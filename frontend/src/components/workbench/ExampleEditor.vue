<!--
  ApiExample 编辑器：响应头 / 状态码 / 模板 / 预览 / 校验 / 函数库。

  设计取舍：
  - 模板用 Monaco（自定义语言 `simmock-template`，见 TemplateEditor.vue）；
    「放大编辑」弹窗里是第二个编辑器实例。
  - 预览实时（debounce）调用 POST /template/preview。
  - 格式化对 JSON 模板做 JSON.parse + JSON.stringify(2)；非 JSON 跳过。
  - 校验调用 /template/validate；**问题只以编辑器红线（marker）呈现**，
    右下角的文本问题列表已在 F2 删除。哪些 marker 要显示由
    `utils/previewMarkers.filterMarkersForDisplay`（纯函数、有单测）决定。
-->
<template>
  <div class="example-editor">
    <header class="ee-meta">
      <el-form :inline="true" :model="form" class="meta-form" size="small" :disabled="readonly">
        <el-form-item class="meta-item-name" :label="t('common.field.name')">
          <el-input v-model="form.name" class="meta-name-input" />
        </el-form-item>
        <!--
          顶部字段行重新设计。740px 编辑器宽度下，三个外置
          label（Name / Status code / Delay）加上 Random 延迟的两个数字框
          放不进一行，延迟整组被换到第二行、两行各空一半（用户截图）。
          状态码只有 200/404 这类三位值，语义改由 aria-label/title 承担；
          可见 label 只保留 Name，名称输入吃掉剩余宽度。
        -->
        <el-form-item>
          <el-tooltip
            :disabled="currentProtocol !== 'websocket'"
            :content="t('protocol.wsStatusLockedTip')"
            placement="top"
          >
            <el-autocomplete
              v-model="form.status_code"
              :fetch-suggestions="statusCodeSuggestions"
              :placeholder="t('exampleEditor.statusPlaceholder')"
              class="meta-status-input"
              :aria-label="t('exampleEditor.statusCode')"
              :title="t('exampleEditor.statusCode')"
              :disabled="readonly || currentProtocol === 'websocket'"
              value-key="value"
              @select="(item: any) => { form.status_code = Number(item.value) }"
            >
              <template #default="{ item }">
                <span style="font-weight: 600">{{ item.value }}</span>
                <span style="color: var(--mp-color-text-placeholder); margin-left: 8px; font-size: 12px">{{ item.label }}</span>
              </template>
            </el-autocomplete>
          </el-tooltip>
        </el-form-item>
        <!-- 延迟同样不挂外置 label：三个选项文案本身都含 delay
             （No delay / Fixed delay / Random delay），下拉自解释；
             组合语义用 role=group + aria-label 保留给读屏。 -->
        <el-form-item v-if="currentProtocol !== 'websocket'" class="meta-item-delay">
          <div class="delay-row" role="group" :aria-label="t('exampleEditor.delay')">
            <el-select
              v-model="form.delay_strategy"
              size="small"
              class="delay-mode"
              :aria-label="t('exampleEditor.delay')"
              @change="onDelayStrategyChange"
            >
              <el-option :label="t('exampleEditor.delayNone')" value="none" />
              <el-option :label="t('exampleEditor.delayFixed')" value="fixed" />
              <el-option :label="t('exampleEditor.delayRandom')" value="random_range" />
            </el-select>
            <span class="delay-gap"></span>
            <!-- 固定：单输入 ms -->
            <template v-if="form.delay_strategy === 'fixed'">
              <el-input-number
                v-model="form.delay_min"
                :min="0"
                :max="600000"
                size="small"
                class="delay-num"
                controls-position="right"
                :aria-label="`${t('exampleEditor.delay')} ${t('exampleEditor.msPlaceholder')}`"
                :placeholder="t('exampleEditor.msPlaceholder')"
              />
              <span class="delay-unit">ms</span>
            </template>
            <!-- 随机：min ~ max；下限默认 0 -->
            <template v-else-if="form.delay_strategy === 'random_range'">
              <el-input-number
                v-model="form.delay_min"
                :min="0"
                :max="600000"
                size="small"
                class="delay-num"
                controls-position="right"
                :aria-label="`${t('exampleEditor.delay')} ${t('exampleEditor.minPlaceholder')}`"
                :placeholder="t('exampleEditor.minPlaceholder')"
              />
              <span class="delay-sep">~</span>
              <el-input-number
                v-model="form.delay_max"
                :min="1"
                :max="600000"
                size="small"
                class="delay-num"
                controls-position="right"
                :aria-label="`${t('exampleEditor.delay')} ${t('exampleEditor.maxPlaceholder')}`"
                :placeholder="t('exampleEditor.maxPlaceholder')"
              />
              <span class="delay-unit">ms</span>
              <el-tooltip :content="t('exampleEditor.weakPresetTip')" placement="top">
                <el-button v-if="!readonly" :icon="Timer" link type="primary" class="delay-preset" @click="applyWeakNetworkPreset" />
              </el-tooltip>
            </template>
          </div>
        </el-form-item>
      </el-form>
      <!--
        「试一试」放在**顶部字段行右侧** —— 四个页签下都点得到，
        且不会像放在页签行那样挤掉页签/卡片的宽度（实测会挡住「后置步骤」）。
      -->
      <el-tooltip :content="t('exampleEditor.tryTip')" placement="top">
        <el-button size="small" class="ee-meta-try" @click="onOpenTry">
          <el-icon><cpu /></el-icon><span class="btn-text">{{ t('exampleEditor.tryBtn') }}</span>
        </el-button>
      </el-tooltip>
    </header>

    <div class="ee-body">
      <section class="ee-left">
        <el-tabs v-model="activeTop" class="ee-tabs mp-card-tabs">
          <el-tab-pane name="match" :lazy="true">
            <template #label>
              <span class="ee-top-tab-label"><span class="ee-top-tab-text">{{ t('exampleEditor.matchTab') }}</span></span>
            </template>
        <!-- 路由匹配条件 -->
        <section class="ee-card ee-card-dark ee-card-match">
          <!--
            标题行重排。
            原来「标题 + 模式下拉 + 两行长提示 + 帮助图标」挤在同一行：提示被压成
            两行、与下拉贴在一起，视觉上互不相干。现在拆成两层：
            ① 标题行 = 标题 + 模式下拉（靠左）…… 帮助图标（靠右）；
            ② 说明行 = 独占一行的小字。
          -->
          <div class="ee-card-head">
            <div class="ee-card-title-row">
              <span class="ee-card-title-text">{{ t('exampleEditor.matchModeTitle') }}</span>
              <!-- 原生 <select> 的下拉面板在 macOS 上不吃 color-scheme，仍是白底，
                   所以换成 el-select + 深色 popper（.ee-dark-popper）。 -->
              <el-select
                v-model="matchMode" class="ee-mode-sel" size="small" :disabled="readonly"
                popper-class="ee-dark-popper" :aria-label="t('exampleEditor.matchModeAria')" :title="MATCH_MODE_HINT"
              >
                <el-option :label="t('exampleEditor.matchAll')" value="all" />
                <el-option :label="t('exampleEditor.matchAny')" value="any" />
              </el-select>
              <!-- 靠右用外层 span 兜底：help-icon 自己的 .ee-card-help 带 margin-left:6px，
                   直接给它加类会被那条同特异性规则盖掉（实测 ? 仍贴着下拉）。 -->
              <span class="ee-card-help-slot">
                <help-icon
                  :tip="MATCH_MODE_DETAIL" anchor="stub-conditions"
                />
              </span>
            </div>
          </div>
          <p v-if="pathTemplateUnderExact" class="ee-match-warn" data-testid="path-template-warn">
            <i18n-t keypath="exampleEditor.pathTemplateWarn" tag="span">
              <template #strong1><strong>{{ t('exampleEditor.pathParamStrong') }}</strong></template>
              <template #strong2><strong>{{ t('exampleEditor.pathParamStrong') }}</strong></template>
              <template #code><code>{…}</code></template>
            </i18n-t>
          </p>
          <!-- 分段控件 → 下划线页签（与「试一试」「响应」同构；计数用固定宽高徽标占位） -->
          <div class="ee-sub-tabs" role="tablist" :aria-label="t('exampleEditor.matchGroupAria')">
            <button
              v-for="o in matchSegOptions" :key="o.value" type="button" role="tab"
              :id="`ee-match-tab-${o.value}`" :aria-controls="`ee-match-pane-${o.value}`"
              class="ee-sub-tab" :class="{ 'is-on': activeMatch === o.value }"
              :aria-selected="activeMatch === o.value ? 'true' : 'false'"
              :tabindex="activeMatch === o.value ? 0 : -1"
              @click="activeMatch = o.value"
              @keydown="onSubTabKeydown($event, matchSegOptions.map((x) => x.value), activeMatch, (v) => (activeMatch = v as typeof activeMatch))"
            >
              <span class="ee-sub-tab-label">{{ o.label }}</span><span class="ee-cnt" :class="{ 'is-blank': !o.count }">{{ o.count || '' }}</span>
            </button>
          </div>

          <!-- 四组共用同一张表结构（MatchCondRow 渲染行），差异只有 key 控件，
               由 key-mode / key-placeholder / suggestions / key-title 四个 prop 传入。
               组内不再有「Header 条件」这类标题——上方分段控件已写明分组。 -->
          <div
          v-show="activeMatch === 'headers'" :id="`ee-match-pane-headers`" role="tabpanel"
          :aria-labelledby="`ee-match-tab-headers`"
        >
          <div class="ee-match-group">
            <div v-if="currentProtocol === 'websocket'" class="ee-ws-protocol-bar">
              <span class="ee-ws-protocol-label">{{ t('protocol.wsSubprotocolMatch') }}</span>
              <el-input
                :model-value="wsSubprotocolValue"
                size="small"
                clearable
                :disabled="readonly"
                class="ee-ws-protocol-input"
                :placeholder="t('protocol.wsSubprotocolPlaceholder')"
                :aria-label="t('protocol.wsSubprotocolMatch')"
                @update:model-value="onWsSubprotocolInput"
              />
            </div>
            <div v-if="currentProtocol === 'grpc'" class="ee-grpc-routing-bar">
              <div v-if="grpcProjectHeader" class="ee-grpc-routing-head">
                <span class="ee-grpc-routing-tag">{{ t('exampleEditor.grpcRoutingAutoTag') }}</span>
                <code class="ee-grpc-routing-code">{{ grpcProjectHeader }}</code>
                <el-tooltip :content="t('exampleEditor.grpcRoutingCopyTip')" placement="top">
                  <button
                    type="button"
                    class="ee-grpc-routing-copy"
                    :class="{ 'is-copied': grpcRoutingCopied }"
                    :aria-label="t('exampleEditor.grpcRoutingCopyTip')"
                    @click="onCopyGrpcRoutingHeader"
                  >
                    <el-icon :size="13"><Check v-if="grpcRoutingCopied" /><CopyDocument v-else /></el-icon>
                  </button>
                </el-tooltip>
              </div>
              <p class="ee-grpc-routing-hint">{{ t('exampleEditor.grpcMetadataHint') }}</p>
            </div>
            <div v-if="!matchConditions.headers.length" class="ee-match-empty">{{ t('exampleEditor.emptyHeaders') }}</div>
            <table v-else class="ee-match-tbl">
              <colgroup>
                <col style="width: 32px" /><col style="width: 30%" /><col style="width: 92px" /><col /><col style="width: 96px" />
              </colgroup>
              <thead>
                <tr><th></th><th>key</th><th>{{ t('exampleEditor.operator') }}</th><th>value</th><th></th></tr>
              </thead>
              <tbody>
                <MatchCondRow
                  v-for="(item, idx) in matchConditions.headers"
                  :key="item._key"
                  :item="item"
                  :readonly="readonly"
                  key-mode="autocomplete"
                  :key-placeholder="t('exampleEditor.keyHeaderPH')"
                  :suggestions="headerNameSuggestions"
                  :interface-vars="captureVarNames"
                  :interface-var-sources="interfaceVarSources" :global-var-sources="globalVarSources"
                  :project-id="props.projectId || ''"
                  :api-id="props.modelValue?.api_id"
                  :request-ctx="requestCtx"
                  @remove="removeMatchCondition('headers', idx)"
                />
              </tbody>
            </table>
            <el-button v-if="!readonly" size="small" class="ee-match-add" @click="addMatchCondition('headers')" :icon="Plus">{{ t('exampleEditor.addRow') }}</el-button>
          </div>
          </div>

          <!-- Query 条件 -->
          <div
          v-show="activeMatch === 'query'" :id="`ee-match-pane-query`" role="tabpanel"
          :aria-labelledby="`ee-match-tab-query`"
        >
          <div class="ee-match-group">
            <div v-if="currentProtocol === 'grpc' && matchConditions.query.length" class="ee-body-hidden-warn">
              <span>{{ t('exampleEditor.grpcQueryIgnoredWarn', { n: matchConditions.query.length }) }}</span>
            </div>
            <div v-if="!matchConditions.query.length" class="ee-match-empty">{{ t('exampleEditor.emptyQuery') }}</div>
            <table v-else class="ee-match-tbl">
              <colgroup>
                <col style="width: 32px" /><col style="width: 30%" /><col style="width: 92px" /><col /><col style="width: 96px" />
              </colgroup>
              <thead>
                <tr><th></th><th>key</th><th>{{ t('exampleEditor.operator') }}</th><th>value</th><th></th></tr>
              </thead>
              <tbody>
                <MatchCondRow
                  v-for="(item, idx) in matchConditions.query"
                  :key="item._key"
                  :item="item"
                  :readonly="readonly"
                  key-mode="input"
                  :key-placeholder="t('exampleEditor.keyQueryPH')"
                  :interface-vars="captureVarNames"
                  :interface-var-sources="interfaceVarSources" :global-var-sources="globalVarSources"
                  :project-id="props.projectId || ''"
                  :api-id="props.modelValue?.api_id"
                  :request-ctx="requestCtx"
                  @remove="removeMatchCondition('query', idx)"
                />
              </tbody>
            </table>
            <el-button v-if="!readonly && currentProtocol !== 'grpc'" size="small" class="ee-match-add" @click="addMatchCondition('query')" :icon="Plus">{{ t('exampleEditor.addRow') }}</el-button>
          </div>
          </div>

          <!-- Path 条件：仅 path 里声明了 {param} 的接口展示 -->
          <div
          v-show="activeMatch === 'path'" :id="`ee-match-pane-path`" role="tabpanel"
          :aria-labelledby="`ee-match-tab-path`"
        >
          <div v-if="hasPathParams || matchConditions.path.length" class="ee-match-group">
            <div v-if="currentProtocol === 'grpc' && matchConditions.path.length" class="ee-body-hidden-warn">
              <span>{{ t('exampleEditor.grpcPathIgnoredWarn', { n: matchConditions.path.length }) }}</span>
            </div>
            <div v-if="!matchConditions.path.length" class="ee-match-empty">{{ t('exampleEditor.emptyPath', { list: apiPathParams.join(t('common.sep.list')) }) }}</div>
            <table v-else class="ee-match-tbl">
              <colgroup>
                <col style="width: 32px" /><col style="width: 30%" /><col style="width: 92px" /><col /><col style="width: 96px" />
              </colgroup>
              <thead>
                <tr><th></th><th>key</th><th>{{ t('exampleEditor.operator') }}</th><th>value</th><th></th></tr>
              </thead>
              <tbody>
                <MatchCondRow
                  v-for="(item, idx) in matchConditions.path"
                  :key="item._key"
                  :item="item"
                  :readonly="readonly"
                  key-mode="autocomplete"
                  :key-placeholder="t('exampleEditor.keyPathPH')"
                  :suggestions="pathParamSuggestions"
                  :interface-vars="captureVarNames"
                  :interface-var-sources="interfaceVarSources" :global-var-sources="globalVarSources"
                  :project-id="props.projectId || ''"
                  :api-id="props.modelValue?.api_id"
                  :request-ctx="requestCtx"
                  @remove="removeMatchCondition('path', idx)"
                />
              </tbody>
            </table>
            <el-button v-if="!readonly && hasPathParams && currentProtocol !== 'grpc'" size="small" class="ee-match-add" @click="addMatchCondition('path')" :icon="Plus">{{ t('exampleEditor.addRow') }}</el-button>
          </div>
          <div v-else class="ee-match-empty">{{ t('exampleEditor.noPathParams') }}</div>
          <!-- Path 组隐藏但有存量条件：只提示不生效（不自动删，防误伤；逐条用行尾删除键清理） -->
          <div v-show="hasHiddenPathConditions && currentProtocol !== 'grpc'" class="ee-body-hidden-warn">
            <span>{{ t('exampleEditor.hiddenPathWarn', { param: '{param}', n: matchConditions.path.length }) }}</span>
          </div>
          </div>

          <!-- Body 匹配条件：GET / HEAD / DELETE / OPTIONS 不展示 -->
          <div
          v-show="activeMatch === 'body'" :id="`ee-match-pane-body`" role="tabpanel"
          :aria-labelledby="`ee-match-tab-body`"
        >
          <graphql-match-helper
            v-if="currentProtocol === 'graphql'"
            :rows="matchConditions.body"
            :readonly="readonly"
            @update:rows="onGraphqlRowsUpdate"
          />
          <div v-if="canHaveBody" class="ee-match-group">
            <div v-if="!matchConditions.body.length" class="ee-match-empty">{{ t('exampleEditor.emptyBody') }}</div>
            <table v-else class="ee-match-tbl">
              <colgroup>
                <col style="width: 32px" /><col style="width: 30%" /><col style="width: 92px" /><col /><col style="width: 96px" />
              </colgroup>
              <thead>
                <tr><th></th><th>key</th><th>{{ t('exampleEditor.operator') }}</th><th>value</th><th></th></tr>
              </thead>
              <tbody>
                <MatchCondRow
                  v-for="(item, idx) in matchConditions.body"
                  :key="item._key"
                  :item="item"
                  :readonly="readonly"
                  key-mode="input"
                  :key-placeholder="t('exampleEditor.keyBodyPH')"
                  :key-title="t('exampleEditor.keyBodyTitle')"
                  :interface-vars="captureVarNames"
                  :interface-var-sources="interfaceVarSources" :global-var-sources="globalVarSources"
                  :project-id="props.projectId || ''"
                  :api-id="props.modelValue?.api_id"
                  :request-ctx="requestCtx"
                  @remove="removeMatchCondition('body', idx)"
                />
              </tbody>
            </table>
            <el-button v-if="!readonly" size="small" class="ee-match-add" @click="addMatchCondition('body')" :icon="Plus">{{ t('exampleEditor.addRow') }}</el-button>
          </div>
          <div v-else class="ee-match-empty">{{ t('exampleEditor.noBody') }}</div>
          <!-- Body 组隐藏但有存量条件：只提示不生效（不自动删，防误伤；逐条用行尾删除键清理） -->
          <div v-show="hasHiddenBodyConditions" class="ee-body-hidden-warn">
            <span>{{ t('exampleEditor.hiddenBodyWarn', { method: (apiMethod || 'GET').toUpperCase(), n: matchConditions.body.length }) }}</span>
          </div>
          </div>

          <!--
            命中测试结果 alert 已完全迁到「试一试」抽屉内渲染，不再在路由匹配
            卡下方展示。原因：
            命中结论 + 响应返回，路由卡保留旧结论是多余的信息回音。
            2) 用户也提到样式问题：旧 alert 横跨整个左栏宽度，文案和「路由
            匹配条件」卡的排版气质不搭。
            父组件仍然接收 @match-result 事件更新 matchResult ref，留作
            未来某处需要"外部能看到命中状态"时再用。目前不渲染。
          -->
        </section>
          </el-tab-pane>
          <el-tab-pane name="resp" :lazy="true">
            <template #label>
              <span class="ee-top-tab-label"><span class="ee-top-tab-text">{{ t('exampleEditor.respTab') }}</span></span>
            </template>
        <!-- 响应模板 Code 卡：头部（格式下拉 + 5 图标）→ 编辑器 → 内嵌预览 -->
        <code-template-card
          :preview-collapsed="previewCollapsed"
          :class="{ 'ee-code-card--asset': isBinaryFormat, 'ee-code-card--structured': isStructuredProtocol }"
          @toggle-preview="onTogglePreview"
        >
          <template #format>
            <!--
              响应头 / 响应体 的页签**收进卡头部**，两个分区合成一张卡
              （原来它们是卡外的一组页签 + 两张各自独立的卡）。
            -->
            <div class="ee-sub-tabs ee-sub-tabs--in-card" role="tablist" :aria-label="t('exampleEditor.respSegAria')">
              <button
                v-for="o in respSegOptions" :key="o.value" type="button" role="tab"
                :id="`ee-resp-tab-${o.value}`" :aria-controls="`ee-resp-pane-${o.value}`"
                class="ee-sub-tab" :class="{ 'is-on': activeResp === o.value }"
                :aria-selected="activeResp === o.value ? 'true' : 'false'"
                :tabindex="activeResp === o.value ? 0 : -1"
                @click="activeResp = o.value"
                @keydown="onSubTabKeydown($event, respSegOptions.map((x) => x.value), activeResp, (v) => (activeResp = v as typeof activeResp))"
              >
                <span class="ee-sub-tab-label">{{ o.label }}</span><span class="ee-cnt" :class="{ 'is-blank': !o.count }">{{ o.count || '' }}</span>
              </button>
            </div>
            <!--
              5 个格式药丸 → 一个下拉（把头部一行还给内容）。
              格式清单与语义不变：JSON/XML/HTML/Text/资源。
              ⚠️ 曾有一个「图片」格式（正文贴 base64，≤64KB），下线：
              它与「资源」的区别只是「内联本体」vs「引用」，而内联那条既限大小、
              又只能走 JSON 那侧的资源库流程，还多一整套 base64 解析与闸门。
              保留两个标签的代价是用户必须先想清「我要的是内联还是引用」
              而这两件事在界面上长得一模一样（实测反馈：「图片应该也属于资源
              类型，有必要区分吗」）。现在只有一个格式、一个语法。
            -->
            <template v-if="activeResp === 'b' && !isStructuredProtocol">
              <span
                v-if="isJsonOnlyProtocol"
                class="ee-format-badge"
                :title="currentProtocol === 'grpc' ? t('protocol.grpcBodyProtoJsonHint') : t('protocol.graphqlFormatLabel')"
              >{{ currentProtocol === 'grpc' ? t('protocol.grpcFormatLabel') : t('protocol.graphqlFormatLabel') }}</span>
              <el-select
                v-else
                v-model="responseFormat" class="ee-dark-sel" size="small" :disabled="readonly"
                popper-class="ee-dark-popper" :aria-label="t('exampleEditor.respFormatAria')"
                @change="onFormatChange"
              >
                <el-option label="JSON" value="json" />
                <el-option label="XML" value="xml" />
                <el-option label="HTML" value="html" />
                <el-option label="Text" value="text" />
                <el-option :label="t('exampleEditor.formatAsset')" value="asset" />
              </el-select>
            </template>
          </template>
          <template #actions>
            <!-- 统一 AI 助手入口：响应模板页的上下文由页面桥注册，不再在卡片头部挂旧模板助手按钮。 -->
            <snippet-menu v-if="!readonly && activeResp === 'b' && !isBinaryFormat" v-show="!isStructuredProtocol" @insert="onInsertSnippet" />
            <el-tooltip
              v-if="!readonly && activeResp === 'b' && !isBinaryFormat && !isStructuredProtocol"
              :content="t('exampleEditor.funcLibTip')" placement="top"
            >
              <el-button size="small" link class="ee-code-action" :aria-label="t('exampleEditor.funcLibAria')" @click="functionVisible = true">
                <el-icon><magic-stick /></el-icon>
              </el-button>
            </el-tooltip>
            <el-tooltip :content="t('exampleEditor.versionsTip')" placement="top">
              <el-button size="small" link class="ee-code-action" :aria-label="t('exampleEditor.versionsAria')" @click="openVersions">
                <el-icon><clock /></el-icon>
              </el-button>
            </el-tooltip>
            <el-tooltip :content="t('exampleEditor.commentsTip')" placement="top">
              <el-button size="small" link class="ee-code-action" :aria-label="t('exampleEditor.commentsAria')" @click="openComments">
                <el-icon><chat-line-square /></el-icon>
              </el-button>
            </el-tooltip>
            <!-- 资源格式下 body 是 asset:<id>，按 JSON/XML 美化只会破坏它；
                 卡片接管正文后连按钮一起隐藏，而不是留下一个禁用的灰图标。 -->
            <el-tooltip v-if="!readonly && activeResp === 'b' && !isBinaryFormat && !isStructuredProtocol" :content="t('common.action.format')" placement="top">
              <span class="ee-code-action-wrap">
                <el-button size="small" link class="ee-code-action" @click="onFormatBody()">
                  <el-icon><brush /></el-icon>
                </el-button>
              </span>
            </el-tooltip>
            <el-tooltip v-if="activeResp === 'b' && !isStructuredProtocol" :content="t('exampleEditor.copyTplTip')" placement="top">
              <el-button size="small" link class="ee-code-action" data-testid="tpl-copy-btn" @click="onCopyTemplate">
                <el-icon><document-copy /></el-icon>
              </el-button>
            </el-tooltip>
            <el-tooltip v-if="activeResp === 'b' && !isBinaryFormat && !isStructuredProtocol" :content="t('exampleEditor.expandTplTip')" placement="top">
              <el-button size="small" link class="ee-code-action" data-testid="tpl-expand-btn" @click="expandVisible = true">
                <el-icon><full-screen /></el-icon>
              </el-button>
            </el-tooltip>
            <el-tooltip v-if="activeResp === 'b' && !isBinaryFormat && !isStructuredProtocol" :content="t('exampleEditor.wrapTip')" placement="top">
              <el-button
                size="small" link class="ee-code-action" :class="{ 'is-wrap-on': wrapOn }"
                data-testid="tpl-wrap-btn" :aria-pressed="wrapOn ? 'true' : 'false'" @click="toggleWrap"
              >
                <SIcon name="wrap-text" class="wrap-glyph" />
              </el-button>
            </el-tooltip>
            <!-- 代码区 light/dark：只改外观，只读态也允许切换 -->
            <el-tooltip v-if="activeResp === 'b' && !isBinaryFormat && !isStructuredProtocol" :content="codeThemeStore.theme === 'dark' ? t('common.action.codeThemeToLight') : t('common.action.codeThemeToDark')" placement="top">
              <el-button size="small" link class="ee-code-action" data-testid="tpl-theme-btn" :aria-label="codeThemeStore.theme === 'dark' ? t('common.action.codeThemeToLight') : t('common.action.codeThemeToDark')" @click="codeThemeStore.toggle()">
                <el-icon>
                  <span class="mp-icon-swap mp-icon-swap--theme" aria-hidden="true">
                    <span class="mp-icon-swap__layer mp-icon-swap__layer--sun" :class="{ 'is-visible': codeThemeStore.theme === 'light' }" data-mp-motion-preserve><Sunny /></span>
                    <span class="mp-icon-swap__layer mp-icon-swap__layer--moon" :class="{ 'is-visible': codeThemeStore.theme === 'dark' }" data-mp-motion-preserve><Moon /></span>
                  </span>
                </el-icon>
              </el-button>
            </el-tooltip>
          </template>
          <template #editor>
            <!-- 响应头页签：内容与响应体在**同一张卡**内切换 -->
            <div
              v-show="activeResp === 'h'" id="ee-resp-pane-h" role="tabpanel"
              aria-labelledby="ee-resp-tab-h"
            >
              <div v-if="currentProtocol === 'grpc'" class="ee-grpc-quick">
                <span class="ee-grpc-quick-title">{{ t('protocol.grpcStatusQuickAdd') }}</span>
                <el-select
                  :model-value="grpcStatusValue"
                  class="ee-grpc-status-sel"
                  size="small"
                  clearable
                  :disabled="readonly"
                  popper-class="ee-dark-popper"
                  :placeholder="t('protocol.grpcStatusHeader')"
                  :aria-label="t('protocol.grpcStatusHeader')"
                  @update:model-value="onGrpcStatusChange"
                >
                  <el-option
                    v-for="opt in GRPC_STATUS_OPTIONS"
                    :key="opt.value"
                    :label="opt.label"
                    :value="opt.value"
                  />
                </el-select>
                <el-input
                  :model-value="grpcMessageValue"
                  class="ee-grpc-msg-input"
                  size="small"
                  :disabled="readonly"
                  :placeholder="t('protocol.grpcMessageHeader')"
                  :aria-label="t('protocol.grpcMessageHeader')"
                  @update:model-value="onGrpcMessageInput"
                />
                <span class="ee-grpc-quick-hint">{{ t('protocol.grpcStatusHint') }}</span>
              </div>
              <div class="ee-card-title ee-card-title--in-card">
                {{ t('exampleEditor.respHeaders') }}
                <help-icon :tip="t('exampleEditor.respHeadersHelp')" anchor="response-headers" />
              </div>
              <kv-editor label="" :model-value="(form.response_headers as any) || {}" :readonly="readonly" :vars-enabled="true" :interface-vars="captureVarNames" :interface-var-sources="interfaceVarSources" :global-var-sources="globalVarSources" :request-ctx="requestCtx" :project-id="props.projectId || ''" :api-id="props.modelValue?.api_id" :locked-keys="isBinaryFormat ? CONTENT_TYPE_LOCK : []" :locked-hint="CONTENT_TYPE_LOCK_HINT" @update:model-value="form.response_headers = $event" />
            </div>
            <div
              v-show="activeResp === 'b'" id="ee-resp-pane-b" role="tabpanel"
              aria-labelledby="ee-resp-tab-b"
              :class="{ 'ee-resp-pane--asset': isBinaryFormat }"
            >
            <!--
              原先这里有两条只服务 base64 的东西，随「图片」格式一起下线：
              1) 折叠条（摘要 + 展开/收起）：它存在的唯一理由是 2MB base64 正文
              把 Monaco 拖卡（规格 §8）。正文只剩 `asset:<id>` 十来个字符后，
              没有要折的东西，留着只是让资源格式比 JSON 多一道无用开关。
              2) 编辑器上那道 `v-if="!isBinaryFormat || base64Expanded"`：
              同样只为「折叠时不挂载 Monaco」，折叠条一撤就该去掉
              否则资源格式下编辑器默认不挂载，进来是一片空白。
              现在与 JSON 一样：编辑器始终可编辑，不挂载判断一律取消。
            -->
            <!-- 资源格式改用卡片：正文只有 asset:<id> 一种合法形态，用代码编辑器
                 会让用户在一个「写别的都错」的框里编辑；四态与动作见 AssetResponseCard。 -->
            <sse-events-editor
              v-if="currentProtocol === 'sse'"
              :model-value="form.sse_events"
              :project-id="props.projectId"
              :api-id="props.modelValue?.api_id"
              :readonly="readonly"
              @update:model-value="form.sse_events = $event"
            />
            <ws-rules-editor
              v-else-if="currentProtocol === 'websocket'"
              :model-value="form.ws_rules"
              :project-id="props.projectId"
              :api-id="props.modelValue?.api_id"
              :readonly="readonly"
              @update:model-value="form.ws_rules = $event"
            />
            <template v-else>
              <div v-if="currentProtocol === 'grpc' && !isBinaryFormat" class="ee-grpc-proto-hint">{{ t('protocol.grpcBodyProtoJsonHint') }}</div>
              <asset-response-card
                v-if="isBinaryFormat"
                class="tpl-asset-card"
                :body="form.response_body || ''"
                :ref-state="refState"
                :readonly="readonly"
                @pick="assetPickerVisible = true"
                @remove="onRemoveAsset"
                @update:body="onResponseBodyChange"
              />
              <template-editor v-else ref="editorRef" :model-key="templateModelKey" :model-value="form.response_body || ''" class="tpl-monaco" :project-id="props.projectId || ''" :capture-vars="captureVarNames" :readonly="readonly" @update:model-value="onResponseBodyChange" />
            </template>
            </div>
          </template>

          <!-- 内嵌预览：各分支整体搬入 preview slot；空模板不传 slot（RULING-1），
               卡内 v-if="$slots.preview" 整块不渲染；校验面板删除，问题只经 markers + 此处错误展示 -->
          <!-- ⚠️ 资源格式走**另一个分支**：slot 的 v-if 必须包含 isBinaryFormat，
               否则「正文为空的新建 asset 模板」整块预览区都不渲染，
               用户永远看不到「保存后可预览」这条提示 —— 而那正是他此刻最需要知道的事。
               预览卡自己内部处理空/未保存/加载中/错误各种形态。 -->
          <template
            v-if="activeResp === 'b' && ((currentProtocol === 'sse' && (form.sse_events?.length ?? 0) > 0) || (currentProtocol !== 'sse' && currentProtocol !== 'websocket' && (hasPreviewBody || isBinaryFormat)))"
            #preview
          >
            <div v-if="currentProtocol === 'sse'" class="preview-output">
              <body-preview-box :text="sseWirePreview" format="text" />
            </div>
            <div v-else-if="isBinaryFormat" class="preview-output">
              <asset-response-preview
                :project-id="props.projectId || ''"
                :body="form.response_body || ''"
                :ref-id="referencedAssetId"
                :asset="referencedAsset"
                :ref-state="refState"
                :show-actions="false"
                @open-tab-url="assetOpenTabUrl = $event"
                @retry="loadReferencedAsset"
              />
            </div>
            <div v-else class="preview-output" :class="{ 'preview-output--scroll': !preview?.ok }">
              <body-preview-box v-if="preview?.ok && responseFormat === 'json'" :text="preview.output || ''" format="json" />
              <body-preview-box v-else-if="preview?.ok && responseFormat === 'xml'" :text="preview.output || ''" format="xml" />
              <body-preview-box v-else-if="preview?.ok && responseFormat === 'html'" :text="preview.output || ''" format="xml">
                <template #head>
                  <span class="preview-html-label">{{ t('exampleEditor.srcLabel') }}</span>
                  <button type="button" class="preview-html-open" @click="openPreviewNewWindow">{{ t('exampleEditor.previewLabel') }}</button>
                </template>
              </body-preview-box>
              <body-preview-box v-else-if="preview?.ok" :text="preview.output || ''" format="text" />
              <div v-else-if="preview?.error" class="preview-error">
                <inline-error-hint
                  :title="previewErrorTitle"
                  :detail="templateErrorText(preview!.error)"
                  :location="preview!.error!.path ? t('exampleEditor.errPath', { path: preview!.error!.path }) : ''"
                >
                  <p v-if="previewErrorHint" class="preview-undefined-hint">{{ previewErrorHint }}</p>
                </inline-error-hint>
              </div>
              <div v-else class="preview-empty">{{ t('exampleEditor.previewLoading') }}</div>
              <!--
                F4：warning 级校验文本出口（琥珀色小字；error 行沿用上方 inline 红字，两者可共存）。
                放分支之外：preview ok 但 validate 有 warning 时同样需要出口。
                与 suppressed 一起包进预览提示区。preview.ok 时正文框
                会吃掉全部剩余高度，这两段文字会被挤到裁切线以下（实测 98px
                容器里 warning 只露 6px）；提示区自己限高并滚动，正文仍是主区。
              -->
              <div
                v-if="suppressedParseCount > 0 || warningIssues.length"
                class="preview-footnotes"
                :class="{ 'preview-footnotes--with-body': !!preview?.ok }"
              >
                <!--
                  被抑制的「模板文本不是合法 JSON」误报：给一个文本出口，
                  否则用户完全不知道原始文本其实不是合法 JSON。
                -->
                <p v-if="suppressedParseCount > 0" class="preview-suppressed" data-testid="preview-suppressed-hint">
                  <i18n-t keypath="exampleEditor.suppressedParse" tag="span">
                    <template #code><code>${…}</code></template>
                  </i18n-t>
                </p>
                <ul v-if="warningIssues.length" class="preview-warns" :aria-label="t('exampleEditor.warnListAria')">
                  <li v-for="(w, idx) in warningIssues" :key="`${w.code}-${idx}`">
                    <span v-if="w.line" class="warn-loc">{{ t('exampleEditor.lineNo', { n: w.line }) }}</span>
                    <!-- ⚠️ 走真源：同一响应里 marker 已用 validateIssueText，列表直读中文 message 会让英文界面下方列表与标记语言不一致 -->
                    <span class="warn-msg">{{ validateIssueText(w) }}</span>
                    <span v-if="w.path" class="warn-path">@ {{ w.path }}</span>
                  </li>
                </ul>
              </div>
            </div>
          </template>

          <!-- 预览标题行右侧的放大按钮（图标）：不随预览内容滚动 -->
          <template v-if="activeResp === 'b' && !isStructuredProtocol" #preview-actions>
            <!--
              请求参数来源：原本是正文上方的两行说明，收成悬浮图标后
              预览正文才能与编辑器严格上下等高。
            -->
            <preview-call-source
              v-if="lastCallCtx && !ctxUserTouched"
              :ctx="lastCallCtx"
              :can-open-log="!!props.projectId && !!props.modelValue?.api_id"
              @open-log="openSourceLog"
            />
            <!--
              资源预览的“新标签打开”放这里：与来源/放大按钮同一行，
              不占资源头第二行。
            -->
            <el-tooltip v-if="assetOpenTabUrl" :content="t('assets.previewOpenTab')" placement="top">
              <el-button
                size="small" link class="ee-code-action"
                :aria-label="t('assets.previewOpenTab')"
                @click="openAssetInNewTab"
              >
                <el-icon><top-right /></el-icon>
              </el-button>
            </el-tooltip>
            <el-tooltip :content="previewZoomed ? t('exampleEditor.zoomOut') : t('exampleEditor.zoomIn')" placement="top">
              <!-- 用 el-button link + .ee-code-action，与卡片头部那排图标完全同款；
                   裸 <button> 会带上浏览器默认的 2px 边框和灰底（实测 rgb(239,239,239)）。 -->
              <el-button
                ref="previewZoomBtnRef"
                size="small" link class="ee-code-action"
                :aria-label="previewZoomed ? t('exampleEditor.zoomOutAria') : t('exampleEditor.zoomInAria')"
                @click="previewZoomed = !previewZoomed"
              >
                <el-icon><full-screen /></el-icon>
              </el-button>
            </el-tooltip>
          </template>
        </code-template-card>

        <!-- 放大后的预览：独立浮层（标题栏 + 内容），与编辑器的「放大编辑」同形 -->
        <!-- 遮罩：点空白处关闭（用户反馈"不能点击旁边关闭"） -->
        <div v-if="previewZoomed" class="preview-modal-mask" @click.self="previewZoomed = false">
        <div class="preview-modal" :class="{ 'is-fullscreen': previewFullscreen }" role="dialog" aria-modal="true" :aria-label="t('exampleEditor.livePreviewZoomed')" tabindex="-1" ref="previewModalRef" @click.stop>
          <div class="preview-modal__head">
            <span>{{ t('exampleEditor.livePreview') }}</span>
            <preview-call-source
              v-if="lastCallCtx && !ctxUserTouched"
              class="preview-modal__source"
              :ctx="lastCallCtx"
              :can-open-log="!!props.projectId && !!props.modelValue?.api_id"
              @open-log="openSourceLog"
            />
            <button
              type="button" class="preview-modal__close"
              :title="t('exampleEditor.closeEsc')" :aria-label="t('exampleEditor.closePreviewEsc')"
              data-testid="preview-modal-close" @click="previewZoomed = false"
            >
              <el-icon><close /></el-icon>
            </button>
          </div>
          <div class="preview-modal__body">
            <div v-if="isBinaryFormat" class="preview-output">
              <asset-response-preview
                :project-id="props.projectId || ''"
                :body="form.response_body || ''"
                :ref-id="referencedAssetId"
                :asset="referencedAsset"
                :ref-state="refState"
                expanded
                :fullscreen="previewFullscreen"
                show-fullscreen
                @toggle-fullscreen="previewFullscreen = !previewFullscreen"
                @retry="loadReferencedAsset"
              />
            </div>
            <div v-else class="preview-output" :class="{ 'preview-output--scroll': !preview?.ok }">
              <body-preview-box v-if="preview?.ok && responseFormat === 'json'" :text="preview.output || ''" format="json">
                <template #head>
                  <span class="preview-html-label">JSON</span>
                  <PreviewActions variant="dark" can-open-tab can-download show-fullscreen :fullscreen="previewFullscreen"
                    @open-tab="openPreviewInNewTab" @download="downloadPreviewText"
                    @toggle-fullscreen="previewFullscreen = !previewFullscreen" />
                </template>
              </body-preview-box>
              <body-preview-box v-else-if="preview?.ok && responseFormat === 'xml'" :text="preview.output || ''" format="xml">
                <template #head>
                  <span class="preview-html-label">XML</span>
                  <PreviewActions variant="dark" can-open-tab can-download show-fullscreen :fullscreen="previewFullscreen"
                    @open-tab="openPreviewInNewTab" @download="downloadPreviewText"
                    @toggle-fullscreen="previewFullscreen = !previewFullscreen" />
                </template>
              </body-preview-box>
              <body-preview-box v-else-if="preview?.ok && responseFormat === 'html'" :text="preview.output || ''" format="xml">
                <template #head>
                  <span class="preview-html-label">{{ t('exampleEditor.srcLabel') }}</span>
                  <PreviewActions variant="dark" can-open-tab can-download show-fullscreen :fullscreen="previewFullscreen"
                    @open-tab="openPreviewInNewTab" @download="downloadPreviewText"
                    @toggle-fullscreen="previewFullscreen = !previewFullscreen" />
                </template>
              </body-preview-box>
              <body-preview-box v-else-if="preview?.ok" :text="preview.output || ''" format="text">
                <template #head>
                  <span class="preview-html-label">TEXT</span>
                  <PreviewActions variant="dark" can-open-tab can-download show-fullscreen :fullscreen="previewFullscreen"
                    @open-tab="openPreviewInNewTab" @download="downloadPreviewText"
                    @toggle-fullscreen="previewFullscreen = !previewFullscreen" />
                </template>
              </body-preview-box>
              <div v-else-if="preview?.error" class="preview-error">
                <inline-error-hint
                  :title="previewErrorTitle"
                  :detail="templateErrorText(preview!.error)"
                  :location="preview!.error!.path ? t('exampleEditor.errPath', { path: preview!.error!.path }) : ''"
                >
                  <p v-if="previewErrorHint" class="preview-undefined-hint">{{ previewErrorHint }}</p>
                </inline-error-hint>
              </div>
              <div v-else class="preview-empty">{{ t('exampleEditor.previewLoading') }}</div>
            </div>
          </div>
        </div>
        </div>
        <!-- 放大编辑：第二个 TemplateEditor 经同一 update 链与卡内编辑器双向实时同步。
             F5：去掉 append-to-body 让弹层留在本组件 DOM 内，本文件 scoped 样式才能
             命中弹层 chrome（teleport 到 body 后 scoped 后代选择器无锚点）；定位仍是
             fixed 全屏遮罩，视觉与交互不变。 -->
        <!-- 与「实时预览放大」同一口径：88vw × 84vh，点遮罩/✕ 都能关 -->
        <el-dialog
          v-model="expandVisible" :title="t('exampleEditor.expandDlgTitle')" width="88%"
          destroy-on-close class="ee-expand-dark" @opened="onExpandOpened"
        >
          <!-- 放大框里的工具条：格式化 / 自动换行。
               与卡内那排图标同一套动作（onFormatBody / toggleWrap），
               原来放大后这两件事就做不了了。 -->
          <div class="ee-expand-bar">
            <el-tooltip v-if="!readonly" :content="isBinaryFormat ? BINARY_FORMAT_HINT : t('common.action.format')" placement="top">
              <el-button
                size="small" link class="ee-code-action" data-testid="tpl-expand-format-btn"
                :disabled="isBinaryFormat" @click="onFormatBody()"
              >
                <el-icon><brush /></el-icon>
              </el-button>
            </el-tooltip>
            <el-tooltip :content="t('exampleEditor.wrapTip')" placement="top">
              <el-button
                size="small" link class="ee-code-action" :class="{ 'is-wrap-on': wrapOn }"
                data-testid="tpl-expand-wrap-btn" :aria-pressed="wrapOn ? 'true' : 'false'" @click="toggleWrap"
              >
                <SIcon name="wrap-text" class="wrap-glyph" />
              </el-button>
            </el-tooltip>
          </div>
          <template-editor ref="expandEditorRef" :model-value="form.response_body || ''" :project-id="props.projectId || ''" :capture-vars="captureVarNames" :readonly="readonly" @update:model-value="onResponseBodyChange" />
        </el-dialog>
          </el-tab-pane>
          <el-tab-pane name="pre" :lazy="true">
            <template #label>
              <span class="ee-top-tab-label"><span class="ee-top-tab-text">{{ t('exampleEditor.preSteps') }}</span><span class="ee-cnt" :class="{ 'is-blank': !(props.apiPreSteps || []).length }">{{ (props.apiPreSteps || []).length || '' }}</span></span>
            </template>
        <ApiStepsPane kind="pre" :steps="props.apiPreSteps" :bank-ops="bankOps" :can-edit="!readonly" :ops-state="stepOpsState"
          :results="stepTestResults.pre" :testing-step-idx="testingStepIdx.pre"
          @manage-bank="openBank" @edit-op="onEditStepOp" @test-step="(opId: string, i: number) => onTestStep('pre', opId, i)" />
          </el-tab-pane>
          <el-tab-pane name="post" :lazy="true">
            <template #label>
              <span class="ee-top-tab-label"><span class="ee-top-tab-text">{{ t('exampleEditor.postSteps') }}</span><span class="ee-cnt" :class="{ 'is-blank': !(props.apiPostSteps || []).length }">{{ (props.apiPostSteps || []).length || '' }}</span></span>
            </template>
        <ApiStepsPane kind="post" :steps="props.apiPostSteps" :bank-ops="bankOps" :can-edit="!readonly" :ops-state="stepOpsState"
          :results="stepTestResults.post" :testing-step-idx="testingStepIdx.post"
          @manage-bank="openBank" @edit-op="onEditStepOp" @test-step="(opId: string, i: number) => onTestStep('post', opId, i)" />
          </el-tab-pane>
        </el-tabs>
      </section>
    </div>

    <el-dialog v-model="diffVisible" :title="t('exampleEditor.diffTitle', { base: diffBase, target: diffTarget })" width="820px" append-to-body>
      <el-table :data="diffRows" size="small" v-loading="diffLoading" max-height="460">
        <el-table-column prop="field" :label="t('exampleEditor.diffField')" width="180" />
        <el-table-column :label="`v${diffBase}`" min-width="280">
          <template #default="{ row }"><pre class="diff-cell">{{ prettyDiff(row.base) }}</pre></template>
        </el-table-column>
        <el-table-column :label="`v${diffTarget}`" min-width="280">
          <template #default="{ row }"><pre class="diff-cell">{{ prettyDiff(row.target) }}</pre></template>
        </el-table-column>
      </el-table>
      <el-empty v-if="!diffLoading && !diffRows.length" :description="t('exampleEditor.diffEmpty')" :image-size="64" />
    </el-dialog>

    <el-drawer
      v-model="commentsVisible"
      :size="commentsDrawerSize"
      append-to-body
      :show-close="false"
      header-class="cmt-drawer-head"
      body-class="cmt-drawer-body"
    >
      <!-- 头部与 AI 助手面板同视觉：标题左对齐，右侧排序/关闭图标按钮。 -->
      <template #header="{ close, titleId }">
        <div class="cmt-head-bar">
          <span :id="titleId" role="heading" aria-level="2" class="cmt-head-title">{{ t('exampleEditor.commentsTitle') }}</span>
          <div class="cmt-head-acts">
            <el-tooltip :content="commentSortLabel" placement="bottom">
              <button
                type="button"
                class="ai-icon-btn"
                :aria-label="commentSortLabel"
                @click="toggleCommentSort"
              >
                <el-icon><ArrowDownBold v-if="commentSort === 'desc'" /><ArrowUpBold v-else /></el-icon>
              </button>
            </el-tooltip>
            <button type="button" class="ai-icon-btn" :aria-label="t('aiAssistant.close')" @click="close">
              <el-icon><Close /></el-icon>
            </button>
          </div>
        </div>
      </template>
      <div class="cmt-shell">
        <div ref="cmtListEl" v-loading="commentsLoading" class="cmt-list">
          <div v-for="c in sortedComments" :key="c.id" class="cmt-item">
            <div class="cmt-head">
              <img v-if="cmtAvatars[c.id]" :src="cmtAvatars[c.id]" alt="" class="cmt-avatar" />
              <span v-else class="cmt-avatar cmt-avatar-fallback">{{ cmtInitial(c) }}</span>
              <span class="cmt-user">{{ c.display_name || c.username || t('exampleEditor.deletedUser') }}</span>
              <span class="cmt-time">{{ formatTime(c.created_at) }}</span>
              <el-button class="mp-icon-danger" v-if="c.can_delete" link size="small" @click="removeComment(c.id)" :icon="Delete">{{ t('common.action.delete') }}</el-button>
            </div>
            <div class="cmt-body">{{ c.body }}</div>
            <div v-if="c.image_ids?.length" class="cmt-images">
              <button
                v-for="imageId in c.image_ids"
                :key="imageId"
                type="button"
                class="cmt-image"
                :aria-label="t('aiAssistant.imageOpen')"
                @click="openCommentImage(imageId)"
              >
                <img v-if="cmtImageUrls[imageId]" :src="cmtImageUrls[imageId]" alt="" />
              </button>
            </div>
          </div>
          <el-empty v-if="!commentsLoading && !comments.length" class="cmt-empty" :description="t('exampleEditor.noComments')" :image-size="64" />
        </div>
        <!-- 评论输入区：固定在抽屉底部，列表在上方独立滚动；
             结构、视觉与 AI 助手输入区完全一致（圆角容器 + 内嵌操作行 +
             右对齐圆形发送按钮），并支持粘贴图片。 -->
        <div class="cmt-composer" @paste="onCommentPaste">
          <el-input
            v-model="commentDraft"
            class="cmt-input"
            type="textarea"
            :autosize="{ minRows: 3, maxRows: 6 }"
            resize="none"
            maxlength="4000"
            :placeholder="t('exampleEditor.commentPlaceholder')"
          />
          <div class="cmt-composer-actions">
            <div v-if="commentImages.length" class="cmt-thumbs">
              <div v-for="(img, index) in commentImages" :key="img.url" class="cmt-thumb">
                <img :src="img.url" alt="" />
                <button
                  type="button"
                  class="cmt-thumb-remove"
                  :aria-label="t('aiAssistant.imageRemove')"
                  @click="removeCommentImage(index)"
                ><el-icon><Close /></el-icon></button>
              </div>
            </div>
            <button
              type="button"
              class="cmt-image-btn"
              :aria-label="commentImageBusy ? t('aiAssistant.imageUploading') : t('aiAssistant.imageAdd')"
              :aria-busy="commentImageBusy ? 'true' : 'false'"
              :disabled="commentImageBusy || commentImages.length >= commentImageLimit"
              @click="pickCommentImages"
            >
              <el-icon v-if="commentImageBusy" class="is-loading"><Loading /></el-icon>
              <el-icon v-else><Picture /></el-icon>
            </button>
            <input
              ref="commentImageInput"
              type="file"
              class="cmt-image-input"
              accept="image/png,image/jpeg,image/webp"
              multiple
              @change="onCommentImagesPicked"
            />
            <button
              type="button"
              class="cmt-composer-send"
              :aria-label="t('exampleEditor.postComment')"
              :aria-busy="commentPosting ? 'true' : 'false'"
              :disabled="!commentDraft.trim()"
              @click="postComment"
            >
              <el-icon v-if="commentPosting" class="is-loading"><Loading /></el-icon>
              <el-icon v-else><ArrowUpBold /></el-icon>
            </button>
          </div>
        </div>
      </div>
    </el-drawer>
    <AssistantImagePreview
      :open="commentPreviewOpen"
      :src="commentPreviewSrc"
      :alt="t('exampleEditor.commentImageAlt')"
      @close="closeCommentPreview"
    />

    <function-library
      v-model:visible="functionVisible"
      :request-ctx="requestCtx"
      :project-id="props.projectId"
      :api-id="props.modelValue?.api_id"
      @insert="onInsertSnippet"
      @closed="focusTplEditor"
    />
    <!-- 资源选择器：选中往 body 写 asset:<id>。挂在本组件内（不 teleport），
         与放大编辑抽屉同理由：teleport 到 body 后 scoped 样式打不中。 -->
    <asset-picker
      v-model="assetPickerVisible"
      :project-id="props.projectId || ''"
      @pick="onAssetPicked"
    />
    <el-dialog
      v-model="versionsVisible"
      :title="t('exampleEditor.versionsTitle')"
      width="760px"
      class="ver-dialog"
      append-to-body
    >
      <template v-if="!versionDetail">
        <!--
          列宽合计 672px < 弹窗可用宽 760-22*2=716px：留 44px 余量，
          否则表格横向溢出、底部出滚动条。也不加 fixed="right"，
          不溢出时固定列只会在「操作」左侧多一道阴影竖线。
          操作列从 160 收到 132，按钮改为全站图标习语
          （.mp-ops/.mp-op 30×30 + tooltip）：三个文字按钮在 160px 内必折行，
          并会把整张表撑出横向滚动条。
        -->
      <div class="ver-table-wrap">
      <el-table :data="versions" size="small" v-loading="versionsLoading" max-height="420">
          <el-table-column prop="version_no" :label="t('exampleEditor.verVersion')" width="68">
            <template #default="{ row }">
              <el-tag size="small" :type="row.version_no === versions[0]?.version_no ? 'success' : 'info'">
                v{{ row.version_no }}
              </el-tag>
            </template>
          </el-table-column>
          <el-table-column :label="t('exampleEditor.verSource')" width="88">
            <template #default="{ row }">
              <el-tag size="small" :type="sourceTagType(row.source)">{{ sourceLabel(row.source) }}</el-tag>
            </template>
          </el-table-column>
          <el-table-column :label="t('exampleEditor.verAuthor')" width="92">
            <template #default="{ row }">{{ row.display_name || row.created_by_name || '-' }}</template>
          </el-table-column>
          <el-table-column :label="t('exampleEditor.verTime')" width="150">
            <template #default="{ row }">{{ formatTime(row.created_at) }}</template>
          </el-table-column>
          <el-table-column prop="status_code" :label="t('exampleEditor.statusCode')" width="68" />
          <el-table-column prop="body_chars" :label="t('exampleEditor.verBodyChars')" width="74" />
          <el-table-column :label="t('common.actions')" width="132" align="center">
            <template #default="{ row }">
              <!-- 全站图标操作习语（theme.css .mp-ops/.mp-op）：30×30 + tooltip，
                   保证一行放下；文字 link 按钮会折行并撑出横向滚动条。 -->
              <div class="mp-ops">
                <el-tooltip :content="t('exampleEditor.verView')" placement="top">
                  <button
                    type="button"
                    class="mp-op"
                    :aria-label="t('exampleEditor.verView')"
                    @click="viewVersion(row.version_no)"
                  ><el-icon :size="18"><Reading /></el-icon></button>
                </el-tooltip>
                <el-tooltip
                  v-if="hasPrevVersion(row.version_no)"
                  :content="t('exampleEditor.verDiff')"
                  placement="top"
                >
                  <button
                    type="button"
                    class="mp-op"
                    :aria-label="t('exampleEditor.verDiff')"
                    @click="openDiff(row.version_no - 1, row.version_no)"
                  ><el-icon :size="18"><CopyDocument /></el-icon></button>
                </el-tooltip>
                <el-tooltip v-if="!readonly" :content="t('exampleEditor.verRollback')" placement="top">
                  <button
                    type="button"
                    class="mp-op is-warning"
                    :aria-label="t('exampleEditor.verRollback')"
                    @click="onRollback(row.version_no)"
                  ><el-icon :size="18"><RefreshLeft /></el-icon></button>
                </el-tooltip>
              </div>
            </template>
          </el-table-column>
        </el-table>
      </div>
        <div class="ver-hint">{{ t('exampleEditor.verHint') }}</div>
      </template>
      <template v-else>
        <div class="ver-detail-head">
          <el-button link size="small" @click="versionDetail = null" :icon="Fold">{{ t('exampleEditor.verBack') }}</el-button>
          <span class="ver-detail-title">
            v{{ versionDetail.version_no }} · {{ sourceLabel(versionDetail.source) }} ·
            {{ formatTime(versionDetail.created_at) }} · {{ versionDetail.display_name || versionDetail.created_by_name || '-' }}
          </span>
        </div>
        <div class="ver-detail-meta">
          <el-tag size="small">{{ t('exampleEditor.verStatusCode', { v: versionDetail.snapshot.status_code ?? '-' }) }}</el-tag>
          <el-tag v-if="versionDetail.snapshot.response_format" size="small" type="success">
            {{ versionDetail.snapshot.response_format }}
          </el-tag>
          <span class="ver-name">{{ versionDetail.snapshot.name }}</span>
        </div>
        <body-preview-box :text="prettyBody(versionDetail.snapshot.response_body)"
          format="auto" max-height="360px" />
      </template>
    </el-dialog>
    <!-- AI 覆盖前的并排对比：与响应预览同一套行号树 -->
    <el-dialog
      v-model="aiCompareVisible"
      :title="t('exampleEditor.aiCompareTitle')"
      width="720px"
      append-to-body
      @close="resolveAiCompare(false)"
    >
      <template v-if="aiCompare">
        <p class="ai-compare-hint">
          {{ t('exampleEditor.aiCompareHint', { old: countLines(aiCompare.old), gen: countLines(aiCompare.gen) }) }}
        </p>
        <div class="ai-compare-pair">
          <div class="ai-compare-col">
            <div class="ai-compare-label">{{ t('exampleEditor.aiCompareOld') }}</div>
            <body-preview-box :text="cutForCompare(aiCompare.old)" format="auto" />
          </div>
          <div class="ai-compare-col">
            <div class="ai-compare-label">{{ t('exampleEditor.aiCompareGen') }}</div>
            <body-preview-box :text="cutForCompare(aiCompare.gen)" format="auto" />
          </div>
        </div>
      </template>
      <template #footer>
        <el-button @click="resolveAiCompare(false)" :icon="Close">{{ t('common.action.cancel') }}</el-button>
        <el-button type="primary" @click="resolveAiCompare(true)" :icon="Check">{{ t('exampleEditor.aiCompareConfirm') }}</el-button>
      </template>
    </el-dialog>
    <try-runner
      v-model:visible="tryVisible"
      :request-ctx="requestCtx"
      @update:request-ctx="onTryCtxUpdate"
      :mock-base-url="props.mockBaseUrl || ''"
      :api-path="props.apiPath || '/'"
      :api-method="props.apiMethod || 'GET'"
      :api-match-type="props.apiMatchType"
      :example-id="form.id ?? null"
      :api-id="props.modelValue?.api_id"
      :api-protocol="currentProtocol"
      :api-grpc-spec="props.apiGrpcSpec ?? null"
      :proto-filename="props.protoFilename || ''"
      :risks="tryRisks"
      :project-id="props.projectId || ''"
      :project-code="props.projectCode || ''"
      :interface-vars="captureVarNames"
      :can-view-logs="isStrictMember !== false"
      @refill="refillTryCtx"
      @sent="() => schedulePreview(0)"
    />
    <data-bank-drawer
      v-if="bankVisible"
      v-model:visible="bankVisible"
      :readonly="readonly"
      :project-id="props.projectId || ''"
      :api-id="props.modelValue?.api_id"
      @changed="onBankChanged"
    />
    <!--
      步骤行 ✏️ 专用：只开操作编辑弹窗，不连带开抽屉。
      常驻挂载，不用 v-if —— 弹窗内部要按打开动作拉数据源/重置表单，v-if 会让
      每次开关都重建组件。与抽屉里的弹窗是同一个组件（BankOpDialog）。
    -->
    <bank-op-dialog
      v-model="bankOpDialogVisible"
      :project-id="props.projectId || ''"
      :readonly="readonly"
      :op="bankOpEditing"
      :api-id="props.modelValue?.api_id"
      :interface-vars="captureVarNames"
      @saved="loadBankOps"
    />
  </div>
</template>

<script setup lang="ts">
import { useDrawerSize } from '@/composables/useDrawerSize'
import { computed, onBeforeUnmount, onMounted, reactive, ref, toRaw, watch, inject, nextTick } from 'vue'
import type { Ref } from 'vue'
import { useI18n } from 'vue-i18n'
// ⚠️ 图标必须逐个 import：本仓没有 `app.component()` 全局注册图标（main.ts 只装
// ElementPlus 本体），模板里写一个没 import 的标签（如曾经的 `<close />`）Vue 只会
// 打一条 resolveComponent 警告并**渲染成空**——按钮还在 DOM 里但 0 宽 0 高，
import { ArrowDownBold, ArrowUpBold, Brush, ChatLineSquare, Check, Clock, Close, CopyDocument, Cpu, Delete, DocumentCopy, Fold, FullScreen, Loading, MagicStick, Moon, Picture, Plus, Promotion, QuestionFilled, Reading, RefreshLeft, SIcon, Sunny, Timer, TopRight, Warning } from '@/components/icons'
import { ElMessage } from 'element-plus'
import { shortId } from '@/utils/shortId'

import { commentImagePath, createComment, createCommentWithImages, deleteComment, listComments, type ProjectComment } from '@/api/comments'
import { fetchAvatarBlob } from '@/api/profile'
import api, { loadStoredToken } from '@/api/client'
import AssistantImagePreview from '@/components/assistant/AssistantImagePreview.vue'
import { AIInputImageError, compressImageFile } from '@/utils/aiImage'
import { useCodeThemeStore } from '@/stores/codeTheme'
import { diffExampleVersions, type ExampleVersionDiff } from '@/api/examples'
import {
  updateExample,
  listExampleVersions,
  getExampleVersion,
  rollbackExample,
  type ApiExample,
  type ExampleVersionMeta,
  type ExampleVersionDetail,
} from '@/api/examples'
import {
  MAX_PAGE_SIZE,
  listOperations,
  runOperation,
  type BankOperation,
} from '@/api/bank'
import {
  previewTemplate,
  validateTemplate,
  type PreviewResult,
  type RequestCtx,
  type ValidateIssue,
} from '@/api/template'
import FunctionLibrary from './FunctionLibrary.vue'
import TryRunner from './TryRunner.vue'
import PreviewCallSource from './PreviewCallSource.vue'
import { fetchAssetBlob, formatBytes, listAssets, type Asset } from '@/api/assets'
import { smartFillCtx } from '@/utils/smartRequest'
import { filterMarkersForDisplay, resolveEffectiveIsJson } from '@/utils/previewMarkers'
import {
  ctxFromLastCall,
  mergeAutoHeaders,
  sanitizeClientHeaders,
  strRecord,
  templateNeedsRequestContext,
  undefinedVariableKind,
} from '@/utils/lastCallContext'
import { getLastRequestContext, type LastRequestContext } from '@/api/logs'
import {
  buildPreviewCacheKey,
  invalidatePreviewCacheForExample,
  invalidateProjectPreviewCache,
  sharedPreviewCache,
} from '@/utils/apiDetailCache'
import { formatTime } from '@/utils/datetime'
import {
  onAssistantApplied,
  shouldReloadAssets,
  shouldReloadBankOps,
  shouldReloadBankVariables,
} from '@/utils/assistantApplied'
import { invalidateBankVars } from '@/utils/bankVarNames'
import { useRouter } from 'vue-router'
import { confirmAction } from '@/utils/confirm'
import { resolveStepOpsState } from '@/utils/guestAccess'
// 裸数字判定：与 BankOpDialog、放大窗（CodeExpandDialog）共用一份 ——
// 三处的 parse→stringify 都曾被 20 位以上整数换成科学计数法。
import { isBareNumber } from '@/utils/codeFormat'
// 保精度的 JSON 美化（纯文本扫描，数字字面量原样复制）
import { prettyJsonLossless } from '@/utils/jsonPretty'
import {
  formatXml,
} from '@/utils/highlight'
import KvEditor from './KvEditor.vue'
import MatchCondRow from './MatchCondRow.vue'
import GraphqlMatchHelper from './GraphqlMatchHelper.vue'
import SseEventsEditor from './SseEventsEditor.vue'
import WsRulesEditor, { validateWsRules } from './WsRulesEditor.vue'
import { type MatchCond as MatchCondition, countEnabledConds } from '@/utils/matchOps'
import { normalizeProtocol } from '@/utils/protocolMeta'
import { formatSseWirePreview } from '@/utils/sseParser'
import { countEnabledHeaders } from '@/utils/httpBodyFormat'
import VarInput from './VarInput.vue'
import TemplateEditor from './TemplateEditor.vue'
import CodeTemplateCard from './CodeTemplateCard.vue'
import ApiStepsPane from './ApiStepsPane.vue'
import {
  countOtherFormatDrafts,
  switchFormatDraft,
  type ResponseFormat,

  CONTENT_TYPE_LOCK,
  isReverseUnmappableFormat,
  parseAssetRef,
  RESP_FORMAT_TO_CT,
  resolveFormatOnLoad,
} from '@/utils/assetLibrary'
import { approveOperationRun } from '@/utils/bankWriteGuard'
import { buildStepTestFailure, buildStepTestResult, type StepTestResult } from '@/utils/stepTestFormat'
import type { ApiProtocol, ApiStep, GrpcMethodSpec, MatchType } from '@/api/apis'
import { copyToClipboard } from '@/utils/clipboard'
import HelpIcon from '@/components/common/HelpIcon.vue'
import BodyPreviewBox from '@/components/common/BodyPreviewBox.vue'
import PreviewActions from '@/components/common/PreviewActions.vue'
import { downloadTextPreview, openTextPreview } from '@/utils/textPreview'
import InlineErrorHint from '@/components/common/InlineErrorHint.vue'
import AssetResponsePreview from './AssetResponsePreview.vue'
import AssetPicker from './AssetPicker.vue'
import AssetResponseCard from './AssetResponseCard.vue'
import SnippetMenu from './SnippetMenu.vue'
import DataBankDrawer from './DataBankDrawer.vue'
import BankOpDialog from './BankOpDialog.vue'
import { useAssistantOverlay } from '@/composables/useAssistantOverlay'
import { useAssistantPageBridgeStore } from '@/stores/assistantPageBridge.ts'
import type { PageState, ApplyMode, ApplyPayload, ApplyResult } from '@/stores/assistantPageBridge.ts'
import { limitSampleVars, loadSampleVarValues } from '@/utils/sampleVars.ts'
import {
  appErrorText,
  templateErrorText,
  transportErrorText,
  specificErrorText,
  validateIssueText,
} from '@/utils/errorText.ts'

/**
 * 由 WorkbenchView provide 的手册打开器。
 * 传入 heading id 可定位到手册相应小节；传空则打开首页。
 */
const openManual = inject<(anchor?: string) => void>('openManual', () => {})

/**
 * 真实成员三态（WorkbenchView provide，与后端 assert_member_only 同口径）：
 * true：owner/member(含 viewer)/admin —— bank-operations、last-request 等可发
 * false：公开项目访客 —— 这些请求必 403，发了只会弹「仅项目成员可查看…」
 * 全局错误，不发；UI 无感知：步骤下拉/添加按钮
 * 对 readonly 本来就禁用，bankOps 空只影响已有步骤回显名（现状行为）
 * undefined：成员名单未回（子先于父挂载的竞态窗口）——先不发，watch 到
 * true 再补发
 * inject 默认 undefined 恒发（老行为）：provide 链缺失（非工作台宿主）时
 * 宁可回到弹窗现状，也不让功能静默消失。
 */
const isStrictMember = inject<Ref<boolean | undefined>>(
  'isStrictMember', ref(undefined),
)

const { t } = useI18n()
const router = useRouter()
/** 代码区 light/dark（项目 B）：按钮只切外观，不改任何模板数据 */
const codeThemeStore = useCodeThemeStore()

const props = defineProps<{
  modelValue: ApiExample
  /** 所属项目 id：数据银行（前置步骤/AI 助手）按项目拉取操作资产 */
  projectId?: string
  /** 所属项目 code：gRPC grpcurl 命令自动注入 x-simmock-project 路由头 */
  projectCode?: string
  /** Mock 端点的基础 URL（origin + /mock/{code}），用于试一试抽屉
   *  里"测试发送"按钮拼出完整 URL；试一试里的模拟 path 拼在它后面。 */
  mockBaseUrl?: string
  /** 当前 API 的 path（如 /test），试一试打开时填进模拟上下文的 path 默认值 */
  apiPath?: string
  /** 当前 API 的匹配方式：试一试的 path_params 回显只在 template 路由才推导 */
  apiMatchType?: MatchType
  /** 当前 API 的 method（GET/POST/...），试一试打开时对齐模拟请求方式 */
  apiMethod?: string
  /** 当前 API 的协议类型（http / graphql / sse / websocket / grpc） */
  apiProtocol?: ApiProtocol
  /** 当前 API 的 gRPC 规范（仅 protocol === 'grpc' 时存在） */
  apiGrpcSpec?: GrpcMethodSpec | null
  /** 当前 gRPC 接口所选 .proto 资产的文件名（grpcurl -proto 用） */
  protoFilename?: string
  /** 只读（公开项目访客）：表单禁用 + 隐藏写操作按钮，试一试/AI 生成等照常用 */
  readonly?: boolean
  /** 接口级前后置步骤（ApiDetailView 透传，与 form.pre_steps/post_steps 同引用，原地编辑） */
  apiPreSteps?: ApiStep[] | null
  apiPostSteps?: ApiStep[] | null
}>()
const emit = defineEmits<{
  (e: 'saved', value: ApiExample): void
}>()

/**
 * form：本编辑器维护的可写副本。
 * 对于老数据（没有 delay_strategy）按业务规则补默认：
 *   - response_delay > 0  →  fixed（沿用原延迟值）
 *   - response_delay = 0  →  none
 * 这样老数据进入编辑器时延迟下拉始终有值，UI 不出现空白选项。
 */
function normalizeDelayFields(target: Partial<ApiExample>) {
  if (!target.delay_strategy) {
    // 老数据没填策略：靠 response_delay 反推
    target.delay_strategy = (target.response_delay || 0) > 0 ? 'fixed' : 'none'
    if (target.delay_strategy === 'fixed' && target.delay_min == null) {
      target.delay_min = target.response_delay || 0
    }
  }
  // 归并已废弃的策略到 random_range，避免 UI 下拉显示空白
  if ((target.delay_strategy as string) === 'random_max') {
    target.delay_strategy = 'random_range'
    target.delay_min = 0
  }
  if ((target.delay_strategy as string) === 'weak_network') {
    target.delay_strategy = 'random_range'
    if (target.delay_min == null) target.delay_min = 800
    if (target.delay_max == null) target.delay_max = 3000
  }
}

function cloneProtocolFields(raw?: ApiExample | null): Pick<ApiExample, 'sse_events' | 'ws_rules'> {
  return {
    sse_events: Array.isArray(raw?.sse_events) ? raw.sse_events.map((e) => ({ ...e })) : null,
    ws_rules: raw?.ws_rules ? JSON.parse(JSON.stringify(raw.ws_rules)) : null,
  }
}

function normalizedExampleSnapshot(raw: ApiExample): ApiExample {
  return { ...raw, ...cloneProtocolFields(raw) }
}

const _initial = { ...props.modelValue }
_initial.sse_events = Array.isArray(props.modelValue.sse_events)
  ? props.modelValue.sse_events.map((e) => ({ ...e }))
  : null
_initial.ws_rules = props.modelValue.ws_rules
  ? JSON.parse(JSON.stringify(props.modelValue.ws_rules))
  : null
normalizeDelayFields(_initial)
if (normalizeProtocol(props.apiProtocol) === 'websocket') _initial.status_code = 101
const form = reactive<ApiExample>(_initial)
// 载入时的正文基线：保存前只在“用户真的改过正文”时才静默格式化。
// 不能用长度阈值判断（P2-1）：600KB~1MB 的紧凑 JSON 美化后会膨胀过 1MB，
// 用户只改名字也会被后端判成“改大了”。基线随载入/回滚/保存成功同步。
let loadedBody = _initial.response_body || ''
const saving = ref(false)
const preview = ref<PreviewResult | null>(null)
const issues = ref<ValidateIssue[]>([])
/** F4：warning 级校验问题的文本出口数据源（预览条内琥珀色小字列表） */
const warningIssues = computed(() => (issues.value || []).filter((i) => i.level === 'warning'))
/**
 * 空隐藏（RULING-1）：空模板不传 preview slot，卡内 v-if="$slots.preview"
 * 整块不渲染；有内容即回。禁传空 slot 糊弄。
 */
const hasPreviewBody = computed(() => !!((form.response_body || '').trim()))
/** 预览条收起态（卡内切换，localStorage 按项目隔离记忆） */
const previewCollapsedKey = `simmock:tpl-preview-collapsed:${props.projectId || 0}`
const previewCollapsed = ref(false)
/** 实时预览是否放大（浮层） */
const previewZoomed = ref(false)
/** 放大预览是否全屏（与资源预览的 el-dialog fullscreen 同一档） */
const previewFullscreen = ref(false)
/** 内嵌资源预览的“新标签打开”URL：交给卡片头动作行，避免资源头多占一行。 */
const assetOpenTabUrl = ref('')
function openAssetInNewTab() {
  if (!assetOpenTabUrl.value) return
  const w = window.open(assetOpenTabUrl.value, '_blank')
  if (!w) {
    ElMessage.warning(t('exampleEditor.popupBlocked'))
    return
  }
  try {
    w.opener = null
  } catch {
    /* 旧内核不支持置空则保持原样，不阻断预览 */
  }
}
/** 浮层本体（tabindex=-1，打开后把焦点收进来）与「放大预览」按钮（关闭后把焦点还回去） */
const previewModalRef = ref<HTMLElement | null>(null)
const previewZoomBtnRef = ref<{ $el?: HTMLElement } | null>(null)

/**
 * 纯函数：给定"可见弹层的 z-index 列表"与浮层基准 z，判断是否有弹层压在浮层**之上**。
 * 抽成纯函数只为可测（真值表见 frontend/scripts/icon-imports.test.mts 的 ①-c 组）。
 */
function anyOverlayAbove(visibleZs: number[], baseZ: number): boolean {
  return visibleZs.some((z) => Number.isFinite(z) && z > baseZ)
}

/**
 * 是否存在"压在实时预览浮层上面"的 Element Plus 弹层（el-dialog / el-drawer /
 * el-message-box）。用于 onKeyDown 决定这次 Esc 要不要礼让。
 *
 * ⚠️ 当前层级下这个判据**恒为 false**，是有意的（别当成"已经修好了"）：
 *   EP 弹层的 z-index 基数是 2000、每次开弹层 +1（node_modules/element-plus/es/
 *   hooks/use-z-index/index.mjs `defaultInitialZIndex = 2e3`），本仓 main.ts 没有
 *   覆盖；而浮层是 3000/3001。所以「放大编辑」dialog 与浮层同开时 dialog 是 2025，
 *   永远在浮层**下面** —— 此时浮层才是最上层，Esc 就该由浮层消费（否则用户按 Esc
 *   会觉得"什么都没发生"，因为 dialog 在遮罩底下关掉了）。
 *   换言之：**「一次 Esc 关两层」在本层级下依然会发生**（EP 自己的 document 级
 *   handler 照样关它那个 dialog），只是被关掉的第二层本来就看不见，净效果可接受；
 *   本判据是为将来把浮层改成走 EP 的 nextZIndex()、或引入更高层弹层时预留的，
 *   那时它才会真正生效。要现在就彻底避免两层同关，只能在 window **capture** 阶段
 *   截住 Esc 并 stopPropagation —— 代价是连 Monaco 等其它 Esc 消费者一起吞掉，
 *   收益不抵成本，故不做。
 *
 * 判据两条缺一不可：
 * ① 该 `.el-overlay` 真的可见 —— EP 关闭态的 overlay 仍留在 DOM 里但 display:none，
 *    零盒子，不能用"存在即开着"；
 * ② 它的 z-index 严格大于浮层遮罩自身的 computed z-index（阈值现取 DOM，CSS 改了
 *    也不会失配；浮层关闭时 ref 为 null → 落到 body → 'auto' → 回退 3000）。
 */
function elDialogLayerAbovePreview(): boolean {
  const maskZ = Number(getComputedStyle(previewModalRef.value?.parentElement ?? document.body).zIndex)
  const base = Number.isFinite(maskZ) ? maskZ : 3000
  const visibleZs = Array.from(document.querySelectorAll<HTMLElement>('.el-overlay'))
    .filter((el) => el.getClientRects().length > 0)
    .map((el) => Number(getComputedStyle(el).zIndex))
  return anyOverlayAbove(visibleZs, base)
}

// 焦点管理：打开时焦点进浮层（读屏与键盘用户才知道上下文变了），关闭时还给放大按钮。
// ⚠️ 已知差距（有意 defer，别当成做完了）：没有 Tab 陷阱 / inert，Tab 仍能走出浮层。
// 严格说"声明 aria-modal 却不 inert"比不声明更容易误导读屏；补 Tab 循环约 15 行，
// 与全站其它弹层（el-dialog 同样无陷阱）一并做更合适，单独给这一个浮层加反而割裂。
// 残留边角：浮层开着时切到「响应头」页签会让放大按钮卸载 → 关闭时 ref 为 null，
// 焦点落回 body（用户点不到那个按钮，概率极低，暂不处理）。
watch(previewZoomed, async (open) => {
  await nextTick()
  if (open) previewModalRef.value?.focus()
  else {
    previewFullscreen.value = false
    previewZoomBtnRef.value?.$el?.focus?.()
  }
})
try {
  previewCollapsed.value = localStorage.getItem(previewCollapsedKey) === '1'
} catch { /* 非浏览器环境忽略 */ }
function onTogglePreview() {
  previewCollapsed.value = !previewCollapsed.value
  try {
    localStorage.setItem(previewCollapsedKey, previewCollapsed.value ? '1' : '0')
  } catch { /* 配额异常忽略 */ }
}
/** 放大编辑抽屉开关（抽屉内第二个 TemplateEditor 经同一链双向同步） */
const expandVisible = ref(false)

/**
 * 换行开关（code 头 ⏎ 按钮，切 wordWrap on/off，默认 off）。
 * - 卡内 + 抽屉内两个编辑器同步下发（抽屉编辑器每次打开重建，
 *   经 @opened 补下发；monaco 未就绪时由 TemplateEditor 排队）。
 * - 按项目隔离记 localStorage，重载/切换后保持。
 */
const wrapKey = `simmock:tpl-wrap:${props.projectId || 0}`
const wrapOn = ref(false)
try {
  wrapOn.value = localStorage.getItem(wrapKey) === '1'
} catch { /* 非浏览器环境忽略 */ }
function applyWrap() {
  const opt: { wordWrap: 'on' | 'off' } = { wordWrap: wrapOn.value ? 'on' : 'off' }
  editorRef.value?.updateOptions?.(opt)
  expandEditorRef.value?.updateOptions?.(opt)
}
/** 放大弹窗每次打开：补下发换行设置 + marker（destroy-on-close 会重建实例） */
function onExpandOpened() {
  applyWrap()
  applyMarkersToEditors()
}

function toggleWrap() {
  wrapOn.value = !wrapOn.value
  try {
    localStorage.setItem(wrapKey, wrapOn.value ? '1' : '0')
  } catch { /* 配额异常忽略 */ }
  applyWrap()
}

/** 复制模板全文（空模板给 warning，不 toast 成功误导；空口径对齐 onFormatBody） */
async function onCopyTemplate() {
  const body = form.response_body || ''
  if (!body.trim()) {
    ElMessage.warning(t('exampleEditor.tplEmpty'))
    return
  }
  try {
    await copyToClipboard(body)
    ElMessage.success(t('exampleEditor.tplCopied'))
  } catch {
    ElMessage.error(t('common.copy.failed'))
  }
}

/** HTML 页面效果新窗口打开：Blob URL + 用户手势 window.open（不被拦截）；
 * 无预览输出时直接提示；URL 延时释放（新窗口已加载完，10s 足够）。 */
function openPreviewNewWindow() {
  const html = preview.value?.output || ''
  if (!html.trim()) {
    ElMessage.warning(t('exampleEditor.noPreviewPage'))
    return
  }
  const url = URL.createObjectURL(new Blob([html], { type: 'text/html;charset=utf-8' }))
  // 注意：features 里不能带 noopener——Chrome 对带 noopener 的 open 直接返回 null，
  // 会误判为拦截。改用拿到句柄后手动断开 opener（防模板页脚本反控本页 tabnabbing）。
  const w = window.open(url, '_blank')
  if (!w) {
    URL.revokeObjectURL(url)
    ElMessage.error(t('exampleEditor.popupBlocked'))
    return
  }
  try {
    w.opener = null
  } catch {
    /* 旧内核不支持置空则保持原样，不阻断预览 */
  }
  window.setTimeout(() => URL.revokeObjectURL(url), 10000)
}

/** 放大预览顶栏的「新标签打开」：HTML 走渲染版，其余格式按纯文本打开。 */
function openPreviewInNewTab() {
  if (responseFormat.value === 'html') {
    openPreviewNewWindow()
    return
  }
  if (!openTextPreview(preview.value?.output || '', responseFormat.value)) {
    ElMessage.warning(t('exampleEditor.popupBlocked'))
  }
}

/** 放大预览顶栏的「下载」：文本响应按当前格式下载。 */
function downloadPreviewText() {
  downloadTextPreview(preview.value?.output || '', responseFormat.value)
}

const functionVisible = ref(false)
const tryVisible = ref(false)

/**
 * 卸载时打断在途预览：组件没了而请求还在跑，会浪费渲染池；迟到响应还会往
 * 已销毁的 ref 写值。定时器同理（原本只 clear 不 abort）。
 */
onBeforeUnmount(() => {
  if (previewTimer) clearTimeout(previewTimer)
  previewAbort?.abort()
  previewAbort = null
  if (grpcRoutingCopiedTimer) {
    clearTimeout(grpcRoutingCopiedTimer)
    grpcRoutingCopiedTimer = null
  }
})

const bankVisible = ref(false)
const bankOps = ref<BankOperation[]>([])
/** 加载成功的是哪个项目的 bankOps（切项目自动失效，避免旧列表冒充新项目） */
const bankOpsLoadedFor = ref<string | null>(null)
const bankOpsLoaded = computed(
  () => props.projectId != null && bankOpsLoadedFor.value === props.projectId,
)
/** 步骤行「已删除」的判据：访客 restricted，成员判定未回/未加载完 loading，否则 ready */
const stepOpsState = computed(() =>
  resolveStepOpsState(isStrictMember.value, bankOpsLoaded.value),
)
/** 步骤行 ✏️ 的弹窗状态：待编辑行 + 开关（与抽屉各自独立，互不牵连） */
const bankOpDialogVisible = ref(false)
const bankOpEditing = ref<BankOperation | null>(null)

/* 试发送外呼风险项（模板级前置 + 接口级前后置 + 模板 http_ 外呼函数） */
const tryRisks = computed<string[]>(() => {
  const risks: string[] = []
  const nSteps = (form.pre_steps || []).length
    + (props.apiPreSteps || []).length + (props.apiPostSteps || []).length
  if (nSteps > 0) risks.push(t('exampleEditor.riskSteps', { n: nSteps }))
  if (/\bhttp_(get|post)\s*\(/.test(form.response_body || '')) {
    risks.push(t('exampleEditor.riskHttpFn'))
  }
  return risks
})

/** 单步超时已下沉到 ApiStepsPane 的行内输入（每步独立），此处不重复计算 */
/**
 * 当前接口引用到的操作会捕获的**接口级**变量名（供模板补全 + 页面桥本地试运行用样例值）。
 *
 * ⚠️ 按 scope 拆：只收 `scope !== 'global'` 的规则（缺省即 interface）。
 * 混进 global 规则会让 `${vars.interface.` 联想出/回显成本该用 `vars.global.` 引用的
 * 名字 —— 用户照着补全写下的模板，后端渲染时是「接口级未定义」，而界面上一点提示都没有。
 */
const captureVarNames = computed(() => {
  const ids = [...(form.pre_steps || []), ...(props.apiPreSteps || []), ...(props.apiPostSteps || [])].map((s) => s.op_id)
  const names: string[] = []
  for (const op of bankOps.value) {
    if (ids.includes(op.id)) {
      for (const r of op.capture_rules || []) {
        if (r.scope !== 'global') names.push(r.var)
      }
    }
  }
  return names
})
/** 项目级名单：只收 `scope === 'global'` 的规则。
 *
 * ⚠️ 为什么不复用上面那份名单：页面桥的 `sample_vars` 有 `interface` / `global`
 * 两个键，同名变量在不同作用域有不同真值。只发一份会把接口级引用错配到项目级值。
 * 与接口级名单同一套 ids 过滤（"当前接口引用到的操作"），只是 scope 相反。
 */
const globalCaptureVarNames = computed(() => {
  const ids = [...(form.pre_steps || []), ...(props.apiPreSteps || []), ...(props.apiPostSteps || [])].map((s) => s.op_id)
  const names: string[] = []
  for (const op of bankOps.value) {
    if (ids.includes(op.id)) {
      for (const r of op.capture_rules || []) {
        if (r.scope === 'global') names.push(r.var)
      }
    }
  }
  return names
})
/**
 * 两个作用域**各一张**来源映射（供 VarInput hover 显示“来源：<op 名>”，o.name 无则用 `#${o.id}`）。
 *
 * ⚠️ 必须分开：同一张表里放两种 scope 时，同名变量（一个接口级规则
 * 叫 `token`、一个 global 规则也叫 `token`）会互相覆盖，hover 于是指出**另一个作用域**
 * 的来源（`Object.fromEntries` 后写覆盖先写，连"谁赢"都不确定）。
 */
const interfaceVarSources = computed<Record<string, string>>(() =>
  Object.fromEntries(
    (bankOps.value || []).flatMap((o) =>
      ((o.capture_rules || []) as { var: string; scope?: string }[])
        .filter((r) => r.scope !== 'global')
        .map((r) => [r.var, o.name || `#${shortId(o.id)}`])),
  ),
)
/** `scope === 'global'` 的规则 → 来源映射（`${vars.global.*}` 的 hover 用它）。 */
const globalVarSources = computed<Record<string, string>>(() =>
  Object.fromEntries(
    (bankOps.value || []).flatMap((o) =>
      ((o.capture_rules || []) as { var: string; scope?: string }[])
        .filter((r) => r.scope === 'global')
        .map((r) => [r.var, o.name || `#${shortId(o.id)}`])),
  ),
)

/**
 * 加载全量操作（步骤下拉 + 变量来源映射都按 op 遍历，见 interfaceVarSources / globalVarSources）。
 *
 * 带**代际号**：这个函数有 5 个调用方（onMounted / openBank / 抽屉 @changed /
 * @saved / onEditStepOp 的失败兜底），连点两下就会并发。没有代革号时先发后至会把
 * bankOps 覆盖成旧全集 —— 后果轻（两份都是全量，只是旧几秒），但会让"刚建的操作
 * 在下拉里找不到"，而用户会以为自己没保存成功。补上。
 */
let bankOpsSeq = 0
/** 成员判定未回时挂起的补发标记：watch(isStrictMember) 变 true 时据此补拉 */
let bankOpsPending = false
async function loadBankOps() {
  if (!props.projectId) return
  // 访客不发（发了必 403 弹全局错误）；名单未回先不发，watch 补发
  if (isStrictMember.value === false) return
  if (isStrictMember.value === undefined) { bankOpsPending = true; return }
  bankOpsPending = false
  const seq = ++bankOpsSeq
  try {
    // 起 list_operations 是服务端分页端点，故按 page_size 上界一页页
    // 翻完，翻到就停 —— 与 `ProjectVarsView.ensurePlaintext` 同一手法。
    // ⚠️ 不能只拉第一页：下拉会静默缺后半截操作，用户选不到，且没有任何报错。
    const all: BankOperation[] = []
    let p = 1
    while (true) {
      const { data } = await listOperations(props.projectId, {
        page: p,
        pageSize: MAX_PAGE_SIZE,
      })
      if (seq !== bankOpsSeq) return // 已有更新的加载在飞，丢弃这次
      all.push(...data.items)
      if (p * MAX_PAGE_SIZE >= data.total) break
      p += 1
    }
    if (seq === bankOpsSeq) {
      bankOps.value = all
      bankOpsLoadedFor.value = props.projectId
    }
  } catch {
    /* 拦截器已提示 */
  }
}

/**
 * 数据银行里「操作/变量」增删改成功。
 *
 * 除了原有的步骤下拉刷新（loadBankOps），还要让两个模板编辑器的补全名册失效
 * 重拉：否则刚在抽屉里新建的全局变量，回到编辑器打 `${vars.global.` 时列表里
 */
function onBankChanged() {
  invalidateBankVars(props.projectId || undefined)
  invalidateProjectPreviewCache(props.projectId || '')
  loadBankOps()
  // 省略实参 = force：绕过缓存重拉，不能复用刚才那份旧的
  editorRef.value?.refreshBankVars?.()
  expandEditorRef.value?.refreshBankVars?.()
}

/**
 * AI 写数据银行后，本页持有的两份派生数据也要失效：
 * bankOps 名册：ApiStepsPane 用它的 label 显示步骤；不重拉时，AI 刚建的操作
 * 会显示成「已删除」，删除/改名的操作仍显示旧名。抽屉关着时它的 @changed
 * 根本不会发，所以必须在本组件订阅全局事件；
 * 变量补全名册：AI 新建/改名/删除变量后，`${vars.global/interface.` 的补全
 * 仍用旧缓存（tplCompletionProvider 的内存槽只有 refreshBankVars 会换）。
 */
let editorRefreshEpoch = 0
const queuedEditorTasks = new Set<'ops' | 'vars' | 'asset'>()
function queueEditorTask(kind: 'ops' | 'vars' | 'asset', pid: string, run: () => void): void {
  if (queuedEditorTasks.has(kind)) return
  queuedEditorTasks.add(kind)
  const epoch = editorRefreshEpoch
  queueMicrotask(() => {
    queuedEditorTasks.delete(kind)
    if (epoch !== editorRefreshEpoch || props.projectId !== pid) return
    run()
  })
}
let stopAssistantApplied: (() => void) | null = null
onMounted(() => {
  stopAssistantApplied = onAssistantApplied((detail) => {
    const pid = props.projectId
    if (!pid) return
    if (shouldReloadBankOps(detail, pid)) {
      queueEditorTask('ops', pid, () => { void loadBankOps() })
      return
    }
    if (shouldReloadBankVariables(detail, pid)) {
      queueEditorTask('vars', pid, () => {
        // 先清共享名册缓存。
        invalidateBankVars(pid)
        // 省略实参 = force：绕过缓存重拉，不能复用旧名册
        editorRef.value?.refreshBankVars?.()
        expandEditorRef.value?.refreshBankVars?.()
      })
      return
    }
    if (shouldReloadAssets(detail, pid)) {
      if (referencedAssetId.value == null) return
      if (detail.resource_id != null && detail.resource_id !== referencedAssetId.value) return
      queueEditorTask('asset', pid, () => {
        if (referencedAssetId.value != null) void loadReferencedAsset()
      })
    }
  })
})
onBeforeUnmount(() => {
  stopAssistantApplied?.()
  stopAssistantApplied = null
  editorRefreshEpoch += 1
  queuedEditorTasks.clear()
})
watch(() => props.projectId, () => {
  editorRefreshEpoch += 1
  queuedEditorTasks.clear()
})
/** 步骤试运行结果：按步号存，重跑同一步覆盖旧结果；父级持有，两个页签各自一份 */
const stepTestResults = ref<Record<'pre' | 'post', StepTestResult[]>>({ pre: [], post: [] })
const testingStepIdx = ref<Record<'pre' | 'post', number | null>>({ pre: null, post: null })
let stepTestSeq = 0

/**
 * 试运行某一步引用的操作，结果进本区间的公共预览框（不弹窗）。
 * 参数化操作先采集 request_ctx，写操作再过红框确认——与数据银行抽屉的
 * 「试运行」同一条闸门（approveOperationRun 抽到 utils/bankWriteGuard
 * 共用，避免两处实现漂移）。
 */
async function onTestStep(phase: 'pre' | 'post', opId: string, stepIdx: number) {
  const pid = props.projectId
  if (!pid || props.readonly) return
  const op = bankOps.value.find((o) => o.id === opId)
  if (!op) {
    ElMessage.warning(t('exampleEditor.opMissing', { id: shortId(opId) }))
    return
  }
  const capturedSeq = ++stepTestSeq
  const capturedApiId = props.modelValue?.api_id
  // 参数化操作先采集 request_ctx（试运行没有真实请求），写操作再过红框
  const approval = await approveOperationRun(pid, op, props.modelValue?.api_id ?? undefined)
  if (!approval || capturedSeq !== stepTestSeq || props.modelValue?.api_id !== capturedApiId || props.projectId !== pid) return
  testingStepIdx.value = { ...testingStepIdx.value, [phase]: stepIdx }
  const t0 = performance.now()
  try {
    const { data } = await runOperation(pid, opId, {
      request_ctx: approval.requestCtx,
      // api_id（4 路径矩阵第 2 行）：本组件永远在某个接口的上下文里（props.modelValue
      // 就是那个接口的模板），所以这里带值 —— 接口级变量照写，而**不勾**
      // write_project_vars（只想看结果，不动项目级共享变量）。
      api_id: props.modelValue?.api_id ?? undefined,
    })
    if (capturedSeq !== stepTestSeq || props.modelValue?.api_id !== capturedApiId || props.projectId !== pid) return
    const ms = Math.round(performance.now() - t0)
    upsertResult(phase, buildStepTestResult(op, stepIdx, ms, data))
  } catch (e: any) {
    if (capturedSeq !== stepTestSeq || props.modelValue?.api_id !== capturedApiId || props.projectId !== pid) return
    const ms = Math.round(performance.now() - t0)
    // 只取错误首句：axios 拦截器已经弹过 toast，这里不再整页倾倒
    // 同上：`e.message` 是 axios 引擎原文，不能上屏（P2-3）。
    const msg = specificErrorText(e) || t('exampleEditor.stepRunFailed')
    upsertResult(phase, buildStepTestFailure(op, stepIdx, ms, msg))
  } finally {
    if (capturedSeq === stepTestSeq && props.modelValue?.api_id === capturedApiId && props.projectId === pid) {
      testingStepIdx.value = { ...testingStepIdx.value, [phase]: null }
    }
  }
}
/* 同一步重跑覆盖旧结果，其余步骤的结果保留 */
function upsertResult(phase: 'pre' | 'post', r: StepTestResult) {
  const rest = stepTestResults.value[phase].filter((x) => x.stepIdx !== r.stepIdx)
  stepTestResults.value = {
    ...stepTestResults.value,
    [phase]: [...rest, r].sort((a, b) => a.stepIdx - b.stepIdx),
  }
}
function clearTestResults(phase: 'pre' | 'post') {
  stepTestResults.value = { ...stepTestResults.value, [phase]: [] }
}

/** 前后置页签里的「管理数据银行」：开抽屉并重拉一次，保证下拉是最新操作列表 */
function openBank() {
  if (props.readonly) return
  bankVisible.value = true
  loadBankOps()
}

/** 步骤行 ✏️：只开这一个操作的编辑弹窗，不开数据银行抽屉。
 *  行数据取自 bankOps —— 那正是下拉的数据源，行上的 ✏️ 也只在该操作存在时出现，
 *  取不到说明它刚被删（另一端并发），给个提示而不是静默无反应。 */
function onEditStepOp(opId: string) {
  if (props.readonly) return
  const row = (bankOps.value || []).find((o) => o.id === opId)
  if (!row) {
    ElMessage.warning(t('exampleEditor.opMissing', { id: shortId(opId) }))
    loadBankOps()
    return
  }
  bankOpEditing.value = row
  bankOpDialogVisible.value = true
}
onMounted(loadBankOps)
// 带回放槽落地时自动打开试一试（一次性消费）
onMounted(() => {
  if (consumeReplaySlot()) tryVisible.value = true
})

/**
 * AI 助手结果应用：
 * editor：只填入编辑器（草稿），不保存
 * try：先自动保存再打开试一试——「测试发送」真打 mock 端点读的是
 * 数据库里的模板，不保存的话命中的仍是旧模板（用户实测踩坑）
 * save：填入并保存，不打开抽屉
 * try/save 失败（校验不通过等）不打开试一试，避免误导。
 */
async function onAiApply(template: string, mode: 'editor' | 'try' | 'save'): Promise<ApplyResult> {
  if (props.readonly && mode !== 'editor') {
    ElMessage.warning(t('exampleEditor.readonlyMember'))
    return { ok: false, reason: 'readonly' }
  }
  // try/save 会落库，先并排预览 diff 再覆盖（editor 模式仅填入不确认）
  if (mode !== 'editor') {
    const ok = await confirmAiApply(template)
    if (!ok) return { ok: false, reason: 'cancelled' }
  }
  onResponseBodyChange(template)
  if (mode === 'editor') {
    ElMessage.success(t('exampleEditor.aiFilledEditor'))
    return { ok: true }
  }
  try {
    await onSave({ silent: true, source: 'ai_apply' }) // 版本历史里标记「AI 应用」
  } catch {
    ElMessage.error(t('exampleEditor.aiSaveFailed'))
    return { ok: false, reason: 'save_failed' }
  }
  if (mode === 'try') {
    onOpenTry()
    ElMessage.success(t('exampleEditor.aiSavedTry'))
  } else {
    ElMessage.success(t('exampleEditor.aiFilledSaved'))
  }
  return { ok: true }
}

/**
 * 统一 AI 助手入口的页面桥 provider（设计 §4/§5）：
 * getState 每次发送时读当前模板/选区/样例值，page_token 由 bridge 注入；
 * 实体 id 匹配也由 bridge 严格完成，这里只负责复用既有的三态写回。
 * 请求级状态不落库、不写日志、不进会话历史。
 */
const pageBridge = useAssistantPageBridgeStore()
const sampleVars = ref<Record<string, Record<string, string>>>({ interface: {}, global: {} })
let sampleVarsSeq = 0
let unregisterPage: (() => void) | null = null
const pageBridgeId = computed(() => `example-editor-${props.projectId || 0}-${props.modelValue?.id ?? 'new'}`)

async function refreshSampleVars(): Promise<void> {
  // 访客跳过（双保险）：bank-variables 对访客 403。实际通常连请求都不会发——
  // 访客的 bankOps 为空 → captureVarNames 空 → loadSampleVarValues 见空名单
  // 直接返回（sampleVars.ts）。这里挡在更外层，语义上也不该为访客拉变量。
  if (isStrictMember.value === false) return
  const seq = ++sampleVarsSeq
  const projectId = props.projectId || ''
  const apiId = props.modelValue?.api_id ?? undefined
  const [interfaceValues, globalValues] = await Promise.all([
    loadSampleVarValues(projectId, captureVarNames.value, 'interface', apiId),
    loadSampleVarValues(projectId, globalCaptureVarNames.value, 'global'),
  ])
  if (seq !== sampleVarsSeq) return
  sampleVars.value = limitSampleVars(interfaceValues, globalValues)
}

function getPageState(): PageState | null {
  const activeEditor = expandEditorRef.value && expandVisible.value
    ? expandEditorRef.value
    : editorRef.value
  const selection = activeEditor?.getSelectionInfo?.() ?? null
  return {
    kind: 'example_editor',
    page_token: '',
    project_id: props.projectId || '',
    api_id: props.modelValue?.api_id ?? null,
    example_id: props.modelValue?.id ?? null,
    response_format: responseFormat.value === 'text' ? 'text' : 'json',
    current_body: (form.response_body || '').slice(0, 20000),
    selection: selection ? { text: selection.text.slice(0, 2000) } : null,
    sample_vars: sampleVars.value,
    readonly: !!props.readonly,
  }
}

function registerExamplePage(): void {
  unregisterPage?.()
  const label = t('aiAssistant.pageTemplateChip', {
    method: props.apiMethod,
    path: props.apiPath,
    name: props.modelValue?.name,
  })
  unregisterPage = pageBridge.registerPage(pageBridgeId.value, {
    kind: 'example_editor',
    label: props.readonly ? `${label} ${t('aiAssistant.pageReadonly')}` : label,
    getState: getPageState,
    apply: async (mode: ApplyMode, payload: ApplyPayload): Promise<ApplyResult> => {
      if (props.readonly) return { ok: false, reason: 'readonly' }
      if (typeof payload.body !== 'string') return { ok: false, reason: 'missing_body' }
      if (mode !== 'buffer' && mode !== 'save' && mode !== 'trial') {
        return { ok: false, reason: 'unsupported_mode' }
      }
      const applyMode = mode === 'buffer' ? 'editor' : mode === 'trial' ? 'try' : 'save'
      return await onAiApply(payload.body, applyMode)
    },
  })
}

/**
 * AI 覆盖落库前并排预览（当前 vs AI 生成），空模板直接过。
 * 原先用 ElMessageBox 拼 HTML 字符串：弹窗里没有 Vue 宿主，三角折叠做不到，
 * 只能两段死文本；改 el-dialog 后与响应预览同一套行号树。
 */
const aiCompareVisible = ref(false)
const aiCompare = ref<{ old: string; gen: string } | null>(null)
let aiCompareResolve: ((v: boolean) => void) | null = null

/** 只 resolve 一次：确认 / 取消 / 右上 ✕ / ESC / 点遮罩（@close）全走这里。
 *  确认时先置空再关弹窗，@close 二次触发即空操作。 */
function resolveAiCompare(apply: boolean) {
  aiCompareVisible.value = false
  const r = aiCompareResolve
  aiCompareResolve = null
  aiCompare.value = null
  r?.(apply)
}

/** 沿用原口径：单侧超 1500 字截断，避免超长模板把弹窗撑爆 */
const COMPARE_LIMIT = 1500
function cutForCompare(text: string): string {
  return text.length > COMPARE_LIMIT ? text.slice(0, COMPARE_LIMIT) + t('exampleEditor.truncatedSuffix') : text
}
function countLines(t: string): number {
  return t.split('\n').length
}

async function confirmAiApply(template: string): Promise<boolean> {
  const old = (editorRef.value?.getValue?.() ?? form.response_body ?? '') as string
  if (!old.trim()) return true
  aiCompare.value = { old, gen: template }
  aiCompareVisible.value = true
  return new Promise<boolean>((resolve) => { aiCompareResolve = resolve })
}

// M14：命中测试相关状态
// 用本组件局部 ref 而不是塞到 form 里，因为它跟「未保存修改」无关，
// 不进入未保存对比；matchResult 重新点测试按钮时整体替换。
const exampleId = computed(() => form.id)
/* 当前最新版本号，保存时作为 If-Match；null=未取到，退回 last-write-wins */
const latestVersion = ref<number | null>(null)
/** latestVersion 对应的 example id：区分「同一示例刷新失败」与「切换示例」 */
let latestVersionForId: string | null = null

async function loadLatestVersion() {
  const id = props.modelValue?.id
  const pid = props.projectId
  const aid = props.modelValue?.api_id
  if (!id || !pid || !aid) {
    latestVersion.value = null
    latestVersionForId = null
    return
  }
  // 切换示例后立即清掉旧示例的版本号，防止新版本查询返回前用户保存把旧版本带进 If-Match
  if (latestVersionForId !== id) latestVersion.value = null
  try {
    const { data } = await listExampleVersions(pid, aid, id)
    // 请求期间切换了 example：丢弃过期响应
    if (props.modelValue?.id !== id) return
    latestVersion.value = data[0]?.version_no ?? null
    latestVersionForId = id
  } catch {
    // 同一示例刷新失败时保留上一次有效值：置 null 会让下一次保存退化为
    // last-write-wins（不带 If-Match），宁可拿旧版本触发 409 也不静默覆盖。
    // 切换示例后的首次加载失败仍置 null（没有可信的旧值可沿用）。
    if (latestVersionForId !== id) latestVersion.value = null
  }
}

/**
 * 只取最新版本号、不落盘：父组件要在内容也拉取成功后再一起应用，
 * 避免「版本已前进、内容还是旧的」导致旧内容以新 If-Match 保存成功。
 * 返回 undefined = 取失败（调用方应保留旧值）；null = 确实还没有版本。
 */
async function fetchLatestVersion(): Promise<number | null | undefined> {
  const id = props.modelValue?.id
  const pid = props.projectId
  const aid = props.modelValue?.api_id
  if (!id || !pid || !aid) return undefined
  try {
    const { data } = await listExampleVersions(pid, aid, id)
    if (props.modelValue?.id !== id) return undefined
    return data[0]?.version_no ?? null
  } catch {
    return undefined
  }
}

function setLatestVersion(v: number | null) {
  const id = props.modelValue?.id
  if (!id) return
  latestVersion.value = v
  latestVersionForId = id
}

watch(() => props.modelValue?.id, loadLatestVersion, { immediate: true })

// ===== 路由匹配条件（参考 wiremock-ui predicate 设计） =====

function createMatchCondition(): MatchCondition {
  return {
    _key: Math.random().toString(36).slice(2, 9),
    key: '',
    operator: 'equalTo',
    value: '',
    caseInsensitive: false,
  }
}

/** 后端条件字典 → 可编辑行（headers/query/body/path 四组同形） */
function toCondRows(obj: Record<string, any>): MatchCondition[] {
  return Object.entries(obj || {}).map(([k, v]) => {
    const vv = v as any
    return {
      _key: Math.random().toString(36).slice(2, 9),
      key: k,
      operator: typeof vv === 'object' && vv ? (vv.operator || 'equalTo') : 'equalTo',
      value: typeof vv === 'object' && vv ? (vv.value || '') : (typeof vv === 'string' ? vv : ''),
      caseInsensitive: typeof vv === 'object' && vv ? (vv.caseInsensitive || false) : false,
      // 「保留但不生效」：缺省 true；后端契约 enabled:false（兼容 disabled:true）
      enabled: typeof vv === 'object' && vv ? (vv.enabled !== false && vv.disabled !== true) : true,
    }
  })
}

/** 可编辑行 → 后端条件字典（空 key 的行丢弃；全空返回 null） */
function fromCondRows(rows: MatchCondition[]): Record<string, any> | null {
  const out: Record<string, any> = {}
  for (const c of rows) {
    if (!c.key) continue
    const cond: Record<string, any> = { operator: c.operator, value: c.value || '', caseInsensitive: c.caseInsensitive || false }
    // 只有「不生效」才落盘这个键；生效时省略 = 缺省生效（与存量数据同形）
    if (c.enabled === false) cond.enabled = false
    out[c.key] = cond
  }
  return Object.keys(out).length ? out : null
}

/** 空行（不落盘：fromCondRows 丢弃空 key） */
function blankCondRow(): MatchCondition {
  return { _key: Math.random().toString(36).slice(2, 9), key: '', operator: 'equalTo', value: '', caseInsensitive: false, enabled: true }
}
/** 页签计数：有 key 且未停用（停用 = 保留但不参与匹配，与试一试/数据银行同口径） */
function condCount(rows: MatchCondition[]): number {
  return countEnabledConds(rows)
}

function initMatchConditions() {
  const groups = {
    headers: toCondRows((form.match_headers as any) || {}),
    query: toCondRows((form.match_query as any) || {}),
    body: toCondRows((form.match_body as any) || {}),
    path: toCondRows((form.match_path_params as any) || {}),
  }
  for (const k of Object.keys(groups) as (keyof typeof groups)[]) {
    if (!groups[k].length) groups[k].push(blankCondRow())
  }
  matchConditions.value = groups
}

type MatchGroup = 'headers' | 'query' | 'body' | 'path'

const matchConditions = ref<Record<MatchGroup, MatchCondition[]>>({
  headers: [],
  query: [],
  body: [],
  path: [],
})

function onGraphqlRowsUpdate(rows: MatchCondition[]): void {
  matchConditions.value.body = rows
}

const WS_SUBPROTOCOL_HEADER = 'sec-websocket-protocol'
function isWsSubprotocolRow(row: MatchCondition): boolean {
  return row.key.trim().toLowerCase() === WS_SUBPROTOCOL_HEADER && row.operator === 'equalTo'
}
function newHeaderCondKey(): string {
  return `hdr-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`
}
const wsSubprotocolValue = computed<string>({
  get: () => matchConditions.value.headers.find(isWsSubprotocolRow)?.value || '',
  set: (value) => {
    if (props.readonly) return
    const headers = matchConditions.value.headers
    const idx = headers.findIndex(isWsSubprotocolRow)
    const next = headers.map((row) => ({ ...row }))
    if (!value) {
      if (idx < 0) return
      next.splice(idx, 1)
      matchConditions.value.headers = next
      return
    }
    if (idx >= 0) {
      next[idx] = { ...next[idx], value, enabled: true }
    } else {
      next.push({
        _key: newHeaderCondKey(),
        key: 'Sec-WebSocket-Protocol',
        operator: 'equalTo',
        value,
        caseInsensitive: false,
        enabled: true,
      })
    }
    matchConditions.value.headers = next
  },
})
function onWsSubprotocolInput(value: string): void {
  wsSubprotocolValue.value = value
}

const GRPC_STATUS_OPTIONS = [
  { value: '0', label: '0 OK' },
  { value: '3', label: '3 INVALID_ARGUMENT' },
  { value: '5', label: '5 NOT_FOUND' },
  { value: '7', label: '7 PERMISSION_DENIED' },
  { value: '13', label: '13 INTERNAL' },
  { value: '14', label: '14 UNAVAILABLE' },
]
function responseHeaderValue(name: string): string {
  const headers = (form.response_headers || {}) as Record<string, unknown>
  const key = Object.keys(headers).find((k) => k.toLowerCase() === name.toLowerCase())
  if (!key) return ''
  const value = headers[key]
  if (typeof value === 'string') return value
  if (value == null) return ''
  if (typeof value === 'object' && 'value' in (value as any)) {
    return String((value as any).value ?? '')
  }
  return String(value)
}
function setResponseHeader(name: string, value: string | null | undefined): void {
  if (props.readonly) return
  const headers: Record<string, any> = { ...((form.response_headers as any) || {}) }
  const key = Object.keys(headers).find((k) => k.toLowerCase() === name.toLowerCase())
  const nextValue = value == null ? '' : String(value)
  if (!nextValue) {
    if (!key) return
    delete headers[key]
  } else {
    headers[key || name] = nextValue
  }
  form.response_headers = headers as any
}
const grpcStatusValue = computed<string>(() => responseHeaderValue('grpc-status'))
const grpcMessageValue = computed<string>(() => responseHeaderValue('grpc-message'))
function onGrpcStatusChange(value: string | null | undefined): void {
  setResponseHeader('grpc-status', value ?? '')
}
function onGrpcMessageInput(value: string): void {
  setResponseHeader('grpc-message', value)
}

const matchHeaderPreset = ref('')




const COMMON_HEADERS = [
  { value: 'Content-Type' },
  { value: 'Accept' },
  { value: 'Accept-Encoding' },
  { value: 'Accept-Language' },
  { value: 'Authorization' },
  { value: 'Cache-Control' },
  { value: 'Cookie' },
  { value: 'grpc-timeout' },
  { value: 'Idempotency-Key' },
  { value: 'If-Match' },
  { value: 'If-None-Match' },
  { value: 'If-Modified-Since' },
  { value: 'Last-Event-ID' },
  { value: 'Origin' },
  { value: 'Range' },
  { value: 'Referer' },
  { value: 'Sec-WebSocket-Protocol' },
  { value: 'traceparent' },
  { value: 'tracestate' },
  { value: 'User-Agent' },
  { value: 'X-Api-Key' },
  { value: 'X-Correlation-Id' },
  { value: 'X-Forwarded-For' },
  { value: 'X-Forwarded-Proto' },
  { value: 'X-Mock-Token' },
  { value: 'X-Real-IP' },
  { value: 'X-Request-Id' },
  { value: 'X-Requested-With' },
  { value: 'X-SimMock-Project' },
  { value: 'X-Tenant-Id' },
  { value: 'X-Trace-Id' },
]

function headerNameSuggestions(query: string, cb: (results: { value: string }[]) => void) {
  const q = query.toLowerCase()
  const filtered = COMMON_HEADERS.filter(h => h.value.toLowerCase().includes(q))
  cb(filtered.length > 0 ? filtered : COMMON_HEADERS)
}

// 常用 HTTP 状态码列表，用于状态码输入框的下拉建议
const COMMON_STATUS_CODES = [
  { value: '200', label: '200 - OK' },
  { value: '201', label: '201 - Created' },
  { value: '204', label: '204 - No Content' },
  { value: '301', label: '301 - Moved Permanently' },
  { value: '302', label: '302 - Found' },
  { value: '304', label: '304 - Not Modified' },
  { value: '400', label: '400 - Bad Request' },
  { value: '401', label: '401 - Unauthorized' },
  { value: '403', label: '403 - Forbidden' },
  { value: '404', label: '404 - Not Found' },
  { value: '405', label: '405 - Method Not Allowed' },
  { value: '409', label: '409 - Conflict' },
  { value: '422', label: '422 - Unprocessable Entity' },
  { value: '429', label: '429 - Too Many Requests' },
  { value: '500', label: '500 - Internal Server Error' },
  { value: '502', label: '502 - Bad Gateway' },
  { value: '503', label: '503 - Service Unavailable' },
  { value: '504', label: '504 - Gateway Timeout' },
]

function statusCodeSuggestions(query: string, cb: (results: { value: string; label: string }[]) => void) {
  const q = query.trim()
  if (!q) {
    cb(COMMON_STATUS_CODES)
    return
  }
  const filtered = COMMON_STATUS_CODES.filter(
    item => item.value.startsWith(q) || item.label.toLowerCase().includes(q.toLowerCase())
  )
  cb(filtered.length > 0 ? filtered : COMMON_STATUS_CODES)
}

initMatchConditions()

// 监听匹配条件变化，自动同步到 form（修复编辑 key/value 不同步的 bug）
watch(matchConditions, () => syncMatchConditionsToForm(), { deep: true, flush: 'sync' })

function syncMatchConditionsToForm() {
  form.match_headers = fromCondRows(matchConditions.value.headers) as any
  form.match_query = fromCondRows(matchConditions.value.query) as any
  form.match_body = fromCondRows(matchConditions.value.body) as any
  form.match_path_params = fromCondRows(matchConditions.value.path) as any
}

function addMatchCondition(type: MatchGroup) {
  matchConditions.value[type].push(createMatchCondition())
  syncMatchConditionsToForm()
}

function removeMatchCondition(type: MatchGroup, idx: number) {
  matchConditions.value[type].splice(idx, 1)
  syncMatchConditionsToForm()
}

/**
 * 按接口请求方法裁剪匹配条件组：GET / HEAD / DELETE / OPTIONS 一般不带 body，
 * 不展示 Body 匹配（存量数据保留，切回 POST 等方法仍在）。
 */
const canHaveBody = computed(() => {
  const protocol = currentProtocol.value
  // GraphQL 的 operationName / variables / query 条件在 GET（query string）同样生效；
  // gRPC 方法固定 POST，条件匹配 ProtoJSON 请求体。
  if (protocol === 'graphql' || protocol === 'grpc') return true
  return !['GET', 'HEAD', 'DELETE', 'OPTIONS'].includes((props.apiMethod || 'GET').toUpperCase())
})
/** Body 组被隐藏但还有存量条件：提示不生效（不自动删，需逐条清理） */
const hasHiddenBodyConditions = computed(() =>
  !canHaveBody.value && condCount(matchConditions.value.body) > 0,
)
/** 匹配模式的完整口径（下拉 title + 帮助图标）——语义容易误解，写死一处 */
const MATCH_MODE_HINT = computed(() => t('exampleEditor.matchModeHintLong'))
const MATCH_MODE_DETAIL = computed(() => t('exampleEditor.matchModeDetail'))

/** 路由模式：all=全部满足（默认），any=任一满足 */
const matchMode = computed<'all' | 'any'>({
  get: () => (form.match_mode === 'any' ? 'any' : 'all'),
  set: (v) => { form.match_mode = v },
})

/** 接口 path 里声明的 {param} 占位名（如 /orders/{id} → ['id']） */
const apiPathParams = computed<string[]>(() => {
  const names: string[] = []
  for (const m of (props.apiPath || '').matchAll(/\{([a-zA-Z_][a-zA-Z0-9_]*)\}/g)) {
    if (!names.includes(m[1])) names.push(m[1])
  }
  return names
})
/**
 * 路径里写了 `{xx}` 但「路由匹配」是**精确匹配** —— 这是本项目最容易踩的静默坑：
 * 精确匹配把 `/seed/95/{id}` 当**字面量**比较，于是 `/seed/95/22` 直接 404
 * 「我明明配了条件却没命中」，且没有任何提示。
 * 这里给一条明确警告，并告诉他去哪儿改（上方「路由匹配」下拉）。
 */
const pathTemplateUnderExact = computed(
  () => (props.apiMatchType || 'exact') !== 'template' && /\{[^}]+\}/.test(props.apiPath || ''),
)

/** 有路径参数可配时才展示 Path 条件组 */
const hasPathParams = computed(() => apiPathParams.value.length > 0)
const hasHiddenPathConditions = computed(() =>
  !hasPathParams.value && matchConditions.value.path.length > 0,
)
function pathParamSuggestions(query: string, cb: (results: { value: string }[]) => void) {
  const all = apiPathParams.value.map((p) => ({ value: p }))
  const q = query.toLowerCase()
  const filtered = all.filter((h) => h.value.toLowerCase().includes(q))
  cb(filtered.length > 0 ? filtered : all)
}

/**
 * 两层页签本地状态：
 * - activeTop/activeResp/activeMatch 只控制展示，不写入 form，
 *   不进 savedSnapshot / hasUnsavedChanges 对比，切换页签永不触发未保存提示。
 * - 默认落「响应 / 响应体」（Monaco 首屏可见初始化，避免隐藏容器量高异常）。
 */
const activeTop = ref<'match' | 'resp' | 'pre'>('resp')
const activeResp = ref<'h' | 'b'>('b')
const activeMatch = ref<'headers' | 'query' | 'path' | 'body'>('headers')
/** 当前 API 协议（归一化，缺省 http） */
const currentProtocol = computed<ApiProtocol>(() => normalizeProtocol(props.apiProtocol))
const grpcProjectCode = computed(() => (props.projectCode || '').trim())
const grpcProjectHeader = computed(() =>
  grpcProjectCode.value ? `x-simmock-project: ${grpcProjectCode.value}` : '',
)
const grpcRoutingCopied = ref(false)
let grpcRoutingCopiedTimer: ReturnType<typeof setTimeout> | null = null

async function onCopyGrpcRoutingHeader() {
  if (!grpcProjectHeader.value) return
  try {
    await copyToClipboard(grpcProjectHeader.value)
    ElMessage.success(t('exampleEditor.grpcRoutingCopied', { header: grpcProjectHeader.value }))
    grpcRoutingCopied.value = true
    if (grpcRoutingCopiedTimer) clearTimeout(grpcRoutingCopiedTimer)
    grpcRoutingCopiedTimer = setTimeout(() => {
      grpcRoutingCopied.value = false
      grpcRoutingCopiedTimer = null
    }, 1500)
  } catch {
    ElMessage.error(t('common.copy.failed'))
  }
}
const isStructuredProtocol = computed(() =>
  currentProtocol.value === 'sse' || currentProtocol.value === 'websocket',
)
const isJsonOnlyProtocol = computed(() =>
  currentProtocol.value === 'grpc' || currentProtocol.value === 'graphql',
)
const sseWirePreview = computed(() => formatSseWirePreview(form.sse_events || []))
/** 响应头条数（响应子切换计数用） */
const respHeaderCount = computed(() => countEnabledHeaders(form.response_headers as Record<string, unknown> | null))
/** 匹配子切换选项（带计数） */
/**
 * 页签按「这个接口能不能用得上」显隐：
 *
 * - **Path**：只有 `match_type === 'template'` 才会从 URL 解析 `{xx}`
 *   （后端 `_match_template`）；其它模式下 Path 条件**永远不会被求值**。
 * - **Body**：GET / HEAD / DELETE / OPTIONS 一般不带请求体（`canHaveBody`）。
 *
 * ⚠️ 但**有存量条件时一律保留页签**：隐藏了用户就没法删掉那条永远不会生效的
 * 条件，只能靠改库。所以是「用不上且没有存量」才隐藏。
 */
const matchSegOptions = computed<{ label: string; count: number; value: 'headers' | 'query' | 'path' | 'body' }[]>(() => {
  const isTemplate = (props.apiMatchType || 'exact') === 'template'
  const isGrpc = currentProtocol.value === 'grpc'
  const all: { label: string; count: number; value: 'headers' | 'query' | 'path' | 'body' }[] = [
    { label: isGrpc ? 'Metadata' : 'Header', count: condCount(matchConditions.value.headers), value: 'headers' },
    { label: 'Query', count: condCount(matchConditions.value.query), value: 'query' },
    { label: 'Path', count: condCount(matchConditions.value.path), value: 'path' },
    { label: 'Body', count: condCount(matchConditions.value.body), value: 'body' },
  ]
  return all.filter((o) => {
    if (isGrpc && o.value === 'query') return o.count > 0
    if (isGrpc && o.value === 'path') return o.count > 0
    if (o.value === 'path') return isTemplate || o.count > 0
    if (o.value === 'body') return canHaveBody.value || o.count > 0
    return true
  })
})

/** Path 页签被隐藏时把选中态挪走，避免停在看不见的页签上。 */
watch(matchSegOptions, (opts) => {
  if (!opts.some((o) => o.value === activeMatch.value)) activeMatch.value = 'headers'
})
/** 响应子切换选项（响应头带计数） */
const wsRulesCount = computed(() => {
  const rules = form.ws_rules
  if (!rules) return 0
  return (rules.on_connect?.length || 0)
    + (rules.on_message?.length || 0)
    + (rules.interval_push?.enabled ? 1 : 0)
})
const respSegOptions = computed<{ label: string; count: number; value: 'h' | 'b' }[]>(() => {
  if (currentProtocol.value === 'sse') {
    return [
      { label: t('exampleEditor.segHeaders'), count: respHeaderCount.value, value: 'h' },
      { label: t('protocol.sseSectionEvents'), count: form.sse_events?.length || 0, value: 'b' },
    ]
  }
  if (currentProtocol.value === 'websocket') {
    return [
      { label: t('protocol.wsSectionHandshake'), count: respHeaderCount.value, value: 'h' },
      { label: t('protocol.wsRulesTabLabel'), count: wsRulesCount.value, value: 'b' },
    ]
  }
  return [
    { label: t('exampleEditor.segHeaders'), count: respHeaderCount.value, value: 'h' },
    { label: t('exampleEditor.segBody'), count: 0, value: 'b' },
  ]
})

// 编辑器实例引用：函数库插入片段时用 editorRef.value?.insert(text)；
// 换行开关用 updateOptions 下发 wordWrap（TemplateEditor 已 expose，monaco 未就绪时排队）
interface TplEditorHandle {
  insert: (t: string) => void
  /* 当前选区（无选区 null）——发送 AI 前读取随 context.selection 上行 */
  getSelectionInfo: () => { start: number, end: number, text: string } | null
  getValue: () => string
  setValue: (v: string) => void
  focus: () => void
  setMarkers: (m: any[]) => void
  clearMarkers: () => void
  updateOptions: (opts: { wordWrap: 'on' | 'off' }) => void
  /** 数据银行变量增删改后重拉补全名册（force 默认 true） */
  refreshBankVars: (force?: boolean) => void
}
const editorRef = ref<TplEditorHandle | null>(null)
/** 放大抽屉内第二个编辑器：同 update 链双向同步，换行态经 @opened 同步下发 */
const expandEditorRef = ref<TplEditorHandle | null>(null)
/**
 * 最近一次算出的「要显示」的 marker。
 * 放大编辑弹窗是 `destroy-on-close`，每次打开都新建一个 TemplateEditor 实例，
 * 之前只在打开时下发 wordWrap，**没下发 marker** —— 于是卡内有红线、弹窗里干干净净
 * 。这里缓存一份，打开时补下发。
 */
type MarkerForEditor = { severity: 'warning' | 'error'; message: string; code?: string; line?: number; column?: number; endLine?: number; endColumn?: number }
const lastMarkers = ref<MarkerForEditor[]>([])
/** 被抑制的 json_parse_error 条数（>0 时在预览区给一条说明） */
const suppressedParseCount = ref(0)
/**
 * 预览/校验是否在途。
 *
 * `onSave` 的「仍有 N 处错误」告警读的是 `lastMarkers`，而它只由 `runPreview`
 * 更新（400ms 防抖 + 渲染 0.2~1.5s）。粘贴坏模板后立刻 Cmd+S 时计数还是上一版的
 * → 不告警（或误报）。所以在途时改弹一句"正在校验"，不要用陈旧计数。
 */
const previewInFlight = ref(0)
/**
 * 在途时点过保存 → 结果落地后补一次告警。
 * 存**保存时的模板文本**而不是 bool：用户保存后可能继续编辑，
 * 被 abort 的旧结果不会走到 `syncCombinedMarkers`，于是 bool 会挂起到**下一轮**
 * （针对未保存的新文本）才消费 → 告警数字指向错误版本。
 */
const pendingSaveTpl = ref<string | null>(null)
/**
 * 预览要用的 `is_json`。
 *
 * 真跑的 `is_json_mode` 取的是**合并后的响应头**里的 Content-Type
 * （显式头最高权威，其次按 responseFormat 派发），而预览原来只看 responseFormat。
 * 用户在「响应头」里手写 `Content-Type: text/plain` 而格式仍是 JSON 时，
 * 真跑走文本、预览却按 JSON → 假红线。
 */
const effectiveIsJson = computed(() =>
  resolveEffectiveIsJson(
    responseFormat.value,
    form.response_headers as Record<string, unknown> | null,
  ),
)

/**
 * "未保存修改"追踪（按需对比，无持续监听）：
 * - savedSnapshot 是上一次"已保存"的快照 JSON 字符串
 * - hasUnsavedChanges() 在保存 / 切换 / 离开等离散时机才做一次
 *   JSON 对比；任何字段（包含 KV 嵌套）变了都算 dirty
 * - 用 JSON.stringify 而不是浅比较，主要因为 response_headers / match_*
 *   是嵌套对象，浅比较会漏检。之前用 deep watch 常驻监听，每次击键都全量
 *   序列化，纯属多余消耗——离开/切换时的确认弹窗只需要在那一刻对比一次。
 */
function snapshotOf(v: ApiExample): string {
  return JSON.stringify(v)
}
let savedSnapshot = snapshotOf(normalizedExampleSnapshot(toRaw(form)))
/**
 * 窄语义：只看当前 form 与已保存快照是否一致（**不含**其它格式的草稿）。
 *
 * 图片预览卡用它：预览端点读的是库里那份正文，其它格式的草稿与它无关。
 * 若拿宽语义判 dirty，「JSON 有个草稿」就会阻塞一张早已保存好的图片预览，
 * 而用户按「保存后才能预览」的提示去点保存时，onSave 又会清空那些草稿 ——
 * 提示文字把用户引向数据丢失（评审 Important）。
 */
function currentBodyDirty(): boolean {
  return snapshotOf(toRaw(form)) !== savedSnapshot
}

/**
 * 按需对比：当前 form 与已保存快照是否一致，
 * **或**任一其它格式还留着非空草稿。
 *
 * 宽语义的理由：用户在 JSON 写了一段后切到 asset（正文为空、等于已保存态），
 * 窄语义会判定「没有未保存」，关闭编辑器时 JSON 草稿静默丢失。
 * 所以这个判据只给「离开/切换确认」这类会丢整个编辑上下文的调用方用。
 */
function hasUnsavedChanges(): boolean {
  if (currentBodyDirty()) return true
  return countOtherFormatDrafts(draftByFormat.value, responseFormat.value as ResponseFormat) > 0
}

// 模拟请求上下文：method/path 默认对齐所属 API（R3 前端验证 2c：此前硬编码
// GET /demo 导致 POST 接口悬浮 request.method 显示 GET）；headers/query/body 保持空。
// 用 ref 而不是 reactive，方便整体替换；初始打开折叠态由 ctxOpen 控制
const requestCtx = ref<RequestCtx>({
  method: (props.apiMethod || 'GET').toUpperCase(),
  path: props.apiPath && props.apiPath !== '/' ? props.apiPath : '/demo',
  headers: {},
  query: {},
  path_params: {},
  body: '',
  client_ip: '',
})
// method/path 跟随 apiMethod/apiPath（用户在试一试里手动改过则不再覆盖——
// 沿用 smartFillCtx“只补缺不覆盖”口径，避免洗掉用户手工上下文）
let lastSyncedMethod = requestCtx.value.method
let lastSyncedPath = requestCtx.value.path
function resetRequestCtxToApi() {
  const m = (props.apiMethod || 'GET').toUpperCase()
  const p = props.apiPath && props.apiPath !== '/' ? props.apiPath : '/demo'
  requestCtx.value = {
    method: m,
    path: p,
    headers: {},
    query: {},
    path_params: {},
    body: '',
    client_ip: '',
  }
  lastSyncedMethod = m
  lastSyncedPath = p
}
watch([() => props.apiMethod, () => props.apiPath], ([m, p]) => {
  const nm = (m || 'GET').toUpperCase()
  const np = p && p !== '/' ? p : '/demo'
  if (requestCtx.value.method === lastSyncedMethod) {
    requestCtx.value.method = nm
    lastSyncedMethod = nm
  }
  if (requestCtx.value.path === lastSyncedPath) {
    requestCtx.value.path = np
    lastSyncedPath = np
  }
})

/**
 * 实时预览回显：打开/切换接口时取该接口**最近一次调用**的请求参数，
 * 免得用户每次想看预览都得先点一次「试一试」。
 *
 * - 跨人、跨设备（服务端调用日志），只读、已脱敏（敏感值为 ***）。
 * - 只回填一次：用户一旦打开/改动「试一试」，后续预览一律用当前上下文，
 *   迟到的日志响应不再覆盖。
 * - 无论有没有最近调用，都用与「试一试」同源的智能预填补齐模板引用但上下文缺失的字段
 *   （applySmartPreviewDefaults 只补缺不覆盖），仍缺变量时才走预览错误区提示。
 */
const lastCallCtx = ref<LastRequestContext | null>(null)
const lastCallLoading = ref(false)
/** 日志请求失败（网络/超时）：提示要与「确实没有调用记录」分开，不能误报。 */
const lastCallLoadFailed = ref(false)
const ctxUserTouched = ref(false)
let lastCallSeq = 0
/** 成员判定未回时挂起的补发标记：watch(isStrictMember) 变 true 时据此补拉 */
let lastCallPending = false

function applyLastCallContext(ctx: LastRequestContext) {
  const next = ctxFromLastCall(ctx, {
    method: props.apiMethod,
    path: props.apiPath,
  })
  requestCtx.value = next
  // 与 method/path 的「用户在试一试里改过就不再覆盖」口径对齐：
  // 这次是我们主动回填，同步基线，之后接口元变化才会再对齐。
  lastSyncedMethod = next.method
  lastSyncedPath = next.path
}

/**
 * 用户已接管「试一试」时，只补日志里的自动请求头（Host/User-Agent 等）。
 *
 * 这些头由浏览器生成，用户不会在 Headers 页签手写；真跑必然带，预览却会
 * 因为用户行里没有而报 `${request.headers.Host}` 未定义。日志里存的是真实
 * 请求头，作为底座合并进来（用户行覆盖同名头）。
 */
function mergeLastCallHeaders(ctx: LastRequestContext) {
  requestCtx.value = {
    ...requestCtx.value,
    headers: mergeAutoHeaders(ctx.request_headers, requestCtx.value.headers),
  }
}

async function loadLastCallContext(abortExisting = false) {
  const needsReqCtx = templateNeedsRequestContext(
    form.response_body,
    form.response_headers as Record<string, unknown> | null,
  )
  // 切接口时先作废在途预览：它渲染的是上一个接口的上下文，落进新接口会
  // 短暂显示错误内容。仅当切换接口或模板确实依赖
  // request 上下文时才打断，避免不依赖 request 的快速预览被并发日志请求杀掉。
  if (abortExisting || needsReqCtx) {
    previewAbort?.abort()
    previewAbort = null
  }
  const apiId = props.modelValue?.api_id
  const projectId = props.projectId
  if (!apiId || !projectId) {
    // 切到「尚未保存」的接口：必须让上一接口的在途响应作废，否则它落地后
    // 会把 A 的请求参数回填进 B（seq 不递增 = 旧响应仍被当成最新）。
    lastCallSeq += 1
    lastCallLoading.value = false
    lastCallCtx.value = null
    lastCallLoadFailed.value = false
    applySmartPreviewDefaults()
    if (form.response_body?.trim() && preview.value == null && !previewTimer && previewInFlight.value === 0) {
      schedulePreview(0)
    }
    return
  }
  // 访客不发（403 静默但白发）：预览走默认示例上下文；名单未回先不发，watch 补发。
  // 该请求已 silent（P3-7），这里省的是无谓的请求与「加载中」态。
  if (isStrictMember.value === false) {
    lastCallSeq += 1
    lastCallLoading.value = false
    lastCallCtx.value = null
    lastCallLoadFailed.value = false
    applySmartPreviewDefaults()
    if (form.response_body?.trim() && preview.value == null && !previewTimer && previewInFlight.value === 0) {
      schedulePreview(0)
    }
    return
  }
  if (isStrictMember.value === undefined) { lastCallPending = true; return }
  lastCallPending = false
  const seq = ++lastCallSeq
  // 模板确实依赖 request 上下文时取消预约中的首轮预览：等日志回来再渲染，
  // 避免先用空上下文跑一次再被回显结果打断（两次渲染都走子进程，白花一次）。
  if (needsReqCtx && previewTimer) {
    clearTimeout(previewTimer)
    previewTimer = null
  }
  lastCallLoading.value = true
  lastCallCtx.value = null
  lastCallLoadFailed.value = false
  try {
    const { data } = await getLastRequestContext(projectId, apiId)
    if (seq !== lastCallSeq) return
    lastCallCtx.value = data
    if (data) {
      // 用户已接管后不能再整包覆盖（会冲掉他填的 query/body），但自动请求头
      // 必须补：否则「打开试一试早于日志返回」会让预览永久缺 Host。
      if (ctxUserTouched.value) mergeLastCallHeaders(data)
      else applyLastCallContext(data)
    }
  } catch {
    // 拉不到日志不阻塞预览：回退到空上下文，错误区会给出「去试一试」的指引。
    if (seq === lastCallSeq) {
      lastCallCtx.value = null
      lastCallLoadFailed.value = true
    }
  } finally {
    if (seq !== lastCallSeq) return
    lastCallLoading.value = false
    // 即使有最近一次调用，也把模板引用的缺失字段（如 request.body.name）按
    // 智能预填补齐：最近调用可能是空 body，不该让预览继续报「没有这个参数」。
    if (!ctxUserTouched.value) applySmartPreviewDefaults()
    const stillNeedsReqCtx = templateNeedsRequestContext(
      form.response_body,
      form.response_headers as Record<string, unknown> | null,
    )
    // 不依赖 request 的模板首帧已并发渲染完成，无需再重跑一次；依赖 request 时 0ms 立即重跑。
    if (
      form.response_body?.trim()
      && (stillNeedsReqCtx || (preview.value == null && !previewTimer && previewInFlight.value === 0))
    ) {
      schedulePreview(0)
    }
  }
}

/**
 * 归因分支：
 * `undefined_variable` 不只来自 request.* —— 拼写错误、vars.*、函数名写成变量
 * 都会落到同一个 code。只有**报错信息里点名的变量确实是 request.\*** 时，
 * 才谈得上「回显的记录里没有它」；其余一律保留通用的「实时预览渲染失败」。
 *
 * 判据本身放在 `utils/lastCallContext.ts` 的纯函数里；
 * 这里只把组件状态喂进去。
 *
 * `user_touched`：用户打开/改过「试一试」后，预览用的是他当前的上下文，
 * 继续声称「用的是最近一次调用」就是假话。
 */
const previewUndefinedKind = computed(() => undefinedVariableKind(
  preview.value?.error,
  {
    userTouched: ctxUserTouched.value,
    loadFailed: lastCallLoadFailed.value,
    hasCall: !!lastCallCtx.value,
  },
))

/**
 * 成员判定回落后补发挂起的请求：子组件 onMounted 早于父组件 provide 的
 * 名单返回（竞态窗口），期间两个加载函数只置 pending 不发。变 true 时
 * 按挂起标记补拉一次；变 false（访客）什么都不做——不发就是修复本身。
 * 变回 undefined（切项目）不需要动作：新的判定回来后由 true/false 分支处理。
 */
watch(isStrictMember, (v) => {
  // only-changed watch：v===true 时上一态必为 undefined/false，无 true→true 场景
  if (v !== true) return
  if (bankOpsPending) {
    bankOpsPending = false
    void loadBankOps()
  }
  if (lastCallPending) {
    lastCallPending = false
    void loadLastCallContext()
  }
})
const previewErrorTitle = computed(() => {
  switch (previewUndefinedKind.value) {
    case 'path_params': return t('exampleEditor.previewPathParamTitle')
    case 'load_failed': return t('exampleEditor.previewCallLoadFailedTitle')
    case 'has_call': return t('exampleEditor.previewMissingParamTitle')
    case 'no_call': return t('exampleEditor.previewNoCallTitle')
    default: return t('exampleEditor.previewFailedTitle')
  }
})
/** 空串 = 不追加归因说明（通用错误 / 用户接管后只保留错误本身）。 */
const previewErrorHint = computed(() => {
  switch (previewUndefinedKind.value) {
    case 'path_params': return t('exampleEditor.previewPathParamHint')
    case 'load_failed': return t('exampleEditor.previewCallLoadFailedHint')
    case 'has_call': return t('exampleEditor.previewMissingParamHint', {
      time: formatTime(lastCallCtx.value!.created_at),
    })
    case 'no_call': return t('exampleEditor.previewNoCallHint')
    default: return ''
  }
})

/** 打开调用日志页，并按当前接口筛选（最近一条就在列表顶部）。 */
function openSourceLog() {
  const projectId = props.projectId
  const apiId = props.modelValue?.api_id
  if (!projectId || !apiId) return
  void router.push({
    name: 'workbench-logs',
    params: { id: projectId },
    query: { api_id: String(apiId) },
  })
}

/**
 * 打开「试一试」前智能预填：
 * 把命中该模板所必需的请求信息自动带进模拟上下文，减少手填
 * method/path 对齐所属 API（apiMethod/apiPath）
 * match_headers/match_query 的可还原条件回填（如 header num 必须=1 → 自动填 num=1）
 * body 两层合成：match_body 条件 + 模板里 request.body.* 引用的建议值
 * （如 repeat(request.body.num) 或 default(request.body.num, 3) → 生成 {"num": 3}）
 * 只补缺不覆盖：用户已调过的 header/query/body 键保持不动。
 */
function onOpenTry() {
  // 用户已接管模拟请求：此后预览用当前上下文，迟到的「最近一次调用」不再覆盖。
  ctxUserTouched.value = true
  // 日志回放优先——有回放槽且对准本接口时直接采用，不做智能预填
  if (consumeReplaySlot()) {
    tryVisible.value = true
    return
  }
  requestCtx.value = smartFillCtx(requestCtx.value, makeFillInput())
  tryVisible.value = true
}

/** 智能预填输入（打开与重填共用） */
function makeFillInput() {
  return {
    apiMethod: props.apiMethod,
    apiPath: props.apiPath,
    matchHeaders: (form.match_headers as any) || null,
    matchQuery: (form.match_query as any) || null,
    matchBody: (form.match_body as any) || null,
    matchPathParams: (form.match_path_params as any) || null,
    template: form.response_body,
  }
}

/**
 * 预览默认上下文：没有最近调用记录时，用与「试一试」同一套 smartFillCtx 从
 * 匹配条件 + 模板里的 request.body.* 引用生成示例请求（如 `name` → "demo"），
 * 避免 gRPC/HTTP 模板一打开就因 `request.body.x` 未定义而预览失败。
 * 用户一旦接管「试一试」（ctxUserTouched），不再自动改动预览上下文。
 */
function applySmartPreviewDefaults(): void {
  if (ctxUserTouched.value) return
  const next = smartFillCtx(requestCtx.value, makeFillInput())
  requestCtx.value = next
  lastSyncedMethod = next.method
  lastSyncedPath = next.path
}

/**
 * 试一试抽屉里改参数：标记用户接管，预览改用这份上下文。
 *
 * ⚠️ TryRunner 的 localCtx watcher **无条件**回写，父级回显「最近一次调用」
 * 时它也会 emit 一次。只有抽屉真的打开着，这次回写才代表用户动过参数；
 * 否则「打开接口」这一步就会把回显标记成用户接管，来源行永远不显示。
 */
function onTryCtxUpdate(next: RequestCtx) {
  if (tryVisible.value) ctxUserTouched.value = true
  // 用户行只是「叠加在真实请求之上」的覆盖层：Host/User-Agent 等浏览器自动头
  // 从最近一次调用记录补回，否则预览与真跑不一致（用户反馈：
  // 试一试渲染出了 request.headers.Host，预览却报未定义）。
  requestCtx.value = {
    ...next,
    headers: mergeAutoHeaders(lastCallCtx.value?.request_headers, next.headers),
  }
  schedulePreview()
}

/**
 * 抽屉内按当前模板重填（不关抽屉）。
 * merge=仅补缺（默认），overwrite=覆盖并报告被改的键。
 */
function refillTryCtx(mode: 'merge' | 'overwrite') {
  // 重填也是用户主动接管：之后预览只认这份上下文。
  ctxUserTouched.value = true
  const base = mode === 'overwrite'
    ? {
        method: 'GET', path: '/', headers: {}, query: {}, path_params: {}, body: '',
        // 覆盖重填只重置请求本身；正文格式、行与模拟 IP 是用户的编辑状态，
        // 必须保留 —— 否则 form-data 行被静默清空、格式回落 raw，发送变成
        // 智能预填生成的 JSON 正文。
        body_format: requestCtx.value?.body_format,
        body_raw_type: requestCtx.value?.body_raw_type,
        body_rows: requestCtx.value?.body_rows,
        client_ip: requestCtx.value?.client_ip,
      }
    : requestCtx.value
  const beforeH = { ...(requestCtx.value.headers || {}) }
  const beforeQ = { ...(requestCtx.value.query || {}) }
  // 不再 `as any`：类型同步后字段缺失会直接编译报错，而不是被断言掩盖。
  const next = smartFillCtx(base, makeFillInput())
  requestCtx.value = next
  if (mode === 'overwrite') {
    const changed: string[] = []
    for (const [k, v] of Object.entries(next.headers || {})) {
      if (beforeH[k] !== v) changed.push(t('exampleEditor.headerChangeItem', { key: k }))
    }
    for (const [k, v] of Object.entries(next.query || {})) {
      if (beforeQ[k] !== v) changed.push(t('exampleEditor.queryChangeItem', { key: k }))
    }
    ElMessage.success(
      changed.length
        ? t('exampleEditor.refillChanged', {
          list: changed.slice(0, 8).join(t('common.sep.list')) + (changed.length > 8 ? '…' : ''),
        })
        : t('exampleEditor.refillNoChange'),
    )
  } else {
    ElMessage.success(t('exampleEditor.refillFilled'))
  }
}

/**
 * 日志回放槽（sessionStorage，一次性）：
 * 日志详情点"用此请求试一试"后写入，打开抽屉时若对准本接口则直接采用。
 */
const REPLAY_KEY = 'simmock:replay'
function consumeReplaySlot(): boolean {
  try {
    const raw = sessionStorage.getItem(REPLAY_KEY)
    if (!raw) return false
    const slot = JSON.parse(raw)
    const apiId = props.modelValue?.api_id ?? (form as any).api_id
    // P1-4：双比对 apiId + projectId，防止跨项目同 api_id 污染
    if (!slot || slot.apiId !== apiId) return false
    if (slot.projectId != null && props.projectId != null && slot.projectId !== props.projectId) return false
    const c = slot.ctx || {}
    requestCtx.value = {
      method: c.method || 'GET',
      path: c.path || '/',
      headers: sanitizeClientHeaders(c.headers),
      query: strRecord(c.query),
      path_params: {},
      body: typeof c.body === 'string' ? c.body : '',
      client_ip: '',
    }
    sessionStorage.removeItem(REPLAY_KEY)
    return true
  } catch {
    return false
  }
}

// ===== 版本对比 =====
const diffVisible = ref(false)
const diffLoading = ref(false)
const diffBase = ref(0)
const diffTarget = ref(0)
const diffRows = ref<ExampleVersionDiff['changes']>([])

function prettyDiff(v: unknown) {
  if (v === null || v === undefined) return '—'
  if (typeof v === 'string') return v
  try { return JSON.stringify(v, null, 2) } catch { return String(v) }
}

function hasPrevVersion(no: number) {
  return versions.value.some((v) => v.version_no === no - 1)
}

let diffSeq = 0
async function openDiff(baseNo: number, targetNo: number) {
  const exampleId = props.modelValue?.id
  const pid = props.projectId
  const aid = props.modelValue?.api_id
  if (!exampleId || !pid || !aid) return
  const seq = ++diffSeq
  diffBase.value = baseNo
  diffTarget.value = targetNo
  diffVisible.value = true
  diffLoading.value = true
  diffRows.value = []
  try {
    const { data } = await diffExampleVersions(pid, aid, exampleId, baseNo, targetNo)
    if (seq !== diffSeq) return
    diffRows.value = data.changes
  } catch {
    if (seq === diffSeq) diffVisible.value = false
  } finally {
    if (seq === diffSeq) diffLoading.value = false
  }
}

// ===== 评论 =====
const commentsVisible = ref(false)
/**
 * 模板评论抽屉宽度：桌面 420px（内容是评论列表，不需要更宽），窄屏 92%。
 * 从写死 size="420px" 改为 useDrawerSize —— 这是全仓唯一写死 **px**
 * 的抽屉，实测 390px 视口下宽 420px、**超出视口 30px**（theme.css 的
 * .el-drawer max-width 兜底也在这轮补上，双保险）。
 * 为什么桌面值不是百分比：评论抽屉内容窄（作者 + 时间 + 正文），
 * 1440px 屏给它 64% 会是 920px 的空旷抽屉；固定 px 更适合它。
 * 但窄屏必须换成百分比 —— px 在 390px 视口没有意义。
 */
const commentsDrawerSize = useDrawerSize('420px', '92%')
const comments = ref<ProjectComment[]>([])
const commentsLoading = ref(false)
const commentPosting = ref(false)
const commentDraft = ref('')
/* 评论排序：默认时间倒序（最新在前），与后端 ORDER BY id DESC 同口径。
   头部按钮可切换正序；排序是纯前端展示层，不改接口契约。 */
const commentSort = ref<'desc' | 'asc'>('desc')
const cmtListEl = ref<HTMLElement | null>(null)
const commentSortLabel = computed(() => (
  commentSort.value === 'desc'
    ? t('exampleEditor.commentSortDesc')
    : t('exampleEditor.commentSortAsc')
))
const sortedComments = computed(() => {
  const dir = commentSort.value === 'desc' ? -1 : 1
  return [...comments.value].sort((a, b) => {
    const byTime = a.created_at.localeCompare(b.created_at)
    return (byTime || a.id.localeCompare(b.id)) * dir
  })
})
async function toggleCommentSort() {
  commentSort.value = commentSort.value === 'desc' ? 'asc' : 'desc'
  // 换序后列表回到顶部：否则旧滚动位置落在完全不同的条目上，用户会失去方位。
  await nextTick()
  cmtListEl.value?.scrollTo({ top: 0 })
}
/*
 * 评论图片：选图时本地压缩成 WebP 预览，发评论时随正文一次
 * multipart 上传（后端没有未绑定图片/TTL 清理）。
 */
const commentImageLimit = 4
const commentImages = ref<{ blob: Blob; url: string }[]>([])
const commentImageBusy = ref(false)
const commentImageInput = ref<HTMLInputElement | null>(null)
const cmtImageUrls = reactive<Record<string, string>>({})
let cmtImageToken = 0
const commentPreviewOpen = ref(false)
const commentPreviewSrc = ref<string | null>(null)
let commentPreviewUrl: string | null = null

function pickCommentImages() {
  commentImageInput.value?.click()
}

function warnCommentImageLimit() {
  ElMessage.warning(t('exampleEditor.commentImageLimit', { max: commentImageLimit }))
}

async function addCommentImages(files: File[]) {
  if (commentImageBusy.value || !files.length) return
  const available = Math.max(0, commentImageLimit - commentImages.value.length)
  if (available <= 0) {
    warnCommentImageLimit()
    return
  }
  const accepted = files.slice(0, available)
  if (accepted.length < files.length) warnCommentImageLimit()
  commentImageBusy.value = true
  try {
    for (const file of accepted) {
      try {
        const blob = await compressImageFile(file)
        commentImages.value.push({ blob, url: URL.createObjectURL(blob) })
      } catch (err) {
        if (err instanceof AIInputImageError && err.code === 'too-large') {
          ElMessage.warning(t('aiAssistant.imageTooLarge', { name: file.name }))
        } else if (err instanceof AIInputImageError && err.code === 'unsupported-type') {
          ElMessage.warning(t('aiAssistant.imageTypeUnsupported'))
        } else {
          ElMessage.error(t('aiAssistant.imageUploadFailed'))
        }
      }
    }
  } finally {
    commentImageBusy.value = false
  }
}

function onCommentImagesPicked(event: Event) {
  const input = event.target as HTMLInputElement
  const files = Array.from(input.files ?? [])
  input.value = ''
  void addCommentImages(files)
}

/** 粘贴图片：与 AI 助手同一入口语义——只接管带文件的粘贴，纯文本粘贴不受影响。 */
function onCommentPaste(event: ClipboardEvent) {
  const files = Array.from(event.clipboardData?.files ?? [])
  if (!files.length) return
  event.preventDefault()
  void addCommentImages(files)
}

function removeCommentImage(index: number) {
  const [removed] = commentImages.value.splice(index, 1)
  if (removed) URL.revokeObjectURL(removed.url)
}

function clearCommentImages() {
  for (const img of commentImages.value) URL.revokeObjectURL(img.url)
  commentImages.value = []
}

/** 列表缩略图：Bearer 端点 <img> 拉不了，axios 取 Blob 转 objectURL（同头像）。 */
async function loadCommentImageThumbs(rows: ProjectComment[]) {
  const projectId = props.projectId
  if (!projectId) return
  const mine = ++cmtImageToken
  const ids = [...new Set(rows.flatMap((c) => c.image_ids ?? []))]
    .filter((id) => !cmtImageUrls[id])
  await Promise.all(ids.map(async (id) => {
    try {
      const { data } = await api.get(commentImagePath(projectId, id, true), {
        responseType: 'blob',
      })
      if (mine !== cmtImageToken) return
      cmtImageUrls[id] = URL.createObjectURL(data)
    } catch {
      /* 装饰性：失败保留占位，点击原图仍会再试 */
    }
  }))
}

async function openCommentImage(imageId: string) {
  const projectId = props.projectId
  if (!projectId) return
  try {
    const { data } = await api.get(commentImagePath(projectId, imageId), {
      responseType: 'blob',
    })
    if (commentPreviewUrl) URL.revokeObjectURL(commentPreviewUrl)
    commentPreviewUrl = URL.createObjectURL(data)
    commentPreviewSrc.value = commentPreviewUrl
    commentPreviewOpen.value = true
  } catch {
    ElMessage.error(t('aiAssistant.imageOpenFailed'))
  }
}

function closeCommentPreview() {
  commentPreviewOpen.value = false
  if (commentPreviewUrl) URL.revokeObjectURL(commentPreviewUrl)
  commentPreviewUrl = null
  commentPreviewSrc.value = null
}

async function openComments() {
  commentsVisible.value = true
  await loadComments()
}

let commentsSeq = 0
async function loadComments() {
  const projectId = props.projectId
  const exampleId = props.modelValue?.id
  if (!projectId || !exampleId) return
  const seq = ++commentsSeq
  commentsLoading.value = true
  try {
    const { data } = await listComments(projectId, { example_id: exampleId })
    if (seq !== commentsSeq) return
    comments.value = data
    void loadCommentAvatars(data)
    void loadCommentImageThumbs(data)
  } catch {
    if (seq === commentsSeq) comments.value = []
  } finally {
    if (seq === commentsSeq) commentsLoading.value = false
  }
}

/* 评论头像：Bearer 受保护端点 <img> 发不了请求，必须 axios 取 Blob 转 objectURL
   （同 useAvatarUrl 机制）；列表场景逐条 fetch，objectURL 按 comment id 缓存，
   组件卸载时统一 revoke。上限 200 条，量级安全。 */
const cmtAvatars = reactive<Record<string, string>>({})
let cmtAvatarToken = 0

async function loadCommentAvatars(rows: ProjectComment[]) {
  const mine = ++cmtAvatarToken
  const urls = rows.filter((c) => c.avatar_url && !cmtAvatars[c.id])
  await Promise.all(urls.map(async (c) => {
    try {
      const { data } = await fetchAvatarBlob(c.avatar_url!)
      if (mine !== cmtAvatarToken) return
      cmtAvatars[c.id] = URL.createObjectURL(data)
    } catch {
      /* 装饰性：失败保持首字母兜底 */
    }
  }))
}

function cmtInitial(c: ProjectComment): string {
  const name = c.display_name || c.username || ''
  return name ? name.slice(0, 1).toUpperCase() : '?'
}

onBeforeUnmount(() => {
  diffSeq += 1
  commentsSeq += 1
  versionsSeq += 1
  versionDetailSeq += 1
  previewSeq += 1
  cmtAvatarToken++
  for (const url of Object.values(cmtAvatars)) URL.revokeObjectURL(url)
  cmtImageToken++
  for (const url of Object.values(cmtImageUrls)) URL.revokeObjectURL(url)
  clearCommentImages()
  closeCommentPreview()
})

async function postComment() {
  const body = commentDraft.value.trim()
  const projectId = props.projectId
  const exampleId = props.modelValue?.id
  if (!body || !projectId || !exampleId) return
  commentPosting.value = true
  try {
    const blobs = commentImages.value.map((img) => img.blob)
    if (blobs.length) {
      await createCommentWithImages(
        projectId, { body, example_id: exampleId }, blobs,
      )
    } else {
      await createComment(projectId, { body, example_id: exampleId })
    }
    commentDraft.value = ''
    clearCommentImages()
    await loadComments()
    // 新评论按当前排序出现在列表首/尾，滚动过去让用户直接看到它。
    await nextTick()
    if (commentSort.value === 'desc') cmtListEl.value?.scrollTo({ top: 0 })
    else if (cmtListEl.value) cmtListEl.value.scrollTop = cmtListEl.value.scrollHeight
    ElMessage.success(t('exampleEditor.commentPosted'))
  } finally {
    commentPosting.value = false
  }
}

async function removeComment(id: string) {
  const projectId = props.projectId
  if (!projectId) return
  if (!(await confirmAction(t('exampleEditor.commentDeleteConfirm')))) return
  try {
    await deleteComment(projectId, id)
    comments.value = comments.value.filter((c) => c.id !== id)
  } catch {
    // 全局拦截器已提示具体原因，这里不重复弹
  }
}

// ===== 历史版本：查看 / 回滚 =====
const versionsVisible = ref(false)
const versions = ref<ExampleVersionMeta[]>([])
const versionsLoading = ref(false)
const versionDetail = ref<ExampleVersionDetail | null>(null)

async function openVersions() {
  versionsVisible.value = true
  versionDetail.value = null
  await loadVersions()
}

let versionsSeq = 0
async function loadVersions() {
  const pid = props.projectId
  const aid = props.modelValue?.api_id
  if (!pid || !aid || !exampleId.value) return
  const seq = ++versionsSeq
  versionsLoading.value = true
  try {
    const { data } = await listExampleVersions(pid, aid, exampleId.value)
    if (seq !== versionsSeq) return
    versions.value = data
  } catch {
    if (seq === versionsSeq) versions.value = []
  } finally {
    if (seq === versionsSeq) versionsLoading.value = false
  }
}

let versionDetailSeq = 0
async function viewVersion(no: number) {
  const pid = props.projectId
  const aid = props.modelValue?.api_id
  if (!pid || !aid || !exampleId.value) return
  const seq = ++versionDetailSeq
  const { data } = await getExampleVersion(pid, aid, exampleId.value, no)
  if (seq !== versionDetailSeq) return
  versionDetail.value = data
}

watch(() => props.modelValue?.id, () => {
  diffSeq += 1
  commentsSeq += 1
  versionsSeq += 1
  versionDetailSeq += 1
})

async function onRollback(no: number) {
  const pid = props.projectId
  const aid = props.modelValue?.api_id
  if (props.readonly || !pid || !aid || !exampleId.value) return
  if (
    !(await confirmAction(
      t('exampleEditor.rollbackConfirm', { no }),
      t('exampleEditor.rollbackTitle'),
    ))
  ) {
    return
  }
  versionsLoading.value = true
  try {
    const { data } = await rollbackExample(pid, aid, exampleId.value, no)
    Object.assign(form, data)
    form.sse_events = Array.isArray(data.sse_events) ? data.sse_events.map((e) => ({ ...e })) : null
    form.ws_rules = data.ws_rules ? JSON.parse(JSON.stringify(data.ws_rules)) : null
    loadedBody = data.response_body || ''
    savedSnapshot = snapshotOf(toRaw(form)) // 回滚即保存态，后续对比以此为准
    // 回滚等同于「回到已保存快照」：草稿也应清空，否则旧草稿会盖过回滚回来的正文。
    draftByFormat.value = {}
    invalidatePreviewCacheForExample(exampleId.value)
    versionDetail.value = null
    versionsVisible.value = false
    schedulePreview(0)
    ElMessage.success(t('exampleEditor.rolledBack', { no }))
  } finally {
    versionsLoading.value = false
  }
}

const SOURCE_KEY: Record<string, string> = {
  create: 'exampleEditor.srcCreate',
  manual: 'exampleEditor.srcManual',
  ai_apply: 'exampleEditor.srcAi',
  rollback: 'exampleEditor.srcRollback',
  drift: 'exampleEditor.srcDrift',
}
function sourceLabel(s: string): string {
  const key = SOURCE_KEY[s]
  return key ? t(key) : s
}
function sourceTagType(s: string): string {
  return ({ create: 'info', manual: '', ai_apply: 'success', rollback: 'warning', drift: 'info' })[s] || 'info'
}
function prettyBody(body: unknown): string {
  if (typeof body !== 'string' || !body) return ''
  try {
    return JSON.stringify(JSON.parse(body), null, 2)
  } catch {
    return body
  }
}

let previewTimer: ReturnType<typeof setTimeout> | null = null

/**
 * 在途预览请求的中断器。
 *
 * ⚠️ debounce（400ms）只防"未发出的请求"，**不取消已发出、还在路上的请求**。
 * 快速打字时服务器渲染要 0.2–1.5s，于是在途请求会堆积：实测 10 个在途并发
 * 即出现 `render_busy`（渲染池只有 2 个 worker）。加 abort 后每次新预览先打断
 * 上一个，在途数量恒为 1。
 *
 * 与预览中止的同模式，但这里不需要"停止按钮"
 * 语义就是"旧预览自动作废"，不告诉用户"你取消了什么"。
 */
let previewAbort: AbortController | null = null

function schedulePreview(delayMs = 400) {
  if (previewTimer) clearTimeout(previewTimer)
  // ⚠️ 触发后必须置 null：原来从不置空，
  // 于是 `previewTimer` 永远非空、无法当"在途"指示器，onSave 只能读陈旧 marker。
  previewTimer = setTimeout(() => {
    previewTimer = null
    runPreview()
  }, delayMs)
}

/**
 * 响应模板编辑器内容变化时的统一回调。
 *
 * 历史 bug：原来这里写 ``v-model="form.response_body as any"``，
 * Vue 编译器会把它展开成 ``form.response_body as any = $event``，
 * 这是非法 JS，等价于回写被静默丢弃 —— 用户改了模板，``form.response_body``
 * 永远不变，保存会被误判为"无修改"而直接返回。
 *
 * 改回显式的 ``:model-value`` + ``@update:model-value``：在 handler 里
 * 既写回 form，又顺便调度预览，行为和原 v-model 一致但绑定可靠。
 */
const responseFormat = ref('json')

/**
 * ★ 上一次格式（写入前的值）—— `onFormatChange` 的 prevFmt 只能从这里取。
 *
 * **为什么不能读 responseFormat.value**：
 * el-select 的 `@change` 在 `v-model` 写入**之后**才触发。进 onFormatChange 时
 * `responseFormat.value` 已经是新格式，于是 `prevFmt === nextFmt`，
 * `switchFormatDraft` 走进「同格式切换」的 no-op 分支 —— 正文不清空、草稿不建立，
 * 整个草稿机制在真机上完全失效。纯函数断言（测 switchFormatDraft 本身）和
 * 形状断言（只断言「调用了」）都看不见这一层，只有浏览器实测能抓到。
 *
 * 机制：flush:'sync' 的 watcher 在这次赋值的那一刻同步触发，第二个参数就是旧值。
 * @change 稍后触发时读它，拿到的才是真正的 prev。
 * 程序性改动（如 syncFormatFromHeaders 在切 example 时反推格式）也会更新它
 * 无害：那种情况下 onFormatChange 根本不会跑。
 */
const lastPrevFormat = ref<ResponseFormat>('json')
watch(
  responseFormat,
  (_next, prev) => { lastPrevFormat.value = prev as ResponseFormat },
  { flush: 'sync' },
)

/**
 * 各格式的正文草稿（仅会话内，不入库、不写 localStorage）。
 * 切走时把当前正文存进来，切回时取回去 —— 解决「JSON 切到资源再切回来原文丢失」。
 * 保存成功后清空（见 onSave），避免旧草稿在下次切换时复活。
 */
const draftByFormat = ref<Partial<Record<ResponseFormat, string>>>({})

/* ---------------------------------------------------------------------------
 * B4（规格 §8）：资源格式的编辑器接入
 * ------------------------------------------------------------------------- */

/** asset：正文是 `asset:<id>` 一个引用，不是普通文本 */
const isBinaryFormat = computed(() => responseFormat.value === 'asset')

/** 格式化在资源格式下的统一提示文案（两处引用同一个常量，别各写一遍） */
const BINARY_FORMAT_HINT = computed(() => t('exampleEditor.binaryFormatHint'))

const CONTENT_TYPE_LOCK_HINT = computed(() => t('exampleEditor.contentTypeLockHint'))

const assetPickerVisible = ref(false)

/**
 * 选中资源 → 直接写正文 `asset:<id>`。
 *
 * 旧版是「候选 → 应用」两步；用户明确要求去掉确认条：卡片只有输入框，
 * 选资源与手填 ID 都立即生效。防御层保留 —— 候选跨格式写入曾是一个 P0：
 * 选完资源切回 JSON、再点「应用」会把 asset:<id> 写进 JSON 正文。
 */
function onAssetPicked(a: Asset) {
  if (!isBinaryFormat.value) return
  if (props.readonly) return
  form.response_body = `asset:${a.id}`
  resetAssetDelivery()
  schedulePreview(0)
  ElMessage.success(t('exampleEditor.assetReferenced', { id: shortId(a.id) }))
}

/**
 * 模板级下发覆盖（asset_delivery）的清理。
 *
 * 控件已从界面移除：下发方式固定跟随资源库 / 资源类型。
 * 但存量模板可能带着显式 inline/attachment —— 换资源或移除引用时若不清，
 * 那个不可见的旧决策会跟着新资源复活。重置写**显式 null**（= 继承），
 * 不是 delete / undefined：后端 update 走 `exclude_unset`，省略等于「没改」。
 */
function resetAssetDelivery() {
  if ((form as any).asset_delivery != null) (form as any).asset_delivery = null
}

/**
 * 移除引用 = 正文清空 + 显式把本地覆盖清成 null。
 */
function onRemoveAsset() {
  if (props.readonly) return
  form.response_body = ''
  resetAssetDelivery()
  schedulePreview(0)
  ElMessage.success(t('exampleEditor.assetRemoved'))
}

/**
 * 正文里的资源引用 id。**整串**必须是 `asset:<数字>`，与后端
 * `services/asset_response._STRICT_RE` 同一形态（`\A\s*asset:([1-9]\d{0,9})\s*\Z`）。
 *
 * ⚠️ 必须整串：后端 `mock.py` 只在 `fmt == "asset"` 时才解析引用，而正文里
 * 出现两个引用 / 前后带别的东西都判不出 id —— 界面上却会「看起来有引用」。
 * 一条模板因此**至多一个**引用，标量 ref 够用，不需要数组。
 */
const referencedAssetId = computed<string | null>(() => {
  if (!isBinaryFormat.value) return null
  const parsed = parseAssetRef(form.response_body)
  return parsed.kind === 'ok' ? parsed.id : null
})

/** 取资源的状态。用来在「取不到」时**说清为什么**，而不是让控件默默许愿。 */
const refState = ref<'idle' | 'loading' | 'ready' | 'error' | 'restricted'>('idle')
const referencedAsset = ref<Asset | null>(null)
/** 请求序号：慢的旧响应不能覆盖新的（连着改两次引用，先发的后到是常态）。 */
let refSeq = 0

/**
 * 按 id 定向取一次被引用的资源 —— 为了拿到资源库那一级的 delivery，
 * 让「跟随资源库（当前：X）」里的 X 有值可显示。
 *
 * 用 `listAssets({ assetId })` 而不是取全量再前端过滤：全量是分页的（20/页），
 * 「翻到某一页找到 id 5」既慢又不可靠。
 *
 * ⚠️ **已知陈旧性（如实记，不掩饰）**：资源库里改了 delivery 而这个编辑器
 * **没有重新打开**时，括号里显示的是**打开时那一份**。重新打开编辑器或切换
 * example 会重新取。这是**有意接受**的：为了一个括号里的提示去做轮询或订阅，
 * 代价（请求量 + 一套失效同步）大于收益；真正生效的值由后端在运行时读资源行，
 * 不依赖这里的显示 —— 这里显示旧值不会让响应行为出错，只会让提示过期。
 */
async function loadReferencedAsset() {
  const seq = ++refSeq
  // 访客不拉资源库（后端 member-only，发了必 403）：如实显示「仅成员可见」。
  if (isStrictMember.value === false) {
    referencedAsset.value = null
    refState.value = 'restricted'
    return
  }
  // 成员判定未回：先不发，watch(isStrictMember) 补发。
  // 但旧行也必须清：从 asset:385 切到 386 时若直接 return，新 id 会顶着
  // 385 的名称/类型显示（对着错误的资源做判断）；有引用时进 loading，
  // 与「正在等成员判定」的事实一致。没有引用则保持 idle。
  if (isStrictMember.value === undefined) {
    // 有引用：清旧行、进 loading（新 id 不能顶着旧资源显示）；
    // 引用被清空：必须回到 idle，否则沿用上一次的 loading 会一直转圈
    referencedAsset.value = null
    refState.value = referencedAssetId.value != null ? 'loading' : 'idle'
    return
  }
  const id = referencedAssetId.value
  if (id == null || !props.projectId) {
    referencedAsset.value = null
    refState.value = 'idle'
    return
  }
  // 先清旧行再进 loading：从 asset:385 切到 asset:386 时，若保留旧行，
  // 卡片会在新 id 标题下继续显示 385 的名称/缩略图；请求失败时旧行还会一直
  // 留在界面上，把 error 状态盖住。loading 期间只显示 id 与「正在读取」。
  referencedAsset.value = null
  refState.value = 'loading'
  try {
    const { data } = await listAssets(props.projectId, { assetId: id })
    if (seq !== refSeq) return // 竞态：过期的响应直接丢
    referencedAsset.value = data?.items?.[0] || null
    refState.value = 'ready'
  } catch {
    if (seq !== refSeq) return
    referencedAsset.value = null
    refState.value = 'error'
  }
}
// 引用变化就重取。非资源格式 / 正文为空时 id 为 null，loadReferencedAsset 直接
// 短路成 idle，**不发请求** —— 绝大多数模板是 JSON 格式，编辑器打开时零额外开销。
watch([referencedAssetId, () => props.projectId, isStrictMember], loadReferencedAsset, { immediate: true })

function onResponseBodyChange(next: string) {
  form.response_body = next
  // 正文一变（换 ID / 手改引用 / 清空），模板级下发覆盖就属于旧引用。
  // 控件已不在界面上，不清的话它会隐形地跟到新资源上。
  resetAssetDelivery()
  schedulePreview()
}

/**
 * 响应格式 → Content-Type 映射（与"格式化/校验/预览"使用同一套语义）
 * 单独提出来：onFormatChange 和首次进入时反向推断都依赖这张表
 */

/**
 * 在响应头里"大小写不敏感"地找 Content-Type 这个 key。
 * - HTTP header key 大小写不敏感（RFC 7230），但 JS 对象 key 严格
 * - 找到返回真实存在的 key（保留用户原始写法）；找不到返回 undefined
 */
function findContentTypeKey(headers: Record<string, any>): string | undefined {
  for (const k of Object.keys(headers || {})) {
    if (k.toLowerCase() === 'content-type') return k
  }
  return undefined
}

/**
 * 切换响应格式时：
 *  1. 更新 responseFormat ref
 *  2. 同步响应头里的 Content-Type；
 *     - 已有任意大小写写法的 Content-Type：原地更新它的 value（保留 key 大小写）
 *     - 没有：以标准写法 "Content-Type" 新增一行
 *  通过整体替换 response_headers 引用，保证 KvEditor 子组件感知到变化。
 */
/** 子页签的方向键/Home/End 导航（APG tablist 口径；Enter/Space 由 button 原生处理）。 */
function onSubTabKeydown(
  e: KeyboardEvent,
  order: string[],
  current: string,
  setActive: (v: string) => void,
) {
  const at = order.indexOf(current)
  let next = at
  if (e.key === 'ArrowRight') next = (at + 1) % order.length
  else if (e.key === 'ArrowLeft') next = (at - 1 + order.length) % order.length
  else if (e.key === 'Home') next = 0
  else if (e.key === 'End') next = order.length - 1
  else return
  e.preventDefault()
  const v = order[next]
  setActive(v)
  document.getElementById(e.currentTarget instanceof HTMLElement ? (e.currentTarget as HTMLElement).id.replace(/-tab-.*$/, `-tab-${v}`) : '')?.focus()
}

function onFormatChange(fmt: string) {
  // ⚠️ prevFmt 只能取 lastPrevFormat（写入前记录），**不能取 responseFormat.value**：
  // el-select 的 @change 在 v-model 写入之后才触发，此刻它已是新值。详见
  // lastPrevFormat 的声明处注释。
  const nextFmt = fmt as ResponseFormat
  const prevFmt = lastPrevFormat.value
  const switched = switchFormatDraft(draftByFormat.value, prevFmt, form.response_body, nextFmt)
  draftByFormat.value = switched.drafts
  form.response_body = switched.body

  responseFormat.value = fmt
  // M18：把格式作为 example 的一等公民字段写入；保存后后端会以此为
  // Content-Type 派发依据（前提是用户没显式在响应头里写 Content-Type）。
  // 这条改动是修复"切了 XML 但请求仍返回 JSON"的根因——之前依赖响应头
  // 同步，一旦 key 写错（例如写成 "Content"），后端就走兜底 application/json。
  ;(form as any).response_format = fmt
  // ⚠️ asset 格式**不动 Content-Type**（规格 §9：它的 CT 由具体资源决定）。
  // 原来会掉进下面的兜底分支写出 `application/json` —— 那是纯错误信息：
  // 运行时会忽略显式 CT（§6 的优先级反转只在资源格式上），所以这个头
  // 不会生效，却会让用户在「响应头」里看到一个与实际不符的值，
  // 也会让 syncFormatFromHeaders 的反推落到 json 上（见该函数）。
  // 存量已有的 CT 也**不清掉**：不清是保守的（用户自己填的），而反推侧
  // 已经对 asset 短路，两者不冲突。
  if (!isReverseUnmappableFormat(fmt)) {
    const ct = RESP_FORMAT_TO_CT[fmt] || 'application/json'
    const hdrs: Record<string, any> = { ...((form.response_headers as any) || {}) }
    const existing = findContentTypeKey(hdrs)
    if (existing) {
      hdrs[existing] = ct
    } else {
      hdrs['Content-Type'] = ct
    }
    form.response_headers = hdrs as any
  }
  // ⚠️ 切离「资源」格式 → 把模板级 asset_delivery **清成 null（= 回到继承）**。
  //
  // ## 为什么必须清
  // 这个字段只在资源格式下有意义（`mock.py` 只在 `fmt == "asset"` 时解析引用）。
  // 留着不清的后果不是「多一个无害字段」：用户切到 JSON 又切回来时，那个覆盖会
  // **原地复活**，而他中间已经看过一遍界面、以为设置重置过了 —— 于是又是一条
  // 「我明明什么都没选，它却变了」的报告。
  //
  // ## 为什么条件里有 `!= null`
  // 存量 JSON 模板压根没有这个键，不该因为「切了下格式」就被凭空写一个 null 出去
  // —— 那会给一条与资源无关的模板带上一辈子垃圾字段。已经 null 的更是别碰。
  //
  // ## ★ 这里**只清前端 state，绝不发请求**
  // 用户还没点保存，改个格式不该产生一次写库（那会让「取消编辑」也留下痕迹）。
  // 真正落库是 onSave 把 `toRaw(form)` 整体 PUT，那一刻 payload 里带的是显式的
  // `asset_delivery: null` —— 后端 `exclude_unset` 下这是「设为继承」而不是「没改」。
  // 所以这里**不需要**自己调接口，加一条就等于多一条绕过保存的写路径。
  if (fmt !== 'asset' && (form as any).asset_delivery != null) {
    (form as any).asset_delivery = null
  }
  // 切换格式后立即按新格式重跑预览+校验，
  // 否则问题列表和预览还停在旧格式的结果上，得手动点格式化才刷新。
  schedulePreview(0)
}

/**
 * 反向推断：从已有的 Content-Type 反推 responseFormat。
 * 用在首次进入 example / 切换 example 时，确保 tab 高亮跟数据一致。
 * 找不到任何映射时不动 responseFormat（保留上一轮选择 / 默认 json）。
 */
function syncFormatFromHeaders(fallbackToDefault = false) {
  if (isJsonOnlyProtocol.value) {
    responseFormat.value = 'json'
    return
  }
  // 判定逻辑搬进 `utils/assetLibrary.ts::resolveFormatOnLoad`。
  //
  // 搬动理由（实测，不是推测）：原先它内联在这里，而测试运行器**无法 import
  // .vue**（没有 SFC 编译），于是「把短路条件 `|| RESP_FORMAT_TO_CT[fmtField]`
  // 去掉」这条变异全绿逃逸 —— 而去掉的后果是存量 json 模板遇到用户手填的
  // `Content-Type: application/xml` 时，tab 被拨到 xml，**格式被悄悄改掉**。
  // 现在它是纯函数，值断言盯得住。
  const next = resolveFormatOnLoad(
    (form as any).response_format,
    form.response_headers as Record<string, unknown> | null | undefined,
  )
  if (next) responseFormat.value = next
  else if (fallbackToDefault) responseFormat.value = 'json'
}

watch(currentProtocol, (proto) => {
  if (proto === 'websocket') form.status_code = 101
  if (!isJsonOnlyProtocol.value) return
  responseFormat.value = 'json'
  if ((form as any).response_format && (form as any).response_format !== 'json') {
    ;(form as any).response_format = 'json'
  }
})

function onFormatBody(opts: { silent?: boolean } = {}) {
  const silent = !!opts.silent
  const notify = {
    success: (msg: string) => { if (!silent) ElMessage.success(msg) },
    warning: (msg: string) => { if (!silent) ElMessage.warning(msg) },
    error: (msg: string) => {
      if (silent) console.warn(t('exampleEditor.logAutoFormat', { msg }))
      else ElMessage.error(msg)
    },
  }
  const body = form.response_body || ''
  const fmt = responseFormat.value
  if (!body.trim()) {
    notify.warning(t('exampleEditor.tplEmpty'))
    return
  }
  try {
    if (fmt === 'json') {
      // ⚠️ 裸数字优先短路：23 位整数是合法 JSON
      //    number，parse→stringify 一趟按 IEEE 754 重排会变成 1.23e+21。
      //    判定函数与另外两处编辑器共用一份（utils/codeFormat.ts::isBareNumber）。
      // 不是合法 JSON 时（多半是文本里带 ${} 模板表达式）退化成只去首尾空白，
      //    并照旧报成功 —— 用户点的是「格式化」这个动作，不是「必须是 JSON」。
      // ⚠️ 保精度美化：不用 JSON.stringify(JSON.parse(x), null, 2) —— 那一趟会把
      //    20 位以上的整数换成科学计数法，对象里的长数字也一样（RESULTMSG 实测）。
      let result = body.trim()
      if (!isBareNumber(result)) {
        try {
          JSON.parse(result) // 验合法性
          result = prettyJsonLossless(result)
        } catch {
          result = body.trim()
        }
      }
      form.response_body = result
      notify.success(t('exampleEditor.formatted'))
    } else if (fmt === 'xml') {
      // 复用 formatXml：叶子节点合并一行，不断开 <code>0</code> 这类行内元素
      form.response_body = formatXml(body)
      notify.success(t('exampleEditor.formatted'))
    } else if (fmt === 'html') {
      // 复用 formatXml（含 HTML 空元素处理）：叶子节点合并一行
      form.response_body = formatXml(body)
      notify.success(t('exampleEditor.formatted'))
    } else {
      form.response_body = body.trim()
      notify.success(t('exampleEditor.formatted'))
    }
  } catch (e: any) {
    notify.error(t('exampleEditor.formatFailed', { detail: e?.message || e }))
  }
}

/**
 * 预览请求被 axios reject 时，尽量把真实原因（HTTP 状态 + 后端消息 / 422
 * 同时把完整 reason 打到控制台，便于排查偶发的请求失败。
 */
function previewRejectError(reason: any): { code: string; message: string; path?: string | null } {
  console.error(t('exampleEditor.logPreviewRejected'), reason)
  const status = reason?.response?.status
  const data = reason?.response?.data
  const detail = data?.detail
  const detailMsg = Array.isArray(detail)
    ? detail[0]?.msg ?? ''
    : typeof detail === 'string'
      ? detail
      : ''
  // ⚠️ 走真源：`data.message` 是中文原文，
  // `reason.message` 是 axios 的英文引擎原文（"Request failed with status code 500"），
  // 两个都不能直接上屏。目录键 → message_en → message 由 `appErrorText` 统一判。
  const msg =
    appErrorText(data && typeof data === 'object' ? (data as Record<string, unknown>) : null) ||
    detailMsg ||
    (typeof data === 'string' ? data : '') ||
    transportErrorText(reason) ||
    t('exampleEditor.unknownReason')
  return {
    code: 'request_failed',
    message: status
      ? t('exampleEditor.previewFailedHttp', { status, msg })
      : t('exampleEditor.previewFailed', { msg }),
  }
}

let previewSeq = 0
async function runPreview() {
  const seq = ++previewSeq
  const tpl = form.response_body ?? ''
  // ⚠️ abort 必须在空模板早退**之前**：
  // 否则在途的慢预览（0.2~1.5s）落地后会把旧模板的 marker 重新画回去，
  // 竞态下「清空后重开弹窗又出现红线」。
  previewAbort?.abort()
  previewAbort = null
  // 直接执行时取消预约中的那一轮：否则 timer 到点又跑一次，同一模板会发
  // 两次 /template/preview。
  if (previewTimer) {
    clearTimeout(previewTimer)
    previewTimer = null
  }
  if (!tpl.trim()) {
    preview.value = { ok: true, mode: 'text', output: '' }
    issues.value = []
    // ⚠️ 必须走统一的 applyMarkersToEditors：
    // 原来只清卡内编辑器，没更新 lastMarkers / suppressedParseCount，
    // 于是「弹窗里把内容删空」→ 卡内 0 条、弹窗仍 1 条；
    // 关掉再打开还会把旧红线经 @opened 重放回来（连卡内也被污染）。
    lastMarkers.value = []
    suppressedParseCount.value = 0
    pendingSaveTpl.value = null
    applyMarkersToEditors()
    return
  }
  // 仅当模板依赖 request 上下文且最近一次调用的回显还在路上时才用「加载中」占位，
  // 别拿空上下文渲染出一闪而过的「变量未定义」；不依赖 request 时直接渲染，不卡等待。
  if (
    lastCallLoading.value
    && templateNeedsRequestContext(tpl, form.response_headers as Record<string, unknown> | null)
  ) {
    if (!preview.value?.ok) {
      preview.value = { ok: false, mode: 'auto', error: null }
    }
    return
  }
  const capturedCacheKey = currentPreviewCacheKey()
  const capturedProjectId = props.projectId || 0
  const capturedApiId = form.api_id || props.modelValue?.api_id || 0
  const capturedExampleId = form.id || props.modelValue?.id || 0
  // （在途请求已在函数开头 abort 过，这里只需建新的）
  const abort = new AbortController()
  previewAbort = abort
  // 用**计数**而不是 bool：连续快速输入时会有多轮并发，
  // 单个 bool 会被先结束的那一轮 finally 清掉，导致后一轮被当成"不在途"。
  previewInFlight.value += 1
  try {
    // M10-B：preview 与 validate 并行跑，markers 合并显示
    //   - preview 反映"实际渲染时会不会失败"，含表达式求值错误
    //   - validate 反映"模板结构是否合法"，含 JSON 解析、$if/$switch 形状等
    // 两者侧重不同：纯静态错误（比如多写个逗号）validate 能命中；
    // 动态错误（比如 ${undefined_fn()}）只有 preview 才能看到。
    const [previewRes, validateRes] = await Promise.allSettled([
      // 预览与校验都用 auto，由后端嗅探内容类型——XML/HTML/TXT 模板在 JSON 页签下
      // 若强制 json 会报 json_parse_error 整行红线，而后端本就
      // 支持嗅探回退。页签仅决定展示分区与保存的 response_format，不参与本次调用
      //（preview.value.mode 无任何消费，展示分区看 responseFormat）。
      // silent 让偶发失败不再触发全局 ElMessage，统一由下面的 previewRejectError 展示真因。
      previewTemplate({
        template: tpl,
        mode: 'auto',
        // 与真跑的 Content-Type 判据同源（含用户在响应头里显式覆盖 CT 的情况）
        is_json: effectiveIsJson.value,
        // asset 格式真跑**不渲染**、只做严格解析，预览必须同语义
        format: responseFormat.value,
        // 原始响应头交给后端推算 CT→is_json（前端自算在模板渲染/空串/禁用行上对不齐）
        response_headers: (form.response_headers || {}) as Record<string, unknown>,
        request: requestCtx.value,
        // project_id 只用于读该项目的**项目级持久变量**，让
        // ${vars.global.*} 在编辑器里直接渲染得出来（不必每次点「试一试」）。
        // 没有项目上下文时不传。
        project_id: props.projectId || null,
        // api_id 用于读**本接口**的接口级持久值喂 ${vars.interface.*}。
        // 不给它，预览会把接口级值当项目级渲染、同时把正确的
        // ${vars.interface.X} 判成未定义 —— 两个结论都与真跑相反，用户会照
        // 预览去"修"一个本来正确的模板。
        api_id: props.modelValue?.api_id ?? null,
      }, { silent: true, signal: abort.signal }),
      // 校验也必须知道响应格式：`$if/$switch/$set/$raw` 只在
      // JSON 渲染里生效，XML/HTML/文本走字符串插值会把指令键原样输出。
      // 不传 format 时后端保持旧行为（只看模板形态），于是编辑器全绿、真跑
      // 才暴露 —— 与 preview 共用同一个 `effectiveIsJson`/`responseFormat` 事实源。
      validateTemplate(
        {
          template: tpl,
          mode: 'auto',
          format: responseFormat.value,
          is_json: effectiveIsJson.value,
          response_headers: (form.response_headers || {}) as Record<string, unknown>,
        },
        { silent: true, signal: abort.signal },
      ),
    ])

    const previewData =
      previewRes.status === 'fulfilled'
        ? previewRes.value.data
        : abort.signal.aborted
          // 被我们自己 abort：不是错误，别把"preview failed"画成一条红线。
          //
          // ⚠️ 这里**不能**沿用旧的 `preview.value`：
          // 用户打字中途的预览几乎必然是失败态，于是上一轮的 `previewData.error`
          // 会被原样交给 `syncCombinedMarkers`。而 `issues.value = validateIssues`
          // 是**整体替换**（带行号的 validate marker 会正确清掉），唯独这条
          // **无行号**的 preview 红线没人清 —— 用户已修好模板，只要不再打字，
          // 那条"变量未定义 x"就一直钉在编辑器里。
          // 清成"没有错误、也没有新输出"的中性态，等下一轮真实结果来覆盖。
          // ok=false 且 error=null：预览区走"预览加载中…"分支，
          // 而不是假装这一轮成功、给一个空输出。
          ? { ok: false, mode: 'auto', error: null }
          : ({ ok: false, mode: 'auto', error: previewRejectError(previewRes.reason) } as PreviewResult)
    // N3（D3 的残留）：`abort` 只中和了 preview 结果，
    // 而 `Promise.allSettled` 要**两个都 settle** 才返回 —— validate 通常几十毫秒就
    // fulfilled，preview 慢（渲染子进程 0.2~1.5s）。用户清空模板 → 空分支同步 abort+清空
    // → 迟到的这里仍把**旧模板的 validate issues** 写回 `issues` 并画回红线，
    // 再经 `lastMarkers` 被 @opened 重放。所以这里必须先看 abort 信号。
    if (abort.signal.aborted) {
      if (seq === previewSeq) {
        issues.value = []
        lastMarkers.value = []
        suppressedParseCount.value = 0
        applyMarkersToEditors()
      }
      return
    }
    preview.value = previewData

    const validateIssues =
      validateRes.status === 'fulfilled' ? validateRes.value.data.issues : []
    // 把后台校验问题写到右下角问题列表（与点"校验"按钮一致）
    issues.value = validateIssues

    if (
      seq === previewSeq
      && previewData.ok === true
      && capturedProjectId
      && capturedApiId
      && capturedExampleId
    ) {
      sharedPreviewCache.set(
        capturedCacheKey,
        { preview: previewData, issues: validateIssues },
        {
          projectId: capturedProjectId,
          apiId: capturedApiId,
          exampleId: capturedExampleId,
        },
      )
    }

    syncCombinedMarkers(previewData, validateIssues, tpl)
  } catch {
    preview.value = {
      ok: false,
      mode: 'auto',
      error: { code: 'request_failed', message: t('exampleEditor.previewApiFailed') },
    }
  } finally {
    // 在途计数递减（N6-4）：无论成功/失败/提前 return 都要减
    previewInFlight.value = Math.max(0, previewInFlight.value - 1)
  }
}

/**
 * 把 validate + preview 错误合并成 monaco markers。
 *
 * 显示与否交给 `utils/previewMarkers.filterMarkersForDisplay`（纯函数、有单测）。
 *
 * 合并策略：
 *   - validate 的每条 issue 单独一条 marker
 *   - 如果 preview 也失败：再加一条 preview 错误 marker（多半是表达式/
 *     渲染期错误，validate 抓不到）
 *   - 完全干净时清空，避免上一轮的红线残留
 */
function syncCombinedMarkers(
  previewData: PreviewResult | null,
  validateIssues: ValidateIssue[],
  previewedTpl: string,
) {
  if (!editorRef.value) return
  // 统一一个本地形状，line/column 全部允许 undefined；TemplateEditor.setMarkers
  // 内部会再做默认值处理。
  type LocalMarker = {
    severity: 'warning' | 'error'
    message: string
    code?: string
    line?: number
    column?: number
    endLine?: number
    endColumn?: number
  }
  const markers: LocalMarker[] = validateIssues.map((i) => ({
    severity: i.level === 'warning' ? 'warning' : 'error',
    message: (i.line ? t('exampleEditor.lineNo', { n: i.line }) + ' ' : '') + validateIssueText(i) + (i.path ? `  @ ${i.path}` : ''),
    line: i.line ?? undefined,
    column: i.column ?? undefined,
    endLine: i.end_line ?? undefined,
    endColumn: i.end_column ?? undefined,
    code: i.code,
  }))

  if (previewData && !previewData.ok && previewData.error) {
    const e = previewData.error
    const dup = markers.some(
      (m) => m.code === e.code && m.message.includes(templateErrorText(e)),
    )
    if (!dup) {
      markers.push({
        severity: 'error',
        message: templateErrorText(e) + (e.path ? `  @ ${e.path}` : ''),
        code: e.code,
      })
    }
  }

  // 预览成功 = 模板**确实能渲染**。此时把 error 级 marker 全部丢掉，只留 warning。
  //
  // 典型场景：`"EBELN": 410${random_float(0,1,4)}004306`
  // 把 `${...}` 写在引号外 —— 原始文本不是合法 JSON，validate 报 JSON 语法错，
  // 但渲染后是合法数字，预览完全成功。这种"红线"只会误导用户去改一个没问题的模板。
  // 预览失败时仍然全部展示（那才是真有问题）。
  // 显示哪些 marker 由纯函数决定（可单测，见 utils/previewMarkers.ts）：
  // 只抑制「模板文本不是合法 JSON」且「渲染结果本身是合法 JSON」的误报；
  // `orphan_branch_key` / `set_not_first` / `sibling_key_dropped` 这类
  // 引擎静默丢键的 error 永远保留（preview 看不到它们，validate 才有）。
  const visible = filterMarkersForDisplay(
    markers,
    { ok: previewData?.ok, mode: previewData?.mode, output: previewData?.output },
    responseFormat.value,
  )

  // asset 格式：引用语法合法但**资源不存在**时，真跑会 500（invalid_asset_body），
  // 而 preview 只做语法解析 → 绿。前端已经查过资源（referencedAsset），据此补一条红线
  // ⚠️ 抑制计数必须在 push **之前**算：push 会改变 visible.length，
  // 算在后面会让「被抑制的 parse 错」计数偏小（甚至为 0），琥珀提示就不出现了。
  const suppressedCount = markers.length - visible.length
  if (isBinaryFormat.value && refState.value === 'ready' && !referencedAsset.value) {
    visible.push({
      severity: 'error',
      message: t('exampleEditor.assetMissingMarker'),
      code: 'invalid_asset_body',
    } as MarkerForEditor)
  }
  lastMarkers.value = visible as MarkerForEditor[]
  suppressedParseCount.value = suppressedCount
  applyMarkersToEditors()
  // 在途时点过保存 → 现在结果到了，补一次告警（否则这次保存的"仍有错误"提示永不出现）
  if (pendingSaveTpl.value !== null && pendingSaveTpl.value === previewedTpl) {
    pendingSaveTpl.value = null
    const errCount = visible.filter((m) => m.severity === 'error').length
    if (errCount > 0) {
      ElMessage.warning({
        message: t('exampleEditor.savedWithErrors', { n: errCount }),
        duration: 5000,
      })
    }
  }
}

/** 把 `lastMarkers` 下发给卡内 + 放大弹窗两个编辑器（弹窗实例可能还没建） */
function applyMarkersToEditors() {
  const list = lastMarkers.value
  for (const ed of [editorRef.value, expandEditorRef.value]) {
    if (!ed) continue
    if (list.length === 0) ed.clearMarkers()
    else ed.setMarkers(list)
  }
}

async function onSave(opts: { silent?: boolean; source?: 'manual' | 'ai_apply' } = {}) {
  if (props.readonly) {
    ElMessage.warning(t('exampleEditor.readonlyMember'))
    return
  }
  if (currentProtocol.value === 'websocket') {
    const wsErrKey = validateWsRules(form.ws_rules)
    if (wsErrKey) {
      ElMessage.warning(t(wsErrKey))
      return
    }
  }
  saving.value = true
  try {
    // 保存前自动格式化（静默）：JSON 美化缩进；含 ${} 模板表达式
    // 无法标准解析时保持原文，不阻断保存
    // P3-4/P2-1：只在用户真的改过正文时格式化。存量 >1MB 或
    // 600KB~1MB 的紧凑 JSON 若被“保存前美化”改动，后端会把用户没改过的
    // 大模板判成“改大了”而 400；未改正文时整表单原样回传，改个名字仍能保存。
    // 用户真编辑了正文则照常格式化/提交，由后端给出明确的上限错误。
    if ((form.response_body || '') !== loadedBody) {
      onFormatBody({ silent: true })
    }
    const payload = toRaw(form)
    // ⚠️ 快照必须在 `await` **之前**取：保存请求在途时
    // 用户仍可继续编辑（saving 不锁编辑器），`await` 之后读 `form` 拿到的是
    // **未保存的新文本** → 落地时版本比对会把告警指向错误版本，且不能整行覆写新编辑。
    const targetExampleId = payload.id
    const targetApiId = payload.api_id ?? (form as any).api_id
    if (!props.projectId || !targetApiId) return
    const snapBeforeSave = snapshotOf(payload)
    const savedTplSnapshot = form.response_body || ''
    const resp = await updateExample(props.projectId, targetApiId, targetExampleId, payload, opts.source, latestVersion.value)
    const data = resp.data
    invalidatePreviewCacheForExample(data.id)
    if (form.id !== targetExampleId || (form as any).api_id !== targetApiId) {
      if (!opts.silent) {
        ElMessage.success(t('exampleEditor.tplSaved', { name: data.name || '' }))
      }
      emit('saved', data)
      return
    }
    const etag = String(resp.headers?.etag || '').replace(/"/g, '')
    if (etag && Number.isFinite(Number(etag))) {
      latestVersion.value = Number(etag)
      latestVersionForId = payload.id
    }
    // silent：被「保存并试一试/填入并保存」等复合动作复用时不弹本提示，
    // 由调用方弹一个带完整语义的提示
    if (!opts.silent) {
      ElMessage.success(t('exampleEditor.tplSaved', { name: form.name || '' }))
      // Q2：保存**不拦**坏模板（允许存草稿是刻意的），但至少要提醒
      const errCount = lastMarkers.value.filter((m) => m.severity === 'error').length
      if (previewTimer || previewInFlight.value > 0) {
        // 结果还没回来：不要用陈旧计数（粘贴后立刻保存是常见路径）
        pendingSaveTpl.value = savedTplSnapshot
        ElMessage.info({ message: t('exampleEditor.checkingLatest'), duration: 3000 })
      } else if (errCount > 0) {
        ElMessage.warning({
          message: t('exampleEditor.savedStillErrors', { n: errCount }),
          duration: 5000,
        })
      }
    }
    const editedWhileSaving = snapshotOf(toRaw(form)) !== snapBeforeSave
    loadedBody = data.response_body || ''
    if (!editedWhileSaving) {
      // 先把服务器返回值合入 form，再用 form 当前状态做 snapshot，
      // 保证 snapshot 的属性顺序与 form 一致，避免对比误判为有修改
      Object.assign(form, data)
      form.sse_events = Array.isArray(data.sse_events) ? data.sse_events.map((e) => ({ ...e })) : null
      form.ws_rules = data.ws_rules ? JSON.parse(JSON.stringify(data.ws_rules)) : null
      savedSnapshot = snapshotOf(toRaw(form))
      // 保存成功：用户已确认落库，草稿使命完成。清空避免下次切换时旧草稿复活。
      draftByFormat.value = {}
    } else {
      // 保存请求在途期间用户已继续编辑：保留当前输入，禁止 emit('saved') 回流经 modelValue watcher 覆写 form。
      skipNextModelSyncForId = data.id
      const baseForSnapshot = { ...toRaw(form), ...data }
      if ((data as any).asset_delivery === undefined) {
        (baseForSnapshot as any).asset_delivery = null
      }
      savedSnapshot = snapshotOf(baseForSnapshot as ApiExample)
    }
    invalidatePreviewCacheForExample(data.id)
    emit('saved', data)
  } finally {
    saving.value = false
  }
}

/**
 * M14：用上方「模拟请求上下文」里的 headers + query 做一次命中测试。
 *
 * 关键判断：
 * - 用 saved 后的 example id 调后端（exampleId）；如果当前有未保存修改，
 *   后端拿到的还是上次保存的 match_headers/match_query，结果可能与
 *   屏幕上正在编辑的不一致 —— 给用户一个温和提示，让他先保存
 * - 把 requestCtx 里复杂结构（path_params/body）有意忽略：本接口只看
 *   header/query 是否被满足，避免把 UI 上的杂项数据传过去引发误解
 */
/**
 * 切换延迟策略时补齐字段默认：
 *   - none          清空 min/max
 *   - fixed         缺失时给 0
 *   - random_range  缺失时给 0/1000
 * 同步把 response_delay 维持成 delay_min（fixed）或 0（其它），让兼容字段
 * 在后端也保持一份合理值。
 */
function onDelayStrategyChange(v: string) {
  switch (v) {
    case 'none':
      form.delay_min = null
      form.delay_max = null
      form.response_delay = 0
      break
    case 'fixed':
      if (form.delay_min == null) form.delay_min = 0
      form.delay_max = form.delay_min
      form.response_delay = form.delay_min || 0
      break
    case 'random_range':
      if (form.delay_min == null) form.delay_min = 0
      if (!form.delay_max) form.delay_max = 1000
      form.response_delay = 0
      break
  }
}

/** 「弱网典型值」快捷：填入业界常用的 800~3000ms 移动弱网仿真 */
function applyWeakNetworkPreset() {
  form.delay_min = 800
  form.delay_max = 3000
}

function onInsertSnippet(snippet: string) {
  // 如果编辑器已经初始化，把片段插到光标处；否则降级到追加末尾。
  if (editorRef.value) {
    editorRef.value.insert(snippet)
  } else {
    form.response_body = (form.response_body || '') + snippet
  }
  schedulePreview(0)
}

/**
 * 函数库抽屉关闭后把焦点交还给响应体模板编辑器，用户不点鼠标就能接着敲模板。
 *
 * 为什么等 closed 事件、且要调两次 focus：
 *  - 抽屉可见性一 false，element-plus 的 focus-trap 立刻 stopTrap()，把焦点
 *    tryFocus 回"打开抽屉的那个按钮"（实测点击后 ~50ms 就发生）；
 *  - closed 是关闭动画结束后才发，晚于上面那次抢焦点，所以能覆盖它；
 *  - 但 monaco 在"抽屉刚隐藏"这一帧的 focus() 可能不生效（编辑器可见性判定
 *    滞后一帧），实测同步调完 activeElement 还停在按钮上，下一帧再调才落稳。
 * 稳定态下 editor.focus() 是同步生效的，多这一次调用不花钱，只买保险。
 */
function focusTplEditor() {
  editorRef.value?.focus()
  nextTick(() => editorRef.value?.focus())
}

function currentPreviewCacheKey(): string {
  return buildPreviewCacheKey({
    projectId: props.projectId || '',
    apiId: form.api_id || props.modelValue?.api_id || '',
    exampleId: form.id || props.modelValue?.id || '',
    format: responseFormat.value,
    responseBody: form.response_body || '',
    responseHeaders: form.response_headers as Record<string, unknown> | null,
  })
}

function hydratePreviewFromCache(): boolean {
  const hit = sharedPreviewCache.get(currentPreviewCacheKey())
  if (hit) {
    preview.value = hit.preview
    issues.value = hit.issues
    return true
  }
  preview.value = null
  issues.value = []
  return false
}

// 第一次进编辑器：先尝试命中内存预览缓存（秒开），同时不依赖 request 上下文时 0ms 并发复验；依赖时留短窗口给 last-request 接管
syncFormatFromHeaders()
applySmartPreviewDefaults()
hydratePreviewFromCache()
schedulePreview(
  templateNeedsRequestContext(
    form.response_body,
    form.response_headers as Record<string, unknown> | null,
  ) ? 400 : 0,
)

let skipNextModelSyncForId: string | null = null
const templateModelKey = computed(() => `p:${props.projectId || ''}:ex:${props.modelValue?.id ?? 'new'}`)

// 父组件切换 example 时重置本组件状态
watch(
  () => props.modelValue,
  (next, prev) => {
    // 飞行期在途编辑刚触发的 emit('saved') 回流：只对齐服务端基准快照，绝不覆写正在编辑的 form。
    if (skipNextModelSyncForId !== null && next.id === skipNextModelSyncForId) {
      skipNextModelSyncForId = null
      loadedBody = next.response_body || ''
      const baseForSnapshot = { ...toRaw(form), ...next }
      if ((next as any).asset_delivery === undefined) {
        (baseForSnapshot as any).asset_delivery = null
      }
      savedSnapshot = snapshotOf(baseForSnapshot as ApiExample)
      return
    }
    skipNextModelSyncForId = null
    Object.assign(form, next)
    form.sse_events = Array.isArray(next.sse_events) ? next.sse_events.map((e) => ({ ...e })) : null
    form.ws_rules = next.ws_rules ? JSON.parse(JSON.stringify(next.ws_rules)) : null
    loadedBody = next.response_body || ''
    // 反推 responseFormat：切到另一条模板时映射不到显式格式须复位为 'json'，防上一条 asset/xml 格式泄漏
    syncFormatFromHeaders(next.id !== prev?.id)
    hydratePreviewFromCache()
    schedulePreview(0)
    // modelValue 变化时同步路由匹配条件
    initMatchConditions()
    // 切换 example 时清空所有格式草稿与待应用候选：它们属于上一条 example 的
    // 编辑上下文，带过来会让新 example「继承」一份与它无关的正文。
    //
    // ⚠️ **只有 id 真的变了才清**（评审 Important）：本 watcher 监听的是 prop 的
    // 对象身份，而「设为默认」等操作会把 examples 数组整体替换成新对象 —— 当前
    // example 即使没被改动也会换成一个新对象，id 不变。只按对象身份清，用户正在
    // 编辑的草稿就会在一次与他无关的元数据刷新里无声消失。
    // 真实切换 example 时父组件另有 `:key` 重挂载，不依赖这里兜底。
    if (next.id !== prev?.id) {
      draftByFormat.value = {}
    }
    if (next.id !== prev?.id) {
      previewAbort?.abort()
      previewAbort = null
      lastMarkers.value = []
      suppressedParseCount.value = 0
      pendingSaveTpl.value = null
      applyMarkersToEditors()
      previewZoomed.value = false
      previewFullscreen.value = false
      assetOpenTabUrl.value = ''
      expandVisible.value = false
      diffVisible.value = false
      commentsVisible.value = false
      versionsVisible.value = false
      assetPickerVisible.value = false
      functionVisible.value = false
      tryVisible.value = false
      comments.value = []
      commentsLoading.value = false
      commentDraft.value = ''
      clearCommentImages()
      closeCommentPreview()
      versions.value = []
      versionsLoading.value = false
      versionDetail.value = null
      diffLoading.value = false
      diffRows.value = []
      if (aiCompareVisible.value) resolveAiCompare(false)
      activeTop.value = 'resp'
      activeResp.value = 'b'
      ctxUserTouched.value = false
      if (next.api_id === prev?.api_id) {
        if (lastCallCtx.value) applyLastCallContext(lastCallCtx.value)
        else resetRequestCtxToApi()
      } else {
        stepTestSeq += 1
        stepTestResults.value = { pre: [], post: [] }
        testingStepIdx.value = { pre: null, post: null }
        bankVisible.value = false
        bankOpDialogVisible.value = false
        bankOpEditing.value = null
        lastCallCtx.value = null
        lastCallLoadFailed.value = false
        resetRequestCtxToApi()
      }
      registerExamplePage()
    }
    // ⚠️ `Object.assign` **不会删除**目标上多出来的键：从一条 asset 模板
    // （asset_delivery='inline'）切到一条 JSON 模板（后端没这个键 → undefined），
    // 赋值覆盖不了「目标上原本就有」的值，于是上一条模板的覆盖会**跟着走**，
    // 保存时写进一条与资源无关的模板。缺键一律显式归位成 null（= 继承）。
    if ((next as any).asset_delivery === undefined) {
      (form as any).asset_delivery = null
    }
    normalizeDelayFields(form)
    if (currentProtocol.value === 'websocket') form.status_code = 101
    if (next.id !== prev?.id) applySmartPreviewDefaults()
    // 所有 form 修改完成后再取 snapshot，作为新的干净基线
    savedSnapshot = snapshotOf(toRaw(form))
  },
)

/**
 * 全局快捷键：⌘/Ctrl+S 触发保存。
 *
 * - 仅在编辑器挂载期间生效；卸载时移除监听，避免离开后还拦截浏览器原生
 *   "保存网页"
 * - 即使不 dirty 也会阻断浏览器默认行为：在 mock 平台里"保存网页"几乎
 *   没有意义，拦掉更好
 */
function onKeyDown(e: KeyboardEvent) {
  // Esc 关掉「实时预览（放大）」浮层：与「放大编辑」el-dialog 的 Esc 语义对齐。
  // ① 只在浮层开着时吃这次按键；② 有 Element Plus 弹层**压在浮层上面**时礼让给它
  // ③ 不 preventDefault，别处想收 Esc 照收。
  if (e.key === 'Escape' && previewZoomed.value && !elDialogLayerAbovePreview()) {
    previewZoomed.value = false
    return
  }
  const isSave = (e.metaKey || e.ctrlKey) && (e.key === 's' || e.key === 'S')
  if (!isSave) return
  e.preventDefault()
  if (!saving.value && hasUnsavedChanges()) onSave()
}

/**
 * 离开页面（关闭/刷新/导航）时若有未保存修改，触发浏览器原生确认弹窗。
 * 注意浏览器只看 returnValue 是否被设置，不会展示自定义文案。
 */
function onBeforeUnload(e: BeforeUnloadEvent) {
  if (!loadStoredToken()) return
  if (hasUnsavedChanges()) {
    e.preventDefault()
    e.returnValue = ''
  }
}

onMounted(() => {
  window.addEventListener('keydown', onKeyDown)
  window.addEventListener('beforeunload', onBeforeUnload)
  registerExamplePage()
  void refreshSampleVars()
  // 先取该接口最近一次调用，预览用它回显（拿到前预览显示「加载中」）。
  void loadLastCallContext()
  // 首次挂载：根据已有 Content-Type 反推格式 tab
  syncFormatFromHeaders()
  // 换行记忆态下发（monaco 未就绪时 TemplateEditor 侧排队，挂载后补下发）
  applyWrap()
})
// 同一实例内切接口（父组件未按 example id 重挂载时）：重新拉最近一次调用，
// 并清掉「用户已接管」标记，让新接口的回显生效。
watch([() => props.modelValue?.api_id, () => props.projectId], () => {
  ctxUserTouched.value = false
  void loadLastCallContext(true)
})
// 名称/方法/路径/只读态变化时按同一实体 id 重注册，bridge 会复用首次 token。
watch([
  () => props.modelValue?.name,
  () => props.apiMethod,
  () => props.apiPath,
  () => props.readonly,
], registerExamplePage)
// 名单 / 当前接口 id 变化时重拉两个命名空间的真值；代际号丢弃迟到响应。
watch([
  captureVarNames,
  globalCaptureVarNames,
  () => props.modelValue?.api_id,
  () => props.projectId,
], () => { void refreshSampleVars() })
// 响应头中修改或停用 Content-Type 引起有效 JSON 判定变化时，立即刷新预览与校验标记。
// 必须声明在 responseFormat 与首次 syncFormatFromHeaders() 之后，避免 setup 阶段同步求值触发 TDZ。
watch(effectiveIsJson, (next, prev) => {
  if (next !== prev) schedulePreview(0)
})
onBeforeUnmount(() => {
  // 作废在途的「最近一次调用」请求：卸载后不再改状态、不再触发预览。
  lastCallSeq += 1
  unregisterPage?.()
  unregisterPage = null
  window.removeEventListener('keydown', onKeyDown)
  window.removeEventListener('beforeunload', onBeforeUnload)
  // AI 覆盖确认弹窗还开着就卸载（切路由/关外层抽屉）时，el-dialog 随组件树
  // 一起销毁，close 不触发 → 存起来的 resolve 永不调用 →
  // await confirmAiApply(...) 永久挂起：不保存、不报错、无任何提示。
  // 卸载时按「用户没确认」收口，调用方走取消分支。
  if (aiCompareResolve) {
    aiCompareResolve(false)
    aiCompareResolve = null
  }
})

// 通过 defineExpose 把 hasUnsavedChanges / onSave / saving 暴露给父组件，
 // 父组件的「保存」按钮与离开确认统一调用按需对比
// fetchLatestVersion + setLatestVersion：AI 应用后父组件替换了 modelValue 但
// id 不变，watcher 不会重跑。父组件先取版本、再取内容，内容成功后才落版本，
// 避免「新版本 + 旧内容」以新 If-Match 保存成功。
defineExpose({
  hasUnsavedChanges,
  onSave,
  saving,
  openTry: onOpenTry,
  fetchLatestVersion,
  setLatestVersion,
})
useAssistantOverlay(() => previewZoomed.value, 'preview-zoom')
useAssistantOverlay(() => expandVisible.value || diffVisible.value || commentsVisible.value || versionsVisible.value || aiCompareVisible.value, 'example-dialog')
</script>

<style scoped>
.example-editor {
  flex: 1;
  display: flex;
  flex-direction: column;
  min-height: 0;
}

.ee-meta {
  /*
   * 与左栏 .sl-head（响应模板标题栏）共用高度：两栏第一条横线必须落在同一 y
   * ad-top-row-h 由 ApiDetailView 的 .ad-body 提供；本组件单独使用的场景
   * （抽屉等）走 43px 兜底。border-box 是必需的：没有全局 border-box 时
   * content-box 的 min-height 不含 padding/border，两侧会各算各的。
   */
  box-sizing: border-box;
  min-height: var(--ad-top-row-h, 43px);
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  row-gap: 8px;
  column-gap: 12px;
  padding: 6px 12px;
  border-bottom: 1px solid var(--mp-color-border-light);
  overflow: hidden;
  /* 容器查询基准：数字框宽度按**编辑器实际宽度**降级，
     而不是按视口——工作台目录栏可拖宽，1280 视口下编辑区也能只剩 364px。 */
  container-type: inline-size;
}

/*
 * 顶部字段行（方案 A）：只留 Name 一个外置 label。
 * 740px 编辑器宽度下，三个 label + Random 延迟控件放不进一行，
 * 延迟整组会被换到第二行、两行各空一半。去掉 Status/Delay 的可见
 * label 后，名称输入吃掉剩余宽度，语义由 aria-label/title 承担。
 * 间距统一由 gap 控制：inline form 的 el-form-item 自带 margin-right，
 * 不归零就会和 gap 叠加（实测 40/28px 交替的根因见 theme.css 同款注释）。
 */
.meta-form :deep(.el-form-item) { margin-bottom: 0; margin-right: 0; flex-shrink: 0; }
.meta-form :deep(.meta-item-name) { flex: 1 1 120px; min-width: 110px; }
/* 延迟项允许收缩到容器宽度：inherent 宽约 367px，1280 视口的 meta 内容宽
   只有 340px，不让它收缩就整组溢出（overflow:hidden 裁掉右侧预设图标）。 */
.meta-form :deep(.meta-item-delay) { flex: 0 1 auto; min-width: 0; max-width: 100%; }
.delay-row { max-width: 100%; }
.meta-name-input { width: 100%; }
/* 状态码固定窄框：只放 200/404 这类三位值。 */
.meta-form :deep(.meta-status-input) { width: 72px; }
/* 窄视口（≤900px）仍让名称独占一行：此时整个工作台已很挤，
   与字段宽度无关，优先保证名称可读。 */
@media (max-width: 900px) {
  .meta-form :deep(.meta-item-name) { flex: 1 1 100%; min-width: 0; max-width: none; }
}
/* 窄分栏兜底：只允许整项换到第二行（延迟整坨一起下去），行与行左对齐、垂直居中 */
.meta-form { display: flex; align-items: center; align-content: flex-start; flex-wrap: wrap; row-gap: 8px; column-gap: 10px; flex: 1; min-width: 0; }

.ee-body {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  /* 高度链的起点：ee-left 作为 flex 项拿到**确定高度**，卡片才能按可用空间
     收缩/撑满；否则 el-tabs 的 height:100% 无处可依（auto 父级），
     卡片只能由内容撑高 → 底部溢出被裁（1920×1080 窗口化实测）。 */
  display: flex;
  flex-direction: column;
}

.ee-left {
  /* 不收缩：窗口过矮时让内容把 .ee-body 撑出滚动，而不是把卡片压到
     `.el-tabs__content` 的 overflow:hidden 下面裁掉（1280×640 实测裁 54px、
     1280×560 裁 134px，且整页不再有滚动入口）。 */
  flex: 1 0 auto;
  min-height: 0;
  padding: 12px 16px 24px;
  display: flex;
  flex-direction: column;
}

.ee-right { border-left: 1px solid var(--mp-color-border-light); }

/* 两层页签：顶层 el-tabs + 页内 segmented 子切换。
 * 子切换用 v-show 显隐（非 v-if），Monaco / KvEditor 实例常驻不重建；
 * el-tab-pane 开 lazy，未进过的页签不初始化 Monaco。 */
.ee-tabs { padding: 0 4px; }
.ee-tabs :deep(.el-tabs__header) { margin-bottom: 10px; }
/* 与卡片标题（13px）对齐：顶层页签默认 14px 在本卡偏大 */
.ee-tabs :deep(.el-tabs__item) { font-size: 13px; }
.ee-sub-tabs {
  display: flex;
  gap: 2px;
  align-items: flex-end;
  border-bottom: 1px solid var(--el-border-color-lighter);
  margin-bottom: 10px;
}
.ee-sub-tab {
  border: 0;
  border-bottom: 2px solid transparent;
  background: none;
  cursor: pointer;
  font: inherit;
  font-size: 13px;
  font-weight: 600;
  color: var(--mp-color-text-regular);
  padding: 6px 12px;
  border-radius: 6px 6px 0 0;
  display: inline-flex;
  align-items: center;
  gap: 0;
}
.ee-sub-tab:hover { color: var(--mp-color-text-primary); background-color: var(--mp-color-bg-soft); }
/* 选中下划线只覆盖 label 文字宽，与菜单 el-tabs 的 active-bar 同口径。
   不能按按钮宽度画线：有计数时按钮宽还含徽标（20px + gap 6px），线会拖出尾巴。
   下划线挂 label 的 ::after，bottom 负值把线压到按钮 border box 底部（6px padding + 2px 边框）。 */
.ee-sub-tab-label { display: inline-flex; align-items: center; align-self: stretch; position: relative; }
.ee-sub-tab.is-on {
  color: var(--mp-color-primary, #2563eb);
  border-bottom-color: transparent;
}
.ee-sub-tab.is-on .ee-sub-tab-label::after {
  content: '';
  position: absolute;
  left: 0;
  right: 0;
  bottom: -8px;
  height: 2px;
  border-radius: 1px;
  background-color: var(--mp-color-primary);
}
/* 顶层 el-tabs 的 label 插槽：文字 + 胶囊徽标同一行居中 */
.ee-top-tab-label { display: inline-flex; align-items: center; align-self: stretch; }
.ee-top-tab-text { display: inline-flex; align-items: center; align-self: stretch; position: relative; }
/* 顶层选中线只覆盖文字（与子页签/菜单同口径），不包含胶囊徽标。
   label/text 都 align-self:stretch 撑满 item 内容盒，线 bottom:0 即贴 item 底边。 */
.ee-tabs .el-tabs__item.is-active .ee-top-tab-text::after {
  content: '';
  position: absolute;
  left: 0;
  right: 0;
  bottom: 0;
  height: 2px;
  border-radius: 1px;
  background: var(--code-tok-key);
}
/* 计数徽标：固定宽高；无计数时零宽不占位，文字在按钮底块里居中 */
.ee-cnt {
  min-width: 20px;
  max-width: 48px;
  height: 17px;
  box-sizing: border-box;
  display: inline-grid;
  place-items: center;
  padding: 0 5px;
  margin-left: 6px;
  font-size: 11px;
  font-weight: 600;
  color: var(--mp-color-text-secondary);
  background: var(--mp-color-bg-soft);
  border: 1px solid var(--mp-color-border);
  border-radius: 999px;
  line-height: 1;
  /* 勾选/取消时宽度平滑展开/收起，tab 名不瞬移 */
  transition: max-width .16s ease, min-width .16s ease, padding .16s ease,
              margin-left .16s ease, border-width .16s ease, opacity .12s ease;
}
.ee-sub-tab.is-on .ee-cnt {
  color: var(--mp-color-primary, #2563eb);
  background: var(--mp-color-primary-soft);
  border-color: var(--el-color-primary-light-7);
}
.ee-cnt.is-blank {
  max-width: 0;
  min-width: 0;
  padding: 0;
  border-width: 0;
  margin-left: 0;
  opacity: 0;
  overflow: hidden;
}
/* 卡头部内的「响应头 / 响应体」页签 ---- */
.ee-sub-tabs--in-card {
  border-bottom: 0;
  margin-bottom: 0;
}
.ee-sub-tabs--in-card .ee-sub-tab { color: var(--code-text-secondary); }
.ee-sub-tabs--in-card .ee-sub-tab:hover { color: var(--code-text-hover); background-color: var(--code-bg-hover); }
.ee-sub-tabs--in-card .ee-sub-tab.is-on {
  color: var(--code-tok-key);
  border-bottom-color: transparent;
}
.ee-sub-tabs--in-card .ee-sub-tab.is-on .ee-sub-tab-label::after {
  content: '';
  position: absolute;
  left: 0;
  right: 0;
  bottom: -8px;
  height: 2px;
  border-radius: 1px;
  background: var(--code-tok-key);
}
.ee-sub-tabs--in-card .ee-cnt { color: var(--code-text-secondary); background: var(--code-bg-chip); border-color: var(--code-border-strong); }
.ee-sub-tabs--in-card .ee-sub-tab.is-on .ee-cnt {
  color: var(--code-tok-key);
  background: var(--code-bg-selected);
  border-color: var(--code-border-selected);
}
/* 卡内标题（响应头）：深色卡上要浅字。
   用复合选择器提高特异性 —— 只写 .ee-card-title--in-card 与 .ee-card-title 同级，
   而后者在样式表里更靠后，会把它盖回去（实测标题仍是 var(--mp-color-text-primary)，深底上看不见）。 */
.ee-card-title.ee-card-title--in-card { color: var(--code-text-strong); margin-bottom: 8px; }
.ee-card-title.ee-card-title--in-card .ee-card-hint { color: var(--code-text-secondary); }
/* 响应头面板现在在深色卡内，原来挂在 .ee-card-dark 下的深色口径要跟过来 */
#ee-resp-pane-h {
  --el-fill-color-blank: var(--code-bg-soft);
  --el-input-bg-color: var(--code-bg-soft);
  --el-input-border-color: var(--code-border);
  --el-input-text-color: var(--code-text);
  --el-input-placeholder-color: var(--code-placeholder);
  --el-text-color-regular: var(--code-text);
  --el-border-color: var(--code-border);
}
#ee-resp-pane-h :deep(.el-input__wrapper) {
  box-shadow: none !important;
  border: 1px solid var(--code-border);
  background: var(--code-bg-soft);
}
#ee-resp-pane-h :deep(.el-input__inner) { color: var(--code-text); }
/*
 * 让黑色卡片**跟着窗口撑满**。
 * 链路：.ee-body(flex:1) → .ee-left → .el-tabs → .el-tabs__content → .el-tab-pane → .code-card
 * 逐层给高度，卡片用 flex 列布局，编辑器吃剩余空间、预览固定在下。
 * min-height 兜底：窗口太矮时仍按 300 起步、由 .ee-body 滚动。
 * ⚠️ 这里必须是 flex 而不是 height:100%：.ee-left 有上下 padding，
 * 子项 100% 会连 padding 一起超出容器（1920×1080 窗口化下恒定溢出 16px 的根因）。
 */
.ee-left :deep(.el-tabs) {
  display: flex;
  flex-direction: column;
  flex: 1 1 auto;
  min-height: 0;
}
.ee-left :deep(.el-tabs__content) {
  flex: 1;
  min-height: 0;
}
.ee-left :deep(.el-tab-pane) {
  height: 100%;
  min-height: 0;
  /* pane 也做 flex 列：卡片才能以 flex 项身份吃满/收缩，而不是被内容撑高 */
  display: flex;
  flex-direction: column;
}
.ee-left :deep(.code-card) {
  height: 100%;
  display: flex;
  flex-direction: column;
}
.ee-left :deep(.code-card__editor) {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
}

/*
 * 实时预览放大：按钮在**标题行**（图标），内容在独立浮层里。
 * 原来按钮在内容区、跟着滚动看不见；浮层也没有标题栏，样式不像"预览"。
 */
.preview-modal {
  position: fixed;
  top: 4vh;
  bottom: 4vh;
  left: 50%;
  transform: translateX(-50%);
  width: 88%;
  box-sizing: border-box;
  z-index: 3000;
  display: flex;
  flex-direction: column;
  background: var(--mp-color-bg-card);
  border: 1px solid var(--mp-color-border);
  border-radius: 12px;
  box-shadow: 0 18px 48px rgba(0, 0, 0, 0.25);
  overflow: hidden;
}
/* 全屏预览：与资源预览的 el-dialog fullscreen 同档（铺满视口、去掉圆角） */
.preview-modal.is-fullscreen {
  top: 0;
  bottom: 0;
  left: 0;
  transform: none;
  width: 100%;
  height: 100%;
  border-radius: 0;
  border: 0;
}
.preview-modal__head {
  display: flex;
  align-items: center;
  gap: 6px;
  justify-content: space-between;
  padding: 10px 14px;
  border-bottom: 1px solid var(--mp-color-border-light);
  font-size: 13px;
  font-weight: 600;
  color: var(--mp-color-text-primary);
}
/* 数据来源图标贴右，紧挨关闭按钮（space-between 会把中间项分散到正中） */
.preview-modal__source {
  margin-left: auto;
}
.preview-modal__close {
  border: 0;
  background: none;
  color: var(--mp-color-text-secondary);
  cursor: pointer;
  display: inline-flex;
  /* 图标本身就是按钮的全部内容，所以必须给它一个**有形的**点击区：
     原来只写 padding:2px，图标一旦没解析出来（未 import）按钮就是 0 尺寸，
     连"这里有个看不见的按钮"都点不到。26px 与 el-dialog 的 ✕ 同量级。 */
  align-items: center;
  justify-content: center;
  width: 26px;
  height: 26px;
  padding: 0;
  border-radius: 6px;
  font-size: 16px;
  transition: background-color 0.15s, color 0.15s;
}
.preview-modal__close:hover { color: var(--mp-color-text-primary); background: var(--mp-color-bg-soft); }
.preview-modal__close:focus-visible { outline: 2px solid var(--mp-color-primary); outline-offset: 1px; }
.preview-modal__body {
  flex: 1;
  min-height: 0;
  /* 实测：浮层里曾有**两个都在滚**的容器 —— 这个 body(665/673) 和 */
  overflow: hidden;
  padding: 14px;
  display: flex;
  flex-direction: column;
}
/* 浮层里的预览内容铺满，不再受 120~240px 限高。
   ⚠️ BodyPreviewBox 的 max-height 是**内联 style**（:style="{ maxHeight }"），
   普通类选择器压不过它，必须 !important。 */
.preview-modal__body,
.preview-modal__body .preview-output {
  height: 100%;
}
.preview-modal__body .mp-body-box {
  /* 与下方同一条规则同形：正文只吃来源行之外的剩余高度。 */
  flex: 1 1 0;
  height: auto;
  min-height: 0;
  max-height: none !important;
}

/*
 * 让黑色卡片**跟着窗口撑满**。
 * 链路：.ee-body(flex:1) → .ee-left → .el-tabs → .el-tabs__content → .el-tab-pane → .code-card
 * 逐层给高度，卡片用 flex 列布局，编辑器吃剩余空间、预览固定在下。
 * min-height 兜底：窗口太矮时仍按 300 起步、由 .ee-body 滚动。
 * ⚠️ 这里必须是 flex 而不是 height:100%：.ee-left 有上下 padding，
 * 子项 100% 会连 padding 一起超出容器（1920×1080 窗口化下恒定溢出 16px 的根因）。
 */
.ee-left :deep(.el-tabs) {
  display: flex;
  flex-direction: column;
  flex: 1 1 auto;
  min-height: 0;
}
.ee-left :deep(.el-tabs__content) {
  flex: 1;
  min-height: 0;
}
.ee-left :deep(.el-tab-pane) {
  height: 100%;
  min-height: 0;
  /* pane 也做 flex 列：卡片才能以 flex 项身份吃满/收缩，而不是被内容撑高 */
  display: flex;
  flex-direction: column;
}
.state-row { padding: 4px 0; border-bottom: 1px dashed var(--el-border-color-lighter); }
.ee-left :deep(.code-card) {
  height: 100%;
  display: flex;
  flex-direction: column;
}
.ee-left :deep(.code-card__editor) {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
}

/* 实时预览放大：浮层铺开，不再受 120~240px 限高 */
.preview-output { position: relative; }
.preview-zoom {
  position: absolute;
  top: 2px;
  right: 4px;
  z-index: 3;
  font-size: 11px;
  line-height: 1;
  padding: 4px 8px;
  border-radius: 4px;
  border: 1px solid var(--code-border);
  background: var(--code-bg-soft);
  color: var(--code-text-secondary);
  cursor: pointer;
}
.preview-zoom:hover { color: var(--code-text-hover); border-color: var(--code-border-hover); }
.preview-output.is-zoomed {
  position: fixed;
  inset: 8vh 8vw;
  z-index: 3000;
  background: var(--code-bg);
  border: 1px solid var(--code-border);
  border-radius: 12px;
  padding: 16px;
  overflow: auto;
  box-shadow: 0 18px 48px rgba(0, 0, 0, 0.55);
}

/*
 * 前置/后置步骤两张卡高度统一。
 * 两页内容不一样（前置的说明有 3 行、后置 1 行），实测卡片 215 vs 195，
 * 切页签时高度会跳。给一个共同的最小高度，谁都不会比它矮。
 */
.ee-left :deep(.ad-steps-pane) { min-height: 260px; }

/*
 * 响应头与「匹配条件」视觉对齐
 * 表格 + 新增按钮装进**同一个圆角灰边容器**（匹配条件那边是 .ee-match-group），
 * 表头/边框/输入框文字色同一套口径。
 */
#ee-resp-pane-h :deep(.kv-editor) {
  border: 1px solid var(--code-border);
  border-radius: 8px;
  padding: 10px 12px 6px;
  background: var(--code-bg-soft);
}
#ee-resp-pane-h :deep(.kv-table) { background: transparent; }
#ee-resp-pane-h :deep(.kv-table th) {
  background: var(--code-bg-chip);
  color: var(--code-text-secondary);
  border-color: var(--code-border);
}
/* 「+ 新增」做成框内最后一行（与匹配条件同款）：无自身边框/圆角、等宽、居中，
   外框由 .kv-editor 统一提供，线条才连贯。 */
#ee-resp-pane-h :deep(.kv-editor > .el-button) {
  width: 100%;
  margin: 0;
  border: 0;
  border-radius: 0;
  /* 与匹配条件的「新增」同口径：表头同色 + 顶部分隔线 */
  background: var(--code-bg-chip);
  border-top: 1px solid var(--code-border);
  color: var(--code-text);
  display: flex;
  justify-content: center;
  align-items: center;
  gap: 4px;
  min-height: 32px;
}
#ee-resp-pane-h :deep(.kv-editor > .el-button:hover) {
  background: var(--code-bg-hover);
  color: var(--code-text);
}

#ee-resp-pane-h :deep(.kv-table),
#ee-resp-pane-h :deep(.kv-table th),
#ee-resp-pane-h :deep(.kv-table td) { border-color: var(--code-border); }
#ee-resp-pane-h :deep(.kv-table th) { background: var(--code-bg-chip); color: var(--code-text-secondary); }
#ee-resp-pane-h :deep(.kv-table tr.is-locked td) { background: var(--code-bg-disabled); }

/*
 * 响应头 / 响应体共用同一张卡，但两页内容高度差很多
 * （响应头只有几行表格、响应体是一整块编辑器）→ 切页签时卡片高度会跳。
 * ⚠️ 第 74/80 轮：卡片最小高度统一由文件末尾的 .code-card 规则负责（446px）；
 * 这里原来还留着一条 `min-height: 460px`，它一直被后面的共享 300px 规则覆盖
 * （同特异度后写胜出），从未生效，已删除以免成为第二个真源。
 */
.ee-left :deep(.code-card__editor) { min-height: 0; }

/* 「试一试」放在顶部字段行最右（.ee-meta 是 flex-wrap，auto 外边距即可靠右） */
.ee-meta-try { margin-left: auto; white-space: nowrap; }

/* 匹配条件卡标题区 */
.ee-card-head { margin-bottom: 10px; }
.ee-card-title-row {
  display: flex;
  align-items: center;
  gap: 10px;
}
.ee-card-title-row .ee-card-title-text {
  font-weight: 600;
  font-size: 13px;
  color: var(--code-text-strong);
  white-space: nowrap;
}
.ee-card-title-row .ee-mode-sel { flex: 0 0 auto; }
.ee-card-help-slot { margin-left: auto; display: inline-flex; align-items: center; }

/* 匹配条件卡内的警告（深底琥珀色）：精确匹配 + 路径含 {xx} 时提示 */
.ee-match-warn {
  margin: 0 0 10px;
  padding: 7px 10px;
  font-size: 12px;
  line-height: 1.6;
  color: var(--code-warn-text);
  background: var(--code-warn-bg);
  border: 1px solid var(--code-warn-border);
  border-radius: 6px;
}
.ee-match-warn code {
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  color: var(--code-warn-text-strong);
}

/* 匹配模式下拉（深色卡内，el-select 版本） */
.ee-mode-sel {
  width: 108px;
  flex: 0 0 auto;
}
.ee-mode-sel :deep(.el-select__wrapper) {
  box-shadow: none !important;
  border: 1px solid var(--code-border);
  background: var(--code-bg-soft);
  min-height: 26px;
  padding: 2px 8px;
}
.ee-mode-sel :deep(.el-select__selected-item) { color: var(--code-text); font-size: 12px; }
/* 响应体格式下拉（el-select 版本，深色卡内） */
.ee-dark-sel {
  width: 104px;
  flex: 0 0 auto;
}
.ee-dark-sel :deep(.el-select__wrapper) {
  box-shadow: none !important;
  border: 1px solid var(--code-border);
  background: var(--code-bg-soft);
  min-height: 28px;
}
.ee-dark-sel :deep(.el-select__selected-item) { color: var(--code-text); font-size: 12.5px; }
.ee-format-badge {
  display: inline-flex;
  align-items: center;
  height: 24px;
  padding: 0 9px;
  border: 1px solid var(--code-border);
  border-radius: var(--mp-radius-sm);
  background: var(--code-bg-chip);
  color: var(--code-text-secondary);
  font-size: 12px;
  font-weight: 500;
  line-height: 1;
  white-space: nowrap;
  user-select: none;
  box-sizing: border-box;
}
.ee-grpc-proto-hint {
  padding: 6px 12px;
  font-size: 12px;
  line-height: 1.5;
  border-bottom: 1px solid var(--code-border);
  color: var(--code-text-secondary);
  background: var(--code-bg-soft);
  box-sizing: border-box;
}

/* 旧的原生 select 口径（保留给其它地方用，不再用于这两处） */
.ee-dark-sel-native {
  background: var(--code-bg-soft);
  border: 1px solid var(--code-border);
  border-radius: 6px;
  color: var(--code-text);
  font: inherit;
  font-size: 12.5px;
  padding: 5px 26px 5px 10px;
  cursor: pointer;
  appearance: none;
  -webkit-appearance: none;
  background-image: var(--code-chevron);
  background-repeat: no-repeat;
  background-position: right 8px center;
}
.ee-dark-sel:hover:not(:disabled) { border-color: var(--code-border-hover); }
.ee-dark-sel:disabled { color: var(--code-text-secondary); cursor: default; }

.ee-sub-seg { margin-bottom: 10px; }
/* 子切换与 small 控件（输入框/按钮 12px）对齐，size=small 兜底之外再锁一行 */
.ee-sub-seg :deep(.el-segmented__item-label) { font-size: 12px; }
/* 分段外框圆角向系统输入框（8px）看齐：容器 8px，滑动指示与选项 6px */
.ee-sub-seg.el-segmented { border-radius: 8px; }
.ee-sub-seg :deep(.el-segmented__item-selected) { border-radius: 6px; }
.ee-sub-seg :deep(.el-segmented__item) { border-radius: 6px; }

/* tooltip 的触发包一层：element-plus 对 disabled 按钮不派发鼠标事件，
   不包就看不到禁用原因。inline-flex 让 span 本身不撑满整行。 */
.ee-code-action-wrap {
  display: inline-flex;
}

/* 资源待应用确认条：走系统浅色皮肤（主色浅底 + 1px 主色边框），
   不用自成一派的深色块。 */
.ee-pending-asset {
  display: flex;
  align-items: center;
  gap: 8px;
  margin: 8px 12px 0;
  padding: 8px 12px;
  border: 1px solid var(--el-color-primary-light-7);
  background: var(--el-color-primary-light-9);
  border-radius: var(--mp-radius-md);
  font-size: 12px;
}
.ee-pending-label { color: var(--mp-color-text-secondary); }
.ee-pending-value { font-weight: 500; color: var(--mp-color-text-primary); }
.ee-pending-id { color: var(--mp-color-text-placeholder); font-family: ui-monospace, monospace; }
.ee-pending-spacer { flex: 1; }

.tpl-toolbar-sep {
  display: inline-block;
  width: 1px;
  height: 16px;
  background: var(--mp-color-border);
  margin: 0 2px;
}

.tpl-area :deep(textarea) {
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 12.5px;
}

.tpl-monaco {
  /*
   * 改成跟视口联动 —— 固定 420/360 时，838 高的窗口里
   * 「编辑器 + 实时预览」会把整页撑到 1030，必须滚动；大屏又用不满。
   */
  /*
   * 编辑器**吃满卡片剩余高度**（卡片撑满一屏）。不再用 clamp(…vh) 定高，
   * 那样窗口变大编辑区不变、还会把整页撑出滚动条。
   */
  flex: 1;
  min-height: 200px;
  height: auto;
  margin-bottom: 8px;
  display: flex;
  /*
   * 窄面板下 Monaco/工具栏会把卡片撑宽 11px，导致溢出 →
   * 整块内容被挤得左移（实测 1100px 视口切到响应体，卡片左边界 916→905）。
   * 给这几层都补 min-width:0，允许收缩到容器宽度以内。
   */
  min-width: 0;
}
.ee-left :deep(.code-card),
.ee-left :deep(.code-card__editor),
.ee-left :deep(.code-card__header) {
  min-width: 0;
}
/*
 * 实时预览限高。
 * 实测 1510×838 下切到「响应体」时整块面板从 642 撑到 945（超视口 → 页面要滚动），
 * 而「响应头」只有 642 不用滚 —— 这就是"响应体时有问题"的来源。
 * 预览区给个上限、内部滚动，配合编辑器高度下调，让整卡装进一屏。
 */
.ee-left :deep(.code-card__preview-body) {
  max-height: clamp(120px, 14vh, 240px);
  overflow: auto;
}

/*
 * 卡头部是 `space-between + flex-wrap`，图标行放不下时会**换到第二行并靠左**
 * 实测 1510×838 切到「响应体」时，图标行从右边缘（left=1419）跳到第二行最左（left=931），
 * 看起来就是"切页签后整体往右/往左漂了一下"。加 margin-left:auto 让它换行后仍贴右。
 */
.ee-left :deep(.code-card__actions) {
  margin-left: auto;
}

.preview-html-label { font-size: 12px; color: var(--code-text-secondary); }
.preview-html-open { background: none; border: 0; color: var(--code-tok-key); cursor: pointer; font-size: 12px; padding: 4px 6px; border-radius: 4px; }
.preview-html-open:hover { color: var(--code-text-hover); background: var(--code-bg-hover); }
.preview-empty {
  flex: 1;
  color: var(--mp-color-text-secondary);
  font-size: 13px;
  border: 1px dashed var(--mp-color-border-light);
  border-radius: 4px;
  display: flex;
  align-items: center;
  justify-content: center;
}

.preview-error { margin-bottom: 8px; }

/* 变量未定义时的「为什么 + 下一步」：跟在 InlineErrorHint 的原因下面，
   别抢错误本身的注意力，但要在同一块语义色里读得下去。 */
.preview-undefined-hint {
  margin: 6px 0 0;
  font-size: 12px;
  line-height: 1.6;
}
/* 错误条结构（短标题 / 行列 / 原因）由 InlineErrorHint 统一给，本页不再写第二份
   红字样式；字号/底色/图标全部沿用 theme.css 的全局 el-alert 皮肤。 */

/* F4：warning 级校验文本出口——预览条内琥珀色小字，与 error 红字共存 */
.preview-warns {
  list-style: none;
  margin: 6px 0 0;
  padding: 0;
  font-size: 12px;
  line-height: 1.6;
}
.preview-warns li {
  display: flex;
  flex-wrap: wrap;
  align-items: baseline;
  gap: 6px;
  color: var(--mp-chip-template);
}
.preview-warns .warn-loc { font-weight: 600; }
.preview-warns .warn-path { color: var(--code-text-secondary); }

/*
 * F1 的图标按钮样式（.ee-code-action / .wrap-glyph）已抽到 theme.css
 * 全局：第二个消费者 CodeExpandDialog（三处放大窗口共用）也要同一排图标，而 scoped
 * 的定义到不了别的组件 —— 它在自己那儿借了 class 却拿不到样式，两处图标一个灰一个
 * 小。留在本地就意味着每个新消费者重抄一遍，副本必然漂。
 */

/* F5：放大抽屉深色化——与 code 卡同底 #1e1e1e、圆角 12px 一致。
 * 抽屉已去 append-to-body（见模板注释），弹层留在本组件 DOM 内；
 * 弹层 chrome 由 el-dialog 子组件渲染、不带本文件 scope 属性，故用 :deep()
 * 把 scope 锚定在 .example-editor 祖先上，只影响本抽屉，不碰全局。 */
.example-editor :deep(.ee-expand-dark) {
  background: var(--code-bg);
  border: 1px solid var(--code-border);
  border-radius: 12px;
}
.example-editor :deep(.ee-expand-dark .el-dialog__header) {
  border-bottom: 1px solid var(--code-border);
  padding-bottom: 12px;
  margin-bottom: 6px;
}
.example-editor :deep(.ee-expand-dark .el-dialog__title) { color: var(--code-text); }
.example-editor :deep(.ee-expand-dark .el-dialog__headerbtn .el-dialog__close) { color: var(--code-text-secondary); }
.example-editor :deep(.ee-expand-dark .el-dialog__headerbtn:hover .el-dialog__close),
.example-editor :deep(.ee-expand-dark .el-dialog__headerbtn:focus-visible .el-dialog__close) { color: var(--code-text-hover); }

.ee-extra {
  margin-top: 12px;
  border: 1px dashed var(--mp-color-border-light);
  padding: 6px 10px;
  border-radius: 4px;
}

/*
 * M14：把响应头 / 匹配条件改成两张并列卡片
 * - 普通卡片用浅边框
 * - 匹配条件卡片用稍粗一点的左边框做颜色提示，
 *   提醒「这块影响 mock 路由是否选你」
 */
.ee-card {
  /*
   * 这里原本有 `margin-top: 12px`，导致「匹配条件」页签下的白边是 22px，
   * 而「响应 / 前置 / 后置」是 10px（它们的内容卡没有上边距）—— 四个页签切换时
   * 卡片起始位置不一致。统一交给 `.el-tabs__header` 的 margin-bottom 提供间距。
   */
  margin-top: 0;
  border: 1px solid var(--mp-color-border-light);
  border-radius: 4px;
  padding: 10px 12px;
  background: var(--code-bg);
}

/*
 * 匹配条件卡改深色，与「响应」「试一试」的深色代码卡统一（用户选型）。
 * 做法是**喂 EP 自己的变量**（与 BankOpDialog 同一条思路）：卡片内的 el-input /
 * el-select 直接变深，不用逐个覆盖它们的内部类。
 */
.ee-card-dark {
  background: var(--code-bg);
  border: 1px solid var(--code-border);
  border-radius: 12px;
  padding: 12px 14px;
  --el-fill-color-blank: var(--code-bg-soft);
  --el-input-bg-color: var(--code-bg-soft);
  --el-input-border-color: var(--code-border);
  --el-input-text-color: var(--code-text);
  --el-input-placeholder-color: var(--code-placeholder);
  --el-text-color-regular: var(--code-text);
  --el-text-color-placeholder: #7a7a7a;
  --el-border-color: var(--code-border);
  --el-border-color-light: var(--code-border);
  --el-border-color-lighter: var(--code-border);
}
.ee-card-dark .ee-card-title { color: var(--code-text-strong); }
.ee-card-dark .ee-card-hint { color: var(--code-text-secondary); }
.ee-card-dark .ee-match-tbl th { background: var(--code-bg-chip); color: var(--code-text-secondary); border-color: var(--code-border); }
.ee-card-dark .ee-match-tbl td { border-color: var(--code-border); }
.ee-card-dark .ee-match-empty { color: var(--code-text-secondary); }
/* 空态/表格容器原来是一块浅灰底（#f7f9fc），深色卡里会亮成一块白 */
.ee-card-dark .ee-match-group {
  background: var(--code-bg-soft);
  border-color: var(--code-border);
}
/* 表格底色已改为 --mp-color-bg-card；深色卡里再透明，透出代码卡底。
   注意类名：表在父组件（`.ee-match-tbl`），单元格在子组件（`.mcr-td`，要 :deep）。 */
.ee-card-dark .ee-match-tbl { background: transparent; }
.ee-card-dark .ee-match-tbl th,
.ee-card-dark .ee-match-tbl td { border-color: var(--code-border); }
.ee-card-dark :deep(.mcr-td) { border-color: var(--code-border); }
.ee-card-dark :deep(.mcr-del) { color: var(--code-text-secondary); }
/* 「Aa 忽略大小写」是个自绘 button（浅色底 #fff / 边 var(--mp-color-border)），深色卡里要跟着变 */
.ee-card-dark :deep(.ci-toggle) {
  background: var(--code-bg-soft);
  border-color: var(--code-border);
  color: var(--code-text-secondary);
}
.ee-card-dark :deep(.ci-toggle:hover:not(:disabled)) { border-color: var(--code-border-hover); color: var(--code-text); }
.ee-card-dark :deep(.ci-toggle.active) {
  background: var(--code-bg-selected);
  border-color: var(--code-border-selected);
  color: var(--code-tok-key);
}
/* 响应头的 KvEditor：表头 #fafafa / 单元格线 var(--mp-color-border-light) / 锁行 #f5f7fa 都要换深 */
.ee-card-dark :deep(.kv-table),
.ee-card-dark :deep(.kv-table th),
.ee-card-dark :deep(.kv-table td) { border-color: var(--code-border); }
.ee-card-dark :deep(.kv-table th) { background: var(--code-bg-chip); color: var(--code-text-secondary); }
.ee-card-dark :deep(.kv-table tr.is-locked td) { background: var(--code-bg-disabled); }
/* 页签/徽标/模式下拉在深色卡内换深色口径（浅色口径仍服务「响应」那组） */
.ee-card-dark .ee-sub-tabs { border-bottom-color: var(--code-border); }
.ee-card-dark .ee-sub-tab { color: var(--code-text-secondary); }
.ee-card-dark .ee-sub-tab:hover { color: var(--code-text-hover); background-color: var(--code-bg-hover); }
.ee-card-dark .ee-sub-tab.is-on {
  color: var(--code-tok-key);
  border-bottom-color: transparent;
}
.ee-card-dark .ee-sub-tab.is-on .ee-sub-tab-label::after {
  content: '';
  position: absolute;
  left: 0;
  right: 0;
  bottom: -8px;
  height: 2px;
  border-radius: 1px;
  background: var(--code-tok-key);
}
.ee-card-dark .ee-cnt { color: var(--code-text-secondary); background: var(--code-bg-chip); border-color: var(--code-border-strong); }
.ee-card-dark .ee-sub-tab.is-on .ee-cnt { color: var(--code-tok-key); background: var(--code-bg-selected); border-color: var(--code-border-selected); }
.ee-card-dark .ee-mode-sel { background: var(--code-bg-soft); border-color: var(--code-border); color: var(--code-text); }
/* EP 输入框在深色面上的 1px 亮内描边（box-shadow）要去掉 */
.ee-card-dark :deep(.el-input__wrapper),
.ee-card-dark :deep(.el-select__wrapper) {
  box-shadow: none !important;
  border: 1px solid var(--code-border);
  background: var(--code-bg-soft);
}
.ee-card-dark :deep(.el-input__inner),
.ee-card-dark :deep(.el-select__selected-item) { color: var(--code-text); }
.ee-card-title {
  display: flex;
  align-items: center;
  gap: 8px;
  font-weight: 600;
  font-size: 13px;
  color: var(--mp-color-text-primary);
  margin-bottom: 6px;
}
.ee-card-help {
  margin-left: 6px;
  font-size: 14px;
  color: var(--el-color-primary);
  cursor: pointer;
  vertical-align: middle;
  transition: color .2s;
}
.ee-card-help:hover { color: var(--el-color-primary-light-3); }

.ee-card-hint {
  font-weight: normal;
  font-size: 12px;
  color: var(--mp-color-text-secondary);
  flex: 1;
}
.ee-match-result {
  margin-top: 10px;
}
.ee-match-actual {
  margin-top: 4px;
  font-size: 12px;
  color: var(--mp-color-text-regular);
}

/* F2 已清理：.ee-issues 死 CSS 随校验面板删除（模板内已无引用） */

/* ===== 路由匹配条件（predicate 模式） ===== */
.ee-match-group {
  margin-top: 12px;
  padding: 10px 12px 4px;
  background: var(--code-bg-soft);
  border: 1px solid var(--mp-color-border-light);
  border-radius: 8px;
}
.ee-match-group + .ee-match-group {
  margin-top: 10px;
}
/*
 * 匹配条件表：与响应头 KvEditor 的 .kv-table 同一套框线语言
 * （border-collapse + 每格 1px solid var(--mp-color-border-light) + 表头 #fafafa）。
 * 列宽由 <colgroup> 声明，配 table-layout: fixed，列宽不随内容跳。
 * 这里只管 table/th：<tr>/<td> 的样式在 MatchCondRow.vue（.mcr-*）
 * 那些元素由子组件渲染，本组件的 scoped 规则够不到。
 *
 * 操作列 96px 的来历：
 * 改前 66px：内容盒 62，「正则」行三控件 Aa24+测14.5+🗑14.5 = 53 实占，
 * 最小需求 53 + gap 2×2 = 57 → 只剩 5px 富余（看着像填满、余量为 0，
 * 下一个人加任何控件立刻溢出）。
 * 改后 96px：内容盒 92，同样三控件 53 实占，最小需求仍是 57 → 富余 35px。
 * **别用 clientWidth − scrollWidth 量余量**：.mcr-acts 是 space-between 的
 * flex 容器，剩余空间全被吞进间隙，scrollWidth 恒等于 clientWidth
 * （实测 92/92），那个差值永远是 0。逐控件实测见 MatchCondRow.vue 的
 * .mcr-acts 上方注释（那条预算的权威处）。
 * 相邻列未被挤坏：key 30% 列 124.5px 不变（固定百分比），value 列
 * 132.5 → 102.5px（-30px 恰为操作列增量，表格总宽 416px 不变），
 * 四个视口（1280/1366/1600/1920）下操作列与 .mcr-acts 均无横向溢出。
 * 窄视口（1280）value 列本就所剩无几（20.5px → 0），那是 30% + 92px 两列
 * 固定宽在窄容器里的既有挤压，与本次放宽无关：放宽前同样是 0。
 */
.ee-match-tbl {
  width: 100%;
  border-collapse: collapse;
  table-layout: fixed;
  font-size: 12.5px;
  background: var(--mp-color-bg-card);
}
.ee-match-tbl th {
  border: 1px solid var(--mp-color-border-light);
  padding: 3px 4px;
  background: var(--mp-color-bg-soft);
  font-weight: 500;
  color: var(--mp-color-text-regular);
  text-align: left;
}
.ee-match-add {
  margin-top: 6px;
  margin-bottom: 2px;
}
/* 条件组为空时的占位提示 */
.ee-match-empty {
  font-size: 12px;
  color: var(--code-text-secondary);
  padding: 2px 0 4px;
}
/* 路由模式切换（全部满足/任一满足） */
.ee-mode-toggle {
  margin-left: 10px;
  flex-shrink: 0;
}
/* Body 组被方法裁掉但还有存量条件时的提示条 */
.ee-body-hidden-warn {
  display: flex;
  align-items: center;
  gap: 8px;
  margin-top: 10px;
  padding: 8px 12px;
  font-size: 12px;
  color: var(--mp-chip-template);
  background: var(--el-color-warning-light-9);
  border: 1px solid var(--el-color-warning-light-9);
  border-radius: 8px;
}
.ee-match-result {
  margin-top: 12px;
}

.ee-match-help {
  color: var(--mp-color-text-secondary);
  cursor: help;
  font-size: 14px;
  margin-left: 4px;
}
.ee-match-help:hover {
  color: var(--mp-color-primary);
}
.ee-match-op-help {
  color: var(--mp-color-text-secondary);
  cursor: help;
  font-size: 13px;
}
.ee-match-op-help:hover {
  color: var(--mp-color-primary);
}

/* 延迟策略 UI：现代化紧凑布局
 * - 输入框统一 100px，与下拉视觉对齐
 * - sep "~" 用更轻的灰，避免和数字争注意力
 * - 「弱网典型值」用 link 按钮，跟主操作分层
 */
/* 延迟整坨是一个单元：内部永不换行，要换由外层整项换下去，避免下拉和数字框分居两行 */
.delay-row {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  flex-wrap: nowrap;
  /* 可收缩：窄容器下整组要让位，不能顶着 overflow 把预设图标裁掉。 */
  flex-shrink: 1;
  min-width: 0;
  max-width: 100%;
}
.delay-gap {
  display: inline-block;
  width: 8px;
}
/* 选择器 96 / 数字框 80：与「无外置 label」配套的紧凑口径。
   数字框用 controls-position="right"（步进器只占右侧 25px）：
   默认两侧各 25px 时 76px 只剩 14px 文本区，600000 的 scrollWidth 40px
   被裁成 1 位数（实测）。右侧步进器下 88px 文本区 42px，六位数可读
   （600000 实测 scrollWidth 40px）。Random 模式下两个框 + ms + 图标
   整组约 366px。 */
.delay-mode {
  width: 96px;
  flex: 0 0 auto;
}
.delay-num {
  width: 88px;
  max-width: 100%;
  /* 允许收缩：极端窄时牺牲数字的后几位，好过整组被裁。 */
  flex-shrink: 1;
  min-width: 72px;
}
/* 窄容器两档（终审 P1 实测：400 档与 460 档之间曾有 104px 死区，
   Random 组 343px 在 240~343px 容器里被 overflow:hidden 静默裁掉
   「~ ms ⏱」——1200 视口即复现，所以两档必须无缝衔接）：
   ≤460px：数字框退回 76px，Random 组约 343px，容器 ≥367px 就放得下；
   ≤460px：延迟整组独占一行、Try 落到下一行靠右——容器小于组宽时
   唯一不裁内容的办法就是让它独占一行（343px 组在 280px 容器里
   收缩下限 72px 也只能兜 8px）。两档同断点，死区不复存在。 */
@container (max-width: 460px) {
  /* 三行布局：延迟整组独占一行（Try 下移）。 */
  .meta-form { flex-basis: 100%; }
  .meta-form :deep(.meta-item-delay) { flex: 1 1 100%; }
  /* 组内两档：整行可用宽 = 容器 - 24(padding)。
     ≤460 但 >340：num 76 + mode 84，Random 组 343px，367px 容器起放得下；
     ≤340：260px 里放不下 6 个控件，继续压——mode 72（"Random…"截断可接受，
     选项在展开列表里）、num 68（文本区 30px，5 位数可读，6 位数滚动），
     间距 4→2：72+2+68+6+68+15+2*5+18 ≈ 262，仍有几像素由 unit/icon 收缩兜住。 */
  .delay-num { width: 76px; }
  .delay-mode { width: 84px; }
  /* min-width:max-content 让行按内容宽参与布局；行比容器宽时由下面的
     ≤240 档转成行内滚动，行自身仍不收缩（收缩会压掉数字框）。 */
  .delay-row { flex-shrink: 0; min-width: max-content; max-width: none; }
  .meta-form :deep(.meta-item-delay) { overflow-x: auto; overflow-y: hidden; }
}
@container (max-width: 340px) {
  /* 极窄档（可用宽 ≈ 260px）：72(mode)+2+68(num)+8(sep)+68(num)+17(unit)
     +20(icon) + 6×2(gap) + 8(margins) = 285，几何上放不下 8 个元素。
     「~」和「ms」的语义已由 placeholder（下限/上限）与 aria-label
     （Delay 下限/上限/毫秒）表达，这里隐藏这两个纯展示节点，
     换取数字框与预设图标完整可点：72+2+68+2+68+2+20=234 ✓ */
  .delay-num { width: 68px; min-width: 68px; }
  .delay-mode { width: 72px; }
  .delay-gap { width: 2px; }
  .delay-row { gap: 2px; }
  .delay-sep { display: none; }
  .delay-unit { display: none; }
  .delay-preset { margin-left: 2px; }
}
@container (max-width: 240px) {
  /* 极端（目录栏拖到近全屏宽，容器 <234px 组需求）：再压控件就要牺牲
     数字可读性。改为组内横向滚动——可见的滚动比 overflow:hidden 的静默
     裁切好：图标/数字框都能滚进来点。min-width:max-content 在 ≤340 档里
     把行撑到内容宽，溢出转成行内滚动。 */
  .delay-row { overflow-x: auto; }
}
.delay-num :deep(.el-input__inner) {
  min-width: 0;
}
.delay-sep {
  color: var(--mp-color-text-secondary);
  font-size: 13px;
  margin: 0 4px;
}
.delay-unit {
  color: var(--mp-color-text-secondary);
  font-size: 12px;
  margin-left: 6px;
}
.delay-preset {
  margin-left: 4px;
  font-size: 14px;
}

/* 忽略大小写切换按钮：Aa 图标，激活时高亮 */
/* 版本对比 */
.diff-cell { margin: 0; white-space: pre-wrap; word-break: break-word; max-height: 180px; overflow: auto; font-size: 12px; }

/* 评论抽屉 */
/*
 * 评论抽屉 = 上方可滚列表 + 底部固定输入区。
 * 输入区与助手同一套结构：圆角容器 + 内嵌操作行 + 圆形发送按钮。
 */
.cmt-shell {
  display: flex;
  flex-direction: column;
  height: 100%;
  min-height: 0;
}
/* 抽屉头/正文：对齐 AI 助手面板的 14/18 内距与浅底图标头部。
   append-to-body 后 header/body 不属于组件根，scoped 选择器命中不了，
   在 el-drawer 上挂 header-class/body-class，再用 :global 选中。 */
:global(.el-drawer__header.cmt-drawer-head) {
  padding: 14px 18px;
  background: var(--mp-color-bg-soft);
  border-bottom: 1px solid var(--mp-color-border-light);
}
:global(.el-drawer__body.cmt-drawer-body) { padding: 14px 18px; }
.cmt-head-bar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  width: 100%;
  min-width: 0;
}
.cmt-head-title {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-size: 15px;
  font-weight: 700;
  color: var(--mp-color-text-primary);
}
.cmt-head-acts { display: flex; flex: 0 0 auto; align-items: center; gap: 4px; }
.cmt-list {
  flex: 1 1 auto;
  display: flex;
  flex-direction: column;
  gap: 10px;
  min-height: 0;
  overflow-y: auto;
  padding-right: 2px;
  /* 滚动条槽位常驻：列表从「无滚动条」变「有滚动条」时行宽不缩，
     删除按钮不会横向位移（输入框长高把列表压短时最容易触发）。 */
  scrollbar-gutter: stable;
}
.cmt-empty { margin: auto; }
/* 单条评论 = 一张软底气泡卡，节奏对齐 AI 助手消息列表。 */
.cmt-item {
  padding: 10px 12px;
  border: 1px solid var(--mp-color-border-light);
  border-radius: var(--mp-radius-md);
  background: var(--mp-color-bg-soft);
}
.cmt-head { display: flex; align-items: center; gap: 8px; font-size: 12px; color: var(--mp-color-text-secondary); }
/* 评论作者头像：与侧边栏头像同视觉语言（圆形、首字母兜底） */
.cmt-avatar {
  width: 22px; height: 22px; border-radius: 50%;
  object-fit: cover; flex-shrink: 0;
}
.cmt-avatar-fallback {
  display: inline-flex; align-items: center; justify-content: center;
  background: var(--mp-color-bg-page); color: var(--mp-color-text-secondary);
  font-size: 11px; font-weight: 600;
}
.cmt-user { font-weight: 600; color: var(--mp-color-text-primary); }
.cmt-time { flex: 1; }
.cmt-body {
  margin-top: 6px;
  white-space: pre-wrap;
  word-break: break-word;
  font-size: 13px;
  line-height: 1.6;
  color: var(--mp-color-text-primary);
}
/* 评论图片：列表缩略图 + 输入区内待发送缩略图（与 AI 助手同一视觉语言）。 */
.cmt-images {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
  margin-top: 8px;
}
.cmt-image {
  width: 56px;
  height: 56px;
  padding: 0;
  border: 1px solid var(--mp-color-border-light);
  border-radius: 8px;
  background: var(--mp-color-bg-soft);
  overflow: hidden;
  cursor: zoom-in;
}
.cmt-image img {
  display: block;
  width: 100%;
  height: 100%;
  object-fit: cover;
}
/* 待发送缩略图：尺寸/圆角/描边与 AI 助手输入区一致（32px）。 */
.cmt-thumbs {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
}
.cmt-thumb {
  position: relative;
  flex: 0 0 auto;
  width: 32px;
  height: 32px;
  border: 1px solid var(--mp-color-border-light);
  border-radius: 8px;
  background: var(--mp-color-bg-soft);
  overflow: visible;
}
.cmt-thumb img {
  display: block;
  width: 100%;
  height: 100%;
  object-fit: cover;
  border-radius: 7px;
}
.cmt-thumb-remove {
  position: absolute;
  top: -5px;
  right: -5px;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 16px;
  height: 16px;
  padding: 0;
  border: 1px solid var(--mp-color-border-light);
  border-radius: 50%;
  background: var(--mp-color-bg-card);
  color: var(--mp-color-text-secondary);
  font-size: 9px;
  cursor: pointer;
}
.cmt-image-input { display: none; }
.cmt-image-btn {
  flex: 0 0 auto;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 32px;
  height: 32px;
  padding: 0;
  border: 0;
  border-radius: 50%;
  background: transparent;
  color: var(--mp-color-text-secondary);
  cursor: pointer;
}
.cmt-image-btn:hover {
  background: var(--mp-color-bg-soft);
  color: var(--mp-color-text-primary);
}
/* 禁用态放在 hover 之后：同特异度后写生效，hover 背景不会透到禁用按钮上。 */
.cmt-image-btn:disabled {
  opacity: .45;
  cursor: not-allowed;
  background: transparent;
  color: var(--mp-color-text-secondary);
}
.cmt-image-btn:focus-visible { outline: 2px solid var(--mp-color-primary); outline-offset: 2px; }
/* 底部固定输入区：与 AI 助手输入区同一套视觉（圆角容器 + 内嵌 textarea +
   右对齐操作行）。容器只差布局语境：这里是 drawer 的 flex 子项，不参与撑高。 */
.cmt-composer {
  flex: 0 0 auto;
  display: flex;
  flex-direction: column;
  min-width: 0;
  margin-top: 12px;
  border: 1px solid var(--mp-color-border);
  border-radius: 14px;
  background: var(--mp-color-bg-card);
  overflow: hidden;
}
.cmt-composer:focus-within {
  border-color: var(--mp-color-text-primary);
  box-shadow: 0 0 0 2px var(--mp-color-primary-soft);
}
.cmt-composer :deep(.el-textarea) { width: 100%; }
.cmt-composer :deep(.el-textarea__inner) {
  min-height: 64px;
  padding: 10px 12px 2px;
  line-height: 1.5;
  border: 0;
  border-radius: 0;
  box-shadow: none !important;
  resize: none;
  /* 长文本到 maxRows 后滚动条出现时不再压缩正文宽度：
     始终预留滚动条槽位，避免换行重排造成的一次闪跳。 */
  scrollbar-gutter: stable;
}
.cmt-composer :deep(.el-textarea__inner:focus) { box-shadow: none !important; }
/* Element Plus 用挂在 .el-textarea 下的隐藏 textarea 量高度，但它不复制
   scrollbar-gutter：克隆量到的正文比可见正文宽 10px，会在换行边界提前出现
   滚动条（输入过程中闪一下）。给克隆补同一个槽位，让测高与可见宽度同口径。 */
.cmt-composer :deep(.el-textarea > textarea[style*="z-index: -1000"]) {
  scrollbar-gutter: stable;
}
.cmt-composer-actions {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: flex-end;
  gap: 6px;
  padding: 6px 8px 8px;
}
.cmt-composer-send {
  flex: 0 0 auto;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 32px;
  height: 32px;
  padding: 0;
  border: 0;
  border-radius: 50%;
  background: var(--mp-color-text-primary);
  color: var(--mp-color-bg-page);
  cursor: pointer;
}
.cmt-composer-send:hover { filter: brightness(.92); }
.cmt-composer-send:disabled {
  background: var(--mp-color-bg-soft);
  color: var(--mp-color-text-placeholder);
  cursor: not-allowed;
  filter: none;
}

/* 历史版本弹窗 */
/*
 * theme.css 给「弹窗里的表格」统一设了 min-width:720；本弹窗列宽合计只有 672，720 的硬下限反而把 684 的正文撑出
 * 36px 横向滚动条。像 .grant-dialog 一样按弹窗收回下限（append-to-body，
 * scoped 选择器匹配不到根节点，必须 :global）。
 */
:global(.ver-dialog .el-dialog__body .el-table) { min-width: 0; }
.ver-table-wrap { width: 100%; min-width: 0; }
/* 回滚不是删除，但会改写当前内容：hover 用 warning 语义（系统 token）。
   弹窗 append-to-body，按钮不带 data-v，必须走 :global。 */
:global(.mp-op.is-warning:hover) {
  color: var(--mp-color-warning);
  background: var(--mp-color-warning-soft);
}
.ver-hint {
  margin-top: 8px;
  font-size: 12px;
  color: var(--el-text-color-secondary);
}
.ver-detail-head {
  display: flex;
  align-items: center;
  margin-bottom: 8px;
}
.ver-detail-title {
  margin-left: 8px;
  font-size: 13px;
  color: var(--el-text-color-regular);
}
.ver-detail-meta {
  display: flex;
  align-items: center;
  gap: 6px;
  margin-bottom: 8px;
}
.ver-name {
  font-size: 13px;
  color: var(--el-text-color-secondary);
}
/* AI 覆盖前的并排对比（两栏等宽，行号天然对齐） */
.ai-compare-hint { margin: 0 0 8px; font-size: 13px; color: var(--mp-color-text-primary); }
.ai-compare-pair { display: flex; gap: 8px; }
.ai-compare-col { flex: 1; min-width: 0; }
.ai-compare-label { margin-bottom: 4px; font-size: 12px; font-weight: 600; color: var(--mp-color-text-regular); }
.tpl-b64-howto-lead { margin: 0; color: var(--mp-color-text-secondary); }
.tpl-b64-howto-sub { margin: 6px 0 0; color: #808080; }

/*
 * （1920×1080 窗口化「响应模板看不全」）：不再用
 * `calc(100vh - 378px)`。那个硬编码估算同时踩了两个坑：
 * ① 卡片是 content-box，height 不含 12px×2 padding + 1px×2 border，
 * 实际占位比估算多 26px → `.ee-body` 恒定溢出 16px，底部被裁；
 * ② 估算绑定「顶部 chrome 约 350px」的假设，换窗口/页签后失配。
 * 现在改为纯 flex 链：卡片 = el-tab-pane 的 flex 项，吃满剩余高度，
 * 窗口多高就多高；min-height 兜底，窗口过矮时由 .ee-body 滚动。
 */
.ee-left :deep(.code-card),
.ee-left :deep(.ee-card),
.ee-left :deep(.ad-steps-pane) {
  height: auto;
  flex: 1 1 auto;
  min-height: 300px;
  display: flex;
  flex-direction: column;
}
/*
 * 响应卡的最小高度单独抬到 446：编辑器 + 实时预览双栏在矮视口仍有可用高度
 * （实测 1536×720 资源格式预览正文只剩 50px，文本资源只露两行就到底）。
 * 视口放不下时由 .ee-body 出纵向滚动条（现有机制），而不是继续压缩内容：
 * 1920×1080 窗口化（Windows 125% 缩放 ≈1536×720）会滚；1499×842 可用高度
 * 474 > 472（446 + 卡片上下 padding/border 26，content-box），仍不滚。
 * 匹配条件卡 / 步骤卡没有双栏内容，保持 300 兜底。
 */
.ee-left :deep(.code-card) {
  min-height: 446px;
}


/*
 * 中间会留一大块空白。现在两边都是 `flex: 1 1 0`，各自内部滚动。
 * basis 用 0 而不是 50%，并给两侧 `box-sizing: border-box`；
 * 预览自带的 margin/border/padding 全部移到 `.code-card__preview-head`。
 * 否则预览外盒比编辑器多 17px，实测上下差 9px。
 */
.ee-left :deep(.code-card__editor) {
  flex: 1 1 0;
  box-sizing: border-box;
  min-height: 0;
}
.ee-left :deep(.code-card__preview) {
  flex: 1 1 0;
  box-sizing: border-box;
  min-height: 0;
  display: flex;
  flex-direction: column;
  margin-top: 0;
  border-top: 0;
  padding-top: 0;
}
.ee-left :deep(.code-card__preview-head) {
  flex: none;
  margin-top: 8px;
  padding-top: 8px;
  border-top: 1px solid var(--code-border);
}
.ee-left :deep(.code-card__preview-body) {
  flex: 1;
  min-height: 0;
  max-height: none;
  overflow: auto;
}


/* 否则匹配条件/响应头这类内容少的页签，下半张卡是一片空黑。 */
.ee-left :deep(.ee-card-match) {
  display: flex;
  flex-direction: column;
}
.ee-left :deep(.ee-card-match > .ee-card-head),
.ee-left :deep(.ee-card-match > .ee-sub-tabs),
.ee-left :deep(.ee-card-match > .ee-match-warn) {
  flex: none;
}
.ee-left :deep(.ee-card-match > [role="tabpanel"]) {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
}
.ee-left :deep(.ee-card-match .ee-match-group) {
  flex: 1;
  min-height: 0;
  overflow: auto;
}
/* 响应头页签：键值框同样吃满 */
.ee-left :deep(#ee-resp-pane-h) {
  height: 100%;
  display: flex;
  flex-direction: column;
  min-height: 0;
}
.ee-left :deep(#ee-resp-pane-h .kv-editor) {
  flex: 1;
  min-height: 0;
  overflow: auto;
}


/*
 * ① 空态文案做成**表格行**（有下边框、行高与真实行一致），不再是一句浮在空框里的话；
 * ② 「新增」按钮与列表**等宽、文字居中**（原来是个靠左的小按钮，视觉上吊着）。
 */
.ee-left :deep(.ee-card-match .ee-match-empty) {
  display: flex;
  align-items: center;
  min-height: 34px;
  padding: 0 8px;
  border-bottom: 1px solid var(--code-border);
  color: var(--code-text-secondary);
  font-size: 12.5px;
}
/* 「新增」做成表格内的最后一行：**去掉自身边框/圆角/外边距**，
   外框由 .ee-match-group 统一提供，线条才连贯（否则看起来是两个盒子）。 */
.ee-left :deep(.ee-card-match .ee-match-add) {
  width: 100%;
  margin: 0;
  border: 0;
  border-radius: 0;
  /* 再加一条顶部分隔线，读起来是"表格的最后一行"，不是一条独立亮带。 */
  background: var(--code-bg-chip);
  border-top: 1px solid var(--code-border);
  color: var(--code-text);
  display: flex;
  justify-content: center;
  align-items: center;
  gap: 4px;
  min-height: 32px;
}
.ee-left :deep(.ee-card-match .ee-match-add:hover) {
  background: var(--code-bg-hover);
  color: var(--code-text);
}


/* 两张表的外框、圆角、内边距、表头、行高、新增行都对齐，切页签不再有观感差异。 */
.ee-left :deep(.ee-card-match .ee-match-group),
.ee-left :deep(#ee-resp-pane-h .kv-editor) {
  border: 1px solid var(--code-border);
  border-radius: 8px;
  padding: 8px 8px 0;
  background: var(--code-bg-soft);
}
.ee-left :deep(.ee-card-match .ee-match-tbl),
.ee-left :deep(#ee-resp-pane-h .kv-table) {
  background: transparent;
  border-collapse: collapse;
}
.ee-left :deep(.ee-card-match .ee-match-tbl th),
.ee-left :deep(#ee-resp-pane-h .kv-table th) {
  background: var(--code-bg-chip);
  color: var(--code-text-secondary);
  border: 1px solid var(--code-border);
  height: 32px;
  font-weight: 500;
}
.ee-left :deep(.ee-card-match .ee-match-tbl td),
.ee-left :deep(#ee-resp-pane-h .kv-table td) {
  border: 1px solid var(--code-border);
  padding: 4px 6px;
}


/*
 * 实测 `.code-card__editor` 高度 300+，但里面的 `.tpl-monaco` 停在 min-height 202，
 * 中间留一大块空 —— 原因是编辑器容器不是 flex 容器（后写规则把它覆盖了）。
 * 这里末尾兜一条，保证「容器 flex 列 + 编辑器 flex:1」。
 */
.ee-left :deep(.code-card__editor) {
  display: flex;
  flex-direction: column;
  flex: 1 1 0;
  box-sizing: border-box;
  min-height: 0;
}
.ee-left :deep(.code-card__editor) .tpl-monaco {
  /*
   * 不再用视口公式算高度。`calc((100vh - 478px) / 2)` 以旧卡片
   * 公式为前提，卡片改成 flex 高度后公式失真 —— 矮视口下 Monaco 比容器还高，
   * 直接盖住预览标题行（1280×700 重叠 53px，「实时预览」点不到）。
   * 容器已是确定高度，Monaco 直接吃满即可。
   */
  height: auto;
  flex: 1 1 0;
  min-height: 0;
  margin-bottom: 0;
}


.ee-left :deep(.ee-card-match .ee-match-tbl th),
.ee-left :deep(#ee-resp-pane-h .kv-table th) {
  text-align: center;
}


/*
 * ① 加遮罩，点遮罩关闭（原来只能点右上角 ✕，而且那个 ✕ 在内容滚走后容易看不见）；
 * ② 尺寸固定为 88% × 84vh（与「放大编辑」「放大窗口」弹窗一致，按可用宽度算）；
 * ③ 只保留**一层**滚动：浮层本身不滚，内容区滚（原来 mask+body 双滚动条）。
 */
.preview-modal-mask {
  position: fixed;
  inset: 0;
  z-index: 3000;
  background: rgba(0, 0, 0, 0.45);
  display: flex;
  align-items: center;
  justify-content: center;
}
.preview-modal {
  position: relative;
  inset: auto;
  transform: none;
  /* 88% 而非 88vw：与「放大编辑」「放大窗口」的 el-dialog(88%) 同口径。
     88vw 按整个视口算，助手停靠后与弹窗类放大框宽度对不上。
     border-box：el-dialog 含边框算 width，这里不算的话实测宽高各多 2px。 */
  width: 88%;
  height: 92vh;
  box-sizing: border-box;
  z-index: 3001;
  display: flex;
  flex-direction: column;
  background: var(--mp-color-bg-card);
  border: 1px solid var(--mp-color-border);
  border-radius: 12px;
  box-shadow: 0 18px 48px rgba(0, 0, 0, 0.25);
  overflow: hidden;
}
.preview-modal.is-fullscreen {
  width: 100%;
  height: 100%;
  border-radius: 0;
  border: 0;
  box-shadow: none;
}
.preview-modal__body {
  flex: 1;
  min-height: 0;
  /* 实测：浮层里曾有**两个都在滚**的容器 —— 这个 body(665/673) 和 */
  overflow: hidden;
  padding: 14px;
  display: flex;
  flex-direction: column;
}


/* 放大编辑弹窗：与「实时预览放大」同一口径（88% 宽 × 84vh 高）。
   ⚠️ 必须用 :global() —— el-dialog 是 **teleport 到 body** 渲染的，
   scoped 的 `.ee-expand-dark :deep(.el-dialog)` 根本匹配不到，
   实测弹窗高度只有 461px（内容撑的），而不是 84vh(704)。 */
:global(.ee-expand-dark) {
  height: 84vh;
  display: flex;
  flex-direction: column;
}
:global(.ee-expand-dark .el-dialog__body) {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
  overflow: hidden;
}
:global(.ee-expand-dark .el-dialog__body .tpl-editor) {
  flex: 1;
  min-height: 0;
}


/*
 * ① 双层滚动条：外层 `.code-card__preview-body` 与内层 `.mp-body-box` 都在滚 →
 * 外层改为不滚，只让内容框滚；
 * ② 底色不一致：`.mp-body-box` 是 #262626，而编辑器区是 #1e1e1e →
 * 预览框改成 #1e1e1e，与编辑框同色。
 */
.ee-left :deep(.code-card__preview-body) {
  overflow: hidden;
  height: 100%;
  min-height: 0;
}
/* 中间还有一层 .preview-output（高度 auto），不约束它的话，
   下面 mp-body-box 的 height:100% 解析不出来 —— 这是滚动条不出现的真正原因。 */
.ee-left :deep(.code-card__preview-body .preview-output) {
  height: 100%;
  min-height: 0;
  overflow: hidden;
  /*
   * 预览正文上方还有「数据来源」行，两者现在同处
   * `.preview-output`。父级必须是 flex 列，正文才能只吃剩余高度。
   */
  display: flex;
  flex-direction: column;
}
.ee-left :deep(.code-card__preview-body .mp-body-box) {
  /* ⚠️ 实测（注入 2000px 内容）：只写 flex:1 时盒子会**长到 2235px**
     （clientHeight === scrollHeight），根本不出滚动条，内容被外层 hidden 裁掉。
     父级改为 flex 列后，`flex:1 1 0 + min-height:0` 才会把高度硬约束在
     **剩余空间**内（而不是整个容器高度，否则会被来源行顶出底部）。 */
  flex: 1 1 0;
  height: auto;
  min-height: 0;
  max-height: 100% !important;
  overflow: auto;
  background: var(--code-bg);
  border-color: var(--code-border);
}


/* 预览浮层内：只让 .mp-body-box 滚（配合上面 body overflow:hidden） */
.preview-modal__body .preview-output {
  height: 100%;
  min-height: 0;
  overflow: hidden;
  /* 同内嵌预览：来源行与正文同处一列，正文只吃剩余高度。 */
  display: flex;
  flex-direction: column;
}

/*
 * 设为 overflow:hidden 后，高出预览区的内容直接消失（实测 1510×838：
 * 错误提示 187px、预览区 98px，下方 161px 永远看不到，也没有滚动条）。
 * 只在该分支让整块预览区自己滚；正文分支仍由 .mp-body-box 单独滚，
 */
.ee-left :deep(.code-card__preview-body .preview-output--scroll),
.preview-modal__body .preview-output.preview-output--scroll {
  overflow-y: auto;
}

/*
 * 正文框 `.mp-body-box` 是 flex:1 1 0，会把剩余高度吃光；同一列里跟在它
 * 后面的提示文字被挤到裁切线以下（实测 1280×720：1 条 warning 高 88.8px，
 * 容器 98px，只露 6px；20 条 warning 高 1775px 时更是整段不可达）。
 * 提示区自己限高 40% 并滚动，保证正文为主、提示可达。
 * 错误分支（无正文框）仍由 `.preview-output--scroll` 整体滚动，
 * 此时提示区不限高，避免嵌套滚动条。
 */
.ee-left :deep(.preview-output .preview-footnotes) {
  flex: 0 0 auto;
}
.ee-left :deep(.preview-output .preview-footnotes--with-body) {
  /* ⚠️ 必须 flex-shrink:0：0 1 auto 实测被压到 12px（不到一行），
     40% 的 max-height 只是上限，不负责保底。 */
  flex: 0 0 auto;
  min-height: 0;
  max-height: 40%;
  overflow-y: auto;
}

/* 助手停靠（≥1100px）时，浮层只铺页面剩余宽度：遮罩收边到面板左界，
   内部的 88% 就自动按剩余宽度算，与 el-dialog 类放大框保持同尺寸。
   ⚠️ 整条选择器必须一起包进 :global()——`:global(body.x) .y` 会被 scoped
   编译器截断成 `body.x { ... }`（实测规则只剩祖先，子选择器丢失）。 */
:global(body.ai-dock-open .preview-modal-mask) { right: var(--ai-dock-width); }
.preview-modal__body .mp-body-box {
  /*
   * 浮层同样是来源行 + 正文两段：正文 flex 吃满剩余高度，来源行不会把它
   * 顶出 body 底部。
   */
  flex: 1 1 0;
  height: auto;
  min-height: 0;
  max-height: 100% !important;
  overflow: auto;
  /*
   * 实测：这里仍是 BodyPreviewBox 默认的 #262626，而编辑器/内嵌预览是 #1e1e1e，
   * 放大后一眼能看出色差。统一成 #1e1e1e。
   */
  background: var(--code-bg);
  border-color: var(--code-border);
}


/* 放大编辑弹窗内的工具条（格式化 / 自动换行） */
.ee-expand-bar {
  display: flex;
  align-items: center;
  gap: 4px;
  padding: 0 2px 8px;
}


/* 被抑制的「模板文本不是合法 JSON」提示（琥珀色小字，与 warning 同一视觉层级） */
.preview-suppressed {
  margin: 6px 0 0;
  font-size: 12px;
  line-height: 1.5;
  color: var(--mp-chip-template);
}
.preview-suppressed code {
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  background: rgba(230, 162, 60, 0.14);
  padding: 0 3px;
  border-radius: 3px;
}

/*
 * 响应体容器（编辑器 slot 的中间层）：本身也要是 flex 列，
 * `.tpl-monaco` 的 flex:1 才有可分配的确定高度。
 */
#ee-resp-pane-b {
  display: flex;
  flex-direction: column;
  height: 100%;
  min-height: 0;
}
#ee-resp-pane-b > :deep(.tpl-monaco) {
  flex: 1 1 0;
  min-height: 0;
}

/*
 * 资源卡：高 改版后只剩输入 + 选择按钮，按内容高度收口。
 * 旧版有缩略图/四态说明，撑满半栏才不空；新版若继续 flex:1，卡里会留
 * 一大块空白边框（实测 1440×900 下约 90px），预览反而被挤到下一屏。
 */
.ee-resp-pane--asset {
  display: flex;
  flex-direction: column;
  height: 100%;
  min-height: 0;
}
.ee-resp-pane--asset > :deep(.tpl-asset-card) {
  flex: 0 0 auto;
  min-height: 0;
}
/* 资源格式下编辑区只占内容高度，把 1:1 对半分给预览——卡片收口后若仍按
   50% 撑开，中间会留一块与内容无关的空白。 */
.ee-code-card--asset :deep(.code-card__editor) {
  flex: 0 0 auto;
  min-height: 0;
}
.ee-left :deep(.code-card.ee-code-card--structured) {
  min-height: 0;
  flex: 0 0 auto;
}
.ee-code-card--structured :deep(.code-card__editor) {
  flex: 0 0 auto;
  min-height: 0;
}
.ee-code-card--structured :deep(#ee-resp-pane-b) {
  height: auto;
}
.ee-code-card--structured :deep(.code-card__preview) {
  flex: 0 0 auto;
  min-height: 0;
}
.ee-code-card--structured :deep(.code-card__preview-body) {
  height: auto;
  max-height: none;
  overflow: visible;
}
.ee-code-card--structured :deep(.code-card__preview-body .preview-output) {
  height: auto;
  overflow: visible;
}
.ee-code-card--structured :deep(.code-card__preview-body .mp-body-box) {
  flex: 0 0 auto;
  height: auto;
  max-height: none !important;
  overflow-y: visible !important;
  overflow-x: auto;
}

/*
 * ==========================================================================
 * 表面收敛
 * 右栏本身已经是 8px 外壳（.wb-main），内容层不再叠第二、第三张卡：
 * .code-card / .ee-card 只保留“内容容器”职责，去掉边框/圆角/底色/内边距；
 * 卡头只做工具栏，不再画分隔线，避免与数据面边框形成 6px 双线；
 * 数据面（Monaco / KV 表 / 资源卡）保留 8px 唯一内框；
 * 实时预览标题行不再加线，预览框自身边框就是分界。
 * 保留：响应体:实时预览 1:1、.code-card 最小高度 446px、匹配条件与响应头对齐。
 * ==========================================================================
 */
.ee-left :deep(.code-card),
.ee-left :deep(.ee-card),
.ee-left :deep(.ee-card-dark) {
  border: 0;
  border-radius: 0;
  background: transparent;
  padding: 0;
}
.ee-left :deep(.code-card__header) {
  border-bottom: 0;
  padding-bottom: 0;
  margin-bottom: 8px;
}
.ee-left :deep(.code-card__preview-head) {
  border-top: 0;
}
/* 数据面圆角回到 8 档：外壳 8、内容 12 的倒挂会让内层“鼓出来”。 */
.ee-left :deep(.tpl-editor),
.ee-left :deep(.tpl-fallback) {
  border-radius: var(--mp-radius-md);
}
/* 内容卡取消后，内部数据面不再替卡片撑高度。匹配条件表与响应头键值表都按内容收口，长内容由 .ee-body 滚。 */
.ee-left :deep(.ee-card-match .ee-match-group) {
  flex: 0 0 auto;
  overflow: visible;
}
.ee-left :deep(#ee-resp-pane-h .kv-editor) {
  flex: 0 0 auto;
  overflow: visible;
}

/* WebSocket 子协议快捷匹配条 */
.ee-ws-protocol-bar {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
  min-width: 0;
  margin-bottom: 8px;
  padding: 6px 10px;
  border: 1px solid var(--code-border);
  border-radius: var(--mp-radius-sm);
  background: var(--code-bg-soft);
  color: var(--code-text);
}
.ee-ws-protocol-label {
  flex: 0 0 auto;
  font-size: 12px;
  color: var(--code-text-secondary);
}
.ee-ws-protocol-input {
  flex: 1 1 160px;
  min-width: 0;
}

/* gRPC 响应头快捷填写条 */
.ee-grpc-quick {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
  min-width: 0;
  margin-bottom: 8px;
  padding: 6px 10px;
  border: 1px solid var(--code-border);
  border-radius: var(--mp-radius-sm);
  background: var(--code-bg-soft);
  color: var(--code-text);
}
.ee-grpc-quick-title {
  flex: 0 0 auto;
  font-size: 12px;
  color: var(--code-text-secondary);
}
.ee-grpc-status-sel {
  width: 176px;
  max-width: 100%;
}
.ee-grpc-msg-input {
  flex: 1 1 160px;
  min-width: 0;
}
.ee-grpc-quick-hint {
  flex: 0 0 auto;
  font-size: 11px;
  color: var(--code-text-secondary);
}

/* gRPC 网关自动项目路由头只读提示条 */
.ee-grpc-routing-bar {
  display: flex;
  flex-direction: column;
  gap: 6px;
  padding: 8px 10px;
  border-bottom: 1px solid var(--code-border);
  background: var(--code-bg-soft);
  color: var(--code-text);
}
.ee-grpc-routing-head {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 6px;
  min-width: 0;
}
.ee-grpc-routing-tag {
  display: inline-flex;
  align-items: center;
  padding: 1px 6px;
  border-radius: var(--mp-radius-sm);
  border: 1px solid var(--code-border);
  background: var(--code-bg-chip);
  color: var(--code-text-secondary);
  font-size: 11px;
  line-height: 1.5;
  flex-shrink: 0;
}
.ee-grpc-routing-code {
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 12px;
  color: var(--code-text);
  background: var(--code-bg-chip);
  padding: 1px 6px;
  border-radius: var(--mp-radius-sm);
  word-break: break-all;
}
.ee-grpc-routing-copy {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 22px;
  height: 22px;
  padding: 0;
  border: 1px solid var(--code-border);
  border-radius: var(--mp-radius-sm);
  background: transparent;
  color: var(--code-text-secondary);
  cursor: pointer;
  flex-shrink: 0;
}
.ee-grpc-routing-copy:hover {
  color: var(--code-text);
  border-color: var(--mp-color-primary);
}
.ee-grpc-routing-copy.is-copied {
  color: var(--mp-color-success);
}
.ee-grpc-routing-hint {
  margin: 0;
  font-size: 12px;
  line-height: 1.5;
  color: var(--code-text-secondary);
}
</style>
