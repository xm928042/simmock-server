<!--
  数据银行「操作」编辑弹窗。
  为什么必须独立成一个组件：前后置步骤行上的 ✏️ 要求「只开这个操作的编辑弹窗，
  不开数据银行抽屉」。但 Element Plus 的 el-drawer 首开前不渲染 body（rendered 门），
  弹窗只要还挂在抽屉模板里，就必然连带把抽屉打开（此前就是靠 openOpById 先
  bankVisible=true 才画得出来）。抽出后抽屉与步骤行复用同一份表单，两边口径一致。
  ============================ Code 卡改造 ============================
  改造成调试闭环：**写 SQL → 试运行（不用保存）→ 在结果预览里点值回填成变量 → 保存**。
  四件事与它们的**承重前提**（改动时先读这四条，违反即返工）：
  1) **写操作必须「先计数 → 带票确认」两跳，且防重**。
  `previewOperation` 在 is_write=true 时第一次**只跑计数、绝不执行**，回
  `need_confirm` + `confirm_token`；确认后**重发同一请求**带
  `confirm_write/confirm_token` 才真执行（后端票据一次性，重放 409）。
  防重三道闸：`:loading` + 同步 `if (runLoading) return` + 请求序号丢弃
  （`runSeq`）。少任何一道，「快速点两下 ▶ = 两次写入」。
  2) **点值回填必须判 `kind` 而非 `typeof value`**。`PickableBodyBox` 发的
  `{path, value, kind}`：json 叶子也可能是字符串（`typeof` 判不出来），
  而 `kind:'text'` 的 path 恒为 `$.body`、value 是**整行字符串**。
  见 `applyPick` 里那段注释 —— 分派逻辑在**弹窗层**（组件无从知道自己挂
  db 还是 http 侧）。
  3) **http 侧的路径要补 `$.body` 前缀**。§4.7 裁决 http 预览只显示 body，
  所以 json 叶子的 path 是**相对 body** 的（`$.data.token`），而 capture
  是对**整个 result**（`{status, headers, body}`）求值的，真路径是
  `$.body.data.token`。漏这一步 = 静默零命中（→ 变量 null，无报错）。
  4) **`regex` 往返不得丢失**。映射在 `utils/opCaptureRules.ts`（展开式，
  有断言钉住），**不要**在本文件里再手抄一份字段表 —— 那正是当初
  「编辑任一已有操作再保存，所有正则静默消失」的成因。
  为什么编辑器用 textarea 而不用 TemplateEditor(Monaco)：那个组件注册的是
  **模板 DSL** 的自定义 Monarch（LANG_ID='simmock-template'），拿来写 SQL
  会高亮成模板语法。Code 卡的深色外壳（#1e1e1e/#3e3e3e/圆角12）由
  `CodeTemplateCard` 提供，编辑器本体只需要一个同样深色的 textarea。
  Monaco 仍被用到，但只用在**格式化判定关键字**那一处（`utils/sqlTokens.ts`，
  按需动态 import，不进首屏）。
  搬来时顺带修掉的三处（都在本组件内闭环，不影响外部）：
  「用上次试运行结果填充」那个全局 tester 卡片已删：样例自动来自
  **本弹窗自己的**试运行结果，跨操作串味的可能从根上没了（父组件不再传
  lastRun，理由见 props 的注释）。
  ============================ 样式清理 ============================
  `.op-code-input` 抽到 styles/theme.css 的**全局**定义（本地副本已删）。
  全局变量页的「放大查看」弹窗要复用同一套暗色代码框；留在本组件 scoped 里
  那边拿不到，只能重抄一份，而重抄的那份迟早会漂。声明逐字未改，变的只是
  作用域（详见 theme.css 里那段注释）。
  放大弹窗上那个 `class="op-expand-dark"` 是**死类**：全仓零条 CSS 定义它，
  挂在那儿纯属误导（看着像弹窗壳有暗色样式，其实暗色来自内部 textarea）。
  已删。删之前 grep 过全仓 src/ + scripts/ + docs/，只有这一处使用。
-->
<template>
  <el-dialog
    v-model="dialogVisible"
    class="db-op-dialog"
    :title="opForm.id ? t('bankOp.titleEdit') : t('bankOp.titleNew')"
    width="min(920px, 94vw)"
    append-to-body
    :close-on-click-modal="false"
  >
    <el-form :model="opForm" label-width="90px" size="small">
      <el-form-item :label="t('common.field.name')" required>
        <el-input v-model="opForm.name" maxlength="100" :disabled="readonly" />
      </el-form-item>
      <el-form-item :label="t('bankOp.type')" required>
        <el-radio-group v-model="opForm.op_type" :disabled="!!opForm.id || readonly">
          <el-radio-button value="db_query">{{ t('bankOp.typeDbQuery') }}</el-radio-button>
          <el-radio-button value="redis_cmd">{{ t('bankOp.typeRedisCmd') }}</el-radio-button>
          <el-radio-button value="http_request">{{ t('bankOp.typeHttpRequest') }}</el-radio-button>
        </el-radio-group>
      </el-form-item>

      <el-form-item :label="t('bankOp.owningSet')">
        <el-select
          v-model="opForm.set_slug"
          :disabled="readonly"
          :placeholder="t('bankOp.owningSetPlaceholder')"
          @change="onOwningSetChange"
        >
          <el-option
            v-for="s in availableSets"
            :key="s.slug"
            :label="`${s.name} (${s.slug})`"
            :value="s.slug"
          />
        </el-select>
      </el-form-item>

      <template v-if="opForm.op_type === 'db_query'">
        <el-form-item :label="t('bankOp.datasource')" required>
          <el-select v-model="opForm.datasource_id" :disabled="readonly" :placeholder="t('bankOp.datasourcePlaceholder')">
            <el-option v-for="d in dbDatasources" :key="d.id" :value="d.id"
              :disabled="d.preset_enabled === false || d.is_enabled === false"
              :label="`${d.source === 'system' ? t('bankOp.systemPrefix') : ''}${d.name}（${d.host}:${d.port}/${d.database_name}）`" />
          </el-select>
        </el-form-item>
        <el-alert v-if="selectedDsDisabledReason" type="warning" :closable="false" show-icon
          :title="selectedDsDisabledReason" class="op-ds-warn" />

        <!-- SQL Code 卡：头栏（左 类型标识·行数 / 右 ✎⧉⛶ ▶ ✦）→ 编辑器 → 预览 -->
        <el-form-item :label="opForm.is_write ? t('bankOp.sqlLabelWrite') : t('bankOp.sqlLabelRead')" required>
          <code-template-card
            class="op-code-card"
            :preview-collapsed="previewCollapsed"
            @toggle-preview="togglePreviewCollapsed"
          >
            <template #format>
              <span class="cc-type">SQL</span>
              <span class="cc-sep">·</span>
              <!--
                超时 / 行数上限：原本在下方表单里（两行、各带标签），现在收进
                头部替代信息量很低的「N 行」。

                行内就地编辑：默认纯文本，点击原地换成输入框，失焦/回车确认、
                Esc 取消。不用 popover（浮层会遮住下方编辑器、还得再点一次才能
                关闭），也不用 el-input-number 的上下加减控件（头部空间窄，
                加减按钮挤掉数值；且它 type=number 时浏览器还会自带 spinner）。
                用普通 text input + inputmode=numeric，无任何附加控件。
              -->
              <span
                class="cc-knob"
                :class="{ 'is-readonly': readonly, 'is-editing': editingKnob === 'timeout' }"
                role="button"
                :tabindex="readonly ? -1 : 0"
                @click="startEditKnob('timeout')"
                @keydown.enter.prevent="startEditKnob('timeout')"
              >
                <template v-if="editingKnob === 'timeout'">
                  <input
                    ref="knobInputEl"
                    v-model="knobDraft"
                    class="cc-knob-input"
                    type="text"
                    inputmode="numeric"
                    :aria-label="t('bankOp.timeoutAria')"
                    @click.stop
                    @blur="commitKnob('timeout', 100, 30000)"
                    @keydown.enter.prevent.stop="commitKnob('timeout', 100, 30000)"
                    @keydown.esc.prevent.stop="cancelKnob"
                  >
                  <span class="cc-knob-unit">ms</span>
                </template>
                <template v-else>{{ t('bankOp.timeoutLabel') }} <b>{{ opForm.timeout_ms }}</b> ms</template>
              </span>
              <span
                v-if="opForm.op_type === 'db_query'"
                class="cc-knob"
                :class="{ 'is-readonly': readonly, 'is-editing': editingKnob === 'maxRows' }"
                role="button"
                :tabindex="readonly ? -1 : 0"
                @click="startEditKnob('maxRows')"
                @keydown.enter.prevent="startEditKnob('maxRows')"
              >
                <template v-if="editingKnob === 'maxRows'">
                  <input
                    ref="knobInputEl"
                    v-model="knobDraft"
                    class="cc-knob-input"
                    type="text"
                    inputmode="numeric"
                    :aria-label="t('bankOp.maxRowsAria')"
                    @click.stop
                    @blur="commitKnob('maxRows', 1, 1000)"
                    @keydown.enter.prevent.stop="commitKnob('maxRows', 1, 1000)"
                    @keydown.esc.prevent.stop="cancelKnob"
                  >
                </template>
                <template v-else>{{ t('bankOp.maxRowsLabel') }} <b>{{ opForm.max_rows }}</b></template>
              </span>
              <el-tag v-if="opForm.is_write" size="small" type="danger" effect="dark">{{ t('bankOp.writeTag') }}</el-tag>
            </template>
            <template #actions>
              <el-tooltip :content="t('common.action.format')" placement="top">
                <el-button size="small" link class="cc-btn" :loading="formatting === 'sql'" :disabled="readonly" @click="onFormat('sql')">
                  <el-icon><brush /></el-icon>
                </el-button>
              </el-tooltip>
              <el-tooltip :content="t('bankOp.copySql')" placement="top">
                <el-button size="small" link class="cc-btn" @click="onCopy(opForm.sql_text, 'SQL')">
                  <el-icon><document-copy /></el-icon>
                </el-button>
              </el-tooltip>
              <el-tooltip :content="t('common.action.expand')" placement="top">
                <el-button size="small" link class="cc-btn" :disabled="readonly" :aria-label="t('common.action.expand')" @click="expandField = 'sql'">
                  <el-icon><full-screen /></el-icon>
                </el-button>
              </el-tooltip>
              <!-- 代码区 light/dark：只切外观，只读态也允许 -->
              <el-tooltip :content="codeThemeStore.theme === 'dark' ? t('common.action.codeThemeToLight') : t('common.action.codeThemeToDark')" placement="top">
                <el-button size="small" link class="cc-btn" :aria-label="codeThemeStore.theme === 'dark' ? t('common.action.codeThemeToLight') : t('common.action.codeThemeToDark')" @click="codeThemeStore.toggle()">
                  <el-icon>
                    <span class="mp-icon-swap mp-icon-swap--theme" aria-hidden="true">
                      <span class="mp-icon-swap__layer mp-icon-swap__layer--sun" :class="{ 'is-visible': codeThemeStore.theme === 'light' }" data-mp-motion-preserve><Sunny /></span>
                      <span class="mp-icon-swap__layer mp-icon-swap__layer--moon" :class="{ 'is-visible': codeThemeStore.theme === 'dark' }" data-mp-motion-preserve><Moon /></span>
                    </span>
                  </el-icon>
                </el-button>
              </el-tooltip>
              <span class="cc-sep" />
              <el-tooltip :content="runTip" placement="top">
                <!-- span 包一层：disabled 的按钮不派发 mouseenter，tooltip 会失灵 -->
                <span>
                  <!--
                    仅图标 + 中性色。文字「试运行」去掉后头部收紧，可发现性靠
                    tooltip（runTip）补。

                    颜色：**不用蓝色**。早先这里用 type="primary"（蓝底白字），
                    但深色卡（#1e1e1e）上那一块蓝格外跳；同时原先的备选
                    plain（浅蓝底 + 浅天蓝字）实测对比度只有 1.37:1，读不出来。

                    现在的做法：去掉 type，用 .cc-run 自己定一套中性配色 ——
                    浅边框 + 亮文字 + 极淡底，靠边框和亮度与旁边的 link 辅助
                    按钮区分（辅助按钮无边框、无底），保持「主操作」的层级感
                    又不引入色相。
                  -->
                  <el-button
                    size="small" class="cc-run"
                    :loading="runLoading" :disabled="readonly || runDisabled" @click="onRun"
                  >
                    <el-icon><video-play /></el-icon>
                  </el-button>
                </span>
              </el-tooltip>
            </template>
            <template #editor>
              <var-text-area
                :model-value="opForm.sql_text ?? ''" class="op-var-code" :rows="6"
                :class="{ 'is-invalid': formatErr?.field === 'sql' }"
                tone="dark"
                :readonly="readonly"
                :project-id="projectId" :api-id="apiId ?? null"
                :scene="apiId ? 'api_step' : 'bank_step'"
                :placeholder="opForm.is_write
                  ? t('bankOp.sqlPlaceholderWrite')
                  : t('bankOp.sqlPlaceholderRead')"
                @update:model-value="opForm.sql_text = $event"
              />
              <inline-error-hint
                v-if="formatErr?.field === 'sql'"
                :title="formatErr.title" :detail="formatErr.detail" :location="formatErr.location"
              />
            </template>
            <template v-if="hasPreview" #preview>
              <p class="cc-preview-status">
                <el-tag v-if="runError" size="small" type="danger">{{ t('common.state.failed') }}</el-tag>
                <el-tag v-else size="small" type="success">{{ runView.status }}</el-tag>
                <span v-if="runElapsed" class="cc-dim">{{ runElapsed }} ms</span>
              </p>
              <el-alert v-if="runError" type="error" :closable="false" :title="runError" class="cc-err-alert" />
              <template v-else>
                <pickable-body-box
                  :text="runView.body" :format="runView.kind"
                  :truncated="runView.truncated"
                  :pickable="!readonly"
                  :target-kind="dragKind"
                  :target-path="dragPath"
                  :test-derived="testDerived"
                  max-height="320px"
                  :empty-text="t('bankOp.emptyResult')"
                  @pick="applyPick" @pick-range="applyPick"
                />
                <div v-if="captureEntries.length" class="cc-capture">
                  <span class="cc-dim">{{ t('bankOp.captureLabel') }}</span>
                  <el-tag v-for="c in captureEntries" :key="c.name" size="small" type="info">
                    {{ c.name }} = {{ c.value }}
                  </el-tag>
                </div>
                <!-- 预算耗尽被短路的规则条数（否则与"真没捕获到"不可区分） -->
                <div v-if="runCaptureSkipped > 0" class="cc-capture">
                  <span class="cc-dim">{{ t('bankOp.captureSkipped', { n: runCaptureSkipped }) }}</span>
                </div>
              </template>
            </template>
          </code-template-card>
        </el-form-item>

        <el-form-item :label="t('bankOp.allowWrite')">
          <el-switch v-model="opForm.is_write" :disabled="readonly" />
          <span class="db-hint">{{ t('bankOp.allowWriteHint') }}</span>
        </el-form-item>
      </template>

      <template v-else-if="opForm.op_type === 'redis_cmd'">
        <el-form-item :label="t('bankOp.datasource')" required>
          <el-select v-model="opForm.datasource_id" :disabled="readonly" :placeholder="t('bankOp.datasourcePlaceholder')">
            <el-option v-for="d in redisDatasources" :key="d.id" :value="d.id"
              :disabled="d.preset_enabled === false || d.is_enabled === false"
              :label="`${d.source === 'system' ? t('bankOp.systemPrefix') : ''}${d.name}（${d.host}:${d.port}/${d.database_name}）`" />
          </el-select>
        </el-form-item>
        <el-alert v-if="selectedDsDisabledReason" type="warning" :closable="false" show-icon
          :title="selectedDsDisabledReason" class="op-ds-warn" />
        <el-form-item :label="t('bankOp.redisCommandLabel')" required>
          <div class="op-redis-cmd-row">
            <el-input
              v-model="opForm.redis_command"
              :disabled="readonly"
              :placeholder="t('bankOp.redisCommandPlaceholder')"
              maxlength="64"
            />
            <el-input-number
              v-model="opForm.timeout_ms"
              :disabled="readonly"
              :min="100"
              :max="30000"
              :step="500"
              :aria-label="t('bankOp.timeoutAria')"
              controls-position="right"
            />
            <el-button
              size="small"
              type="primary"
              :loading="runLoading"
              :disabled="readonly || runDisabled"
              @click="onRun"
            >
              <el-icon><video-play /></el-icon>{{ t('bankOp.run') }}
            </el-button>
          </div>
        </el-form-item>
        <el-form-item :label="t('bankOp.redisArgsLabel')">
          <var-text-area
            :model-value="opForm.redisArgsText"
            class="op-var-code"
            :rows="4"
            tone="dark"
            :readonly="readonly"
            :project-id="projectId"
            :api-id="apiId ?? null"
            :scene="apiId ? 'api_step' : 'bank_step'"
            :placeholder="t('bankOp.redisArgsPlaceholder')"
            @update:model-value="opForm.redisArgsText = $event"
          />
        </el-form-item>
        <el-form-item :label="t('bankOp.allowWrite')">
          <el-switch v-model="opForm.is_write" :disabled="readonly" />
          <span class="db-hint">{{ t('bankOp.redisAllowWriteHint') }}</span>
        </el-form-item>
        <el-alert
          v-if="redisLooksLikeWrite && !opForm.is_write"
          type="warning"
          :closable="false"
          show-icon
          class="op-ds-warn"
        >
          <template #title>
            <span>{{ t('bankOp.redisWriteCommandHint', { cmd: (opForm.redis_command || '').trim().toUpperCase() }) }}</span>
            <el-button
              v-if="!readonly"
              link
              type="warning"
              size="small"
              @click="opForm.is_write = true"
            >{{ t('bankOp.redisEnableWriteBtn') }}</el-button>
          </template>
        </el-alert>
        <el-form-item v-if="hasPreview">
          <div class="op-redis-preview">
            <p class="cc-preview-status">
              <el-tag v-if="runError" size="small" type="danger">{{ t('common.state.failed') }}</el-tag>
              <el-tag v-else size="small" type="success">{{ runView.status }}</el-tag>
              <span v-if="runElapsed" class="cc-dim">{{ runElapsed }} ms</span>
            </p>
            <el-alert v-if="runError" type="error" :closable="false" :title="runError" class="cc-err-alert" />
            <template v-else>
              <pickable-body-box
                :text="runView.body" :format="runView.kind"
                :truncated="runView.truncated"
                :pickable="!readonly"
                :target-kind="dragKind"
                :target-path="dragPath"
                :test-derived="testDerived"
                max-height="260px"
                :empty-text="t('bankOp.emptyResult')"
                @pick="applyPick" @pick-range="applyPick"
              />
              <div v-if="captureEntries.length" class="cc-capture">
                <span class="cc-dim">{{ t('bankOp.captureLabel') }}</span>
                <el-tag v-for="c in captureEntries" :key="c.name" size="small" type="info">
                  {{ c.name }} = {{ c.value }}
                </el-tag>
              </div>
              <div v-if="runCaptureSkipped > 0" class="cc-capture">
                <span class="cc-dim">{{ t('bankOp.captureSkipped', { n: runCaptureSkipped }) }}</span>
              </div>
            </template>
          </div>
        </el-form-item>
      </template>

      <template v-else>
        <!-- 一个深色框装下整个请求：方法 + URL + 试运行在第一行，页签条第二行，
             编辑器与实时预览在下。采用 SimMock 统一的 URL 行 + 页签区形态 ——
             拆成「白底上的方法行 / 白底上的 URL 行 / 一张深色卡」三块时，看起来是
             三个各管一段的物体；合成一块之后「这个请求长什么样」一眼看完。

             原来是三张各自带卡壳的卡（URL/Headers/Body），三个问题：
             ① 不是每个请求都有 Body（GET/DELETE 常见），三张卡却永远全占一屏；
             ② 实时预览挂在 Body 卡上，切去改 Headers 就看不见刚跑出来的结果；
             ③ ✎/⧉/⛶ 三个动作在三张卡上各出现一遍。

             ▶ 试运行放第一行（URL 右侧）而不是某个页签里：试运行与当前在
             哪个页签无关，任何页签下都得能点；塞进页签就会只对那一个可见。
             label 用「请求」而不是「URL」：这一行里现在有方法、URL、试运行三样，
             必填标记盖的是整行（真正必填的只有 URL，方法有默认值）。 -->
        <el-form-item :label="t('bankOp.requestLabel')" required>
          <code-template-card
            class="op-code-card"
            :preview-collapsed="previewCollapsed"
            @toggle-preview="togglePreviewCollapsed"
          >
            <template #top>
              <div class="op-req-row">
                <!-- 原生 select 而不是 el-select：EP 那套 wrapper 的底色/描边走自己的
                     变量与规则，在深色卡上要一路覆盖，而覆盖一旦不生效就是一块白。
                     原生控件 + 自己的类，样式 100% 可控。 -->
                <select
                  v-model="opForm.http_method" class="op-native-sel op-method"
                  :disabled="readonly" :aria-label="t('bankOp.methodAria')"
                >
                  <option v-for="m in ['GET', 'POST', 'PUT', 'PATCH', 'DELETE']" :key="m" :value="m">{{ m }}</option>
                </select>
                <!-- VarInput 是多根模板（fragment）：class/aria-label 会被丢弃并告警，
                     皮肤与无障碍名只能落在外层（.trc-path-field 同做法）。 -->
                <div class="op-url-field" role="group" :aria-label="t('bankOp.urlAria')">
                  <var-input
                    :model-value="opForm.http_url ?? ''" plain
                    tone="dark"
                    :trigger-offset-right="68"
                    placeholder="https://example.com/api/xxx" :readonly="readonly"
                    :project-id="projectId" :api-id="apiId ?? null"
                    :scene="apiId ? 'api_step' : 'bank_step'"
                    @update:model-value="opForm.http_url = $event"
                  />
                  <span class="op-url-acts">
                    <el-tooltip :content="t('bankOp.copyUrl')" placement="top">
                      <el-button size="small" link class="cc-btn" @click="onCopy(opForm.http_url || '', 'URL')">
                        <el-icon><document-copy /></el-icon>
                      </el-button>
                    </el-tooltip>
                    <el-tooltip :content="t('common.action.expand')" placement="top">
                      <el-button size="small" link class="cc-btn" :disabled="readonly" :aria-label="t('common.action.expand')" @click="expandField = 'url'">
                        <el-icon><full-screen /></el-icon>
                      </el-button>
                    </el-tooltip>
                  </span>
                </div>
                <el-tooltip :content="runTip" placement="top">
                  <span>
                    <el-button
                      size="small" type="primary" class="op-run"
                      :loading="runLoading" :disabled="readonly || runDisabled" @click="onRun"
                    >
                      <el-icon><video-play /></el-icon>{{ t('bankOp.run') }}
                    </el-button>
                  </span>
                </el-tooltip>
              </div>
            </template>

            <template #format>
              <HttpTabs
                v-model="activeTab"
                id-prefix="op"
                :tabs="httpTabs"
                :aria-label="t('bankOp.tabsAria')"
              />
            </template>

            <template #actions>
              <el-tooltip :content="fmtTip" placement="top">
                <span>
                  <el-button
                    size="small" link class="cc-btn" :loading="formatting === fmtField"
                    :disabled="readonly || !canFormat" @click="onFormat(fmtField)"
                  >
                    <el-icon><brush /></el-icon>
                  </el-button>
                </span>
              </el-tooltip>
              <el-tooltip :content="t('bankOp.copyTabTip')" placement="top">
                <span>
                  <el-button size="small" link class="cc-btn" :disabled="readonly || !canCopyTab" @click="onCopyTab()">
                    <el-icon><document-copy /></el-icon>
                  </el-button>
                </span>
              </el-tooltip>
              <el-tooltip :content="t('common.action.expand')" placement="top">
                <span>
                  <el-button size="small" link class="cc-btn" :disabled="readonly || !canExpandTab" @click="onExpandTab()">
                    <el-icon><full-screen /></el-icon>
                  </el-button>
                </span>
              </el-tooltip>
            </template>

            <template #editor>
              <!-- v-show 而不是 hidden 属性：.pane 的 display:flex 会赢过 hidden
                   （原型里实测踩过——三个面板同时显示）。v-show 还顺带保住每个
                   文本框的光标/滚动/撤销栈。 -->
              <div v-show="activeTab === 'params'" id="op-pane-params" role="tabpanel" aria-labelledby="op-tab-params">
                <body-kv-rows
                  v-model="paramRows" mode="params" :project-id="projectId" :readonly="readonly"
                  vars-enabled :api-id="apiId ?? null"
                />
              </div>

              <div v-show="activeTab === 'headers'" id="op-pane-headers" role="tabpanel" aria-labelledby="op-tab-headers">
                <div class="op-fmt-row">
                  <div class="op-fmt-group">
                    <button
                      type="button" class="op-fmt-btn"
                      :class="{ 'is-on': headersMode === 'table' }"
                      :disabled="readonly"
                      @click="switchHeadersMode('table')"
                    >{{ t('bodyKvRows.modeTable') }}</button>
                    <button
                      type="button" class="op-fmt-btn"
                      :class="{ 'is-on': headersMode === 'json' }"
                      :disabled="readonly"
                      @click="switchHeadersMode('json')"
                    >{{ t('bodyKvRows.modeJson') }}</button>
                  </div>
                </div>
                <body-kv-rows
                  v-if="headersMode === 'table'"
                  :model-value="headerRows" mode="headers" :project-id="projectId" :readonly="readonly"
                  vars-enabled :api-id="apiId ?? null"
                  :scene="apiId ? 'api_step' : 'bank_step'"
                  @update:model-value="onHeaderRowsUpdate"
                />
                <var-text-area
                  v-else
                  :model-value="opForm.httpHeadersText ?? ''" class="op-var-code" :rows="4"
                  :class="{ 'is-invalid': formatErr?.field === 'headers' }"
                  tone="dark"
                  :readonly="readonly" :project-id="projectId" :api-id="apiId ?? null"
                  :scene="apiId ? 'api_step' : 'bank_step'"
                  placeholder='{"Authorization": "Bearer xxx"}'
                  @update:model-value="opForm.httpHeadersText = $event"
                />
                <inline-error-hint
                  v-if="formatErr?.field === 'headers'"
                  :title="formatErr.title" :detail="formatErr.detail" :location="formatErr.location"
                />
              </div>

              <div v-show="activeTab === 'body'" id="op-pane-body" role="tabpanel" aria-labelledby="op-tab-body">
                <div class="op-fmt-row">
                  <!-- 不用 el-radio-button：EP 那套的底色/描边走自己的变量与规则，
                       在深色卡上要靠一路覆盖才能变深，而覆盖一旦不生效就是一块白
                       （用户连着五轮反馈的就是它）。改成普通 button + 自己的类，
                       样式 100% 可控。ARIA 按 radio 组补：roving tabindex + 方向键。 -->
                  <div class="op-fmt-group" role="radiogroup" :aria-label="t('bankOp.bodyFormatAria')" @keydown="onFmtKeydown">
                    <button
                      v-for="f in BODY_FORMATS" :key="f.value" type="button" class="op-fmt-btn"
                      :class="{ 'is-on': bodyFormat === f.value }"
                      role="radio" :aria-checked="bodyFormat === f.value ? 'true' : 'false'"
                      :tabindex="bodyFormat === f.value ? 0 : -1"
                      :disabled="readonly" @click="bodyFormat = f.value"
                    >
                      {{ f.label }}
                    </button>
                  </div>
                  <select
                    v-if="bodyFormat === 'raw'" v-model="bodyRawType"
                    class="op-native-sel op-fmt-raw" :disabled="readonly" :aria-label="t('bankOp.rawTypeAria')"
                  >
                    <option v-for="r in RAW_TYPES" :key="r.value" :value="r.value">{{ r.label }}</option>
                  </select>
                </div>

                <p v-if="bodyFormat === 'none'" class="op-pane-note">
                  {{ t('bankOp.bodyNoneHint') }}
                </p>
                <template v-else-if="bodyFormat === 'raw'">
                  <var-text-area
                    :model-value="opForm.http_body ?? ''" class="op-var-code" :rows="6"
                    :class="{ 'is-invalid': formatErr?.field === 'body' }"
                    tone="dark"
                    :readonly="readonly" :project-id="projectId" :api-id="apiId ?? null"
                    :scene="apiId ? 'api_step' : 'bank_step'"
                    :placeholder="rawPlaceholder"
                    @update:model-value="opForm.http_body = $event"
                  />
                  <inline-error-hint
                    v-if="formatErr?.field === 'body'"
                    :title="formatErr.title" :detail="formatErr.detail" :location="formatErr.location"
                  />
                </template>
                <template v-else-if="bodyFormat === 'urlencoded'">
                  <body-kv-rows
                    v-model="urlencRows" mode="urlencoded" :project-id="projectId" :readonly="readonly"
                    vars-enabled :api-id="apiId ?? null"
                    :scene="apiId ? 'api_step' : 'bank_step'"
                  />
                </template>
                <template v-else-if="bodyFormat === 'form_data'">
                  <body-kv-rows
                    v-model="formDataRows" mode="form_data" :project-id="projectId" :readonly="readonly"
                    vars-enabled :api-id="apiId ?? null"
                    :scene="apiId ? 'api_step' : 'bank_step'"
                  />
                </template>
              </div>
            </template>

            <!-- 实时预览：从 Body 卡上摘下来常驻，切到任何页签都看得见。
                 响应正文就是 body（§4.7 裁决 A 案），点值回填的路径也是相对 body 的
                 （见文件头承重前提 3） -->
            <template v-if="hasPreview" #preview>
              <p class="cc-preview-status">
                <el-tag v-if="runError" size="small" type="danger">{{ t('common.state.failed') }}</el-tag>
                <el-tag v-else size="small" type="success">{{ runView.status }}</el-tag>
                <span v-if="runElapsed" class="cc-dim">{{ runElapsed }} ms</span>
              </p>
              <el-alert v-if="runError" type="error" :closable="false" :title="runError" class="cc-err-alert" />
              <template v-else>
                <pickable-body-box
                  :text="runView.body" :format="runView.kind"
                  :truncated="runView.truncated"
                  :pickable="!readonly"
                  :target-kind="dragKind"
                  :target-path="dragPath"
                  :test-derived="testDerived"
                  max-height="320px"
                  :empty-text="t('bankOp.emptyResp')"
                  @pick="applyPick" @pick-range="applyPick"
                />
                <div v-if="captureEntries.length" class="cc-capture">
                  <span class="cc-dim">{{ t('bankOp.captureLabel') }}</span>
                  <el-tag v-for="c in captureEntries" :key="c.name" size="small" type="info">
                    {{ c.name }} = {{ c.value }}
                  </el-tag>
                </div>
                <!-- 预算耗尽被短路的规则条数（否则与"真没捕获到"不可区分） -->
                <div v-if="runCaptureSkipped > 0" class="cc-capture">
                  <span class="cc-dim">{{ t('bankOp.captureSkipped', { n: runCaptureSkipped }) }}</span>
                </div>
              </template>
            </template>
          </code-template-card>
        </el-form-item>
        <el-form-item :label="t('bankOp.httpTimeoutLabel')">
          <div class="op-http-opts">
            <el-input-number
              v-model="opForm.timeout_ms"
              :disabled="readonly"
              :min="100"
              :max="60000"
              :step="500"
              :aria-label="t('bankOp.timeoutAria')"
              controls-position="right"
            />
            <span class="op-http-opt-label">{{ t('bankOp.httpFollowRedirects') }}</span>
            <el-switch v-model="opForm.http_follow_redirects" :disabled="readonly" />
          </div>
        </el-form-item>
      </template>

      <!-- 变量表：点值回填的落点。活动行是承重概念，必须有键盘路径（上下方向键）。

           包在 el-form-item 里（label 留空）而不是裸 div：裸 div 会被 el-form 当成
           无标签槽的子元素，整块从 x=form 左边界起排，比上面所有表单项的内容列
           整整左探一个 label-width，看上去就是「歪的」。Element Plus 对
           「无 label 无 label slot」的 form-item 会把表单的 label-width 写进
           .el-form-item__content 的 margin-left（form-item 源码里那一行
           `if (!props.label && !slots.label) return { marginLeft: labelWidth }`），
           所以它跟着 :59 的 label-width 走，不是写死的数字；顺带白拿
           .el-form-item 的 margin-bottom:18px，表格底边不再贴着「超时(ms)」。 -->
      <el-form-item>
        <div class="op-vars" ref="opVarsEl">
          <div class="db-section-title">
            {{ t('bankOp.varsTitle') }}
            <span class="db-hint">{{ t('bankOp.varsHint') }}</span>
            <el-button v-if="!readonly" size="small" class="op-add-var" @click="addRule()">
              <el-icon><plus /></el-icon>{{ t('bankOp.addVar') }}
            </el-button>
          </div>
          <!--
            「全局」列的静态说明。为什么必须写出来：全局变量的写入
            条件是「本操作被挂到接口的前置/后置步骤 + 该接口被真实调用」，而这套
            机制在改造前**界面上一处都没有**。用户配好 global.bcd、点了试运行、
            全局变量页却没有，只会以为自己规则写错了。
            这里是静态文案、不查当前挂载状态：要知道"有没有接口挂我"得再加一个
            后端接口，为一行说明付这个代价不成比例。
          -->
          <p class="op-var-global-hint">
            <i18n-t keypath="bankOp.varsSetHint" tag="span">
              <template #setRef><code>{{ t('bankOp.refSetExample') }}</code></template>
            </i18n-t>
          </p>
          <div class="op-var-table" role="grid" :aria-label="t('bankOp.varsGridAria')">
            <div class="op-var-head" role="row">
              <span role="columnheader">{{ t('bankOp.colVar') }}</span>
              <span role="columnheader">{{ t('bankOp.colTargetSet') }}</span>
              <span role="columnheader">{{ t('bankOp.colPath') }}</span>
              <span role="columnheader">{{ t('bankOp.colRegex') }}</span>
              <span role="columnheader">{{ t('common.actions') }}</span>
            </div>
            <!-- aria-label 是**行**的：role 族（grid/row/cell）只给读屏结构，不给名字，
                 不写的话焦点落在行上只会念「row」—— 与它承载的信息（这是第几行变量）
                 完全无关。行的可及名是「第 N 行变量」，不塞变量名：名字是行内输入框的
                 内容，会逐字变，让容器名跟着变只会多念一次还没输完的东西。 -->
            <div
              v-for="(r, i) in opForm.captureRules" :key="r.uid"
              class="op-var-row" role="row"
              :class="{ 'is-active': i === activeRule }"
              :aria-label="t('bankOp.rowAria', { n: i + 1 })"
              :aria-selected="i === activeRule" tabindex="0"
              :ref="(el) => setRowEl(i, el as HTMLElement | null)"
              @click="activeRule = i"
              @keydown="onRowKeydown($event, i)"
            >
              <span class="op-var-cell op-var-name" role="cell">
                <span v-if="i === activeRule" class="op-var-caret" aria-hidden="true">▶</span>
                <el-input
                  v-model="r.var" size="small" :readonly="readonly"
                  :placeholder="t('bankOp.varNamePlaceholder')"
                />
              </span>
              <!--
                「全局」复选框，取代手输 `global.` 前缀。前缀那套
                读不出来：用户从模板 ${vars.global.x} 顺手下抄成
                vars.global.latest_user_id，被 VAR_NAME_RE 打回，而报错只说
                "字母开头，仅字母数字下划线"——既不指路也不说明那串是引用形态。
                复选框把"设为全局变量"变成一步可见的动作。
                @click.stop：勾选不该冒泡到行的 @click 去改 activeRule
                点一行末尾的复选框就顺带把"活动行"挪走的话，上面的结果预览
                回填会跟着换目标行，用户毫无预告地填错地方。
              -->
              <span class="op-var-cell op-var-set" role="cell" @click.stop>
                <el-select
                  v-model="r.target_set_slug"
                  size="small"
                  clearable
                  :disabled="readonly"
                  :placeholder="t('bankOp.targetSetDefault')"
                  :aria-label="t('bankOp.rowTargetSetAria', { n: i + 1 })"
                >
                  <el-option
                    v-for="s in availableSets"
                    :key="s.slug"
                    :label="s.slug"
                    :value="s.slug"
                  />
                </el-select>
              </span>
              <span class="op-var-cell op-var-path" role="cell">
                <el-input
                  v-model="r.path" size="small" :readonly="readonly"
                  :placeholder="t('bankOp.pathPlaceholder')"
                />
              </span>
              <span v-if="showRegex(i)" class="op-var-cell op-var-regex" role="cell">
                <el-input
                  v-model="r.regex" size="small" :readonly="readonly"
                  :placeholder="t('bankOp.regexPlaceholder')"
                />
              </span>
              <span v-else class="op-var-cell op-var-regex is-empty" role="cell">
                <button
                  v-if="!readonly" type="button" class="cc-link" @click.stop="revealRegex(r.uid)"
                  :title="t('bankOp.revealRegexTitle')"
                >{{ t('bankOp.revealRegex') }}</button>
              </span>
              <!--
                删的理由是它把**全局** activeRule 显示成**每行一格**：界面上看着像
                「这一行的落点是…」，实际是弹窗级状态，是最坏的组合。它当初留下的
                理由是「键盘用户唯一的显式入口」——那条理由现在不成立了：上下键切
                活动行的路径（onRowKeydown → setActiveRule）是后来加的。
              -->
              <span class="op-var-cell op-var-ops" role="cell">
                <!--
                  图标按钮：测试 / 立即写入本行变量 / 删除，都是纯动作。
                  写入按钮只作用于本行（跑已保存的操作，只把这一行的值落到目标变量集），
                  所以放在行操作栏而不是 SQL 卡工具栏。
                -->
                <el-tooltip :content="testTip" placement="top">
                  <span>
                    <el-button
                      size="small" text :icon="Aim"
                      :loading="testState[r.uid]?.loading || autoRunUid === r.uid"
                      :disabled="!canTest" :aria-label="t('bankOp.rowTestAria', { n: i + 1 })"
                      @click.stop="onTestRule(i)"
                    />
                  </span>
                </el-tooltip>
                <el-tooltip v-if="opForm.id" :content="rowWriteTip(r)" placement="top">
                  <span>
                    <el-button
                      size="small" text :icon="Upload"
                      :loading="rowWriteUid === r.uid"
                      :disabled="rowWriteDisabled(r)"
                      :aria-label="t('bankOp.rowWriteAria', { n: i + 1 })"
                      @click.stop="onWriteRule(i)"
                    />
                  </span>
                </el-tooltip>
                <el-button class="mp-icon-danger" v-if="!readonly" size="small" text @click.stop="removeRule(i)">
                  <el-icon><delete /></el-icon>
                </el-button>
              </span>
              <div v-if="testState[r.uid]?.shown" class="op-var-test">
                <!--
                  过期（D4）：note 条下方那条绿标是**上次测试时**的正则的结论。
                  改了路径或正则就转黄，不让旧结论替当前这条背书。
                  判定在 `isStaleTest`（判据只有 captureTargets.testNoteStale 一处），
                -->
                <el-alert
                  v-if="isStaleTest(r.uid)" type="warning" :closable="false"
                  :title="t('bankOp.staleTest')" class="cc-err-alert"
                />
                <p v-else class="op-var-test-head">
                  <el-tag
                    v-if="testState[r.uid]!.error" size="small" type="danger"
                  >{{ t('bankOp.evalFailed') }}</el-tag>
                  <el-tag
                    v-else-if="!testState[r.uid]!.values.length" size="small" type="info"
                  >{{ t('bankOp.noHit') }}</el-tag>
                  <el-tag
                    v-else-if="testState[r.uid]!.values.length === 1" size="small" type="success"
                  >{{ t('bankOp.hitOne') }}</el-tag>
                  <el-tag v-else size="small" type="warning">{{ t('bankOp.hitN', { n: testState[r.uid]!.values.length }) }}</el-tag>
                  <!--
                    删掉这里的「整段正文 + path + regex」回显：
                    它逐字重复**上一行**输入框里的内容，而这行结论只可能在
                    path/regex 没被改过的时候显示（改过走 isStaleTest 那条
                    黄条），所以两者永远一致 —— 是纯冗余，还把「收起」挤远。
                    快照本身没丢：isStaleTest 判过期、note 条靠它对比。
                  -->
                  <button type="button" class="cc-link" @click.stop="hideTest(r.uid)">{{ t('bankOp.hideTest') }}</button>
                </p>
                <el-alert
                  v-if="testState[r.uid]!.error" type="error" :closable="false"
                  :title="testState[r.uid]!.error" class="cc-err-alert"
                />
                <!--
                  0 命中的出路说明：灰色，不是红框。
                  用 `cc-dim` 而不是 `el-alert`：alert 只有 info/warning/success/error
                  四档，没有一档是「这件事没发生，但你可以改改再试」的灰。
                -->
                <p v-else-if="testState[r.uid]!.hint" class="cc-dim op-var-test-hint">
                  {{ testState[r.uid]!.hint }}
                </p>
                <body-preview-box
                  v-else-if="testState[r.uid]!.values.length"
                  :text="testText(testState[r.uid]!.values)" format="auto" max-height="180px"
                />
              </div>
            </div>
          </div>
          <p v-if="!opForm.captureRules.length" class="db-hint op-var-empty">
            {{ t('bankOp.varsEmpty') }}
          </p>
        </div>
      </el-form-item>

      <!-- 超时 / 行数上限已移进 SQL 卡片头部（替代「N 行」），此处不再重复，
           避免同一个值两处可编辑导致口径打架。 -->
      <el-form-item :label="t('common.field.notes')">
        <el-input v-model="opForm.description" type="textarea" :rows="2" maxlength="500" :disabled="readonly" />
      </el-form-item>
    </el-form>
    <template #footer>
      <div class="op-foot">
        <!-- 这里是「重置表单」：清的是**表单**（SQL / 变量 / 试运行结果）。
             试运行结果没有独立的手动清除入口：重置表单会带上预览区，再点一次 ▶ 也能刷新。 -->
        <el-button v-if="!readonly" size="small" text @click="onResetForm" :icon="RefreshLeft">{{ t('bankOp.resetTitle') }}</el-button>
        <span class="op-foot-right">
          <el-button size="small" @click="dialogVisible = false" :icon="Close">{{ t('common.action.cancel') }}</el-button>
          <el-button size="small" type="primary" :loading="saving" :disabled="readonly || detailLoadFailed || detailLoading" @click="onSaveOp" :icon="Check">{{ t('common.action.save') }}</el-button>
        </span>
      </div>
    </template>
  </el-dialog>

  <!--
    放大编辑：三个多行编辑器共用一个弹窗（字段少，写三份弹窗不值）。
    v-model 走 expandModel 的 getter/setter，编辑内容与卡内实时同步。
    ⚠️ 原先这里挂过一个 `class="op-expand-dark"` —— 全仓零条 CSS 定义它，
    是纯死类。弹窗的暗色来自内部 textarea 的 .op-code-input，
    壳本身仍是 EP 默认浅色弹窗，别再以为外面那层壳有暗色样式。
  -->
  <!--
    放大编辑：换成共享的 CodeExpandDialog（与 ProjectVarsView /
    DataBankDrawer 同一份实现），于是这里也一并有了格式化/自动换行
    v-model:text 走 expandModel 的 getter/setter，编辑内容与卡内 textarea 实时同步；
    readonly 时 setter 自己会挡（见 expandModel 定义处的兜底闸）。
    format 按字段给：sql 走 SQL 那套（utils/sqlFormat），headers/body 是 JSON，
    url 是纯文本（格式化按钮不渲染）。
  -->
  <code-expand-dialog
    v-model="expandVisible"
    v-model:text="expandModel"
    :title="expandTitle"
    :format="expandFormat"
    :readonly="readonly"
    vars-enabled
    :project-id="projectId"
    :api-id="apiId ?? null"
    :scene="apiId ? 'api_step' : 'bank_step'"
    storage-key="simmock:bank-op-expand-wrap"
  />

</template>

<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import { useCodeThemeStore } from '@/stores/codeTheme'
import { ElMessage, ElMessageBox } from 'element-plus'
import { Aim, Brush, Check, Close, Delete, DocumentCopy, FullScreen, Moon, Plus, RefreshLeft, Sunny, Upload, VideoPlay } from '@/components/icons'
import {
  createOperation,
  getOperation,
  listBankSets,
  listDataSources,
  previewOperation,
  runOperation,
  testJsonPath,
  updateOperation,
  type BankOperation,
  type BankVariableSet,
  type DataSource,
  type OperationPreviewPayload,
  type OperationPreviewResult,
} from '@/api/bank'
import BodyPreviewBox from '@/components/common/BodyPreviewBox.vue'
import CodeExpandDialog from '@/components/common/CodeExpandDialog.vue'
import InlineErrorHint from '@/components/common/InlineErrorHint.vue'
import { parseJsonError } from '@/utils/jsonErrorText'
import { useAssistantOverlay } from '@/composables/useAssistantOverlay'
import { useAssistantPageBridgeStore } from '@/stores/assistantPageBridge.ts'
import type { ApplyMode, ApplyPayload, ApplyResult, CaptureDraftResult, PageState } from '@/stores/assistantPageBridge.ts'
import type { BankOpHandoffPayload } from '@/stores/assistantHandoff.ts'
import PickableBodyBox from '@/components/common/PickableBodyBox.vue'
import BodyKvRows from './BodyKvRows.vue'
import CodeTemplateCard from './CodeTemplateCard.vue'
import HttpTabs from '@/components/common/HttpTabs.vue'
import VarInput from './VarInput.vue'
import VarTextArea from './VarTextArea.vue'
import { invalidateBankVars, loadBankVarNames } from '@/utils/bankVarNames'
// 裸数字判定：与放大窗（CodeExpandDialog）、响应模板编辑器共用一份 ——
// 三处的 parse→stringify 都曾被 20 位以上整数换成科学计数法。
import { isBareNumber } from '@/utils/codeFormat'
// 保精度的 JSON 美化（纯文本扫描，数字字面量原样复制）
import { prettyJsonLossless } from '@/utils/jsonPretty'
// P1-6：覆盖确认多字段走 HTML 换行，字段名先转义再拼接。
import { escapeHtml } from '@/utils/highlight'
import {
  applyQueryRows, contentTypeOfFormat, countHeaderKeys, deriveBodyFormat,
  headerRowsFromText, headersTextFromRows, mergeQueryRows,
  queryPairsFromUrl, rowToWire, serializeUrlencoded, setContentTypeHeader, splitUrl,
  wireToRow, BODY_FORMATS, RAW_TYPES,
  type BodyFormat, type BodyFormRow, type RawType,
} from '@/utils/httpBodyFormat'
import { copyToClipboard } from '@/utils/clipboard'
import { userFacingErrorText } from '@/utils/errorText.ts'
import { formatSql } from '@/utils/sqlFormat'
import { loadSqlKeywordSource } from '@/utils/sqlTokens'

import { buildStepTestResult, type StepTestResult } from '@/utils/stepTestFormat'
import { isNonIdempotentHttpMethod, isRedisWriteCommand } from '@/utils/bankOperationResult'
import type { PickDetail, PickRangeDetail } from '@/utils/pickRule'
import {
  buildCaptureRules, capturePathForPick, pickTargetRow, suggestVarName, toFormCaptureRules,
  type FormCaptureRule,
} from '@/utils/opCaptureRules'
import {
  applyGateOpen, canonicalTextFromSource, dragTarget, matchDocument, ruleTestNote,
  testNoteStale, literalInPattern,
  type DerivedTestRequest, type DerivedTestResult, type DragTargetKind,
} from '@/utils/captureTargets'
import {
  countUnavailableText, draftWriteConfirmText, promptRequestContext,
  findJsonDuplicateKeys, formatDuplicateKeyList,
} from '@/utils/bankWriteGuard'
import {
  captureMergeNote,
} from '@/utils/bankOpFormApply.ts'
import {
  planBankOpDraftApply, bankOpFormFingerprint, bankOpPrefillPayload, bankOpFieldLabels,
  bankOpApplyFailureReason, type BankOpDraftConsumeResult,
} from '@/utils/bankOpDraftApply.ts'
import { createBankOpOpenDraftGate } from '@/utils/bankOpOpenDraftGate.ts'
import { applyBankOpCaptureDrafts } from '@/utils/bankOpCaptureDrafts.ts'

const { t } = useI18n()
/** 代码区 light/dark（项目 B） */
const codeThemeStore = useCodeThemeStore()

const props = defineProps<{
  /** 弹窗开关（v-model） */
  modelValue: boolean
  projectId: string
  /** 要编辑的操作行；空 = 新建 */
  op?: BankOperation | null
  /**
   * 只读（公开项目访客）。
   *
   * 关掉的是**所有能改到 opForm 的入口**，缺一不可：▶ 试运行（后端 preview 端点是
   * require_member_strict，访客打过去必然 403；前端也绝不能让它看起来"能点"）、
   * ✦ AI（会产生会话记录）、变量行（点值回填是**写**表单的动作，访客改了也保存不了）、
   * **放大编辑**（⛶ 与它那个 textarea —— 走 expandModel 的 setter，与卡内
   * textarea 是**同一份** opForm，漏了它就等于给访客开了一条绕过所有 `:readonly`
   * 的写入通道；保存虽也守着，但前提是「界面上不可写的就真不可写」）。
   * 每加一个能改 opForm 的控件，都要在这里和组件内 `:disabled="readonly"` /
   * `:readonly="readonly"` 的清单里各落一次。
   */
  readonly?: boolean
  /**
   * 当前接口 id（仅用于模板变量联想与步骤上下文标记）。
   * 写入变量统一按每条捕获规则的 `target_set_slug` 或操作所属变量集落库。
   */
  apiId?: string | null
  /** Optional list of project variable sets supplied by DataBankDrawer. */
  sets?: BankVariableSet[]
  /** Default owning variable set slug for newly created operations. */
  defaultSetSlug?: string
  /**
   * 一次性 AI 卡片 handoff。真类型是 assistantHandoff.ts 的
   * BankOpHandoffPayload，不是 bridge 内部用于卡片匹配的 BankOpDraftPayload。
   * 弹窗打开后只消费一次，父级收到 draft-consumed 后清空 handoff。
   */
  draft?: BankOpHandoffPayload | null
}>()

const emit = defineEmits<{
  (e: 'update:modelValue', v: boolean): void
  /** 保存成功后通知父级刷新（操作名/捕获规则可能已变，步骤下拉要跟着更新） */
  (e: 'saved'): void
  /**
   * 「写入变量」（无接口上下文时渲染成「写入全局」）成功写入后触发。
   * 变量列表在父级（DataBankDrawer 的「变量」Tab）手里，不通知的话它用的还是
   * 打开抽屉时那一份 —— 用户切过去看不到刚写入的变量，会再次以为没写进去。
   */
  (e: 'vars-written'): void
  /** draft 已消费（含用户取消覆盖）：父级据此清空一次性 handoff */
  (e: 'draft-consumed'): void
}>()

const dialogVisible = computed({
  get: () => props.modelValue,
  set: (v: boolean) => emit('update:modelValue', v),
})

// 数据银行操作编辑（含前置/后置步骤里点 ✏️ 打开的形态）。
useAssistantOverlay(() => dialogVisible.value, 'bank-op')

/** 表单里的一个变量行。`uid` 只给 v-for 的 key 与每行求值结果用（不发给后端）。 */
interface RuleRow extends FormCaptureRule {
  uid: number
}

/** 表单模型：Partial<BankOperation> + 展示态字段。
 *
 * http_body_format 等五个（0047）直接走 BankOperation 的字段名，保存时原样带回，
 * 不在表单里另存一份 —— 另存一份就会出现「两份真相对不上」。
 * paramRows / urlencRows / formDataRows 是纯 UI 态，由 watcher 同步回上面那五个。
 */
type OpForm = Partial<BankOperation> & {
  is_write: boolean
  captureRules: RuleRow[]
  httpHeadersText: string
  redisArgsText: string
  http_follow_redirects: boolean
}

let uidSeq = 0
function newRule(patch: Partial<FormCaptureRule> = {}): RuleRow {
  uidSeq += 1
  return { var: '', path: '', regex: '', target_set_slug: undefined, uid: uidSeq, ...patch }
}

/** 打开时按 id 拉到的**未脱敏**那一份（列表行的 Header 值是掩码 "***"）。
 *  重置表单也读它，否则点一下重置就把密钥打回掩码值。 */
const editRow = ref<BankOperation | null>(null)
const datasources = ref<DataSource[]>([])
const loadedSets = ref<BankVariableSet[]>([])
const availableSets = computed<BankVariableSet[]>(() => {
  const source = props.sets && props.sets.length > 0 ? props.sets : loadedSets.value
  if (source.length > 0) {
    return [...source].sort((a, b) => {
      if (a.slug === 'global') return -1
      if (b.slug === 'global') return 1
      return (a.sort_order ?? 0) - (b.sort_order ?? 0) || a.slug.localeCompare(b.slug)
    })
  }
  return [{
    id: 'global',
    project_id: props.projectId,
    slug: 'global',
    name: 'global',
    description: '',
    is_builtin: true,
    sort_order: 0,
    variable_count: 0,
    operation_count: 0,
    created_at: '',
    updated_at: '',
  }]
})

const opForm = ref<OpForm>(blankForm())
const dbDatasources = computed(() => datasources.value.filter((d) => d.db_type !== 'redis'))
const redisDatasources = computed(() => datasources.value.filter((d) => d.db_type === 'redis'))

function onOwningSetChange(slug: string) {
  const hit = availableSets.value.find((s) => s.slug === slug)
  opForm.value.set_slug = slug || 'global'
  opForm.value.set_id = hit && hit.id !== 'global' ? hit.id : undefined
}
/** 当前选中的数据源（含系统行）：停用/预设停用时给出警告，保存与执行由后端闸兜底。 */
const selectedDs = computed(() =>
  datasources.value.find((d) => d.id === opForm.value.datasource_id) ?? null,
)
const selectedDsDisabledReason = computed(() => {
  const d = selectedDs.value
  if (!d) return ''
  if (d.preset_enabled === false) return t('bankOp.dsPresetDisabledWarn')
  if (d.is_enabled === false) return t('bankOp.dsDisabledWarn')
  return ''
})
const saving = ref(false)
/** 详情接口失败时列表行含掩码值，禁止保存回填。 */
const detailLoadFailed = ref(false)
const detailLoading = ref(false)
/**
 * 打开代次与 draft 消费门控。
 * 详情请求未回填前，draft watcher 不得消费：否则 currentSql 是空表单，
 * needsOverwriteConfirm 会把「已有 SQL」误判成不需要确认，详情回填后再冲掉草稿行。
 */
const openDraftGate = createBankOpOpenDraftGate()

function blankForm(): OpForm {
  const defaultSlug = props.defaultSetSlug || 'global'
  const matchedSet = availableSets.value.find((s) => s.slug === defaultSlug)
  return {
    op_type: 'db_query',
    set_slug: defaultSlug,
    set_id: matchedSet && matchedSet.id !== 'global' ? matchedSet.id : undefined,
    http_method: 'GET',
    timeout_ms: 5000,
    max_rows: 1000,
    is_write: false,
    captureRules: [],
    httpHeadersText: '',
    redis_command: 'GET',
    redisArgsText: '',
    http_follow_redirects: false,
    http_body_format: 'raw',
    http_raw_type: 'json',
    http_urlencoded: [],
    http_form_data: [],
    http_body_asset_id: null,
  } as OpForm
}

function fillForm(row: BankOperation): OpForm {
  return {
    ...row,
    set_slug: row.set_slug || 'global',
    is_write: !!row.is_write,
    captureRules: toFormCaptureRules(row.capture_rules).map((r) => ({ ...r, uid: ++uidSeq })),
    httpHeadersText: row.http_headers ? JSON.stringify(row.http_headers) : '',
    redisArgsText: Array.isArray(row.redis_args) ? row.redis_args.join('\n') : '',
    http_follow_redirects: Boolean(row.http_follow_redirects),
  }
}

/**
 * 「已保存的捕获规则」指纹：`onWriteRule` 靠它判断表单有没有未保存的改动。
 * 见该函数里那段注释 —— 没有它，用户改了复选框没保存就点写入，会看到一句
 * 与屏幕上的勾选状态**相反**的结论。
 */
const savedRulesFingerprint = ref('')
/** dirty 基线：详情加载完成 / blankForm / 表单重置 / 保存成功后对齐。 */
const baselineFormFingerprint = ref(bankOpFormFingerprint(opForm.value))
function resetBaseline(): void {
  baselineFormFingerprint.value = bankOpFormFingerprint(opForm.value)
}

/** 当前表单的捕获规则指纹（与 savedRulesFingerprint 同一种算法才能比）。 */
function rulesFingerprint(rules: RuleRow[] | undefined): string {
  const built = buildCaptureRules(rules || [])
  return built.ok ? JSON.stringify(built.rules) : ''
}

/** Parse newline-separated Redis arguments into a string array. */
function parseRedisArgs(text: string): string[] {
  return (text || '')
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter((line) => line.length > 0)
}

/** 打开时把表单里的格式字段搬到 UI 态（页签选中项、键值行、选中的资产）。 */
function syncFormatStateFromForm() {
  const f = opForm.value
  const derived = deriveBodyFormat({
    http_body_format: f.http_body_format,
    http_raw_type: f.http_raw_type,
    http_body: f.http_body,
    http_headers: f.http_headers ?? undefined,
  })
  bodyFormat.value = derived.format
  bodyRawType.value = derived.rawType
  urlencRows.value = (f.http_urlencoded ?? []).map(wireToRow)
  formDataRows.value = (f.http_form_data ?? []).map(wireToRow)
  // Params 从 URL 反解析：查询串的唯一真相在 URL 里（后端也只存 http_url）
  paramRows.value = mergeQueryRows(paramRows.value, queryPairsFromUrl(f.http_url || ''))
  syncContentType()
}

/* ==================== 接口请求：页签 + 正文格式（0047） ==================== */

type HttpTabKey = 'params' | 'headers' | 'body'

const activeTab = ref<HttpTabKey>('headers')
const paramRows = ref<BodyFormRow[]>([])
const urlencRows = ref<BodyFormRow[]>([])
const formDataRows = ref<BodyFormRow[]>([])
const bodyFormat = ref<BodyFormat>('raw')
const bodyRawType = ref<RawType>('json')
const rawPlaceholder = computed(() =>
  bodyRawType.value === 'json' ? '{"key": "value"}'
    : bodyRawType.value === 'xml' ? '<root>\n  <item/>\n</root>' : t('bankOp.rawTextPlaceholder'))

/** Params ↔ URL 双向同步的相等性判据：内容一致就不再赋值，否则两个 watcher 会互相触发。 */
const sameRows = (a: BodyFormRow[], b: BodyFormRow[]) => JSON.stringify(a) === JSON.stringify(b)

watch(paramRows, (rows) => {
  const next = applyQueryRows(opForm.value.http_url || '', rows)
  if (next !== opForm.value.http_url) opForm.value.http_url = next
}, { deep: true })

const headersMode = ref<'table' | 'json'>('table')
const headerRows = ref<BodyFormRow[]>(headerRowsFromText(opForm.value.httpHeadersText || '') ?? [])
let syncingHeadersFromRows = false

function onHeaderRowsUpdate(rows: BodyFormRow[]) {
  headerRows.value = rows
  syncingHeadersFromRows = true
  opForm.value.httpHeadersText = headersTextFromRows(rows)
  void nextTick(() => {
    syncingHeadersFromRows = false
  })
}

function switchHeadersMode(mode: 'table' | 'json') {
  if (headersMode.value === mode) return
  if (mode === 'table') {
    const parsedRows = headerRowsFromText(opForm.value.httpHeadersText || '')
    if (parsedRows === null) {
      ElMessage.warning(t('bodyKvRows.headersJsonInvalidSwitch'))
      return
    }
    headerRows.value = parsedRows
  } else {
    opForm.value.httpHeadersText = headersTextFromRows(headerRows.value)
  }
  headersMode.value = mode
}

watch(() => opForm.value.httpHeadersText, (text) => {
  if (syncingHeadersFromRows) return
  const parsedRows = headerRowsFromText(text || '')
  if (parsedRows !== null && !sameRows(parsedRows, headerRows.value)) {
    headerRows.value = parsedRows
  }
})

watch(() => opForm.value.http_url, (url) => {
  const next = mergeQueryRows(paramRows.value, queryPairsFromUrl(url || ''))
  if (!sameRows(next, paramRows.value)) paramRows.value = next
})

/** urlencoded：序列化后的字符串就是 http_body（执行端零改动的那一半）。
 *
 *  **只在 urlencoded 格式下写**。少了这个判断会出一个很难查的 bug：打开一条 raw
 *  操作时 syncFormatStateFromForm 会把 urlencRows 赋成新数组（内容是 []），而
 *  watcher 按引用比较、照样触发 → http_body 被清成空串 → 用户打开自己那条
 *  raw 操作，正文没了。 */
watch(urlencRows, (rows) => {
  if (bodyFormat.value !== 'urlencoded') return
  opForm.value.http_body = serializeUrlencoded(rows)
}, { deep: true })

/** form-data 的行原样带回（后端按行编码 multipart）。 */
watch(formDataRows, (rows) => {
  opForm.value.http_form_data = rows.map((r) => ({
    key: r.key, value: r.value, enabled: r.enabled,
    type: r.type === 'file' ? 'file' : 'text', asset_id: r.assetId ?? null,
  }))
}, { deep: true })

watch([bodyFormat, bodyRawType], () => {
  opForm.value.http_body_format = bodyFormat.value
  opForm.value.http_raw_type = bodyRawType.value
  syncContentType()
})

/**
 * raw 正文的「切走暂存、切回还原」。
 *
 * 为什么需要：urlencoded 的序列化结果就存在 http_body 里（后端只认那一列），
 * 所以从 raw 切到 urlencoded 再填两行，原来那串 JSON 会被 `a=1&b=2` 覆盖；
 * 直接切回 raw 看到的就不是用户写的东西了，而他会以为「我的 JSON 呢」。
 * 暂存一份、切回时还原，代价是一个 ref。
 */
const rawBodyStash = ref<string | null>(null)
watch(bodyFormat, (f, old) => {
  if (old === 'raw' && f !== 'raw') {
    rawBodyStash.value = opForm.value.http_body ?? ''
    return
  }
  if (f === 'raw' && rawBodyStash.value !== null) {
    opForm.value.http_body = rawBodyStash.value
    rawBodyStash.value = null
  }
})

/**
 * 把格式对应的 Content-Type 写进 Headers JSON 文本。
 *
 * **只在我们有确定值可写时动手**（raw / urlencoded）：form-data 的 boundary 由
 * 执行端生成，前端写任何值都是抢执行端的活。用户那段不是
 * 合法 JSON 时原样不动，只把 chips 变成警示色 —— 覆盖他半截的 JSON 比不同步糟得多。
 */
function syncContentType() {
  const ct = contentTypeOfFormat(
    bodyFormat.value, bodyFormat.value === 'raw' ? bodyRawType.value : null)
  const text = opForm.value.httpHeadersText || ''
  if (!ct) return
  const res = setContentTypeHeader(text, ct)
  if (res.ok && res.text !== text) opForm.value.httpHeadersText = res.text
}


/** 页签徽标数：Headers 用文本行数（沿用原来「N 行」的口径），其余用行数。 */
const httpTabs = computed(() => {
  const f = opForm.value
  const rows = bodyFormat.value === 'form_data' ? formDataRows.value : urlencRows.value
  return [
    // 徽标一律是「会发出去多少条」，不是「编辑器里多少行」：
    //   Params → 启用中的行；Headers → JSON 里的键个数；Body → 表单格式的行数，
    //   raw 没有条目可数（有没有正文看旁边的蓝点）。
    { key: 'params' as HttpTabKey, label: 'Params',
      count: paramRows.value.filter((r) => r.enabled).length },
    { key: 'headers' as HttpTabKey, label: 'Headers',
      count: countHeaderKeys(f.httpHeadersText || '') },
    { key: 'body' as HttpTabKey, label: 'Body',
      count: bodyFormat.value === 'urlencoded' || bodyFormat.value === 'form_data'
        ? rows.filter((r) => r.enabled).length : null },
  ]
})

/** 格式单选的键盘路径（与页签条同一套工艺：roving tabindex + ←/→/Home/End）。 */
function onFmtKeydown(e: KeyboardEvent) {
  const keys = BODY_FORMATS.map((f) => f.value)
  const i = keys.indexOf(bodyFormat.value)
  let next: string | null = null
  if (e.key === 'ArrowRight' || e.key === 'ArrowDown') next = keys[(i + 1) % keys.length]
  else if (e.key === 'ArrowLeft' || e.key === 'ArrowUp') next = keys[(i - 1 + keys.length) % keys.length]
  else if (e.key === 'Home') next = keys[0]
  else if (e.key === 'End') next = keys[keys.length - 1]
  if (!next) return
  e.preventDefault()
  bodyFormat.value = next as BodyFormat
  nextTick(() => {
    const el = document.querySelector('.op-fmt-btn.is-on') as HTMLElement | null
    el?.focus()
  })
}

/** 页签条键盘路径：←/→/Home/End。焦点落在按钮上，不在输入框里，所以不用像变量表
    那样判 event.target —— 那条判据是给行内输入框用的。 */
/* ---- 卡壳右上角三个动作：跟着当前页签走 ---- */
const fmtField = computed<'headers' | 'body'>(() =>
  activeTab.value === 'body' ? 'body' : 'headers')

const canFormat = computed(() => {
  if (activeTab.value === 'headers') return canFormatHeaders.value
  if (activeTab.value === 'body') return bodyFormat.value === 'raw' && bodyRawType.value === 'json'
  return false
})

const fmtTip = computed(() => {
  if (activeTab.value === 'params') return t('bankOp.fmtTipParams')
  if (activeTab.value === 'body' && !(bodyFormat.value === 'raw' && bodyRawType.value === 'json')) {
    return t('bankOp.fmtTipRawJsonOnly')
  }
  return t('common.action.format')
})

const canCopyTab = computed(() =>
  !(activeTab.value === 'body' && ['none', 'form_data'].includes(bodyFormat.value)))

const canExpandTab = computed(() => {
  if (activeTab.value === 'params') return false
  if (activeTab.value === 'body') return ['raw', 'urlencoded'].includes(bodyFormat.value)
  return true
})

function currentTabText(): string {
  if (activeTab.value === 'headers') return opForm.value.httpHeadersText || ''
  if (activeTab.value === 'body') {
    return opForm.value.http_body || ''
  }
  // Params：复制查询串本身
  const { query } = splitUrl(opForm.value.http_url || '')
  return query
}

function onCopyTab() {
  const label = activeTab.value === 'headers' ? 'Headers'
    : activeTab.value === 'body' ? 'Body' : t('bankOp.queryTabLabel')
  onCopy(currentTabText(), label)
}

function onExpandTab() {
  if (activeTab.value === 'headers') { expandField.value = 'headers'; return }
  if (activeTab.value === 'body') { expandField.value = 'body'; return }
}



async function onSaveOp() {
  if (props.readonly || detailLoadFailed.value || detailLoading.value) return
  saving.value = true
  try {
    const f = opForm.value
    // 变量名 / global. 前缀拆分 / regex 三件事一次做完，校验失败给中文提示
    const built = buildCaptureRules(f.captureRules)
    if (!built.ok) {
      ElMessage.error(built.error)
      return
    }
    const captureRules = built.rules
    let headers: Record<string, string> | null = null
    if (f.op_type === 'http_request' && f.httpHeadersText && f.httpHeadersText.trim()) {
      try {
        headers = JSON.parse(f.httpHeadersText)
      } catch {
        ElMessage.error(t('bankOp.headersInvalid'))
        return
      }
    }
    const owningSlug = f.set_slug || props.defaultSetSlug || 'global'
    const owningSet = availableSets.value.find((s) => s.slug === owningSlug)
    const payload: Record<string, unknown> = {
      name: f.name,
      op_type: f.op_type,
      set_slug: owningSlug,
      set_id: f.set_id || (owningSet && owningSet.id !== 'global' ? owningSet.id : undefined),
      description: f.description,
      capture_rules: captureRules,
      timeout_ms: f.timeout_ms,
      is_write: f.op_type === 'http_request' ? false : Boolean(f.is_write),
    }
    if (f.op_type === 'db_query') {
      payload.datasource_id = f.datasource_id
      payload.sql_text = f.sql_text
      payload.max_rows = f.max_rows
    } else if (f.op_type === 'redis_cmd') {
      payload.datasource_id = f.datasource_id
      payload.redis_command = (f.redis_command || '').trim()
      payload.redis_args = parseRedisArgs(f.redisArgsText)
    } else {
      const headerDups = await findJsonDuplicateKeys(f.httpHeadersText || '')
      if (headerDups.length) {
        ElMessage.error(
          t('bankOp.headersDuplicate', { keys: formatDuplicateKeyList(headerDups) }),
        )
        return
      }
      payload.http_method = f.http_method
      payload.http_url = f.http_url
      payload.http_headers = headers
      payload.http_body = f.http_body
      payload.http_body_format = bodyFormat.value
      payload.http_raw_type = bodyRawType.value
      payload.http_urlencoded = urlencRows.value.map(rowToWire)
      payload.http_form_data = formDataRows.value.map(rowToWire)
      payload.http_follow_redirects = Boolean(f.http_follow_redirects)
    }
    const saved = f.id
      ? await updateOperation(props.projectId, f.id, payload as Partial<BankOperation>)
      : await createOperation(props.projectId, payload as Partial<BankOperation>)
    opForm.value.id = saved.data.id
    // 保存成功 ⇒ 库里那份就是眼前这份，指纹对齐。之后 onWriteRule 才敢放行。
    savedRulesFingerprint.value = rulesFingerprint(opForm.value.captureRules)
    resetBaseline()
    ElMessage.success(t('bankOp.saved'))
    dialogVisible.value = false
    emit('saved')
  } finally {
    saving.value = false
  }
}

// ---- 试运行（草稿预览，不落库）----
/**
 * 结果展示形态复用 `stepTestFormat`（http 只显示 body 的口径**不允许**在两处各写
 * 一遍：那里分的是 200KB 截断与四类格式，抄一份必然漂）。
 */
const runView = ref<StepTestResult>(emptyView())
const runError = ref('')
const runElapsed = ref(0)
const runLoading = ref(false)
/** 捕获结果（预览区下方展示）。取不到就空着，不编。 */
const runCapture = ref<Record<string, unknown> | null>(null)
/* 本次因请求预算耗尽被短路的规则条数（0 = 没有发生短路）。 */
const runCaptureSkipped = ref(0)
/**
 * 请求序号。每次 ▶ 自增；响应回来时序号对不上就整份丢弃。
 *
 * 为什么需要它：写操作是**两跳**（计数 → 带票执行），两跳之间隔着红框
 * （用户可能停留几秒）。这期间用户完全可以关掉弹窗、换一个操作、再点 ▶。
 * 没有序号，迟到的第一跳响应会把**别的操作**的结果画到当前卡上 ——
 * 而第二跳可能正在对另一个数据源执行写操作。
 */
let runSeq = 0
let writeSeq = 0
/** 试运行成功后的原始 result：变量行的「测试」用它当样例（自动来自本弹窗）。 */
const lastResult = ref<unknown | null>(null)

function emptyView(): StepTestResult {
  return {
    stepIdx: 0, opName: '', ok: true, ms: 0, status: '',
    kind: 'text', body: '', truncated: false,
    // 本弹窗的 ▶ 试运行走 /preview，**不写任何变量**（写走 onWriteRule 的 /run），
    // 所以这里恒为空 —— 与 hasPreview 的判据一致，不参与渲染。
    writeNote: '',
  }
}

/** 只有试过才有结果；没试过不挂 preview slot（Code 卡也不渲染折叠条）。 */
const hasPreview = computed(() => runView.value.status !== '' || !!runError.value)

const runTip = computed(() => (props.readonly
  ? t('bankOp.runTipReadonly')
  : t('bankOp.runTip')))
const runDisabled = computed(() => {
  if (props.readonly) return true
  if (opForm.value.op_type === 'db_query') {
    return !opForm.value.datasource_id || !opForm.value.sql_text?.trim()
  }
  if (opForm.value.op_type === 'redis_cmd') {
    return !opForm.value.datasource_id || !opForm.value.redis_command?.trim()
  }
  return !opForm.value.http_url?.trim()
})

const rowWriteUid = ref<number | null>(null)

function resolvedRowSetSlug(r: Pick<FormCaptureRule, 'target_set_slug'>): string {
  return (r.target_set_slug || opForm.value.set_slug || 'global').trim() || 'global'
}
function rowWriteReady(r: RuleRow): boolean {
  return !!r.var?.trim() && (!!r.path?.trim() || !!r.regex?.trim())
}
function rowWriteDisabled(r: RuleRow): boolean {
  if (props.readonly || !opForm.value.id || rowWriteUid.value !== null) return true
  return runDisabled.value || !rowWriteReady(r)
}
function rowWriteTip(r: RuleRow): string {
  if (props.readonly) return t('bankOp.rowWriteReadonlyTip')
  if (!rowWriteReady(r)) return t('bankOp.rowWriteNeedRuleTip')
  return t('bankOp.rowWriteSetTip')
}

const redisLooksLikeWrite = computed(() =>
  opForm.value.op_type === 'redis_cmd' && isRedisWriteCommand(opForm.value.redis_command),
)

async function onWriteRule(i: number) {
  const r = opForm.value.captureRules[i]
  if (!r || rowWriteUid.value !== null) return
  if (props.readonly) return
  const opId = opForm.value.id
  if (!opId) return
  if (
    rulesFingerprint(opForm.value.captureRules) !== savedRulesFingerprint.value
    || bankOpFormFingerprint(opForm.value) !== baselineFormFingerprint.value
  ) {
    ElMessage.warning(t('bankOp.rulesUnsaved'))
    return
  }
  if (!rowWriteReady(r)) return
  const varName = r.var.trim()
  const targetSetSlug = resolvedRowSetSlug(r)
  const seq = ++writeSeq
  rowWriteUid.value = r.uid
  try {
    const reqOpts = {
      write_project_vars: true,
      target_var: varName,
      target_set_slug: targetSetSlug,
    }
    let { data } = await runOperation(props.projectId, opId, reqOpts)
    if (seq !== writeSeq) return
    if (data.need_confirm || data.preview_only) {
      const built = buildPayload(null)
      const fallbackPayload: OperationPreviewPayload = 'error' in built
        ? {
            op_type: opForm.value.op_type ?? 'db_query',
            sql_text: opForm.value.sql_text ?? null,
            redis_command: opForm.value.redis_command ?? null,
            redis_args: parseRedisArgs(opForm.value.redisArgsText),
            http_method: opForm.value.http_method ?? null,
            http_url: opForm.value.http_url ?? null,
            timeout_ms: opForm.value.timeout_ms ?? 5000,
            max_rows: opForm.value.max_rows ?? 1000,
            is_write: Boolean(opForm.value.is_write),
          }
        : built
      const ok = await confirmDraftWrite(fallbackPayload, data, undefined)
      if (seq !== writeSeq || !ok) return
      ;({ data } = await runOperation(props.projectId, opId, {
        ...reqOpts,
        confirm_token: data.confirm_token,
      }))
      if (seq !== writeSeq) return
    }
    const writtenKeys = Object.keys(data.written_vars || {})
    const writtenText = writtenKeys.length
      ? t('bankOp.writtenSet', { list: writtenKeys.join(t('common.sep.list')) })
      : ''
    const skipped = data.skipped_vars || []
    const captureSkipped = data.capture_skipped || 0
    const budgetHint = captureSkipped > 0
      ? t('bankOp.budgetMore', { n: captureSkipped })
      : ''
    if (skipped.length) {
      ElMessage.warning(t('bankOp.writtenMixed', {
        written: writtenText || t('bankOp.writtenNone'),
        skipped: skipped.map((sk) => t('bankOp.skippedItem', { name: sk.name, reason: sk.reason }))
          .join(t('common.sep.semicolon')),
      }) + budgetHint)
    } else if (writtenText) {
      ElMessage.success(t('bankOp.writtenDone', { written: writtenText }) + budgetHint)
    } else {
      ElMessage.info(t('bankOp.rowWriteNotCaptured') + budgetHint)
    }
    if (writtenText || skipped.length) {
      invalidateBankVars(props.projectId)
      emit('vars-written')
    }
  } catch (e) {
    if (seq !== writeSeq) return
    const msg = errText(e, t('bankOp.writeFailed'))
    ElMessage.error(/request_ctx/.test(msg) ? t('bankOp.writeNeedsCtx', { msg }) : msg)
  } finally {
    if (seq === writeSeq) rowWriteUid.value = null
  }
}
/** 组装 payload。**不含** confirm_* —— 那两个字段只在确认后那一发里给。 */
function buildPayload(requestCtx?: Record<string, unknown> | null): OperationPreviewPayload | { error: string } {
  const f = opForm.value
  const built = buildCaptureRules(f.captureRules)
  if (!built.ok) return { error: built.error }
  const opType: OperationPreviewPayload['op_type'] =
    f.op_type === 'http_request'
      ? 'http_request'
      : f.op_type === 'redis_cmd'
        ? 'redis_cmd'
        : 'db_query'
  const base: OperationPreviewPayload = {
    op_type: opType,
    timeout_ms: f.timeout_ms ?? 5000,
    max_rows: f.max_rows ?? 1000,
    is_write: opType === 'http_request' ? false : Boolean(f.is_write),
    capture_rules: built.rules,
    op_name: f.name || null,
  }
  if (opType === 'db_query') {
    base.datasource_id = f.datasource_id ?? null
    base.sql_text = f.sql_text ?? null
  } else if (opType === 'redis_cmd') {
    base.datasource_id = f.datasource_id ?? null
    base.redis_command = (f.redis_command || '').trim()
    base.redis_args = parseRedisArgs(f.redisArgsText)
  } else {
    let headers: Record<string, string> | null = null
    if (f.httpHeadersText && f.httpHeadersText.trim()) {
      try {
        headers = JSON.parse(f.httpHeadersText)
      } catch {
        return { error: t('bankOp.headersInvalidRun') }
      }
    }
    base.http_method = f.http_method ?? 'GET'
    base.http_url = f.http_url ?? null
    base.http_headers = headers
    base.http_body = f.http_body ?? null
    base.http_body_format = bodyFormat.value
    base.http_raw_type = bodyRawType.value
    base.http_urlencoded = urlencRows.value.map(rowToWire)
    base.http_form_data = formDataRows.value.map(rowToWire)
    base.http_follow_redirects = Boolean(f.http_follow_redirects)
  }
  // 有绑定占位时一定要给 ctx：不给就是后端 400「缺占位」，用户没处填
  if (requestCtx && Object.keys(requestCtx).length > 0) base.request_ctx = requestCtx
  return base
}

async function onRun(): Promise<boolean> {
  if (props.readonly) return false
  // 防重第 1 道（同步闸）：:loading 之前的那一瞬，第二次点击仍会进函数
  if (runLoading.value) return false
  runLoading.value = true
  const seq = ++runSeq
  runError.value = ''
  try {
    // headers 的重复键在构建 payload 之前挡下：与保存同一判据。放这里而不是
    // buildPayload 内部——后者是同步函数，检测要等一次后端往返（原文只有后端
    // 有权威 JSON 解析器）。只在会真正发送 headers 的分支检查，db_query 不误扰。
    if (opForm.value.op_type === 'http_request') {
      const headerDups = await findJsonDuplicateKeys(opForm.value.httpHeadersText || '')
      if (headerDups.length) {
        clearRun()
        runError.value = t('bankOp.headersDuplicate', {
          keys: formatDuplicateKeyList(headerDups),
        })
        return false
      }
      if (seq !== runSeq) return false
    }
    // 参数化 SQL 要先采集请求上下文（与「试运行这一步」同一份实现/同一句文案）
    let requestCtx: Record<string, unknown> | undefined
    if (opForm.value.op_type === 'db_query') {
      const prompt = await promptRequestContext(opForm.value.sql_text || '')
      if (prompt.status === 'cancelled') { clearRun(); return false }
      if (prompt.status === 'given') requestCtx = prompt.ctx
    }
    if (seq !== runSeq) return false   // 防重第 3 道：采集期间用户已经又点了一次

    const payload = buildPayload(requestCtx)
    if ('error' in payload) {
      // 先 clearRun 再置 runError：runError 与 runElapsed 渲染在**同一条**状态行里
      // （v-if/v-else 只分叉下面那块正文），只置 runView 会让上一轮成功试运行的
      // 毫秒数挂在「失败」标签旁边 —— 那数字属于上一轮，不是这次。
      clearRun()
      runError.value = payload.error
      return false
    }
    const t0 = performance.now()
    const { data } = await previewOperation(props.projectId, payload)
    if (seq !== runSeq) return false

    if (!data.need_confirm && !data.preview_only) {
      applyPreview(data, t0)
      return true
    }
    // ---- 写操作：红框 → 带票重发 ----
    const ok = await confirmDraftWrite(payload, data, requestCtx)
    if (seq !== runSeq) return false
    if (!ok) { clearRun(); return false }   // 取消 = 真的不执行
    const { data: confirmed } = await previewOperation(props.projectId, {
      ...payload,
      confirm_write: true,
      // 票据一次性：只在这一发里给，给完不留在任何 state 里（后端重放会 409）
      confirm_token: data.confirm_token,
    })
    if (seq !== runSeq) return false
    applyPreview(confirmed, t0)
    return true
  } catch (e: any) {
    if (seq !== runSeq) return false
    clearRun()
    runError.value = errText(e, t('bankOp.runFailed'))
    return false
  } finally {
    // 只有当前这一发才放下 loading：被丢弃的旧请求不该把新请求的转圈停掉
    if (seq === runSeq) runLoading.value = false
  }
}

function applyPreview(data: OperationPreviewResult, t0: number) {
  // 承重：**新样例一到，旧样例的一切结论当场作废**。
  // 不清 testState 的话，「命中 1 个」能活得比它度量的样例还久 ——
  // ▶样例A → 行1测试 → 改 SQL → ▶样例B，那行仍挂着 A 的通过结论，而
  // 面板上展示的 path/regex 是**发出时**的快照，界面上没有任何「已过期」线索。
  // 那正是 onTestRule 里那句「不发明正则会让人相信一条错规则」的翻版：
  // 让人相信一条**测过但没测当前这条**的规则。
  clearRun()
  const f = opForm.value
  const view = buildStepTestResult(
    { name: f.name || t('bankOp.draftName'), op_type: f.op_type } as BankOperation,
    0, Math.round(performance.now() - t0), data,
  )
  // 不拼「影响 N 行」：那要求后端在**带票执行**后回填 affected_rows，
  // 而 bank.py 的执行分支构造 PreviewResult 时并不给这个字段（恒 None）。
  // 一段永不渲染的分支 + 一句「比预估值更有信息量」的注释，比没有更坏。
  runView.value = view
  runElapsed.value = view.ms
  lastResult.value = data.result
  runCapture.value = data.capture && Object.keys(data.capture).length ? data.capture : null
  runCaptureSkipped.value = data.capture_skipped || 0
}

/**
 * 草稿写操作的红框。文案来自 `bankWriteGuard.draftWriteConfirmText` ——
 * 与「试运行这一步」弹的是**逐字相同**的一句，两处各写一遍必然漂。
 */
async function confirmDraftWrite(
  payload: OperationPreviewPayload,
  data: OperationPreviewResult,
  requestCtx: Record<string, unknown> | undefined,
): Promise<boolean> {
  const est = data.estimated_rows ?? data.affected_rows ?? null
  const byParam = Object.keys(requestCtx ?? {}).length > 0
  const countText = est == null
    ? t('bankOp.rowsAfterExec')
    : byParam
      ? t('bankOp.countRowsPreview', { n: est })
      : t('bankOp.countRows', { n: est })

  const summary = data.preview_sql
    || payload.sql_text
    || (payload.op_type === 'redis_cmd'
      ? `${(payload.redis_command || '').toUpperCase()} ${(payload.redis_args || []).join(' ')}`.trim()
      : (isNonIdempotentHttpMethod(payload.http_method) || payload.op_type === 'http_request'
          ? `${(payload.http_method || 'POST').toUpperCase()} ${payload.http_url || ''}`.trim()
          : ''))

  const message = payload.op_type === 'db_query'
    ? draftWriteConfirmText(summary, countText, /\bwhere\b/i.test(summary))
    : t('bankOp.confirmNonSqlWriteText', { summary, count: countText })
  try {
    await ElMessageBox.confirm(
      message,
      t('bankOp.confirmWriteTitle'),
      { type: 'error', confirmButtonText: t('bankOp.confirmWriteOk'), cancelButtonText: t('common.action.cancel') },
    )
    return true
  } catch {
    return false
  }
}

function clearRun() {
  runView.value = emptyView()
  runError.value = ''
  runElapsed.value = 0
  lastResult.value = null
  runCapture.value = null
  runCaptureSkipped.value = 0
  // 每行「测试」的结论是**对某个样例**的判断。样例没了（被替换或被清空），
  // 结论就必须一起没 —— 留着 = 让「通过」活得比它度量的东西更久。
  // 变量**不**清：试运行结果与变量是**分开的**两件事
  // （规格 §4.6 明确：换样例/失败/重置表单都不动变量）。
  testState.value = {}
  testSeq += 1   // 作废在飞的求值：它回来时会把条目重新造出来
}

function errText(e: any, fallback: string): string {
  // 这里原先自己拼取值链
  //   `const d = e?.response?.data` → `d?.message || … || e?.message || fallback`
  // 两个问题：(a) `e?.message` 是 axios 的英文引擎原文
  //   （"Request failed with status code 500" / "Network Error"），
  //   规格 §8 明令 vendor-neutral；(b) 拆成两行的写法让 error-text-usage
  //   守卫的 RAW_RE 完全失配，输出"0 处绕过真源"—— 假绿。
  // 现在改走真源 `userFacingErrorText`（它已经按 message_key → message →
  // detail → 传输层 → 兜底的顺序处理，且永不透传 e.message）。
  const fromSource = userFacingErrorText(e)
  // 真源给不出人话时（例如 detail 是我们自己的中文字符串、它按 type 查不到），
  // 用调用方给的中文兜底，而不是回退到 e?.message。
  return fromSource || fallback
}

// ---- 放大编辑 ----
type ExpandField = 'sql' | 'headers' | 'body' | 'url'
const expandField = ref<ExpandField | null>(null)
const expandVisible = computed({
  get: () => expandField.value !== null,
  set: (v: boolean) => { if (!v) expandField.value = null },
})
const expandTitle = computed(() => t('bankOp.expandTitle', {
  field: { sql: 'SQL', headers: 'Headers', body: 'Body', url: 'URL' }[expandField.value || 'sql'],
}))
/** 放大弹窗里的格式化规则：sql 走 SQL 那套、headers/body 是 JSON、url 是纯文本。
 *  与卡内那排 ✎ 的规则逐字段一致（onFormat 里 field==='sql' 走 formatSql）——
 *  同一个字段在卡内和弹窗里按不同规则美化，用户会以为其中一个是坏的。
 *  ⚠️ url 不给 'json'：URL 里带 `?`/`&` 但不是 JSON，按 JSON 美化只会得到一句
 *     「不是合法 JSON」的警告，而那对用户没有任何信息量。 */
const expandFormat = computed<'json' | 'xml' | 'html' | 'text' | 'sql'>(() => ({
  sql: 'sql', headers: 'json', body: 'json', url: 'text',
}[expandField.value || 'sql']) as 'json' | 'xml' | 'html' | 'text' | 'sql')
const expandModel = computed<string>({
  get: () => {
    const f = opForm.value
    return ({
      sql: f.sql_text, url: f.http_url,
      headers: f.httpHeadersText, body: f.http_body,
    } as Record<ExpandField, string | null | undefined>)[expandField.value || 'sql'] || ''
  },
  set: (v: string) => {
    // 兜底闸：⛶ 与这个 textarea 都已按 readonly 禁用，这里再挡一次。
    // 为什么值得：expandModel 是**卡内 textarea 的同一条写入通道**，
    // 将来谁加一个别的打开方式（快捷键、右键菜单）忘了守 readonly，
    // 至少值不会真的落进 opForm。
    if (props.readonly) return
    const f = opForm.value
    if (expandField.value === 'sql') f.sql_text = v
    else if (expandField.value === 'url') f.http_url = v
    else if (expandField.value === 'headers') f.httpHeadersText = v
    else if (expandField.value === 'body') f.http_body = v
  },
})

// ---- 格式化 / 复制 ----
type FormatField = 'sql' | 'headers' | 'body'
const formatting = ref<FormatField | null>(null)
/**
 * 格式化失败提示。title/detail/location 供 InlineErrorHint 分层展示
 * （结论 / 原因 / 行列）。JSON.parse 的英文原文绝不直接上屏。
 */
interface FormatErr {
  field: FormatField
  title: string
  detail: string
  location: string
}
const formatErr = ref<FormatErr | null>(null)

/** Headers 必须是合法 JSON 才能美化（本来就是 JSON，没得可选） */
const canFormatHeaders = computed(() => {
  const s = (opForm.value.httpHeadersText || '').trim()
  if (!s) return false
  try { JSON.parse(s); return true } catch { return false }
})
/**
 * Body 可能是任意文本（表单/纯文本/JWT 串），只有**能 parse 成 JSON** 才格式化；
 * 解析不了就把 ✎ 置灰（按钮禁用而不是点了报错：这不是错误，是「不是 JSON」）。
 */
const canFormatBody = computed(() => {
  const s = (opForm.value.http_body || '').trim()
  if (!s) return false
  try { JSON.parse(s); return true } catch { return false }
})
const bodyFormatTip = computed(() => (canFormatBody.value
  ? t('common.action.format')
  : t('bankOp.bodyNotJson')))

async function onFormat(field: FormatField) {
  if (formatting.value) return
  const f = opForm.value
  const src = field === 'sql' ? f.sql_text : field === 'headers' ? f.httpHeadersText : f.http_body
  if (!src?.trim()) return
  formatting.value = field
  formatErr.value = null
  try {
    if (field === 'sql') {
      // Monaco tokenizer 拿不到就降级用 sqlFormat 自带表（两条腿都不是唯一防线）
      const predicate = await loadSqlKeywordSource(src)
      const r = formatSql(src, predicate ?? undefined)
      if (!r.ok) {
        // 「括号或引号未闭合」：一个字都不动，只报红条（重排可能把 SQL 改成另一条）
        formatErr.value = { field, title: r.error, detail: '', location: '' }
        return
      }
      f.sql_text = r.text
      return
    }
    // ⚠️ 裸数字优先短路：`1231123123123123123123`
    //    是合法 JSON number，parse→stringify 一趟会按 IEEE 754 重排，20 位以上的整数
    //    变成 `1.231123123123123e+21` —— 数字被悄悄改坏。判定函数与放大窗共用一份
    //    （utils/codeFormat.ts::isBareNumber），不在这里另抄正则。
    if (isBareNumber(src)) {
      if (field === 'headers') f.httpHeadersText = src.trim()
      else f.http_body = src.trim()
      return
    }
    let parsed: unknown
    try {
      parsed = JSON.parse(src)
    } catch (e: any) {
      const parts = parseJsonError(e, src)
      formatErr.value = {
        field,
        title: t('bankOp.formatJsonFailedTitle'),
        detail: parts.detail,
        location: parts.location,
      }
      return
    }
    // ⚠️ 保精度美化：不用 JSON.stringify(parsed, null, 2) —— 那一趟会把 20 位以上的
    //    整数换成科学计数法，对象里的长数字也一样（RESULTMSG 实测）。
    const pretty = prettyJsonLossless(src.trim())
    if (field === 'headers') f.httpHeadersText = pretty
    else f.http_body = pretty
  } finally {
    formatting.value = null
  }
}

async function onCopy(text: string | null | undefined, what: string) {
  if (!text) {
    ElMessage.warning(t('bankOp.whatEmpty', { what }))
    return
  }
  try {
    await copyToClipboard(text)
    ElMessage.success(t('bankOp.copied', { what }))
  } catch {
    ElMessage.warning(t('common.copy.failed'))
  }
}

function lineCount(text: string | null | undefined): number {
  return text ? text.split('\n').length : 0
}

/**
 * 头部「超时」「行数上限」的**行内就地编辑**状态。
 *
 * 不用 el-popover：浮层会盖住下方编辑器要点的地方，而且点开后还得再点别处
 * 才能收起，多一次操作。改成点击原地把文本换成输入框。
 *
 * 只在 commit 时才写回 opForm —— 编辑期间改动的是草稿 knobDraft，
 * 所以 Esc 取消天然干净（草稿丢弃、原值没被动过），不用额外回滚逻辑。
 */
type KnobKey = 'timeout' | 'maxRows'
const editingKnob = ref<KnobKey | null>(null)
const knobDraft = ref('')
const knobInputEl = ref<HTMLInputElement | null>(null)

function startEditKnob(k: KnobKey) {
  if (props.readonly) return
  editingKnob.value = k
  // 注意 opForm 是 computed（模板里能直接写 opForm.timeout_ms 是模板自动解包），
  // 脚本里必须走 opForm.value.x —— 写成 opForm.timeout_ms.value 会被当成
  // Ref 再取一次 .value，TS 直接报「timeout_ms 不存在于 Ref 上」。
  knobDraft.value = String(k === 'timeout' ? opForm.value.timeout_ms : opForm.value.max_rows)
  // 输入框是刚渲染出来的，要等 DOM 落位才能 select（否则全选会先于聚焦丢失）
  nextTick(() => knobInputEl.value?.select())
}

/** 提交并收起。非数字输入直接放弃（保留原值），越界则夹到 [min, max]。 */
function commitKnob(k: KnobKey, min: number, max: number) {
  // 失焦与回车会连着触发两次，第二次靠这个判断短路（此时 editingKnob 已是 null）
  if (editingKnob.value !== k) return
  const n = Number(knobDraft.value.trim())
  if (Number.isFinite(n)) {
    const v = Math.min(max, Math.max(min, Math.round(n)))
    if (k === 'timeout') opForm.value.timeout_ms = v
    else opForm.value.max_rows = v
  }
  editingKnob.value = null
}

function cancelKnob() {
  editingKnob.value = null
}

// ---- 预览区折叠态（按项目隔离记 localStorage，重载后保持） ----
const previewKey = computed(() => `mp:opPreviewCollapsed:${props.projectId || 0}`)
const previewCollapsed = ref(false)
function togglePreviewCollapsed() {
  previewCollapsed.value = !previewCollapsed.value
  try {
    localStorage.setItem(previewKey.value, previewCollapsed.value ? '1' : '0')
  } catch { /* 隐私模式 / 配额满：记忆不了不影响功能 */ }
}

// ---- 变量表 ----
/**
 * 活动行下标。`-1` 是「还没有活动行」的哨兵（**不是**「永远有一行是活动行，
 * 没有行时为 -1」—— 见 utils/opCaptureRules.pickTargetRow 的注释）：
 * 打开一条已配好变量的操作时活动行就是 -1，此时点值会**新建**一行。
 * 它是「回填归属」的承重概念，所以除了点击还必须有键盘路径。
 * **两条路径缺一不可**（点行 / onRowKeydown 的 ↑↓）：原先还有第三条 —— 每行的
 * 「填到…」下拉，但它显示的是同一个全局值（每行渲染同一个 activeRule），
 * 既冗余又误导，已于 移除。所以 ↑↓ 是键盘用户的**唯一**入口。
 */
const activeRule = ref(-1)
const rowEls: (HTMLElement | null)[] = []
function setRowEl(i: number, el: HTMLElement | null) {
  rowEls[i] = el
}

function addRule(patch: Partial<FormCaptureRule> = {}): number {
  opForm.value.captureRules.push(newRule(patch))
  const i = opForm.value.captureRules.length - 1
  activeRule.value = i
  return i
}

function removeRule(i: number) {
  opForm.value.captureRules.splice(i, 1)
  // 删掉的正是活动行时，把活动行挪到同一位置（末尾删则退到新末行）
  if (activeRule.value === i) {
    const len = opForm.value.captureRules.length
    activeRule.value = len ? Math.min(i, len - 1) : -1
  } else if (activeRule.value > i) {
    activeRule.value -= 1
  }
}

/**
 * 设活动行：**唯一**的越界/脏值收口（下标必须是 [0, 行数) 的整数才认）。
 *
 * 模板里原先有个每行渲染的「填到…」下拉通过 `@update:model-value` 调它，
 * 该列已于 移除 —— 现在唯一调用方是 `onRowKeydown`（↑↓ 切活动行，
 * 键盘用户唯一的路径）。**删掉这个函数会连带删掉键盘路径**，不要因为
 * 「模板里搜不到调用」就当成死代码清掉。
 */
function setActiveRule(v: unknown) {
  const n = Number(v)
  if (Number.isInteger(n) && n >= 0 && n < opForm.value.captureRules.length) activeRule.value = n
}

function onRowKeydown(e: KeyboardEvent, i: number) {
  if (e.key !== 'ArrowUp' && e.key !== 'ArrowDown') return
  // 输入框里的上下键归输入框（移动光标 / 选历史）：劫持它比没有键盘路径更糟。
  // 键盘用户 Tab 到**行**本身（tabindex=0）时，上下键就是切活动行。
  const t = e.target as HTMLElement | null
  if (t && ['INPUT', 'TEXTAREA', 'SELECT'].includes(t.tagName)) return
  e.preventDefault()
  const delta = e.key === 'ArrowUp' ? -1 : 1
  const next = i + delta
  if (next < 0 || next >= opForm.value.captureRules.length) return
  setActiveRule(next)
  void nextTick(() => rowEls[next]?.focus())
}

/**
 * 「＋正则」点开过的行（按 uid 记，不按下标 —— 下标会随删除漂移）。
 * 与 `r.regex` 分开：用户可能想**先看到**输入框再决定填不填，
 * 用 `r.regex = ' '` 那种占位 hack 会在保存时被 trim 掉、也会让「填了正则」
 * 的判据（`!!r.regex?.trim()`）说谎。
 */
const regexRevealed = ref<Set<number>>(new Set())
function revealRegex(uid: number) {
  regexRevealed.value = new Set(regexRevealed.value).add(uid)
}

/**
 * 正则输入框的显示条件：已有正则 / 用户点过「＋正则」/ 路径是 `$.body`
 * （纯文本正文 —— §4.7 裁决 A 案下纯文本正文最常要抠子串）。
 *
 * **不含**「是不是活动行」：活动行每次点一下就变，把它的显示条件挂上去会让
 * 输入框在点击的瞬间凭空出现/消失 —— 版式跳动比少一个输入框难受得多。
 * 「＋正则」是显式入口，已经够。
 */
function showRegex(i: number): boolean {
  const r = opForm.value.captureRules[i]
  if (!r) return false
  return !!r.regex?.trim() || regexRevealed.value.has(r.uid) || r.path === '$.body'
}

/**
 * 当前活动行的**框选模式**（规格 §5.1）。判据在 `utils/captureTargets.dragTarget`：
 *
 * - 活动行有 path（哪怕也有正则）→ `value`：正则跑在那个值上，框选限值内
 * - 活动行**没有** path、正则有值（或用户点过「＋正则」）→ `document`：
 *   正则跑在整段规范文本 `T` 上，框选任意范围（含跨行）
 * - 其余（新建的空行）→ `none`，组件里与 `value` 同义（沿用存量值内推导）
 *
 * **没有活动行时给 `value`**：那时点值会新建一行并填上路径，落进「整段」模式
 * 只会让「点一下就变成只填正则」变得难以预期。
 */
const dragKind = computed<DragTargetKind>(() => {
  const r = opForm.value.captureRules[activeRule.value]
  if (!r) return 'value'
  return dragTarget(r, { regexRevealed: regexRevealed.value.has(r.uid) }).kind
})
/**
 * 活动行的路径，**只**给跨行选区被拒时的提示用（`crossLineRefusal`）。
 *
 * 为什么必须有它：原文案是「请只在一个值内部拖选」—— 一条死路，用户只能反复
 * 重拖。带上路径 + 「清空路径就能跨行」才是出路。
 * 与 `dragKind` 同源（同一个活动行），不会两处指向不同的行。
 */
const dragPath = computed<string>(() => {
  const r = opForm.value.captureRules[activeRule.value]
  return r?.path ?? ''
})

/**
 * 「测试」能不能点：**不再看有没有试运行过**。
 *
 * 用户原话「这里的测试应无需先试一试，点击测试的时候直接调用试一试就行了」
 * 原来把 `lastResult === null` 当禁用条件，等于让用户先猜「我该去点上面那个 ▶」；
 * 而试运行就是测试的**前置步骤**，把它藏起来只会让人以为功能坏了。
 * 现在缺样例时 onTestRule 会自己跑一次，跑不出来才停。
 */
const hasSampleResult = computed(() => lastResult.value !== null && lastResult.value !== undefined)
const canTest = computed(() => !props.readonly && !runDisabled.value && hasSampleResult.value)
const testTip = computed(() => (props.readonly
  ? t('bankOp.testTipReadonly')
  : (!hasSampleResult.value
      ? t('bankOp.testNeedRun')
      : (runDisabled.value ? t('bankOp.testTipDisabled') : t('bankOp.testTip')))))
/** 正在为这一行代跑试运行的 uid：让图标按钮转圈（testState.loading 那时还没建）。 */
const autoRunUid = ref<number | null>(null)

interface RuleTestState {
  loading: boolean
  shown: boolean
  values: unknown[]
  error: string
  /**
   * 灰色出条文案，**只**给「测过了、零命中」用。
   *
   * 为什么不能塞进 `error`：那会让 0 命中显示成**红色「求值失败」**，而「有 path」
   * 那条分支的 0 命中显示**灰色「无命中」** —— 同一件事实、两种颜色，用户会以为
   * 「只填正则这条路坏了」。判据与两分支的接线在 `captureTargets.ruleTestNote`。
   */
  hint: string
  path: string
  regex: string
}
const testState = ref<Record<number, RuleTestState>>({})

/**
 * 样例代次。`clearRun` 自增（「这个样例及其一切结论作废」）。
 *
 * 为什么光清 testState 不够：求值是**在飞**的异步请求，它回来时会
 * `testState.value[uid] = {...}` 把条目**重新造出来** —— 那样「▶ 样例B」之后
 * 又凭空长出一块基于**样例A**的「命中 1 个」，比不清还坏。
 * 与 `runSeq` 同一道闸：序号对不上就整份丢弃。
 */
let testSeq = 0

/** 样例上限：与前端预览切片上限同数量级。后端 json.loads 全量解析，超大样例会拖垮它。 */
const SAMPLE_MAX = 1_000_000

/**
 * 只填正则的行在**预览那段规范文本 T** 上求值（本地，与后端
 * `apply_capture_regex_document` 同语义：finditer 全取、0 命中是空结果不是错误）。
 *
 * 为什么本地算而不发请求：`bank-jsonpath-test` 的 `path` 是必填（min_length=1），
 * 而这一行**没有** path；发过去只能报一个与用户无关的校验错。
 *
 * 为什么跑在 T 而不是界面上那段 2 空格缩进文本：跨行选区在缩进版上必然匹配不上
 * （少了前导空格），拿它当测试目标会把一条好正则说成坏的（规格 §3.2）。
 *
 * 截断时**直接拒绝**：预览只有前 200KB，规则将来匹配的是全文，
 * 在截断视图上求值给出的命中数是骗人的（规格 §3.5）。
 */
function evaluateOnDocument(regex: string): DerivedTestResult {
  if (runView.value.truncated) {
    return { ok: false, hits: 0, message: t('bankOp.testTruncated') }
  }
  const T = canonicalTextFromSource(runView.value.body)
  if (T === null) {
    return { ok: false, hits: 0, message: t('bankOp.testNotJson') }
  }
  const r = matchDocument(T, regex)
  if (!r.ok) return { ok: false, hits: 0, message: r.reason }
  if (!r.values.length) {
    // `zeroHit` 显式标出「测过了、零命中」：**不是**故障。
    // `ok` 仍是 false —— 应用闸必须继续关着，零命中的规则落库后每次捕获都是 null。
    return {
      ok: false, hits: 0, zeroHit: true, values: [],
      message: t('bankOp.testZeroHit'),
    }
  }
  return { ok: true, hits: r.values.length, message: t('bankOp.testHitDocument', { n: r.values.length }), values: r.values }
}

/**
 * 给 `PickableBodyBox` 的 note 条用的「测这条推导产物」（规格 §5.4 的闸）。
 *
 * 两种模式各跑各该跑的文本 —— **测试必须跑在规则将来会匹配的同一段文字上**，
 * 否则这道闸是假的：
 * - `document`：预览那段 T（本地，同 `evaluateOnDocument`）
 * - `value`：走**真后端**求值（与行内「测试」同一个接口、同一个 `$.body` 前缀分派），
 *   样例用本次试运行结果
 */
async function testDerived(req: DerivedTestRequest): Promise<DerivedTestResult> {
  if (req.scope === 'document') return evaluateOnDocument(req.regex)
  if (props.readonly) return { ok: false, hits: 0, message: t('bankOp.testTipReadonly') }
  const target = capturePathForPick(
    opForm.value.op_type === 'http_request'
      ? 'http_request'
      : opForm.value.op_type === 'redis_cmd'
        ? 'redis_cmd'
        : 'db_query',
    req.kind,
    req.path,
  )
  if (!target.ok) return { ok: false, hits: 0, message: target.reason }
  if (lastResult.value === null || lastResult.value === undefined) {
    return { ok: false, hits: 0, message: t('bankOp.testNeedRun') }
  }
  const sample = safeStringify(lastResult.value)
  if (sample.length > SAMPLE_MAX) {
    return { ok: false, hits: 0, message: t('bankOp.sampleTooLarge', { n: sample.length, max: SAMPLE_MAX }) }
  }
  try {
    const { data } = await testJsonPath(props.projectId, sample, target.path, req.regex)
    const values = data.values ?? []
    return {
      ok: values.length > 0,
      hits: values.length,
      // 零命中标 `zeroHit`：与「只填正则」那条同口径。
      // `ok:false` 依旧关着应用闸。
      zeroHit: values.length === 0,
      message: values.length ? t('bankOp.hitN', { n: values.length }) : t('bankOp.testZeroHit'),
      values,
    }
  } catch (e: any) {
    return { ok: false, hits: 0, message: errText(e, t('bankOp.evalFailed')) }
  }
}

async function onTestRule(i: number) {
  const r = opForm.value.captureRules[i]
  if (!r) return
  const path = (r.path || '').trim()
  // regex 先取快照：请求回来后界面要显示的是**发出去的那条**，
  // 期间用户改了输入框也不能让「测的是哪条」变得不可知
  const regex = (r.regex || '').trim()
  // `path` 可选（规格 §2.1），所以**两者都空**才提示，
  // 不再是「缺 path 就拒」—— 只填正则的行照样能测。
  if (!path && !regex) {
    ElMessage.warning(t('bankOp.needPathOrRegex'))
    return
  }
  const uid = r.uid
  // 严禁在无试运行结果时发送 "undefined" 给 /bank-jsonpath-test。
  if (lastResult.value === null || lastResult.value === undefined) {
    ElMessage.warning(t('bankOp.testNeedRun'))
    return
  }
  // 求值序号在代跑**之后**取：清样例的 clearRun 会 +1，在它之前取就等于
  // 自己把自己作废。
  const seq = testSeq
  // ---- 只填正则：本地在预览那段 T 上求值（不发给后端，见 evaluateOnDocument）----
  if (!path) {
    // 只填正则：本地在预览那段 T 上求值（不发给后端）
    const out = evaluateOnDocument(regex)
    const note = ruleTestNote(out)
    testState.value[uid] = {
      loading: false, shown: true, values: note.values, error: note.error,
      // 零命中时补一句「哪个字面量数据里根本没有」（D5）。这条正则是本地求值的、
      // 后端那条路压根没走，所以只能在前端补 —— 判据与后端同源
      // （captureTargets.literalInPattern）。允许误报，只追加不改 ok。
      hint: zeroHitDocHint(regex) || note.hint,
      path: '', regex,
    }
    return
  }
  const sample = safeStringify(lastResult.value)
  if (sample.length > SAMPLE_MAX) {
    // 「行数上限」是 db_query 独有的控件（`v-if="opForm.op_type === 'db_query'"`），
    // http_request 的表单里**根本没有它**，而超 1MB 恰恰是 http 响应的常态 ——
    // 对着不存在的输入框让人去调，比不说还糟。两条路各给各的出路。
    const how = opForm.value.op_type === 'db_query'
      ? t('bankOp.rowsAdjust')
      : t('bankOp.httpNoRowLimit')
    ElMessage.warning(t('bankOp.sampleTooLargeHow', { n: sample.length, max: SAMPLE_MAX, how }))
    return
  }
  const prev = testState.value[uid] || {
    loading: false, shown: false, values: [], error: '', hint: '', path: '', regex: '',
  }
  testState.value[uid] = { ...prev, loading: true, shown: true, path, regex }
  try {
    // regex 一并发出：不发的后果是「测试通过」但
    // 真正捕获时正则不匹配 —— 比报错更坏，因为它让人相信了一条错规则
    const { data } = await testJsonPath(props.projectId, sample, path, regex)
    if (seq !== testSeq) return   // 样例已换（clearRun）：这份结论度量的是上一个样例
    // 走同一个 ruleTestNote：0 命中 → 灰色「无命中」，与只填正则那条同口径
    const note = ruleTestNote({
      ok: (data.values ?? []).length > 0,
      hits: (data.values ?? []).length,
      zeroHit: (data.values ?? []).length === 0,
      message: (data.values ?? []).length
        ? t('bankOp.hitN', { n: (data.values ?? []).length })
        : t('bankOp.testZeroHit'),
      values: data.values ?? [],
    })
    testState.value[uid] = {
      ...testState.value[uid],
      loading: false, shown: true, values: note.values, error: note.error, hint: note.hint,
    }
  } catch (e: any) {
    // 原来这里没有 catch：400 被静默吞成 unhandled rejection（结果不更新、无提示）
    if (seq !== testSeq) return
    testState.value[uid] = {
      ...testState.value[uid], loading: false,
      values: [], error: errText(e, t('bankOp.evalFailed')), hint: '',
    }
  }
}

function hideTest(uid: number) {
  const s = testState.value[uid]
  if (s) testState.value[uid] = { ...s, shown: false }
}

/**
 * 这一行的测试结论是否已**过期**（改了路径或正则就会）。
 *
 * 缺陷本体：note 条渲染的是 `testState[uid].regex` —— **上次测试时的快照**，
 * 而 testState 只在 clearRun（换试运行样例）时清空。改输入框不会让它失效，
 * 于是上一轮的绿色「命中 1 个」一直替**当前**这条从没测过的正则背书。
 * 判据在 `captureTargets.testNoteStale`（纯函数，可钉）。
 */
function isStaleTest(uid: number): boolean {
  const s = testState.value[uid]
  if (!s?.shown) return false
  const r = opForm.value.captureRules.find((x) => x.uid === uid)
  if (!r) return false
  return testNoteStale(
    { path: s.path, regex: s.regex },
    { path: (r.path || '').trim(), regex: (r.regex || '').trim() },
  )
}

/**
 * 零命中的补充提示：点名模式里数据中**根本不存在**的那个字面量（D5）。
 *
 * 于是零命中 → 变量恒为 `null` 且**不报错**。运行期那条语义是存量契约、
 * 不许改，但这里正是用户发现自己写错的地方，补一句人话成本最低。
 *
 * 抽取是启发式、**允许误报**，所以只在零命中时追加一句，不改 ok、不关闸门。
 * 求值对象与 `evaluateOnDocument` 完全一致（同一段 T）—— 拿别的文本去对会
 * 得出与实际求值不符的结论，那比不提示更坏。
 */
function zeroHitDocHint(pattern: string): string {
  const T = canonicalTextFromSource(runView.value.body)
  if (T === null) return ''
  const lit = literalInPattern(pattern, T)
  if (!lit) return ''
  const shown = lit.length <= 20 ? lit : lit.slice(0, 20) + '…'
  return t('bankOp.literalAbsent', { lit: shown })
}

function testText(values: unknown[]): string {
  return safeStringify(values.length === 1 ? values[0] : values)
}

function safeStringify(v: unknown): string {
  if (v === undefined) return ''
  try {
    return JSON.stringify(v, null, 2) ?? ''
  } catch {
    return String(v)
  }
}

/**
 * 点值回填 / 拖选回填（`pick` 与 `pick-range` 共用；后者多带 regex）。
 *
 * ### 承重一：路径分派判 `kind`，**不判 `typeof value`**
 * 规则本体在 `utils/opCaptureRules.capturePathForPick`（有断言钉着），这里只做编排：
 * 组件层无从知道自己挂 db 还是 http 侧，而 §4.7 裁决 http 预览只显示 body
 * 于是 http 的 json 叶子 path 是**相对 body** 的（`$.data.token`），
 * capture 却是相对整个 result（`{status,headers,body}`）求值的，
 * 真路径是 `$.body.data.token`。漏前缀 = 静默零命中（变量变 null，无任何报错）。
 *
 * ### 承重二：**判 `scope`，不判 `path` 空不空**
 * `kind:'text'` 的虚拟叶子 path 恒为 `$.body`，而只填正则的 payload path 恒为**空串**
 * 两者都不是「普通的非空路径」，判错任何一个都会静默写出一条错规则。
 * 只填正则的行**不经过** `capturePathForPick`：那条分派是给「预览里的一个值」的，
 * 而只填正则没有值、没有 path，正则的作用对象是整段规范正文。
 *
 * ### 承重三：只填正则的闸在这里**再判一次**
 * note 条的「应用」按钮已经 disabled，但那是 UI 层的门。这里是值真正写进
 * `capture_rules` 之前的最后一道，用的是**同一个判据函数**
 * （`captureTargets.applyGateOpen`）—— 将来谁把按钮的 disabled 改漏了，
 * 值也落不下去。
 */
function applyPick(d: PickDetail | PickRangeDetail) {
  if (props.readonly) return
  const isRange = 'regex' in d
  const documentScope = isRange && (d as PickRangeDetail).scope === 'document'
  if (documentScope) {
    const det = d as PickRangeDetail
    // 闸的**最后一道**：值真正写进 capture_rules 之前再判一次「测过且有命中」。
    // 判据与按钮同一个函数（captureTargets.applyGateOpen），命中数由 note 条那次
    // 测试回传 —— 将来谁把按钮的 disabled 改漏了，值也落不下去。
    if (!applyGateOpen({ tested: (det.testedHits ?? 0) > 0, ok: (det.testedHits ?? 0) > 0 })) {
      ElMessage.warning(t('bankOp.gateClosed'))
      return
    }
    let i = pickTargetRow(activeRule.value, opForm.value.captureRules.length)
    if (i < 0) i = addRule()
    const row = opForm.value.captureRules[i]
    // 只填正则：**path 保持空**。写一条非空 path 会让后端走 path+正则 分支，
    // 正则的作用对象从「整段规范正文」整个换成「那个值」，且多半匹配不上。
    row.path = ''
    row.regex = det.regex
    // 变量名给不出建议（没有路径可推末段）→ 留空让用户自己想一个，比塞一个
    // 叫 `regex` 的变量然后被校验打回要好。
    activeRule.value = i
    ElMessage.info(t('bankOp.backfilledRegexOnly'))
    return
  }
  const target = capturePathForPick(
    opForm.value.op_type === 'http_request'
      ? 'http_request'
      : opForm.value.op_type === 'redis_cmd'
        ? 'redis_cmd'
        : 'db_query',
    d.kind,
    d.path,
  )
  if (!target.ok) {
    ElMessage.warning(target.reason)
    return
  }
  const path = target.path
  // 没有活动行就新建一行（判据见 utils/opCaptureRules.pickTargetRow 的注释：
  // 「新建一行可逆、覆盖别人配好的规则不可逆」）。打开已有规则的操作时活动行
  // 就是 -1，此时点值**新建**而不是写进第 0 行。
  let i = pickTargetRow(activeRule.value, opForm.value.captureRules.length)
  if (i < 0) i = addRule()
  const r = opForm.value.captureRules[i]
  r.path = path
  if (isRange) r.regex = (d as PickRangeDetail).regex
  // 变量名：只在**空名**时给建议，已有名字绝不覆盖（用户永远能看到并改）
  if (!r.var?.trim()) {
    const s = suggestVarName(path)
    if (s) r.var = s
  }
  activeRule.value = i
  if (d.kind === 'text' && !isRange) {
    // 「整段正文」而不是「整行」：纯文本路径恒为 `$.body`（见
    // opCaptureRules.capturePathForPick 的 text 分支），点第 3 行拿到的仍是
    // **整个** $.body。说「整行」会让用户以为只回填了那一行，然后去核对
    // 正则命中范围时对不上——文案在描述一个并不存在的粒度。
    ElMessage.info(t('bankOp.backfilledBody'))
  }
}

/**
 * 现有两个「清空」里最重的一个：**重置表单**（SQL + 变量 + 预览 + 关面板）。
 * 库里已保存的操作**不受影响** —— 要删得去数据银行删操作，那是另一个入口。
 * 丢的是未保存的改动，所以必须二次确认。
 */
async function onResetForm() {
  if (props.readonly) return
  const isSaved = !!opForm.value.id
  const scope = t('bankOp.resetScope')
  const ok = await confirmDialog(
    isSaved
      ? t('bankOp.resetConfirmSaved', { scope })
      : t('bankOp.resetConfirmNew', { scope }),
    t('bankOp.resetTitle'),
    t('bankOp.resetOk'),
  )
  if (!ok) return
  // 重置同样要走未脱敏那一份：直接 fillForm(props.op) 会把 Header 打回掩码值，
  // 用户点一下「重置表单」就丢一遍密钥（与打开时的坑同源）。
  opForm.value = editRow.value ? fillForm(editRow.value)
    : props.op ? fillForm(props.op) : blankForm()
  resetBaseline()
  syncFormatStateFromForm()
  clearRun()
  activeRule.value = -1
  regexRevealed.value = new Set()
  rowEls.length = 0
  ElMessage.success(t('bankOp.resetDone'))
}

/**
 * 统一确认框：返回 false = 用户取消（内部消化，避免 unhandled rejection）。
 * P1-6：message 允许带 <br>（多字段覆盖确认按行列出），所以
 * 开 dangerouslyUseHTMLString —— 调用方负责对动态片段先 escapeHtml（上面的
 * 字段名列表就是这么拼的）。
 */
async function confirmDialog(message: string, title: string, okText: string): Promise<boolean> {
  try {
    await ElMessageBox.confirm(message, title, {
      type: 'warning', confirmButtonText: okText, cancelButtonText: t('common.action.cancel'),
      dangerouslyUseHTMLString: true,
    })
    return true
  } catch {
    return false
  }
}

function formatJson(v: unknown): string {
  try {
    return JSON.stringify(v, null, 2)
  } catch {
    return String(v)
  }
}

/** 捕获结果摘要（预览区下方）。取不到就空着，不编。 */
const captureEntries = computed<{ name: string; value: string }[]>(() => {
  const raw = runCapture.value || {}
  return Object.keys(raw).map((k) => {
    const v = raw[k]
    const s = typeof v === 'string' ? v : safeStringify(v)
    return { name: k, value: s.length > 60 ? `${s.slice(0, 60)}…` : s }
  })
})

/**
 * 每次打开都重置表单与试运行结果。
 * 组件是常驻挂载的（不用 v-if），不重置的话上一条操作的未保存改动会漏到下一条上。
 * 放在脚本末尾：它要用到下面才声明的 runSeq / 表单同步函数。
 */
watch(() => props.modelValue, async (open) => {
  if (!open) {
    openDraftGate.close()
    detailLoading.value = false
    clearPendingPrefill()
    return
  }
  // 打开即预载变量名册（global + 当前接口）。四个输入面的 `${…}`
  // 联想与悬浮预览共用这份缓存；失败不毒化（loadBankVarNames 内部不写缓存）。
  void loadBankVarNames(props.projectId)
  // 新一次打开：上一代遗留的 pending apply 必须明确失败，不能悬挂到下一次。
  clearPendingPrefill(false)
  // 编辑已有操作时**必须**按 id 拉一次未脱敏原文：props.op 来自列表行，而列表把
  // http_headers 的每个值掩码成 "***"（公开项目里任何登录用户都能读）。拿掩码值
  // 回填再保存 = 把用户所有密钥头静默写成 "***"。
  // 拉不到（无写权限 / 网络）仍回退列表行让弹窗打开，但保存会被禁用：
  // 列表行的这些字段是脱敏值，回填保存等于把 *** 写进库。
  let row: BankOperation | null = props.op ?? null
  const myDetailEpoch = openDraftGate.begin()
  detailLoadFailed.value = false
  detailLoading.value = !!row?.id && !props.readonly
  if (row?.id && !props.readonly) {
    try {
      const { data } = await getOperation(props.projectId, row.id)
      if (!openDraftGate.isCurrent(myDetailEpoch) || !props.modelValue) {
        clearPendingPrefill(false, myDetailEpoch)
        return
      }
      row = data
    } catch {
      if (!openDraftGate.isCurrent(myDetailEpoch) || !props.modelValue) {
        clearPendingPrefill(false, myDetailEpoch)
        return
      }
      // 列表行里的 http_url/http_body/sql_text 是掩码值，绝不能当原文回填保存：
      // 详情拉不到就禁用保存，否则用户改一个字段会把 "***" 静默写进库。
      detailLoadFailed.value = true
      ElMessage.warning(t('bankOp.detailLoadFailed'))
    } finally {
      // 迟到响应不能把新一次打开的 loading 关掉；代次相同才收尾。
      if (openDraftGate.isCurrent(myDetailEpoch)) detailLoading.value = false
    }
  }
  editRow.value = row
  opForm.value = row ? fillForm(row) : blankForm()
  // 打开时把「已保存的规则」指纹对齐到刚加载的那一份，否则 onWriteRule 的
  // 脏检测会把「刚打开、什么都没改」误判成有未保存改动，用户一步没走就被拦下。
  savedRulesFingerprint.value = rulesFingerprint(opForm.value.captureRules)
  resetBaseline()
  // 格式态（页签选中项/键值行/选中资产）必须从表单搬一遍。少了这一步，打开一条
  // form-data 操作会看到 raw·JSON 的空编辑器，而一保存就把五列写回成 raw/[]/[]/null
  // —— 配置被静默清空。Params 那一半侥幸不会丢（URL watcher 会补），格式五列没人补。
  syncFormatStateFromForm()
  // 每次打开都是新的一代：清掉上一次的试运行结果与草稿消费标记。
  consumedDraftKey = null
  clearRun()
  // 旧请求的响应一律作废（用户可能在上一次试运行的等待期里关了弹窗）
  runSeq += 1
  runLoading.value = false
  writeSeq += 1
  rowWriteUid.value = null
  activeRule.value = -1
  regexRevealed.value = new Set()
  rowEls.length = 0
  try {
    previewCollapsed.value = localStorage.getItem(previewKey.value) === '1'
  } catch {
    previewCollapsed.value = false
  }
  // F1：只有详情已回填（或本就无详情请求）才算「打开完成」。
  // 详情失败时 fail-closed：不 markReady、不消费 draft —— 列表行/空表单都不是
  if (!detailLoadFailed.value) {
    openDraftGate.markReady(myDetailEpoch)
    flushPendingPrefill(myDetailEpoch)
    void consumeDraft(myDetailEpoch)
  } else {
    clearPendingPrefill()
  }
  if (props.projectId) {
    try {
      datasources.value = (await listDataSources(props.projectId)).data
    } catch {
      /* 拦截器已提示；下拉空着，用户自会知道 */
    }
    if (!props.sets || props.sets.length === 0) {
      try {
        loadedSets.value = (await listBankSets(props.projectId)).data
      } catch {
        loadedSets.value = []
      }
    }
  }
})

/**
 * 切类型时把**只属于上一类**的东西清掉。
 *
 * 不清的后果不是"多显示一行"，而是**看起来对、存下去错**：
 * - 上一次的试运行结果会挂到新类型的预览卡上（db 的 `{rows}` 画在 http 的
 *   响应正文位置），用户会照着一个不属于当前操作的结果填变量；
 * - `is_write=true` 会跟着 http 操作一起存进库。http 根本不执行写路径
 *   （`execute_operation` 的 http 分支不读 `is_write`），所以它是一条
 *   **永远无法在界面上关掉**的死状态（类型切到 http 后「允许写入」开关不显示），
 *   而用户以为它是生效的。
 *
 * 变量**不清**：变量是对「这次响应」的捕获规则，与操作类型无关
 * （http 的 `$.body.x` 换成 db 的 `$.rows[0].x` 一样是同一件事）。
 *
 * 「测试」结论**清**（在 clearRun 里）：它是对上一个样例的判断，样例都换了。
 */
/*
 * ==================== 统一 AI 助手入口：页面桥 provider ====================
 *
 * 与 的 ExampleEditor 同构：弹窗可见时注册 `kind='bank_op'` provider，
 * 隐藏时 getState 返回 null（bridge 的 active/currentState 自动跳过）。page_token
 * 由 bridge 注入，这里只暴露请求级实体 id 与当前 SQL，绝不写日志/历史/落库。
 *
 * 六个方法（设计 §5 / R44）：getState / apply / addCaptureDrafts / getCaptureVars /
 * focusCaptureArea / draft watcher。draft 的六类判据全部交给
 * `utils/bankOpDraftApply.ts::planBankOpDraftApply`（R51 单一真源），组件只编排 UI。
 */
const pageBridge = useAssistantPageBridgeStore()
let unregisterPage: (() => void) | null = null
/** 同一弹窗实例 id 稳定；名称变化重注册不打断卡片绑定（bridge 按 id 复用 token）。 */
const pageBridgeId = computed(() => `bank-op-${props.projectId || 0}-${opForm.value.id ?? props.op?.id ?? 'new'}-${props.apiId ?? 0}`)
const opVarsEl = ref<HTMLElement | null>(null)

function getPageState(): PageState | null {
  if (!dialogVisible.value) return null
  return {
    kind: 'bank_op',
    page_token: '',   // bridge 注入真 token；provider 自报的一律不信任
    project_id: props.projectId,
    datasource_id: opForm.value.datasource_id ?? null,
    operation_id: opForm.value.id ?? null,
    api_id: props.apiId ?? null,
    example_id: null,
    name: opForm.value.name,
    current_sql: (opForm.value.sql_text ?? '').slice(0, 20000),
    readonly: !!props.readonly,
    dirty: bankOpFormFingerprint(opForm.value) !== baselineFormFingerprint.value,
  }
}

function getCaptureVars(): string[] {
  return opForm.value.captureRules.map((r) => r.var ?? '')
}

/** 滚动到变量区并聚焦首行（点值回填的落点；卡片「打开 SQL 设置」也走这里）。 */
function focusCaptureArea(): void {
  void nextTick(() => {
    const host = opVarsEl.value
    host?.scrollIntoView?.({ block: 'center', behavior: 'smooth' })
    const first = host?.querySelector?.('input') as HTMLInputElement | null
    first?.focus?.()
    if (opForm.value.captureRules.length) activeRule.value = 0
  })
}

function registerBankOpPage(): void {
  unregisterPage?.()
  const label = t('aiAssistant.pageBankOpChip', {
    name: opForm.value.name || t('aiAssistant.pageNewOp'),
  })
  unregisterPage = pageBridge.registerPage(pageBridgeId.value, {
    kind: 'bank_op',
    label: props.readonly ? `${label} ${t('aiAssistant.pageReadonly')}` : label,
    getState: getPageState,
    apply: async (mode: ApplyMode, payload: ApplyPayload): Promise<ApplyResult> => {
      if (props.readonly) return { ok: false, reason: 'readonly' }
      if (mode !== 'fill' && mode !== 'fill_run') return { ok: false, reason: 'unsupported_mode' }
      // fields 优先；旧单 SQL 载荷也走同一消费编排（详情未回填时同样暂存，不提前写）。
      const hasFields = typeof payload.fields === 'object' && payload.fields !== null
      if (!hasFields && typeof payload.sql !== 'string') return { ok: false, reason: 'missing_sql' }
      const result = await consumePrefill(payload)
      const failure = bankOpApplyFailureReason(result)
      if (failure) return { ok: false, reason: failure }
      // fill_run 必须等 fill 最终落表成功后才运行；排队/失败/取消都不能跑旧表单。
      // P1-5：run 是独立端点，失败（含 readonly/runLoading 闸与
      // 试运行报错）不能报 ok:true——卡片会把「填入成功但运行失败」宣告成全成功
      // 并永久禁用。可区分的 run_failed 让卡片给终态提示而不是红色「写回失败」。
      if (mode === 'fill_run') {
        const ran = await onRun()
        if (!ran) return { ok: false, reason: 'run_failed' }
      }
      return { ok: true }
    },
    addCaptureDrafts: async (payload: BankOpHandoffPayload): Promise<CaptureDraftResult> =>
      // 只追加未保存草稿行；有新增才聚焦变量区，跳过项必须提示（设计 §3.5 / §5）。
      // 判重与文案复用 单一真源，组件只注入 UI 副作用。
      applyBankOpCaptureDrafts(payload, {
        readonly: !!props.readonly,
        existing: opForm.value.captureRules,
        addRule: (rule) => { addRule(rule) },
        focusCaptureArea,
        notify: (message, kind) => {
          if (kind === 'warning') ElMessage.warning(message)
          else ElMessage.success(message)
        },
      }),
    getCaptureVars,
    focusCaptureArea,
  })
}

/** bridge.apply('fill') 的 flat 载荷转成 handoff，交给 consumeDraft 同一门控/写入路径。 */
async function consumePrefill(payload: ApplyPayload): Promise<BankOpDraftConsumeResult> {
  const hasFields = typeof payload.fields === 'object' && payload.fields !== null
  // P1-2：fields 归一只用于写入；显式 null 判据必须拿**作者原文**
  // payload.fields —— 归一把缺失键变成默认值，缺 description 的载荷会被误判成
  // 「显式清空」。原文随 handoff 一起过详情门，flush 后仍按原文裁决。
  const rawFields = hasFields ? (payload.fields as unknown as Record<string, unknown>) : undefined
  const d: BankOpHandoffPayload & { rawFields?: Record<string, unknown> } = {
    project_id: payload.project_id ?? props.projectId,
    datasource_id: payload.datasource_id ?? opForm.value.datasource_id ?? null,
    operation_id: payload.operation_id ?? opForm.value.id ?? null,
    sql: typeof payload.sql === 'string' ? payload.sql : '',
    suggestions: [],
    ...(hasFields ? { fields: bankOpPrefillPayload(payload.fields) } : {}),
    ...(rawFields ? { rawFields } : {}),
    page_token_hint: payload.page_token_hint ?? null,
    display: payload.display ?? null,
  }
  return consumeDraft(openDraftGate.currentEpoch(), d, false)
}

/** 消费后提示「跳过」的建议（同名/非法不静默吞，规格 §4.6）。 */
function draftSkipNote(plan: ReturnType<typeof planBankOpDraftApply>): void {
  const note = captureMergeNote({
    rows: [], added: plan.addRules.length, skipped: plan.conflictNames.length + plan.invalidNames.length,
    conflictNames: plan.conflictNames, invalidNames: plan.invalidNames, malformed: 0,
  })
  if (note) ElMessage.warning(note)
}

/** 同一 draft 的指纹：只消费一次；父级清空 handoff 后 watcher 再次触发也不会重放。 */
let consumedDraftKey: string | null = null
/** 同一 draft 的并发消费锁：打开完成时显式补一次 + post watcher 可能同时到达。 */
let consumingDraftKey: string | null = null

/** 详情未就绪时暂存的 handoff，按打开代次 flush，绝不提前写表单。 */
const pendingPrefill = ref<BankOpHandoffPayload | null>(null)
/** apply('fill') 的暂存不应 emit draft-consumed；draft prop 路径保持原行为。 */
let pendingPrefillEmitConsumed = true
/** 暂存属于哪一次打开；旧代次 flush 不得消费新打开的 pending。 */
let pendingPrefillEpoch: number | null = null
/** apply 的 Promise 必须等最终落表/失败才 resolve；draft watcher 路径忽略该 resolver。 */
let pendingPrefillResolve: ((result: BankOpDraftConsumeResult) => void) | null = null
function settlePendingPrefill(result: BankOpDraftConsumeResult): void {
  const resolve = pendingPrefillResolve
  pendingPrefillResolve = null
  resolve?.(result)
}
function clearPendingPrefill(result: BankOpDraftConsumeResult = false, onlyEpoch?: number): void {
  if (onlyEpoch !== undefined && pendingPrefillEpoch !== onlyEpoch) return
  pendingPrefill.value = null
  pendingPrefillEmitConsumed = true
  pendingPrefillEpoch = null
  settlePendingPrefill(result)
}
function draftKey(d: BankOpHandoffPayload): string {
  return JSON.stringify([
    d.project_id, d.datasource_id ?? null, d.operation_id ?? null, d.sql, d.suggestions,
    d.fields ?? null, (d as { rawFields?: unknown }).rawFields ?? null,
    d.page_token_hint ?? null, d.display ?? null,
  ])
}

/** 详情 markReady 后按同一代次消费暂存 handoff；关窗/重开/失败一律不落表。 */
function flushPendingPrefill(epoch: number): void {
  const d = pendingPrefill.value
  if (!d) return
  if (pendingPrefillEpoch !== epoch) return
  if (!openDraftGate.isCurrent(epoch)
    || !openDraftGate.canConsume(detailLoading.value, detailLoadFailed.value)) {
    clearPendingPrefill(false, epoch)
    return
  }
  // P2：pending 跨过一次「关旧开新」后，代次校验挡住的是
  // 打开代次，不挡「同一弹窗里换了一条操作」（id 变了、代次可能恰好相同）。
  // 落表前比对载荷 identity 与当前表单：operation_id 都为 null（新建）时按
  // project_id 一致即可。不匹配一律 settle 失败，绝不把 A 操作的代填写进 B 表单。
  const identityMatches = d.operation_id != null
    ? d.operation_id === opForm.value.id
    : (opForm.value.id == null && d.project_id === props.projectId)
  if (!identityMatches) {
    clearPendingPrefill(false)
    return
  }
  const emitConsumed = pendingPrefillEmitConsumed
  const resolve = pendingPrefillResolve
  pendingPrefill.value = null
  pendingPrefillEmitConsumed = true
  pendingPrefillEpoch = null
  pendingPrefillResolve = null
  // 上面的代次/门控已校验；显式传 d 避免 pending 与 props.draft 之间被替换。
  // resolver 只在真正落表（成功）或明确失败后 settle，apply 不会假成功。
  void consumeDraft(epoch, d, emitConsumed, true)
    .then((result) => { resolve?.(result) })
    .catch(() => { resolve?.(false) })
}

/**
 * 一次性 handoff 消费（R44/R51）：所有判据都来自 planBankOpDraftApply，组件只做
 * 「确认 → 写 SQL → 加草稿行 → 聚焦 → emit」五步编排，绝不内联第二份判据。
 *
 * F1：调用方必须传「打开完成」的代次；详情仍在加载、代次已失效（关窗/重开）或
 * 详情失败时一律不消费 —— 空表单/列表掩码值都不能拿来判断要不要覆盖确认。
 */
async function consumeDraft(
  epoch: number = openDraftGate.currentEpoch(),
  overrideDraft?: BankOpHandoffPayload | null,
  emitConsumed = true,
  trusted = false,
): Promise<BankOpDraftConsumeResult> {
  const d = overrideDraft ?? props.draft
  if (!props.modelValue || !d) return false
  if (!trusted
    && (!openDraftGate.isCurrent(epoch)
      || !openDraftGate.canConsume(detailLoading.value, detailLoadFailed.value))) {
    if (!openDraftGate.isCurrent(epoch)) {
      clearPendingPrefill(false, epoch)
      return false
    }
    if (detailLoadFailed.value) {
      clearPendingPrefill(false)
      return false
    }
    // 详情未回填前只暂存；apply 的 Promise 等 flush 真正落表后才 resolve。
    // 新 prefill 覆盖单槽时，旧的 pending apply 必须先明确失败，不能悬挂。
    clearPendingPrefill(false)
    pendingPrefill.value = d
    pendingPrefillEmitConsumed = emitConsumed
    pendingPrefillEpoch = epoch
    return new Promise<BankOpDraftConsumeResult>((resolve) => {
      pendingPrefillResolve = resolve
    })
  }
  const key = draftKey(d)
  if (consumingDraftKey === key) return false
  consumingDraftKey = key
  try {
    const input = {
      currentSql: opForm.value.sql_text ?? '',
      draft: d,
      readonly: !!props.readonly,
      consumed: consumedDraftKey === key,
      existingVars: getCaptureVars(),
      currentForm: opForm.value,
      // P1-2：显式 null 只认作者原文；draft prop 路径原文就是 fields 本身（未归一）。
      rawFields: (d as { rawFields?: Record<string, unknown> }).rawFields
        ?? (d.fields ? (d.fields as unknown as Record<string, unknown>) : undefined),
    }
    let plan = planBankOpDraftApply(input)
    // 待确认：覆盖确认口径来自同一真源；取消时 SQL / 整单字段 / 草稿都不写。
    if (plan.needsConfirm && plan.nextSql === undefined && plan.nextFields === undefined) {
      // P1-6：多字段必须真的换行。纯文本模式下 `\n` 不换行，
      // 多字段粘成一行；改走 dangerouslyUseHTMLString + <br>，字段名（来自 i18n
      // 译文）仍要先 escapeHtml——译文可能含 <>&，后续键值注入也走同一个闸。
      const labels = plan.overwriteFields?.length
        ? `<br>${bankOpFieldLabels(plan.overwriteFields)
          .map((k) => escapeHtml(t(k))).join('<br>')}`
        : ''
      const ok = await confirmDialog(
        `${t('bankOp.aiOverwriteConfirm', { n: lineCount(opForm.value.sql_text || '') })}${labels}`,
        t('bankOp.aiOverwriteTitle'),
        t('bankOp.aiOverwriteOk'),
      )
      // 确认框期间用户可能关窗/重开：旧代次的结果一律作废。
      if (!openDraftGate.isCurrent(epoch)) return false
      plan = planBankOpDraftApply({ ...input, confirmed: ok })
    }
    if (plan.skipReason === 'consumed' || plan.skipReason === 'readonly' || plan.skipReason === 'no_draft') {
      // 重复 draft 不再 emit；readonly / 空 draft 也保留 handoff 由父级处置。
      if (plan.skipReason !== 'consumed' && emitConsumed) emit('draft-consumed')
      return false
    }
    if (plan.needsConfirm && plan.nextSql === undefined && plan.nextFields === undefined) {
      // 用户取消：清 handoff（draft 路径），但绝不写表单；apply 调用方拿到可区分结果。
      if (emitConsumed) emit('draft-consumed')
      return 'cancelled'
    }
    if (plan.nextFields) {
      const f = bankOpPrefillPayload(plan.nextFields)
      opForm.value.name = f.name
      opForm.value.datasource_id = f.datasource_id
      opForm.value.sql_text = f.sql_text
      opForm.value.timeout_ms = f.timeout_ms
      opForm.value.max_rows = f.max_rows
      opForm.value.description = f.description
      opForm.value.captureRules = toFormCaptureRules(f.capture_rules)
        .map((r) => ({ ...r, uid: ++uidSeq }))
      // P1-1：prefill 落表**绝不**同步 savedRulesFingerprint。
      // 这里的规则来自 AI 代填，还没保存；对齐指纹会让 :onWriteRule 的
      // 「未保存规则不得写入变量」门把 prefill 值当成库里那份，界面显示
      // R2、后端却按库里 R1 写变量。指纹只在打开（详情回填）与保存成功后对齐。
    } else {
      if (plan.datasourceId != null && !opForm.value.id && !opForm.value.datasource_id) {
        opForm.value.datasource_id = plan.datasourceId
      }
      if (plan.nextSql !== undefined) opForm.value.sql_text = plan.nextSql
      // 只追加未保存草稿行，绝不调用保存端点（Global Constraints）。
      for (const r of plan.addRules) {
        addRule({ var: r.var, path: r.path, ...(r.regex ? { regex: r.regex } : {}), ...(r.scope === 'global' ? { global: true } : {}) })
      }
      draftSkipNote(plan)
    }
    if (plan.focusCapture) focusCaptureArea()
    consumedDraftKey = key
    if (emitConsumed) emit('draft-consumed')
    return true
  } finally {
    if (consumingDraftKey === key) consumingDraftKey = null
  }
}

watch(() => [props.modelValue, props.draft], () => {
  if (!props.modelValue || !props.draft) return
  void consumeDraft()
}, { deep: false, flush: 'post' })

watch(() => [opForm.value.id, opForm.value.name, props.readonly], () => {
  if (dialogVisible.value) registerBankOpPage()
}, { immediate: false })

watch(() => dialogVisible.value, (open) => {
  if (open) registerBankOpPage()
  else unregisterPage?.()
}, { immediate: true })

onBeforeUnmount(() => {
  clearPendingPrefill(false)
  unregisterPage?.()
  unregisterPage = null
})

watch(() => opForm.value.op_type, (type, old) => {
  if (type === old) return
  clearRun()
  if (type !== 'db_query') opForm.value.is_write = false
})
</script>

<style scoped>
.db-hint {
  font-size: 12px;
  color: var(--el-text-color-secondary);
}
.db-section-title {
  font-size: 13px;
  font-weight: 600;
  margin: 10px 0 6px;
  display: flex;
  align-items: center;
  gap: 8px;
}
/* ---- 弹窗页脚（重置表单在左，保存/取消在右）---- */
.op-foot {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}
.op-foot-right {
  display: flex;
  align-items: center;
  gap: 8px;
}

/* ---- Code 卡 ---- */
.op-code-card {
  width: 100%;
}
.cc-type {
  font-size: 12px;
  font-weight: 600;
  color: var(--code-tok-key);
}
.cc-sep {
  color: #6b6b6b;
  margin: 0 2px;
}
.cc-lines {
  font-size: 12px;
  color: var(--code-text-secondary);
}

/* 头部可点数值（超时 / 行数上限）：默认纯文本，点击原地换输入框。
   用 span + role=button 而不是 button —— 编辑态里要放一个原生 input，
   嵌进 button 点击会冒泡、且 input 在 button 里语义上不合法。 */
.cc-knob {
  display: inline-flex;
  align-items: center;
  gap: 2px;
  padding: 1px 4px;
  border-radius: 4px;
  font-size: 12px;
  line-height: 18px;
  color: var(--code-text-secondary);
  cursor: pointer;
  transition: background-color 0.15s, color 0.15s;
}
.cc-knob b {
  font-weight: 600;
  color: var(--code-text-strong);
  font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
}
.cc-knob:hover {
  background: var(--code-bg-hover);
  color: var(--code-text);
}
/* 编辑态：光标变文本，且不再叠 hover 底色（会和输入框自身边框混在一起） */
.cc-knob.is-editing {
  cursor: text;
  background: transparent;
  color: var(--code-text);
}
.cc-knob.is-readonly {
  cursor: default;
}
.cc-knob.is-readonly:hover {
  background: transparent;
  color: var(--code-text-secondary);
}
.cc-knob:focus-visible {
  outline: 2px solid var(--code-text-secondary);
  outline-offset: 1px;
}

/* 行内编辑用的输入框。
   深色卡上不能用 Element Plus 默认白底（刺眼），也不要上下加减控件 —— 所以
   type 用 text 而不是 number：number 会带来浏览器原生 spinner。宽度按
   「5 位数（超时上限 30000）」定，右对齐便于扫读位数。 */
.cc-knob-input {
  width: 54px;
  padding: 0 4px;
  border: 1px solid var(--code-text-secondary);
  border-radius: 3px;
  background: var(--code-bg-soft);
  color: var(--code-text);
  font-size: 12px;
  font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
  line-height: 17px;
  text-align: right;
  outline: none;
  -moz-appearance: textfield;
}
.cc-knob-input:focus {
  border-color: var(--code-border-hover);
}
/* 兜底：万一将来有人改成 type=number，把原生 spinner 也去掉 */
.cc-knob-input::-webkit-outer-spin-button,
.cc-knob-input::-webkit-inner-spin-button {
  -webkit-appearance: none;
  margin: 0;
}
.cc-knob-unit {
  color: var(--code-text-secondary);
  font-size: 12px;
}
.cc-btn {
  color: var(--code-text);
}

/*
 * 试运行按钮：深色卡上的中性主操作样式。
 *
 * 刻意不用 Element Plus 的 primary（蓝）——那一块蓝在 #1e1e1e 上格外跳；
 * 也不用 plain（浅蓝底 + 浅天蓝字，实测对比度仅 1.37:1，读不出来）。
 * 按需求也不要边框，于是只剩「更亮 + hover 才出底色」两条线索表达主次：
 *   常态  #ffffff vs #1e1e1e = 16.67:1；旁边 .cc-btn 是 #d4d4d4（11.25:1），
 *          亮度差一档，在一排图标里能看出主辅。
 *   hover 加一层 rgba(255,255,255,.12) 底 —— 辅助按钮 hover 只变色不换底，
 *          这个「手感」差异比单纯调亮更容易被注意到。
 *
 * border 写 transparent 而不是 0：el-button 默认 1px 边框，直接删会让本按钮
 * 比旁边的 link 按钮窄 2px，视觉上错位；transparent 占住盒子但不画线。
 */
.op-code-card :deep(.cc-run.el-button) {
  color: var(--code-text);
  background: transparent;
  border: 1px solid transparent;
}
.op-code-card :deep(.cc-run.el-button:hover:not(.is-disabled)) {
  color: var(--code-text);
  background: var(--code-bg-hover);
}
.op-code-card :deep(.cc-run.el-button:active:not(.is-disabled)) {
  background: var(--code-bg-hover);
}
.op-code-card :deep(.cc-run.el-button.is-disabled) {
  color: var(--code-text-secondary);
  background: transparent;
}
.op-code-card :deep(.cc-run.el-button:focus-visible) {
  outline: 2px solid var(--code-text-secondary);
  outline-offset: 1px;
}
/*
 * 工具栏按钮统一 24×24 方形盒：link 图标按钮（padding 2px → 19×19）与
 * ▶ 试运行（small 默认 padding 5px 11px → 35×24）混排时，实测图标边缘间距
 * 10/10/10/26/18px，肉眼一大一小。统一后间距只由容器 gap(4px) 决定，
 * 纯图标之间一律 15px。
 */
.op-code-card :deep(.code-card__actions .cc-btn.el-button),
.op-code-card :deep(.code-card__actions .cc-run.el-button) {
  width: 24px;
  min-width: 24px;
  height: 24px;
  padding: 0;
}
/* 分隔线原本是空 span，只占 margin 看不见；画成 1×14 竖线，两侧留白由 gap 给。 */
.op-code-card :deep(.code-card__actions .cc-sep) {
  width: 1px;
  height: 14px;
  margin: 0;
  border-radius: 1px;
  flex: 0 0 auto;
  background: var(--code-border-hover);
}
.cc-dim {
  font-size: 12px;
  color: var(--code-text-secondary);
}
.cc-link {
  background: none;
  border: 0;
  padding: 0;
  font-size: 12px;
  color: var(--el-color-primary);
  cursor: pointer;
}
.cc-link:hover { text-decoration: underline; }
/* 格式化失败：文本框进入错误态（提示条由 InlineErrorHint / 全局 alert 皮肤负责）。
   选择器是 .op-var-code —— P1-1 后卡内编辑器不再复用全局 .op-code-input。 */
/* VarTextArea 的根是 wrapper，真正吃皮肤的是内部 textarea。
   与 TryRequestCard 的 .trc-fill-ta 同源（同一份 el-textarea 深色皮肤），
   不在这里另抄一份全局 .op-code-input 定义。 */
.op-var-code :deep(.el-textarea__inner) {
  width: 100%;
  box-sizing: border-box;
  color-scheme: var(--code-scheme);
  background: var(--code-bg-soft);
  color: var(--code-text);
  border: 1px solid var(--code-border);
  border-radius: 8px;
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 12.5px;
  line-height: 1.55;
  padding: 8px 10px;
  resize: vertical;
  /* 原来靠全局 .op-code-input 提供：长行（SQL、base64）横滚不折行。
     不能留在 wrapper 上 —— 那会把候选浮层一起裁掉（P1-1）。 */
  white-space: pre;
  overflow-wrap: normal;
  overflow-x: auto;
}
/* 只读（编辑已有操作时的放大查看态）：压暗一档，避免与可编辑框同貌。 */
.op-var-code :deep(.el-textarea__inner[readonly]) {
  background: var(--code-bg-disabled);
  color: var(--code-text-secondary);
  cursor: default;
}
.op-var-code :deep(.el-textarea__inner:hover) {
  border-color: var(--code-border-hover);
}
.op-var-code :deep(.el-textarea__inner:focus) {
  border-color: var(--mp-color-primary, #2563eb);
}
.op-var-code :deep(.el-textarea__inner::placeholder) {
  color: var(--code-placeholder);
}
.op-var-code.is-invalid :deep(.el-textarea__inner) {
  border-color: var(--mp-color-danger);
}
.cc-err-alert {
  margin-top: 6px;
}
.cc-preview-status {
  display: flex;
  align-items: center;
  gap: 8px;
  margin: 0 0 6px;
}
.cc-capture {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 6px;
  margin-top: 6px;
}
/* ===== 深色卡内的原生控件（把 EP 请出去）=====
   为什么不接着用 el-radio-button / el-select / el-input：它们的底色与描边走 EP
   自己的变量和规则，在 #1e1e1e 上要靠一路覆盖才能变深；只要哪一环没生效（特异性、
   规则顺序、变量作用域，任一环不对），退回的就是一块白。用户连着五轮反馈白块，
   根因全在这一类博弈上。原生控件 + 自己的类，样式 100% 由这里决定。 */
.op-native-sel, .op-native-input {
  background: var(--code-bg-soft);
  border: 1px solid var(--code-border);
  border-radius: 6px;
  color: var(--code-text);
  font: inherit;
  font-size: 12.5px;
  padding: 5px 8px;
  min-width: 0;
  box-sizing: border-box;
}
.op-native-sel { cursor: pointer; }
.op-native-input::placeholder { color: var(--code-placeholder); }
.op-native-sel:disabled, .op-native-input:disabled {
  background: var(--code-bg-disabled); color: var(--code-text-secondary); cursor: default;
}
.op-native-sel:hover:not(:disabled), .op-native-input:hover:not(:disabled) { border-color: var(--code-border-hover); }
.op-native-sel:focus-visible, .op-native-input:focus-visible {
  outline: none; border-color: var(--mp-color-primary, #2563eb);
}
/* 原生 select 的箭头在深色下几乎看不见，自己画一个 */
.op-native-sel {
  appearance: none; -webkit-appearance: none;
  background-image: var(--code-chevron);
  background-repeat: no-repeat;
  background-position: right 8px center;
  padding-right: 24px;
}

/* ---- 接口请求：第一行（方法 + URL + 试运行）（0047）---- */
/* 一行里塞四样，靠 flex + min-width:0 让 URL 输入框吃掉剩余宽度；
   窄屏时整行换行（flex-wrap），不会把 URL 压成一条缝。 */
.op-req-row {
  display: flex; align-items: center; gap: 8px; flex-wrap: wrap;
  /* 与 .op-fmt-row 同一条理由：喂 EP 的变量而不是压它的规则。
     input/select 的底色走 var(--el-input-bg-color, var(--el-fill-color-blank)。 */
  --el-fill-color-blank: var(--code-bg-soft);
  --el-input-bg-color: var(--code-bg-soft);
  --el-input-border-color: var(--code-border);
  --el-input-text-color: var(--code-text);
  --el-input-placeholder-color: var(--code-placeholder);
}
.op-req-row .op-method { flex: 0 0 auto; width: 104px; }
.op-req-row .op-run { flex: 0 0 auto; }


/* ---- 接口请求：Body 格式行（0047）---- */
.op-fmt-row {
  display: flex; align-items: center; gap: 10px; flex-wrap: wrap; margin-bottom: 8px;
  /* ★喂 EP 自己的变量，而不是去压它的规则。
     EP 的radio 规则是 `background:var(--el-button-bg-color,var(--el-fill-color-blank))`
     （白底）。把变量在本容器上设成深色，**EP 那条规则生效出来也是深的** —— 不依赖
    特异性谁赢、不依赖 !important、也不依赖规则在样式表里的先后。之前只写
     :deep() 覆盖，用户在真实浏览器里看到的一直是白块，这条路才是不依赖运气的那条。 */
  --el-button-bg-color: var(--code-bg-soft);
  --el-button-text-color: var(--code-text-secondary);
  --el-button-border-color: var(--code-border);
  /* 边框同理：EP 那条 border 用的是 var(--el-border-color)（浅灰 #e2e8f0）。
     只在本容器内改，不影响别处。 */
  --el-border-color: var(--code-border);
  /* 本行的 JSON 子类型下拉同样吃这几个 */
  --el-fill-color-blank: var(--code-bg-soft);
  --el-input-border-color: var(--code-border);
}
.op-fmt-raw { width: 96px; }

/* ===== 深色面上的 Element Plus 控件 =====
   EP 的 radio-button / select 默认是**白底**（--el-fill-color-blank / __wrapper），
   放在 #1e1e1e 的代码卡上就是一块块白。按卡片自己的配色重画：底 #262626、
   边 #3e3e3e、字 #9ca3af，选中态用卡内一贯的 #9cdcfe（页签条、类型标识、
   预览折叠条都是它）。**不引入新色相**——整张卡只有蓝灰两色，加第三种就花了。
   边框用 border 而不是 EP 的 box-shadow：那层 shadow 是白底设计，留着会在深色面
   上描出一道灰边。 */

/* 输入框（URL）：wrapper 类是 el-input__wrapper */
.op-req-row :deep(.el-input__wrapper.el-input__wrapper),
.op-fmt-row :deep(.el-input__wrapper.el-input__wrapper) {
  background: var(--code-bg-soft);
  /*
   * !important：EP 那条 .el-input__wrapper{box-shadow:0 0 0 1px …} 实测赢过普通
   * 特异性覆盖，浅色 1px 内描边留在深色面上就是一道亮边。
   */
  box-shadow: none !important;
  border: 1px solid var(--code-border);
  border-radius: 6px;
  padding: 1px 10px;
}
.op-req-row :deep(.el-input__inner),
.op-fmt-row :deep(.el-input__inner) { color: var(--code-text); }
.op-req-row :deep(.el-input__inner::placeholder),
.op-fmt-row :deep(.el-input__inner::placeholder) { color: var(--code-placeholder); }
.op-req-row :deep(.el-input__wrapper:hover),
.op-fmt-row :deep(.el-input__wrapper:hover) { border-color: var(--code-border-hover); }
.op-req-row :deep(.el-input__wrapper.is-focus),
.op-fmt-row :deep(.el-input__wrapper.is-focus) { border-color: var(--mp-color-primary, #2563eb); }

/* ---- 接口请求：URL 单行输入（0047）---- */
/* 深色与 .op-code-input 同源（#262626/#3e3e3e/8px 圆角/等宽），但**不复用那个全局类**：
   page-style.test.mts 钉死全仓恰有 2 个文件用 class="op-code-input"，多一个使用点就红。 */
/* URL 输入框要铺满剩余宽度。原生 input 默认按 size 属性撑宽（约 20 字符），
   **不会**自动撑满容器 —— EP 的 el-input 是靠内部那条 width:100% 做到的，
   换成原生控件后这条得自己写，否则就是「输入框只占一半、右边空一大块」。
   select 不铺满（方法/子类型按内容宽即可），所以只给 input。 */
.op-url-field { position: relative; flex: 1 1 auto; min-width: 140px; }
/* VarInput 的 fragment 根会吞掉外部 class：直接按内部结构写 deep（不再有 .op-url-input 中间层）。
   ⚠️ 整块必须排在上面 `.op-req-row :deep(...)` 通用深色皮肤**之后**：两者同类级
   （`.op-url-field[data-v] .el-input__wrapper.el-input__wrapper` 与
   `.op-req-row[data-v] .el-input__wrapper.el-input__wrapper` 同特异度），
   靠顺序取胜。若移回通用块之前，padding 会被压成 10px、圆角 6px ——
   URL 右侧 66px 留位（给 .op-url-acts 的复制/展开按钮）失效，长 URL 尾部被盖住。
   状态规则（:hover / .is-focus）也靠「在本块内、基础规则之后」取胜，不要单独挪走。 */
.op-url-field :deep(.el-input__wrapper.el-input__wrapper) {
  background: var(--code-bg-soft); border: 1px solid var(--code-border); border-radius: 8px;
  box-shadow: none; padding: 1px 98px 1px 10px;
}
/* 状态规则与基础规则同类级、写在它之后：交互色能压过基础 border-color。
   若降到 2 类级（去掉重复类名），会被基础规则反压，hover/focus 边框恒为基础色。 */
.op-url-field :deep(.el-input__wrapper.el-input__wrapper:hover) { border-color: var(--code-border-hover); }
.op-url-field :deep(.el-input__wrapper.el-input__wrapper.is-focus) { border-color: var(--mp-color-primary, #2563eb); }
.op-url-field :deep(.el-input.is-disabled .el-input__wrapper) {
  background: var(--code-bg-disabled); border-color: var(--code-border);
}
.op-url-field :deep(.el-input__inner) {
  color: var(--code-text); font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 12.5px; height: 30px;
}
.op-url-field :deep(.el-input.is-disabled .el-input__inner) { color: var(--code-text-secondary); }
.op-url-field :deep(.el-input__inner::placeholder) { color: var(--code-placeholder); }
.op-url-acts { position: absolute; right: 6px; top: 50%; transform: translateY(-50%); display: flex; gap: 2px; }

/* 下拉选择器（方法 / raw 子类型）：EP 2.9 起 wrapper 类是 **el-select__wrapper**，
   不是 el-input__wrapper —— 写错一个字整块规则静默不生效（这次踩过）。 */
.op-req-row :deep(.el-select__wrapper.el-select__wrapper),
.op-fmt-row :deep(.el-select__wrapper.el-select__wrapper) {
  background: var(--code-bg-soft);
  box-shadow: none !important;
  border: 1px solid var(--code-border);
  border-radius: 6px;
  padding: 4px 10px;
  min-height: 28px;
}
.op-req-row :deep(.el-select__placeholder),
.op-fmt-row :deep(.el-select__placeholder),
.op-req-row :deep(.el-select__selected-item),
.op-fmt-row :deep(.el-select__selected-item) { color: var(--code-text); font-size: 12.5px; line-height: 20px; }
.op-req-row :deep(.el-select__icon),
.op-fmt-row :deep(.el-select__icon) { color: var(--code-text-secondary); }
.op-req-row :deep(.el-select__wrapper:hover),
.op-fmt-row :deep(.el-select__wrapper:hover) { border-color: var(--code-border-hover); }
.op-req-row :deep(.el-select__wrapper.is-focused),
.op-fmt-row :deep(.el-select__wrapper.is-focused) { border-color: var(--mp-color-primary, #2563eb); }

/* 格式单选：一组连体的原生按钮（不再是 el-radio-button）。选中态用卡内一贯的
   #9cdcfe（页签条、类型标识都是它），不引入新色相。 */
.op-fmt-group { display: inline-flex; }
.op-fmt-btn {
  background: var(--code-bg-soft); border: 1px solid var(--code-border); color: var(--code-text-secondary);
  font: inherit; font-size: 12px; padding: 5px 12px; cursor: pointer;
  margin-left: -1px; white-space: nowrap;
}
.op-fmt-btn:first-child { border-radius: 6px 0 0 6px; margin-left: 0; }
.op-fmt-btn:last-child { border-radius: 0 6px 6px 0; }
.op-fmt-btn:hover:not(:disabled) { color: var(--code-text); background: var(--code-bg-hover); }
/* 选中态**不改字重**：改字重会让按钮变宽（实测 +7px），整组宽度跟着跳。 */
.op-fmt-btn.is-on {
  background: var(--code-bg-selected); border-color: var(--code-border-selected); color: var(--code-tok-key);
  position: relative; z-index: 1;
}
.op-fmt-btn:disabled { color: #6b6b6b; cursor: default; }
.op-fmt-btn:focus-visible { outline: 2px solid var(--mp-color-primary, #2563eb); outline-offset: 1px; z-index: 2; }
.op-pane-note {
  font-size: 12px; color: var(--code-text-secondary); background: var(--code-bg-soft);
  border: 1px solid var(--code-border); border-radius: 6px; padding: 6px 9px; margin-top: 8px;
}
.op-pane-note.ok { color: var(--code-ok-text); border-color: rgba(22, 163, 74, 0.3); background: rgba(22, 163, 74, 0.08); }
.op-pane-note.warn { color: var(--code-warn-text); border-color: rgba(245, 158, 11, 0.3); background: rgba(245, 158, 11, 0.08); }
.op-pane-note code { font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; font-size: 11.5px; }
.op-pane-note b { color: var(--code-text); }

.op-action-row {
  display: flex;
  align-items: center;
  gap: 8px;
  margin-left: 12px;
}
/*
 * 深色壳里的编辑器（`.op-code-input`：深色卡 #1e1e1e 同底 + 1px 边框）已抽到
 * styles/theme.css 的全局定义—— 全局变量页的「放大查看」弹窗要复用
 * 同一套暗色代码框，放在本组件 scoped 里的话那边拿不到，只能重抄，而重抄的那份
 * 迟早会漂。本地副本已删，这里只留它自己那份高度。
 */
.op-expand-input {
  min-height: 60vh;
}

/* ---- 变量表 ---- */
.op-vars {
  width: 100%;
  /* 现在它是 .el-form-item__content(display:flex) 的 flex item 了。flex item 的
     min-width:auto 会取 min-content，而这张表里有 108px + 104px 两个固定列加五个
     输入框，min-content 比可用宽还大 —— 不钉 min-width:0，窄窗口下这一项会把
     弹窗撑出横向滚动条。 */
  min-width: 0;
}
.op-add-var {
  margin-left: auto;
}
.op-var-table {
  border: 1px solid var(--el-border-color-lighter);
  border-radius: 6px;
  overflow: hidden;
}
.op-var-head,
.op-var-row {
  display: grid;
  grid-template-columns: 1.05fr 124px 1.35fr 1.2fr 112px;
  align-items: center;
  gap: 6px;
  padding: 5px 8px;
}
.op-redis-cmd-row {
  display: flex;
  align-items: center;
  gap: 8px;
  width: 100%;
}
.op-redis-preview {
  width: 100%;
}
.op-http-opts {
  display: flex;
  align-items: center;
  gap: 10px;
}
.op-http-opt-label {
  font-size: 12px;
  color: var(--el-text-color-secondary);
}
.op-var-head {
  background: var(--el-fill-color-light);
  font-size: 12px;
  color: var(--el-text-color-secondary);
}
.op-var-row {
  border-top: 1px solid var(--el-border-color-lighter);
  cursor: pointer;
}
.op-var-row:focus-visible {
  outline: 2px solid var(--mp-color-primary, #2563eb);
  outline-offset: -2px;
}
.op-var-row.is-active {
  border-left: 3px solid var(--mp-color-primary, #2563eb);
  /* 这条 3px 左边框要从内容宽里扣掉：行和表头的 border-box 一样宽，但活动行
     少了 3px 给轨道，于是前三个 fr 列各窄约 1px，表头「变量名/路径/正则」的
     文字和它下面的输入框差 2px 上下，对不齐（后两个固定列不动，所以只有前三列
     看得见）。把 padding 从 8px 收到 5px，让 border(3) + padding(5) = 表头的
     padding(8) + border(0)：内容起点回到 307，可用宽也回到和表头一样。
     非活动行没有这条边框，padding 本来就是 8px —— 两边都落在 8 上，才都对得上。 */
  padding-left: 5px;
  background: var(--el-color-primary-light-9);
}
.op-var-cell {
  min-width: 0;
  display: flex;
  align-items: center;
  gap: 4px;
}
.op-var-name {
  position: relative;
}
/*
 * 「全局」列：复选框本身只有 ~14px，52px 档里居中即可。
 * justify-content 用 center 而不是 flex-start —— 贴左会与变量名的 caret 视觉
 * 连成一片，分不出"这格是另一列"。
 */
.op-var-global {
  /*
   * 两条各管一面，别合并：
   * 行内 cell 是 `.op-var-cell { display:flex }`（flex 容器）→ justify-content
   * 表头那个 span 是 **grid item**，justify-content 对它无效 → justify-self
   * 只写前一条的症状是表头「全局」两字贴 52px 轨道左沿、下方复选框居中，
   * 肉眼可见错位。
   */
  justify-content: center;
  justify-self: center;
}
.op-var-caret {
  color: var(--mp-color-primary, #2563eb);
  font-size: 10px;
  flex: none;
}
/* 「全局」列的静态说明：讲的是"为什么我配了却没生效"，看不见它的代价是用户反复试错。 */
.op-var-global-hint {
  margin: 0 0 6px;
  font-size: 12px;
  line-height: 1.6;
  color: var(--el-text-color-secondary);
}
.op-var-global-hint .hint-lead {
  font-weight: 600;
  color: var(--el-text-color-regular);
}
.op-var-global-hint code {
  padding: 0 3px;
  border-radius: 3px;
  background: var(--el-fill-color-light);
  font-family: var(--el-font-family-mono, monospace);
}
.op-var-regex.is-empty {
  justify-content: center;
}
.op-var-ops {
  justify-content: flex-end;
}
.op-var-empty {
  margin: 6px 0 0;
}
.op-var-test {
  grid-column: 1 / -1;
  margin-top: 6px;
}
.op-var-test-head {
  display: flex;
  align-items: center;
  gap: 6px;
  margin: 0 0 4px;
}
/*
 * 0 命中的出路说明。刻意不套红框：它是「没匹配上」这个
 * *结果**的说明，不是「求值失败」这个**故障**。
 */
.op-var-test-hint {
  margin: 0;
}
</style>