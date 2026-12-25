<!--
  「试一试」抽屉：用模拟模拟请求发一次真实 Mock 请求，展示完整返回。

  设计取舍：
  - 之前还保留"测试请求"按钮只做匹配条件检测，但现在「测试发送」
    已经是真打一次 Mock 端点，命不命中 + 返回什么状态/body 全真实
    链路都跑到了，测试请求的结论不如测试发送直接，故去掉。
  - 模拟请求上下文（method/path/headers/query/body）双向同步回
    父组件 ExampleEditor 的 requestCtx，编辑器的「实时预览」也使用
    同一份模拟数据。
-->
<template>
  <el-drawer v-model="open" :title="t('try.drawerTitle')" direction="rtl" :size="drawerSize">
    <!-- 内容列：撑满抽屉高度，请求卡吃剩余空间（见 .try-body 注释） -->
    <div class="try-body" :class="{ 'try-body--graphql': currentProtocol === 'graphql' }">

    <!-- GraphQL 请求构建区：把 Query / OperationName / Variables 同步进
         模拟请求上下文，发送与预判仍走下方 TryRequestCard + onSend。 -->
    <section v-if="currentProtocol === 'graphql'" class="gql-builder">
      <div class="gql-head">
        <span class="gql-title">{{ t('protocol.tryGraphqlTitle') }}</span>
        <div class="gql-op-wrap">
          <span class="gql-label">{{ t('protocol.tryGraphqlOperationName') }}</span>
          <el-input
            v-model="gqlOperationName"
            size="small"
            class="gql-op"
            :placeholder="t('protocol.graphqlOperationNamePlaceholder')"
            :aria-label="t('protocol.tryGraphqlOperationName')"
            @input="onGraphqlFieldChange"
          />
        </div>
      </div>
      <div class="gql-row">
        <div class="gql-field">
          <span class="gql-label">{{ t('protocol.tryGraphqlQuery') }}</span>
          <el-input
            v-model="gqlQuery"
            type="textarea"
            :rows="3"
            class="gql-query"
            :aria-label="t('protocol.tryGraphqlQuery')"
            @input="onGraphqlFieldChange"
          />
        </div>
        <div class="gql-field">
          <span class="gql-label">{{ t('protocol.tryGraphqlVariables') }}</span>
          <el-input
            v-model="gqlVariablesText"
            type="textarea"
            :rows="3"
            class="gql-vars"
            :aria-label="t('protocol.tryGraphqlVariables')"
            @input="onGraphqlFieldChange"
          />
          <p v-if="gqlVarsError" class="gql-error" role="alert">{{ gqlVarsError }}</p>
        </div>
      </div>
    </section>

    <try-request-card
      v-if="httpLikeProtocol"
      ref="tryCardRef"
      v-model="localCtx"
      :pin-min-height="histPinnedHeight"
      :api-path="apiPath"
      :api-match-type="apiMatchType"
      :mock-base-url="mockBaseUrl"
      :project-id="projectId || ''"
      :api-id="apiId ?? null"
      :interface-vars="interfaceVars"
      :var-errors="varErrors"
      :blocked-title="varBlockMessage"
      :blocked-detail="varBlockDetail"
      :sending="sending"
      @send="onSend"
    />

    <try-sse-timeline
      v-if="currentProtocol === 'sse'"
      :visible="open"
      :mock-base-url="props.mockBaseUrl"
      :api-path="props.apiPath"
      :api-method="props.apiMethod"
      :initial-query="localCtx.query"
      :initial-headers="localCtx.headers"
      :initial-body="localCtx.body"
      @sent="emit('sent')"
    />

    <try-ws-console
      v-if="currentProtocol === 'websocket'"
      :visible="open"
      :mock-base-url="props.mockBaseUrl"
      :api-path="props.apiPath"
      :initial-subprotocol="initialWsSubprotocol"
      :project-id="props.projectId || ''"
      :api-id="props.apiId ?? null"
      :interface-vars="props.interfaceVars"
    />

    <try-grpc-card
      v-if="currentProtocol === 'grpc'"
      :mock-url="grpcMockUrl"
      :api-path="props.apiPath"
      :grpc-spec="props.apiGrpcSpec"
      :proto-filename="props.protoFilename || ''"
      :project-id="props.projectId || ''"
      :project-code="props.projectCode || ''"
      :current-api-id="props.apiId || ''"
    />
    <!-- 变量解析失败时发送/预判都在这里被拦下：字段级红框与页签 ! 由请求卡内
         各输入框展示，具体原因由请求卡底部的唯一错误回显位给（与 Headers JSON
         语法错误共用同一个位置，不再在抽屉里另起一条）。 -->

    <div v-if="httpLikeProtocol" class="action-bar">
      <el-alert
        v-if="(risks || []).length > 0"
        type="warning"
        :closable="false"
        show-icon
        class="try-risk"
      >
        <template #title>{{ t('try.riskTitle', { dial: (risks || []).length > 1 ? t('try.riskDial') : '', list: (risks || []).join(t('common.sep.semicolon')) }) }}</template>
      </el-alert>
      <el-tooltip :content="t('try.pasteImportTip')" placement="top">
        <el-button plain size="small" @click="openImport" :icon="DocumentAdd">{{ t('try.pasteImport') }}</el-button>
      </el-tooltip>
      <el-tooltip v-if="exampleId" :content="t('try.dryOnlyTip')" placement="top">
        <el-button plain size="small" :loading="dryRunning" @click="onDryRun" :icon="VideoPlay">{{ t('try.dryOnly') }}</el-button>
      </el-tooltip>
      <el-tooltip :content="t('try.refillMergeTip')" placement="top">
        <el-button plain size="small" class="nowrap-btn" @click="emit('refill', 'merge')" :icon="RefreshLeft">{{ t('try.refillMerge') }}</el-button>
      </el-tooltip>
      <el-tooltip :content="t('try.refillOverwriteTip')" placement="top">
        <el-button plain size="small" class="nowrap-btn" @click="emit('refill', 'overwrite')" :icon="RefreshLeft">{{ t('try.refillOverwrite') }}</el-button>
      </el-tooltip>
      <!-- 代码区 light/dark（项目 B）：与 ExampleEditor / BankOpDialog 同一个 store。
           放常驻动作条，不放在结果头（结果头 v-if=sendResult，发请求前点不到）。 -->
      <el-tooltip :content="codeThemeStore.theme === 'dark' ? t('common.action.codeThemeToLight') : t('common.action.codeThemeToDark')" placement="top">
        <el-button
          plain
          size="small"
          :aria-label="codeThemeStore.theme === 'dark' ? t('common.action.codeThemeToLight') : t('common.action.codeThemeToDark')"
          @click="codeThemeStore.toggle()"
        >
          <el-icon>
            <span class="mp-icon-swap mp-icon-swap--theme" aria-hidden="true">
              <span class="mp-icon-swap__layer mp-icon-swap__layer--sun" :class="{ 'is-visible': codeThemeStore.theme === 'light' }" data-mp-motion-preserve><Sunny /></span>
              <span class="mp-icon-swap__layer mp-icon-swap__layer--moon" :class="{ 'is-visible': codeThemeStore.theme === 'dark' }" data-mp-motion-preserve><Moon /></span>
            </span>
          </el-icon>
        </el-button>
      </el-tooltip>
    </div>

    <!--
      仅匹配结论。
      旧版是一个 el-alert：结论标题按条件隐藏，候选链与逐条判定都塞在
      el-alert__description 里，每行靠 inline 标签 + 空格分列 —— 窄抽屉里
      标签、条件、算子、期望值、实际值全挤成一行，用户反馈「胡一坨」。
      新版拆成三段，各自有自己的标题与对齐方式：
      ① 结论头：图标 + 一句话结论（始终显示，作为整块的标题）
      ② 候选模板：仅 >1 时出现，选中者高亮
      ③ 逐条判定：四列表格（判定 / 条件 / 期望 / 实际），值列等宽对齐
      颜色只做辅助（左侧 3px 色调 + 结论图标），不再整块染色。
    -->
    <section v-if="httpLikeProtocol && dryResult" class="dry-result" :class="dryTone">
      <!-- role="status" 只挂在结论行：整块都挂会把候选名、逐条值全念一遍。 -->
      <header class="dry-head" role="status">
        <el-icon class="dry-head-icon" aria-hidden="true"><component :is="dryIcon" /></el-icon>
        <p class="dry-title">{{ dryTitle }}</p>
      </header>
      <!-- reason 只在它能提供额外信息时出现：命中/未命中且逐条判定已渲染时，
           逐条判定已经把结论逐行摊开，再写一遍就是同一件事说两遍。 -->
      <p v-if="dryReasonText" class="dry-reason">{{ dryReasonText }}</p>

      <div v-if="dryResult.candidates.length > 1" class="dry-block">
        <div class="dry-block-title">{{ t('try.dryCandidatesTitle') }}</div>
        <ul class="dry-cands">
          <li
            v-for="c in dryResult.candidates.slice(0, 4)"
            :key="c.example_id"
            class="dry-cand"
            :class="{ 'is-selected': c.selected }"
          >
            <span class="dry-cand-mark" aria-hidden="true">{{ c.selected ? '▶' : '' }}</span>
            <span class="dry-cand-name">
              {{ c.example_name }}<span v-if="c.is_default" class="dry-cand-default">{{ t('try.dryDefaultTag') }}</span>
            </span>
            <span class="dry-cand-score" :title="scoreTip(c.score)">
              {{ c.score && c.score.length ? t('try.dryScore', { cond: c.score[0], strong: c.score[1], len: c.score[2] }) : t('try.dryNoHit') }}
            </span>
          </li>
        </ul>
      </div>

      <!-- 逐条判定：无条件快照 / 老接口字段缺失时整块隐藏（dryCondLoaded） -->
      <div v-if="dryCondLoaded" class="dry-block">
        <div class="dry-block-title">{{ t('try.rowsTitle') }}</div>
        <div class="dry-cond-table">
          <div class="dry-cond-head" aria-hidden="true">
            <span>{{ t('try.dryColVerdict') }}</span>
            <span>{{ t('try.dryColCondition') }}</span>
            <span>{{ t('try.dryColExpected') }}</span>
            <span>{{ t('try.dryColActual') }}</span>
          </div>
          <div
            v-for="(r, i) in dryRows"
            :key="i"
            class="dry-row"
            :title="dryRowTitle(r)"
          >
            <span class="dry-verdict">
              <el-tooltip v-if="r.group === 'path'" :content="t('try.rowEchoTip')" placement="top">
                <span class="dry-pill is-info">{{ t('try.rowEcho') }}</span>
              </el-tooltip>
              <el-tooltip
                v-else-if="r.group === 'body' && !dryBodyParseOk && !r.error"
                :content="t('try.rowBodyRaw')" placement="top"
              >
                <span class="dry-pill is-info">{{ t('try.rowBodyRawShort') }}</span>
              </el-tooltip>
              <span v-else class="dry-pill" :class="r.hit ? 'is-hit' : 'is-miss'">
                {{ r.hit ? t('try.rowHit') : t('try.rowMiss') }}
              </span>
            </span>
            <span class="dry-row-key">{{ dryGroupLabel(r.group) }} · {{ r.key }}</span>
            <span class="dry-row-expected">
              <span class="dry-row-op">{{ dryOpShort(r.operator) }}</span>
              <span v-if="r.operator !== 'absent' && r.operator !== 'exists'" class="dry-row-expected-val">{{ r.expected }}</span>
            </span>
            <code class="dry-row-actual" :class="{ 'is-missing': r.actual === null }">{{ r.actual === null ? t('try.missing') : r.actual }}</code>
          </div>
        </div>
      </div>

      <!--
        候选模板被截断时结论可能失真（真正的赢家可能没被评估到）。
        被测模板本身已强制纳入，其余模板只评估到上限（无显式默认时还会
        额外补入 ID 最小的兜底模板，实际最多 201 条，故文案不带具体数字）。
      -->
      <p v-if="dryResult.candidates_truncated" class="dry-truncated">
        {{ t('try.candidatesTruncated') }}
      </p>
    </section>

    <section v-if="httpLikeProtocol && sendResult" class="send-result">
      <div class="sr-head">
        <span class="sr-status" :class="`is-${statusBand(sendResult.status)}`">
          {{ sendResult.status || 'ERR' }}
        </span>
        <span class="sr-meta">{{ sendResult.durationMs }} ms</span>
        <span class="sr-meta" v-if="sendResult.contentType">{{ sendResult.contentType }}</span>
        <!--
          命中规则是判定结论，不是普通元信息：做成胶囊与右侧操作区分开。
          rule 是后端内部码（exact/template/...），必须经 matchRuleLabel 本地化
          直接插值会让中文界面显示「经 exact 命中」。
        -->
        <span class="sr-hit" v-if="sendResult.hitRule">{{ t('try.hitBy', { rule: matchRuleLabel(sendResult.hitRule) }) }}</span>
        <span class="sr-head-actions">
          <!-- 全屏预览：与资源预览/实时预览共用同一套弹窗壳与动作组 -->
          <el-tooltip v-if="sendResult.body" :content="t('common.action.fullscreen')" placement="top">
            <el-button
              link
              size="small"
              type="primary"
              :icon="FullScreen"
              :aria-label="t('common.action.fullscreen')"
              @click="previewVisible = true"
            />
          </el-tooltip>
          <!-- 图标化 + 悬浮说明；跳转目标改为「命中的模板」（接口 + 响应模板） -->
          <el-tooltip
            v-if="sendResult.hitApiId && projectId"
            :content="t('try.jumpHitTip')"
            placement="top"
          >
            <el-button
              link
              size="small"
              type="primary"
              :icon="Promotion"
              :aria-label="t('try.jumpHitAria')"
              @click="jumpToHit"
            />
          </el-tooltip>
          <el-tooltip :content="t('try.clearTip')" placement="top">
            <el-button
              link
              size="small"
              type="primary"
              :icon="Delete"
              :aria-label="t('try.clearAria')"
              @click="clearResult"
            />
          </el-tooltip>
        </span>
      </div>

      <el-alert v-if="sendResult.error" type="error" :title="sendResult.error" show-icon :closable="false" />

      <template v-else>
        <el-alert
          v-if="stepsFailedKind"
          type="error"
          :closable="false"
          show-icon
          :title="stepsFailedTitle"
        >
          <template #default>
            <el-button v-if="projectId && canViewLogs !== false" link type="primary" size="small" :icon="Document" @click="jumpToLogs">{{ t('try.viewLogs') }}</el-button>
          </template>
        </el-alert>
      </template>

      <div class="sr-url-row">
        <span class="sr-url-label">{{ t('try.reqUrlLabel') }}</span>
        <code class="sr-url" :title="sendResult.url">{{ sendResult.url }}</code>
      </div>

      <!--
        上游响应引用（设计规格 §6）：后端成功响应新增 `X-Mock-Upstream` 头，
        形如 `api:12#5,example:9#5`。纯展示用途 —— 头不存在、格式不对、
        片段缺字段都只是**少显示这一行**，不报错、不影响本次响应本身的展示
        （头是后端 best-effort 写的，不能因为它把整个响应结果弄丢）。
      -->
      <p v-if="upstreamRefs.length" class="sr-upstream" :title="upstreamTitle">
        {{ t('try.upstreamRefs', { list: upstreamText }) }}
      </p>

      <template v-if="!sendResult.error">
        <!--
          跳转提示是**附加**的一行，不取代正文：fetch 跟随完成后字节已在手上，
          所以同源跳转（两步 mock、跳登录页）仍照常显示终点内容。
          ⚠️ 终点地址**必须是可点链接** —— URL 型资源的全部用途就是「跳过去看」，
          退化成纯文本等于把这个功能的入口删了。
          rel="noopener noreferrer"：跨源打开时不把 opener 交出去、也不带 referrer。
        -->
        <p v-if="sendResult.redirected" class="sr-blob-tip">
          {{ redirectNotice(sendResult.finalUrl) }}
          <a
            v-if="sendResult.finalUrl"
            :href="sendResult.finalUrl"
            target="_blank"
            rel="noopener noreferrer"
          >{{ sendResult.finalUrl }}</a>
        </p>

        <!-- 响应头：与响应体同构的折叠块（整行可点 + aria-expanded） -->
        <div class="sr-block">
          <button
            type="button"
            class="sr-block-head"
            :aria-expanded="headersOpen ? 'true' : 'false'"
            @click="headersOpen = !headersOpen"
          >
            <span class="sr-block-title">{{ t('try.respHeaders', { n: Object.keys(sendResult.headers).length }) }}</span>
            <span class="sr-block-toggle">{{ headersOpen ? t('try.collapse') : t('try.expand') }}</span>
          </button>
          <table v-show="headersOpen" class="sr-headers-table">
            <tr v-for="(v, k) in sendResult.headers" :key="k">
              <td class="sr-h-key">{{ k }}</td>
              <td class="sr-h-val">{{ v }}</td>
            </tr>
          </table>
        </div>

        <!--
          任务 11（B5）：响应体按通道分流。判定在 `tryChannelOf`（utils，可单测），
          这里只负责按结论渲染 —— 判据与呈现分开，改判据不需要碰模板。
        -->
        <template v-if="sendResult.channel === 'image'">
          <img
            v-if="sendResult.blobUrl"
            :src="sendResult.blobUrl"
            class="sr-blob-img"
            :alt="t('try.imageAlt')"
          />
          <p v-else class="sr-blob-tip">{{ t('try.imageNotReady') }}</p>
          <p class="sr-blob-tip">{{ t('try.binaryNotText') }}</p>
        </template>

        <div v-else-if="sendResult.channel === 'download'" class="sr-blob-tip">
          <span>{{ t('try.attachmentNote') }}</span>
          <a v-if="sendResult.blobUrl" :href="sendResult.blobUrl" :download="sendResult.downloadName">
            {{ t('try.downloadName', { name: sendResult.downloadName }) }}
          </a>
        </div>

        <!-- 响应体：标题行与响应头同构（格式标签 / 字符数 / 收起） -->
        <div v-else class="sr-block">
          <button
            type="button"
            class="sr-block-head"
            :aria-expanded="bodyOpen ? 'true' : 'false'"
            @click="bodyOpen = !bodyOpen"
          >
            <span class="sr-block-title">{{ t('try.respBodyTitle') }}</span>
            <span class="sr-chip">{{ sendResult.format.toUpperCase() }}</span>
            <span class="sr-body-size">{{ t('try.bodyChars', { n: sendResult.body.length }) }}</span>
            <span class="sr-block-toggle">{{ bodyOpen ? t('try.collapse') : t('try.expand') }}</span>
          </button>
          <div v-show="bodyOpen" class="sr-body-wrap">
            <body-preview-box v-if="sendResult.body" :text="sendResult.body" :format="sendResult.format" />
            <pre v-else class="sr-body">{{ t('try.emptyBody') }}</pre>
          </div>
        </div>
      </template>
    </section>

    <!--
      历史试运行（回填 / 复制响应）
      默认只露最近 3 条；超过 3 条才出现展开按钮，≤3 条时整行不可点、
      不渲染无意义的「展开」控件（用户反馈：只有三条还要点开一次才看得到）。
      展开时用 inline min-height 钉住请求卡当前高度（见 toggleHistory）：
      否则卡片作为 flex 子项会被新内容挤压，点击「展开」的瞬间整页上跳。
    -->
    <section v-if="httpLikeProtocol && history.length" class="try-history">
      <div class="th-head">
        <span class="th-title">{{ t('try.historyTitle', { n: history.length }) }}</span>
        <button
          v-if="history.length > 3"
          type="button"
          class="th-toggle"
          :aria-expanded="histOpen ? 'true' : 'false'"
          @click="toggleHistory"
        >
          {{ histOpen ? t('try.collapse') : t('try.expand') }}
        </button>
      </div>
      <div class="th-list">
        <div v-for="(h, i) in visibleHistory" :key="`${h.t}-${i}`" class="th-row">
          <span class="th-method">{{ h.method }}</span>
          <span class="th-path" :title="h.path">{{ h.path }}</span>
          <span class="th-status" :style="{ background: statusColor(h.status) }">{{ h.status || 'ERR' }}</span>
          <span class="th-meta">{{ fmtTime(h.t) }} · {{ h.durationMs }}ms</span>
          <span class="th-ops">
            <el-button link type="primary" size="small" @click="refillFromHistory(h)" :icon="RefreshLeft">{{ t('try.refill') }}</el-button>
            <el-button link size="small" @click="copyHistoryResp(h)" :icon="CopyDocument">{{ t('try.copyResponse') }}</el-button>
          </span>
        </div>
      </div>
    </section>
    </div>
    <!-- 粘贴导入：外部复制的请求描述 → 解析预览 → 补缺/覆盖填入模拟上下文 -->
    <el-dialog
      v-model="importOpen"
      :title="t('try.importTitle')"
      width="640px"
      append-to-body
      :close-on-click-modal="false"
    >
      <div class="imp-desc">{{ t('try.importDesc') }}</div>
      <el-input
        v-model="importText"
        type="textarea"
        :rows="7"
        :placeholder="t('try.importPlaceholder')"
      />
      <div class="imp-bar">
        <el-button size="small" plain @click="pasteFromClipboard" :icon="DocumentAdd">{{ t('try.pasteFromClipboard') }}</el-button>
        <el-tag v-if="importText.trim()" size="small" :type="importResult.format === 'unknown' ? 'danger' : 'success'">
          {{ importFormatLabel(importResult.format) }}
        </el-tag>
      </div>
      <div v-if="importText.trim() && importResult.format !== 'unknown'" class="imp-preview">
        <div class="imp-row"><span class="imp-k">method</span><span class="imp-v">{{ importResult.parsed.method || t('try.keepUnchanged') }}</span></div>
        <div class="imp-row"><span class="imp-k">path</span><span class="imp-v">{{ importResult.parsed.path || t('try.keepUnchanged') }}</span></div>
        <div class="imp-row"><span class="imp-k">headers</span><span class="imp-v">{{ fmtKv(importResult.parsed.headers) }}</span></div>
        <div class="imp-row"><span class="imp-k">query</span><span class="imp-v">{{ fmtKv(importResult.parsed.query) }}</span></div>
        <div class="imp-row"><span class="imp-k">body</span><span class="imp-v imp-body">{{ importResult.parsed.body || t('try.keepUnchanged') }}</span></div>
      </div>
      <el-alert
        v-for="(w, i) in importResult.warnings"
        :key="i"
        type="warning"
        :closable="false"
        show-icon
        class="imp-warn"
      >
        <template #title>{{ w }}</template>
      </el-alert>
      <template #footer>
        <div class="imp-footer">
          <span class="imp-foot-hint">{{ t('try.importFooterHint') }}</span>
          <span class="imp-foot-btns">
            <el-button @click="importOpen = false" :icon="Close">{{ t('common.action.cancel') }}</el-button>
            <el-button plain :disabled="!hasImportContent" @click="applyImport('merge')" :icon="RefreshLeft">{{ t('try.fillMerge') }}</el-button>
            <el-button type="primary" plain :disabled="!hasImportContent" @click="applyImport('overwrite')" :icon="RefreshLeft">{{ t('try.fillOverwrite') }}</el-button>
          </span>
        </div>
      </template>
    </el-dialog>
    <TextPreviewDialog
      v-model="previewVisible"
      :title="t('try.respBodyTitle')"
      :meta="previewMeta"
      :text="sendResult?.body || ''"
      :format="sendResult?.format || 'text'"
    />
  </el-drawer>
</template>

<script setup lang="ts">
import { computed, onBeforeUnmount, ref, watch } from 'vue'
import { useRouter } from 'vue-router'
import { useI18n } from 'vue-i18n'
import { ElMessage, ElMessageBox } from 'element-plus'
import { Close, CircleCheckFilled, CopyDocument, Delete, Document, DocumentAdd, FullScreen, InfoFilled, Moon, Promotion, RefreshLeft, Sunny, VideoPlay, Warning } from '@/components/icons'
import type { RequestCtx, ResolveVarsItem, ResolveVarsItemResult } from '@/api/template'
import { resolveVars } from '@/api/template'
import { useCodeThemeStore } from '@/stores/codeTheme'
import type { ApiProtocol, GrpcMethodSpec, MatchType } from '@/api/apis'
import { matchTestExample } from '@/api/examples'
import { useDrawerSize } from '@/composables/useDrawerSize'
import TryRequestCard from './TryRequestCard.vue'
import TrySseTimeline from './TrySseTimeline.vue'
import TryWsConsole from './TryWsConsole.vue'
import TryGrpcCard from './TryGrpcCard.vue'
import BodyPreviewBox from '@/components/common/BodyPreviewBox.vue'
import TextPreviewDialog from '@/components/common/TextPreviewDialog.vue'
import { copyToClipboard } from '@/utils/clipboard'
import { shortId } from '@/utils/shortId'
import { importFormatLabel, parseImport } from '@/utils/importRequest'
import { pathForParamExtraction } from '@/utils/tryRequestCard'
import { ctxEquals } from '@/utils/requestCtxSync'
import { sanitizeClientHeaders } from '@/utils/lastCallContext'
import { queryPairsFromUrl, serializeUrlencoded } from '@/utils/httpBodyFormat'
import { cloneRequestCtx, splitResolveBatches, validateOutboundHeaderValues } from '@/utils/tryResolve'
import { scanVarSpans } from '@/utils/varTokens'
import type { BodyFormRow } from '@/utils/httpBodyFormat'
import { mapConditionsToDryRows } from '@/utils/tryDryRows'
import type { DryConditionRow as BackendConditionRow, DryRow as MappedDryRow } from '@/utils/tryDryRows'
import { matchRuleLabel } from '@/utils/matchRuleLabel'
import { normalizeProtocol } from '@/utils/protocolMeta'
import { hasKeyInCurrentLocale } from '@/utils/errorText'
import { useAssistantOverlay } from '@/composables/useAssistantOverlay'
import {
  createBlobSlot,
  downloadNameOf,
  readTryBody,
  redirectNotice,
  tryChannelOf,
  tryFetchErrorText,
  type TryChannel,
} from '@/utils/assetLibrary'

const { t } = useI18n()
/** 代码区 light/dark（项目 B） */
const codeThemeStore = useCodeThemeStore()

const props = defineProps<{
  visible: boolean
  requestCtx?: RequestCtx
  mockBaseUrl?: string
  /** 当前 API 的 path（如 /test），打开试一试时填进模拟请求的 path 默认值 */
  apiPath?: string
  /** 当前 API 的 method（GET/POST/...），SSE / GraphQL 构建与请求方法对齐用 */
  apiMethod?: string
  /** 当前 API 的匹配方式。只有 template 才在卡片里推导 path_params 回显 */
  apiMatchType?: MatchType
  /** 当前编辑的模板 id（dry-run 命中测试用；无 id 时隐藏该按钮） */
  exampleId?: string | null
  /** 外呼风险提示（前置步骤/http_函数），非空则发送前二次确认 */
  risks?: string[]
  /** 所属项目 id（命中跳转用） */
  projectId?: string | null
  /** 所属项目 code（gRPC grpcurl 路由头注入） */
  projectCode?: string
  /** 当前 gRPC 接口所选 .proto 资产文件名（grpcurl -proto 用） */
  protoFilename?: string
  /** 所属接口 id（变量解析：`vars.interface.*` 的持久值与名册都按接口读）。
   *  缺省时不读接口作用域，任何 `vars.interface.*` 都会被后端判成未定义。 */
  apiId?: string | null
  /** 当前接口实时捕获的变量名（含未落库的前置步骤捕获）。 */
  interfaceVars?: string[]
  /** 访客看不到调用日志入口（后端 member-only，点了必 403） */
  canViewLogs?: boolean
  /** 当前 API 的协议类型（http / graphql / sse / websocket / grpc） */
  apiProtocol?: ApiProtocol
  /** 当前 API 的 gRPC 规范（仅 protocol === 'grpc' 时存在） */
  apiGrpcSpec?: GrpcMethodSpec | null
}>()
const emit = defineEmits<{
  (e: 'update:visible', v: boolean): void
  (e: 'update:requestCtx', v: RequestCtx): void
  (e: 'refill', mode: 'merge' | 'overwrite'): void
  /**
   * 试运行发送完成（成功或失败都发）：前置步骤可能刚写回了新的全局变量值，
   * 宿主该重跑预览，否则编辑器里那份预览还是旧值。
   */
  (e: 'sent'): void
}>()

const open = computed({
  get: () => props.visible,
  set: (v) => emit('update:visible', v),
})

/**
 * 窄屏抽屉全屏化。
 *
 * 走 useDrawerSize 唯一真源（Desktop 40% / 窄屏 95%）。
 *
 * 这里原来自己写了一份"winWidth ref + resize 监听 + computed"—— 注意上面那段
 * 注释正是本项目踩过的坑：在 computed 里裸读 `window.innerWidth` 不是响应式依赖，
 * 只在对它求值那一刻读一次，之后用户拖窄窗口**不会变**（UI 测试实测：
 * 820px 视口下抽屉仍是 40% = 328px，请求卡被压成一条）。所以 resize 监听是
 * 必需的，而这份正确实现现在只有 TryRunner 一家有，ManualDrawer 那份没有。
 * useDrawerSize 把"挂监听"这件事做成默认，四个抽屉共用。
 */
const drawerSize = useDrawerSize('40%', '95%')

useAssistantOverlay(() => props.visible, 'try-runner')

const localCtx = ref<RequestCtx>(cloneCtx(props.requestCtx))

/** 当前协议（兼容 ws / gql 别名）与 HTTP 形态（http / graphql 共用请求卡） */
const currentProtocol = computed(() => normalizeProtocol(props.apiProtocol))
const httpLikeProtocol = computed(
  () => currentProtocol.value === 'http' || currentProtocol.value === 'graphql',
)

/** WebSocket 子协议从模拟请求 headers 里大小写无关提取 */
const initialWsSubprotocol = computed(() => {
  const headers = localCtx.value.headers || {}
  for (const [k, v] of Object.entries(headers)) {
    if (k.toLowerCase() === 'sec-websocket-protocol') return v == null ? '' : String(v)
  }
  return ''
})

/** gRPC 引导卡展示的 mock 端点（mockBaseUrl + apiPath） */
const grpcMockUrl = computed(() => {
  const base = (props.mockBaseUrl || '').replace(/\/+$/, '')
  const p = (props.apiPath || '').trim()
  if (!p) return base
  return `${base}${p.startsWith('/') ? '' : '/'}${p}`
})

/* ===================== GraphQL 请求构建区 ===================== */
const gqlQuery = ref('')
const gqlOperationName = ref('')
const gqlVariablesText = ref('{}')
const gqlVarsError = ref('')

function parseGqlVariables(raw = gqlVariablesText.value): {
  ok: boolean
  value: Record<string, unknown>
} {
  const text = raw.trim()
  if (!text) return { ok: true, value: {} }
  try {
    const parsed = JSON.parse(text)
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
      return { ok: false, value: {} }
    }
    return { ok: true, value: parsed as Record<string, unknown> }
  } catch {
    return { ok: false, value: {} }
  }
}

function ensureJsonContentType(headers: Record<string, any>): Record<string, any> {
  const next: Record<string, any> = { ...(headers || {}) }
  let found = false
  for (const key of Object.keys(next)) {
    if (key.toLowerCase() === 'content-type') {
      next[key] = 'application/json'
      found = true
    }
  }
  if (!found) next['Content-Type'] = 'application/json'
  return next
}

function applyGraphqlToCtx() {
  const vars = parseGqlVariables()
  gqlVarsError.value = vars.ok ? '' : t('protocol.tryGraphqlInvalidVars')
  const op = gqlOperationName.value.trim()
  const effectiveMethod = (localCtx.value.method || props.apiMethod || 'POST').toUpperCase()
  if (effectiveMethod === 'GET') {
    const nextQuery: Record<string, string> = { ...(localCtx.value.query || {}) }
    if (gqlQuery.value) nextQuery.query = gqlQuery.value
    else delete nextQuery.query
    if (op) nextQuery.operationName = op
    else delete nextQuery.operationName
    if (vars.ok && Object.keys(vars.value).length > 0) nextQuery.variables = JSON.stringify(vars.value)
    else delete nextQuery.variables
    localCtx.value = {
      ...localCtx.value,
      method: 'GET',
      query: nextQuery,
    }
    return
  }
  const payload: Record<string, unknown> = { query: gqlQuery.value }
  if (op) payload.operationName = op
  if (vars.ok && Object.keys(vars.value).length > 0) payload.variables = vars.value
  localCtx.value = {
    ...localCtx.value,
    method: 'POST',
    body_format: 'raw',
    body_sub_type: 'json',
    body: JSON.stringify(payload, null, 2),
    body_raw_type: 'json',
    headers: ensureJsonContentType(localCtx.value.headers || {}),
  } as RequestCtx
}

function onGraphqlFieldChange() {
  applyGraphqlToCtx()
}

function syncGraphqlFromCtx(ctx: RequestCtx) {
  const raw = ctx.body ?? ''
  if (raw.trim()) {
    try {
      const parsed = JSON.parse(raw)
      if (parsed && typeof parsed === 'object' && typeof parsed.query === 'string') {
        gqlQuery.value = parsed.query
        gqlOperationName.value = typeof parsed.operationName === 'string' ? parsed.operationName : ''
        const vars = parsed.variables
        gqlVariablesText.value = vars && typeof vars === 'object' ? JSON.stringify(vars, null, 2) : '{}'
        gqlVarsError.value = ''
        return
      }
    } catch { /* 非 JSON 正文尝试按 GET query 参数回显 */ }
  }
  const effectiveMethod = (ctx.method || props.apiMethod || '').toUpperCase()
  const queryObj = ctx.query || {}
  const hasQueryParam = typeof queryObj.query === 'string'
  if (effectiveMethod !== 'GET' && !hasQueryParam) return
  gqlQuery.value = typeof ctx.query?.query === 'string' ? ctx.query.query : ''
  gqlOperationName.value = typeof queryObj.operationName === 'string' ? queryObj.operationName : ''
  const rawVars = typeof queryObj.variables === 'string' ? queryObj.variables : ''
  if (rawVars.trim()) {
    try {
      const parsedVars = JSON.parse(rawVars)
      gqlVariablesText.value = JSON.stringify(parsedVars, null, 2)
    } catch {
      gqlVariablesText.value = '{}'
    }
  } else {
    gqlVariablesText.value = '{}'
  }
  gqlVarsError.value = ''
}

function resetGraphqlFields(ctx: RequestCtx) {
  gqlQuery.value = ''
  gqlOperationName.value = ''
  gqlVariablesText.value = '{}'
  gqlVarsError.value = ''
  syncGraphqlFromCtx(ctx)
}

watch(
  () => props.visible,
  (v) => {
    if (v) {
      localCtx.value = cloneCtx(props.requestCtx)
      // ⚠️ 这里也必须走 clearResult 而不是裸 `sendResult.value = null`：
      // 重新打开抽屉会丢掉上一次那条结果的 blobUrl，裸置空等于泄漏
      // （与「清除」按钮同一条路径，本轮一起修）。
      clearResult()
      dryResult.value = null
      dryRows.value = []
      dryCondLoaded.value = false
      dryBodyParseOk.value = false
      // 上一次发送/预判的变量红标不跨抽屉生命周期（重开时输入可能已被外部回填）
      varErrors.value = {}
      varBlockMessage.value = ''
      varBlockDetail.value = ''
      // 历史折叠与卡片钉高都是一次会话内的临时状态：重开抽屉回到默认 3 条。
      histOpen.value = false
      histPinnedHeight.value = null
      if (httpLikeProtocol.value) {
        loadHistory()
      } else {
        history.value = []
      }
      if (currentProtocol.value === 'graphql') {
        resetGraphqlFields(localCtx.value)
      }
    }
  },
)
watch(
  localCtx,
  (v) => {
    emit('update:requestCtx', v)
    // 用户一改请求上下文，上一次发送/预判的错误就过期了：字段红框、页签 !
    // 与卡片底部回显位必须同时清掉。否则「Headers 改成非法 JSON」时会看到
    // 新的语法错误和上一次的变量阻断并排出现（用户截图）。
    varErrors.value = {}
    varBlockMessage.value = ''
    varBlockDetail.value = ''
  },
  { deep: true },
)

// 父级整对象替换上下文时接进发送路径（抽屉开着也要生效）：
// 智能预填（onOpenTry）、抽屉内补缺/覆盖重填（refillTryCtx）、日志复现
// （consumeReplaySlot）都是直接换掉 ExampleEditor 的 requestCtx。旧版这里
// 只在 props.visible 变化时 clone 一次，抽屉开着期间的外部替换到不了
// onSend 用的 localCtx，表现为「重填了 body 但发出去的请求没有 body」。
// 内容相同则跳过，避免与表单回灌互相触发。
watch(
  () => props.requestCtx,
  (v) => {
    if (!v || ctxEquals(localCtx.value, v)) return
    localCtx.value = cloneCtx(v)
    if (currentProtocol.value === 'graphql') syncGraphqlFromCtx(localCtx.value)
  },
  { deep: true },
)

function cloneCtx(src: RequestCtx | undefined): RequestCtx {
  // 唯一克隆口径在 utils/tryResolve.ts：保留 body_format / body_rows /
  // body_raw_type（旧实现只复制七个 UI 字段，发送路径会丢正文）。
  return cloneRequestCtx(src, props.apiPath)
}

/* 测试发送：用模拟请求真打一次 mock 端点，展示完整响应 */
interface SendResp {
  status: number
  durationMs: number
  url: string
  contentType: string
  headers: Record<string, string>
  body: string
  format: 'json' | 'xml' | 'html' | 'text'
  error?: string
  /* 命中来源（后端 X-Mock-* 头） */
  hitApiId?: string | null
  hitExampleId?: string | null
  hitRule?: string
  /**
   * 任务 11（B5）：响应体通道。判据在 `tryChannelOf`（utils/assetLibrary），
   * 这里是**它的结果**而不是判据本身 —— 组件只按结论渲染。
   *
   * `image`/`download` 时 `body` 恒为空串，字节在 `blobUrl`（objectURL）。
   */
  channel: TryChannel
  blobUrl?: string
  downloadName?: string
  /**
   * 本次是否跟随过跳转。**只用于多给一行提示**，不改变通道、不影响读正文
   */
  redirected?: boolean
  /** 跟随完跳转后的终点地址（`redirected` 为真且拿得到时） */
  finalUrl?: string
}

const bodyOpen = ref(true)
/** 响应头默认收起（旧 <details> 的默认态）；每次新发送重置 */
const headersOpen = ref(false)

/* 试跑历史（按接口隔离存 localStorage，最近 20 次） */
interface TryHistoryItem {
  t: number
  method: string
  path: string
  query: Record<string, string>
  headers: Record<string, string>
  body: string
  status: number
  durationMs: number
  respBody: string
}
const histKey = computed(
  () => `simmock:try-history:${props.mockBaseUrl || ''}${props.apiPath || ''}`,
)
const history = ref<TryHistoryItem[]>([])
const histOpen = ref(false)
/**
 * 展开历史时钉住请求卡高度（px）。null = 不钉。
 * 为什么需要：卡片是 .try-body 里的 flex 子项（flex:1 1 auto），历史一展开，
 * 多出来的行会把卡片压缩 —— 实测 660px → 516.5px，点「展开」的瞬间整页上跳，
 */
const histPinnedHeight = ref<number | null>(null)
const tryCardRef = ref<{ rootEl?: () => HTMLElement | null } | null>(null)
/** 默认只露最近 3 条；不足/等于 3 条时没有展开这回事。 */
const visibleHistory = computed(() =>
  histOpen.value ? history.value : history.value.slice(0, 3),
)
function toggleHistory() {
  if (history.value.length <= 3) return
  if (!histOpen.value) {
    // 先量再改状态：Vue 的更新是异步的，此刻读到的仍是展开前的高度。
    // 保留小数：抽屉宽度是 40%，卡高常带 .5px；取整会让展开后仍跳半像素。
    const el = tryCardRef.value?.rootEl?.()
    histPinnedHeight.value = el ? Math.round(el.getBoundingClientRect().height * 100) / 100 : null
  } else {
    histPinnedHeight.value = null
  }
  histOpen.value = !histOpen.value
}
function loadHistory() {
  try {
    const raw = localStorage.getItem(histKey.value)
    const parsed = raw ? JSON.parse(raw) : []
    history.value = Array.isArray(parsed)
      ? parsed.map((item: TryHistoryItem) => ({
          ...item,
          headers: sanitizeClientHeaders(item?.headers),
        }))
      : []
  } catch {
    history.value = []
  }
}
function pushHistory(item: TryHistoryItem) {
  if (!httpLikeProtocol.value) return
  history.value.unshift(item)
  history.value = history.value.slice(0, 20)
  try {
    localStorage.setItem(histKey.value, JSON.stringify(history.value))
  } catch { /* 配额满则丢弃 */ }
}
function refillFromHistory(item: TryHistoryItem) {
  localCtx.value = {
    method: item.method,
    path: item.path,
    headers: sanitizeClientHeaders(item.headers),
    query: { ...item.query },
    path_params: {},
    body: item.body,
    client_ip: '',
  }
}
async function copyHistoryResp(item: TryHistoryItem) {
  try {
    await copyToClipboard(item.respBody)
    ElMessage.success(t('try.copiedResponse'))
  } catch {
    ElMessage.error(t('common.copy.failed'))
  }
}
function fmtTime(t: number): string {
  const d = new Date(t)
  const p = (n: number) => String(n).padStart(2, '0')
  return `${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}`
}
/* 粘贴导入：curl / wget / PowerShell / fetch / HTTP 报文 / URL / JSON → 模拟上下文 */
const importOpen = ref(false)
const importText = ref('')
const importResult = computed(() => parseImport(importText.value))
const hasImportContent = computed(() => {
  const p = importResult.value.parsed
  return !!(
    p.method || p.path || (p.headers && Object.keys(p.headers).length) ||
    (p.query && Object.keys(p.query).length) || p.body
  )
})
function openImport() {
  importText.value = ''
  importOpen.value = true
}
async function pasteFromClipboard() {
  try {
    importText.value = await navigator.clipboard.readText()
    if (!importText.value.trim()) ElMessage.info(t('try.clipboardEmpty'))
  } catch {
    ElMessage.error(t('try.clipboardFailed'))
  }
}
function fmtKv(m?: Record<string, string>): string {
  const es = Object.entries(m || {})
  if (!es.length) return t('try.keepUnchanged')
  const shown = es.slice(0, 4).map(([k, v]) => `${k}=${v}`).join('；')
  return es.length > 4 ? t('try.andMore', { shown, n: es.length }) : shown
}
function applyImport(mode: 'merge' | 'overwrite') {
  const p = importResult.value.parsed
  const cur = localCtx.value
  if (mode === 'overwrite') {
    // 解析出的字段整体替换，没解析出的保留原值
    localCtx.value = {
      method: p.method || cur.method,
      path: p.path || cur.path,
      headers: sanitizeClientHeaders(p.headers ? { ...p.headers } : { ...(cur.headers || {}) }),
      query: p.query ? { ...p.query } : { ...(cur.query || {}) },
      path_params: { ...(cur.path_params || {}) },
      body: p.body ?? cur.body,
      // 正文格式 / 行 / 模拟 IP 不是粘贴导入能提供的字段，必须原样透传
      client_ip: cur.client_ip ?? '',
      body_format: cur.body_format,
      body_raw_type: cur.body_raw_type,
      body_rows: (cur.body_rows ?? []).map((r) => ({ ...r })),
    }
  } else {
    // 合并：headers/query 合并（导入优先）；method/path/body 只填空项，不冲掉已有值
    localCtx.value = {
      method: p.method && !cur.method ? p.method : cur.method,
      path: p.path && (!cur.path || cur.path === '/') ? p.path : cur.path,
      headers: sanitizeClientHeaders({ ...(cur.headers || {}), ...(p.headers || {}) }),
      query: { ...(cur.query || {}), ...(p.query || {}) },
      path_params: { ...(cur.path_params || {}) },
      body: p.body !== undefined && !cur.body ? p.body : cur.body,
      client_ip: cur.client_ip ?? '',
      body_format: cur.body_format,
      body_raw_type: cur.body_raw_type,
      body_rows: (cur.body_rows ?? []).map((r) => ({ ...r })),
    }
  }
  importOpen.value = false
  ElMessage.success(mode === 'merge' ? t('try.filledMerge') : t('try.filledOverwrite'))
}

const sending = ref(false)
const sendResult = ref<SendResp | null>(null)
/** 响应体全屏预览（文本通道；与资源/实时预览同一套壳）。 */
const previewVisible = ref(false)
const previewMeta = computed(() => {
  const r = sendResult.value
  if (!r) return ''
  return [
    r.status ? String(r.status) : 'ERR',
    r.format.toUpperCase(),
    t('try.bodyChars', { n: r.body.length }),
  ].join(' · ')
})

/**
 * 上游响应引用（设计规格 §6）：后端成功响应新增 `X-Mock-Upstream` 响应头，
 * 值形如 `api:12#5,example:9#5`（逗号分隔，`#` 后是该快照 id）。
 *
 * 解析是**纯展示**用途，判据只有一条：不合法就丢。头缺失 / 空串 / 片段格式
 * 不对 / 数字不是数字 → 返回空数组，模板里 `v-if` 自然不渲染这一行。
 * 这里刻意**不抛异常**：头由后端 best-effort 写出，前端任何解析错误都不该
 * 影响响应本身的展示（用户此刻要的是 body，不是一行元信息）。
 */
interface UpstreamRef {
  kind: 'api' | 'example'
  id: string
  /** 快照 id；头里没带 `#` 时为 null（老后端/半截头） */
  snapshotId: string | null
}

const upstreamKindLabel = (kind: UpstreamRef['kind']): string =>
  kind === 'example' ? t('try.upstreamKindExample') : 'API'

/** 解析 `X-Mock-Upstream`；不合法片段逐段跳过，永不抛错。 */
function parseUpstreamHeader(raw: string | null | undefined): UpstreamRef[] {
  if (typeof raw !== 'string' || !raw.trim()) return []
  const out: UpstreamRef[] = []
  for (const seg of raw.split(',')) {
    // 只认 `kind:id` 与 `kind:id#snapshot`（`#` 后没 id 也算认识 id、只是没快照）；
    // 空白容错，其余一律丢弃
    const m = /^\s*(api|example)\s*:\s*([A-Za-z0-9_-]+)\s*(?:#\s*([A-Za-z0-9_-]*)\s*)?$/.exec(seg)
    if (!m) continue
    const id = m[2]
    if (!id) continue
    const snap = m[3] ? m[3] : null
    out.push({
      kind: m[1] as UpstreamRef['kind'],
      id,
      snapshotId: snap,
    })
  }
  return out
}

/** 原始头值（`fetch` 的 headers 键名已小写）；用于 title 排障回显 */
const upstreamRaw = computed(() => sendResult.value?.headers?.['x-mock-upstream'] || '')
const upstreamRefs = computed<UpstreamRef[]>(() => parseUpstreamHeader(upstreamRaw.value))
/** 一行文案：`API 12（快照 #5）、模板 9（快照 #5）` */
const upstreamText = computed(() =>
  upstreamRefs.value
    .map((r) => {
      const label = `${upstreamKindLabel(r.kind)} ${shortId(r.id)}`
      return r.snapshotId === null ? label : t('try.upstreamSnapshot', { label, id: shortId(r.snapshotId) })
    })
    .join('、'),
)
const upstreamTitle = computed(() =>
  upstreamRaw.value ? `X-Mock-Upstream: ${upstreamRaw.value}` : upstreamText.value,
)

function buildSendUrl(ctx: RequestCtx = localCtx.value): string {
  const base = (props.mockBaseUrl || '').replace(/\/$/, '')
  // 路径里可能还留着用户刚打、还没失焦摘走的查询串与 fragment（卡片 @change 才摘）。
  // 查询的唯一真相是 ctx.query，下面会逐项 append —— 不裁掉这里，同一个键就发两遍；
  // fragment 浏览器发送时本就会丢掉，留着只会让 URL 显示与实际请求不一致。
  const rawPath = pathForParamExtraction(ctx.path) || '/'
  const path = rawPath.startsWith('/') ? rawPath : '/' + rawPath
  const url = new URL(base + path, typeof window !== 'undefined' ? window.location.origin : 'http://localhost')
  const q = ctx.query || {}
  for (const [k, v] of Object.entries(q)) {
    if (k) url.searchParams.append(k, v ?? '')
  }
  return url.toString()
}

function pickFormat(ct: string): SendResp['format'] {
  const c = (ct || '').toLowerCase()
  if (c.includes('json')) return 'json'
  if (c.includes('xml')) return 'xml'
  if (c.includes('html')) return 'html'
  return 'text'
}

function prettyBody(body: string, fmt: SendResp['format']): string {
  if (!body) return ''
  if (fmt === 'json') {
    try { return JSON.stringify(JSON.parse(body), null, 2) } catch { return body }
  }
  return body
}

/**
 * 响应字节的 objectURL 槽位（`createBlobSlot`）。
 *
 * 换入/清空/卸载的回收纪律**全在槽位里**：手写 `if (x) revoke(x)` 有三个
 * 漏点（换入第二次、界面清空、卸载），每一个都不报错、只是慢慢吃内存
 * （资源可达 11MB）。详见 `createBlobSlot` 的 docstring。
 */
const blobSlot = createBlobSlot()

/** 「清除」按钮：槽位回收 → 再置空（顺序反了等于没回收）。 */
function clearResult() {
  blobSlot.clear()
  sendResult.value = null
}

/* ========================= 发送/预判前的变量解析 ========================= */

/**
 * 字段级变量错误（key = flattenItems 的不透明字段 id）。
 *
 * 每次 resolveCtx 开头清空：上一轮的红标不能留到重试成功之后
 * （否则用户改好了变量，界面上还是红的）。
 */
const varErrors = ref<Record<string, string>>({})
/** 整条阻断提示（标题中性，具体原因见 varBlockDetail），显示在请求卡下方。 */
const varBlockMessage = ref('')
/** 阻断提示的明细：去重后的字段错误文案。 */
const varBlockDetail = ref('')

/**
 * 待发字段展平为 `(key, text)`。
 *
 * key 是**不透明字段 id**，不是用户可见字段名：
 *   path
 *   headers.<k>
 *   query.<k>
 *   body                     （raw 正文）
 *   body_rows.<i>.value      （urlencoded / form-data 的文本行）
 *
 * urlencoded 不能直接解析 `body` 字符串：`serializeUrlencoded` 会把 `${` 百分号
 * 编码（%24%7B…），后端看到的就不再是变量引用。所以两个表单格式都按**原始行**
 * 展开，解析后再重新序列化。
 * form-data 的文件行不展开（value 是资产 id，不是文本）。
 */
/**
 * raw 正文是否按 JSON 逐叶子渲染。
 *
 * 判据必须是「内容真的能解析成 JSON 对象/数组」：只看首字符 `{`/`[` 会把
 * JSON5、带注释、尾逗号、模板伪 JSON 误判成 JSON，后端 `(invalid JSON)` 随后
 * 把整条发送/预判阻断——而这些正文按文本渲染本来可以正常发出。
 * 显式 `text`/`xml` 一律文本；显式 `json` 但内容非法也回退文本。
 * escape-only（只有 `$${...}`）同理按文本渲染，避免 JSON 无谓重序列化。
 */
function isJsonRawBody(ctx: RequestCtx): boolean {
  const rawType = (ctx.body_raw_type ?? '').trim()
  if (rawType === 'text' || rawType === 'xml') return false
  const body = (ctx.body ?? '').trim()
  if (!body) return false
  if (!body.startsWith('{') && !body.startsWith('[')) return false
  try {
    JSON.parse(body)
    return true
  } catch {
    return false
  }
}

function flattenItems(): ResolveVarsItem[] {
  const ctx = localCtx.value
  const method = (ctx.method || 'GET').toUpperCase()
  // GET/HEAD 真跑不发 body（onSend 的方法判断）：预判也不该拿 body 参与匹配，
  // 变量解析同样跳过——否则「预判说命中/真跑根本没发正文」两路分裂。
  const sendsBody = !['GET', 'HEAD'].includes(method)
  const items: ResolveVarsItem[] = [{ key: 'path', text: ctx.path || '' }]
  for (const [k, v] of Object.entries(ctx.headers || {})) {
    if (k.includes('${')) {
      items.push({ key: `headers_key.${k}`, text: k })
    }
    items.push({ key: `headers.${k}`, text: v == null ? '' : String(v) })
  }
  for (const [k, v] of Object.entries(ctx.query || {})) {
    if (k.includes('${')) {
      items.push({ key: `query_key.${k}`, text: k })
    }
    items.push({ key: `query.${k}`, text: v == null ? '' : String(v) })
  }
  const fmt = ctx.body_format ?? 'raw'
  if (!sendsBody) return items
  if (fmt === 'urlencoded' || fmt === 'form_data') {
    effectiveBodyRows(ctx).forEach((r, i) => {
      if (r.enabled === false || !r.key || r.type === 'file') return
      if (r.key.includes('${')) {
        items.push({ key: `body_rows.${i}.key`, text: r.key })
      }
      items.push({ key: `body_rows.${i}.value`, text: r.value ?? '' })
    })
  } else if (fmt === 'raw' && ctx.body) {
    // JSON 正文必须逐字符串叶子渲染：整段替换会让 O"Reilly / dict 值产出非法 JSON。
    // 只有存在**真实未转义引用**时才走 json 叶渲染；escape-only 用文本渲染。
    const hasRealSpan = scanVarSpans(ctx.body).length > 0
    items.push({ key: 'body', text: ctx.body, kind: hasRealSpan && isJsonRawBody(ctx) ? 'json' : 'text' })
  }
  return items
}

/**
 * 表单正文的**有效行**。
 *
 * 老数据/外部回填可能只有 `body` 字符串、没有 `body_rows`（TryRequestCard 的
 * 内部行还没写回 ctx）。urlencoded 用既有 `queryPairsFromUrl` 解析回行，
 * 不写第二份百分号解码器。
 */
function effectiveBodyRows(ctx: RequestCtx): NonNullable<RequestCtx['body_rows']> {
  const rows = ctx.body_rows ?? []
  if (rows.length) return rows
  if (ctx.body_format === 'urlencoded' && ctx.body) {
    return queryPairsFromUrl('?' + ctx.body).map((p) => ({
      key: p.key, value: p.value, enabled: true, type: 'text',
    }))
  }
  return []
}

/** 单项失败文案。truncated 也当失败：扫描预算耗尽可能还有引用没扫到。 */
function varItemError(r: ResolveVarsItemResult): string {
  const parts: string[] = []
  if (r.missing.length) parts.push(t('try.varUndefined', { names: r.missing.join(t('common.sep.list')) }))
  if (r.bad_expr.length) parts.push(t('try.varBadExpr', { names: r.bad_expr.join(t('common.sep.list')) }))
  if (r.truncated) parts.push(t('try.varTruncated'))
  return parts.length ? parts.join(t('common.sep.semicolon')) : t('try.varResolveFailed')
}

/**
 * 一次 resolveCtx = 零次或多次 `resolveVars` 调用。
 *
 * 语义：
 * 每次发送/预判各调一次；project_id / api_id 取当前界面上下文；
 * **零引用快速路径**：没有任何字段含 `${` 时直接克隆，不发请求
 * （旧实现 70KB 纯文本也会撞形状闸 → 422 → 误报「变量解析失败」）；
 * 引用字段按后端形状闸分批（≤128 项、≤262144 字符），单字段超上限整条
 * 失败并点名字段（绝不切片，切片会改变渲染语义）；
 * 任一 missing / bad_expr / truncated → 写 varErrors 并返回 null，
 * 发送与预判同时被阻断；形状闸(422) 与网络失败用不同文案；
 * 绝不修改用户输入（localCtx 原样保留），也不回退发送字面模板。
 */
async function resolveCtx(mode: 'send' | 'dry'): Promise<RequestCtx | null> {
  varErrors.value = {}
  varBlockMessage.value = ''
  varBlockDetail.value = ''
  const blockedText = () => (mode === 'send' ? t('try.varCannotSend') : t('try.varCannotDryRun'))
  const plan = splitResolveBatches(flattenItems())
  if (plan.error) {
    varErrors.value[plan.error.key] = t('try.varFieldLimit', {
      key: plan.error.key, limit: plan.error.limit,
    })
    varBlockMessage.value = blockedText()
    varBlockDetail.value = varErrors.value[plan.error.key]
    return null
  }
  if (!plan.batches.length) return cloneCtx(localCtx.value)
  const results: ResolveVarsItemResult[] = []
  try {
    for (const batch of plan.batches) {
      const { data } = await resolveVars({
        project_id: props.projectId ?? null,
        api_id: props.apiId ?? null,
        items: batch,
      })
      results.push(...(data.items || []))
    }
  } catch (e: unknown) {
    // 形状闸（422）与网络/限流分开说：前者是「字段太多太大」，后者才是「稍后重试」。
    const status = (e as { response?: { status?: number } })?.response?.status
    varBlockMessage.value = blockedText()
    varBlockDetail.value = status === 422 ? t('try.varShapeBlocked') : t('try.varResolveFailed')
    return null
  }
  const byKey = new Map(results.map((r) => [r.key, r]))
  const values = new Map<string, string>()
  for (const batch of plan.batches) {
    for (const item of batch) {
      const r = byKey.get(item.key)
      if (!r) {
        varErrors.value[item.key] = t('try.varResolveFailed')
        continue
      }
      if (r.text !== null && !r.truncated && r.missing.length === 0 && r.bad_expr.length === 0) {
        values.set(item.key, r.text)
      } else {
        varErrors.value[item.key] = varItemError(r)
      }
    }
  }
  const messages = Object.values(varErrors.value)
  if (messages.length) {
    varBlockMessage.value = blockedText()
    varBlockDetail.value = [...new Set(messages)].join(t('common.sep.semicolon'))
    return null
  }
  return applyResolvedCtx(values)
}

/**
 * 渲染后的头值里若有 CR/LF/NUL/C0（TAB 除外）/DEL：写字段级错误并阻断。
 *
 * 发送（`Headers.set` 会抛 TypeError）与预判（后端会按同一字符集拒绝）
 * 必须同一道闸，否则「预判说能发、真实发送点了没反应」。
 */
function blockOnHeaderInjection(ctx: RequestCtx, mode: 'send' | 'dry'): boolean {
  const bad = validateOutboundHeaderValues(ctx.headers || {})
  if (!bad.length) return false
  for (const key of bad) varErrors.value[key] = t('try.varHeaderInjection')
  varBlockMessage.value = mode === 'send' ? t('try.varCannotSend') : t('try.varCannotDryRun')
  varBlockDetail.value = t('try.varHeaderInjection')
  return true
}

/** 把解析值写回发送用的 ctx 副本；用户输入（localCtx）一个字节都不动。 */
function applyResolvedCtx(values: Map<string, string>): RequestCtx {
  // 与初始化/父级替换走同一个克隆口径：body_format / body_rows 不能再丢。
  const ctx = cloneCtx(localCtx.value)
  const val = (key: string, fallback: string) => values.get(key) ?? fallback
  ctx.path = val('path', ctx.path || '/')
  const headers: Record<string, any> = {}
  for (const [k, v] of Object.entries(ctx.headers || {})) {
    const rk = val(`headers_key.${k}`, k)
    headers[rk] = val(`headers.${k}`, v == null ? '' : String(v))
  }
  ctx.headers = headers
  const query: Record<string, any> = {}
  for (const [k, v] of Object.entries(ctx.query || {})) {
    const rk = val(`query_key.${k}`, k)
    query[rk] = val(`query.${k}`, v == null ? '' : String(v))
  }
  ctx.query = query
  const fmt = ctx.body_format ?? 'raw'
  if (fmt === 'raw' && values.has('body')) ctx.body = values.get('body') ?? ''
  if (fmt === 'urlencoded' || fmt === 'form_data') {
    const rows = effectiveBodyRows(ctx).map((r, i) => ({
      ...r,
      key: values.has(`body_rows.${i}.key`) ? (values.get(`body_rows.${i}.key`) ?? r.key) : r.key,
      value: values.has(`body_rows.${i}.value`) ? (values.get(`body_rows.${i}.value`) ?? '') : r.value,
    }))
    ctx.body_rows = rows
    // urlencoded 的正文由行序列化而来；form-data 的正文由浏览器生成（保持空串）
    if (fmt === 'urlencoded') {
      ctx.body = serializeUrlencoded(rows.map((r) => ({
        key: r.key, value: r.value, enabled: r.enabled !== false,
        type: r.type === 'file' ? 'file' as const : 'text' as const,
      })) as BodyFormRow[])
    }
  }
  return ctx
}

let sendSeq = 0

async function onSend() {
  if (sending.value) return
  const seq = ++sendSeq
  sending.value = true
  let didSend = false
  try {
    // 变量解析在风险确认之前：解析失败时不必让用户先确认一次不会发生的真实发送
    const ctx = await resolveCtx('send')
    if (!ctx || seq !== sendSeq) return
    if (blockOnHeaderInjection(ctx, 'send')) return
    // 真请求写日志、可触发外呼；有风险项时二次确认
    if ((props.risks || []).length > 0) {
      try {
        await ElMessageBox.confirm(
          t('try.confirmSend', { list: (props.risks || []).join('\n') }),
          t('try.confirmSendTitle'),
          { type: 'warning', confirmButtonText: t('try.confirmSendBtn'), cancelButtonText: t('common.action.cancel') },
        )
      } catch {
        return
      }
      if (seq !== sendSeq) return
    }
    const url = buildSendUrl(ctx)
    const method = (ctx.method || 'GET').toUpperCase()
    didSend = true
    const start = performance.now()
    try {
      // Headers 构造可能抛 TypeError（非法头名/值）；放在 try 外会表现为「点击无反应」。
      const cleanHeaders = sanitizeClientHeaders(ctx.headers)
      const headers = new Headers()
      for (const [k, v] of Object.entries(cleanHeaders)) {
        if (k) headers.set(k, v ?? '')
      }
      const init: RequestInit = { method, headers }
      if (!['GET', 'HEAD'].includes(method)) {
        // Body 四分类。form-data 必须用 FormData 发送（boundary 由浏览器
        // 生成），不能把行拼成字符串；其余格式直接发序列化后的字符串。
        if (ctx.body_format === 'form_data') {
          const fd = new FormData()
          for (const r of ctx.body_rows ?? []) {
            if (r.enabled === false || !r.key) continue
            // 文件上传尚未支持（没有资产→Blob 通道）：跳过后与预判
            // form_body_preview 的字段集一致，避免「预判看不到、真跑看得到」。
            if (r.type === 'file') continue
            fd.append(r.key, r.value ?? '')
          }
          headers.delete('content-type')  // 交给浏览器写 multipart boundary
          init.body = fd
        } else if (ctx.body) {
          init.body = ctx.body
        }
      }
      const resp = await fetch(url, init)
      if (seq !== sendSeq) return
      const respHeaders: Record<string, string> = {}
      resp.headers.forEach((v, k) => { respHeaders[k] = v })
      const ct = respHeaders['content-type'] || ''
      const fmt = pickFormat(ct)
      const elapsed = Math.round(performance.now() - start)
      // 通道**只**由 CT/Disposition 决定 —— 它回答「手上这些字节怎么显示」。
      // `resp.redirected` 是**另一条轴**（要不要多给一行提示），不参与分流：
      // fetch 跟随完成后字节已在手上，没有理由丢弃。
      const channel = tryChannelOf(ct, respHeaders['content-disposition'])
      const redirected = resp.redirected === true
      const base = {
        status: resp.status,
        durationMs: elapsed,
        url,
        contentType: ct,
        headers: respHeaders,
        format: fmt,
        channel,
        redirected,
        finalUrl: redirected ? (resp.url || undefined) : undefined,
        hitApiId: respHeaders['x-mock-api-id'] || null,
        hitExampleId: respHeaders['x-mock-example-id'] || null,
        hitRule: respHeaders['x-mock-matched-rule'] || '',
      }
      // ⚠️ 读法由 `readTryBody` 按通道决定（判据在 utils，可单测）：
      // 二进制走 text() 会按 UTF-8 解码，出来是乱码且不可逆。
      // 返回值以 channel 为判别键，所以下面只能顺着 `read.channel` 走 ——
      // 上一版的 `new Blob()` 静默兜底已随该改动删除）。
      const read = await readTryBody(resp, channel)
      if (seq !== sendSeq) return
      if (read.channel === 'image' || read.channel === 'download') {
        const name = downloadNameOf(
          respHeaders['content-disposition'],
          (ctx.path || '/').split('/').pop() || 'download',
        )
        // ⚠️ set() 内部先回收上一份：连点两次发送时第一份不会泄漏
        sendResult.value = { ...base, body: '', blobUrl: blobSlot.set(read.blob), downloadName: name }
        pushHistory({
          t: Date.now(), method, path: ctx.path || '/',
          query: { ...(ctx.query || {}) },
          headers: cleanHeaders,
          body: ctx.body || '',
          status: resp.status, durationMs: elapsed,
          // 历史里只存一行摘要，不存 base64（11MB 会撑爆 localStorage）
          respBody: `[${read.channel === 'image' ? t('try.respImageTag') : t('try.respAttachmentTag')} ${ct} · ${read.blob.size}B]`,
        })
        return
      }
      const text = read.text
      sendResult.value = { ...base, body: prettyBody(text, fmt) }
      // 每次新发送都展开响应体（与日志/预览默认展开一致）
      bodyOpen.value = true
      headersOpen.value = false
      pushHistory({
        t: Date.now(),
        method,
        path: ctx.path || '/',
        query: { ...(ctx.query || {}) },
        headers: cleanHeaders,
        body: ctx.body || '',
        status: resp.status,
        durationMs: elapsed,
        respBody: text.slice(0, 4000),
      })
    } catch (e: unknown) {
      if (seq !== sendSeq) return
      blobSlot.clear()
      sendResult.value = {
        status: 0,
        durationMs: Math.round(performance.now() - start),
        url,
        contentType: '',
        headers: {},
        body: '',
        format: 'text',
        channel: 'text',
        // ⚠️ 不再 `String(e.message)` —— 那会把英文浏览器报错
        // （"Failed to fetch"）摆到界面上，而跨源 302 是 URL 型资源的主场景。
        error: tryFetchErrorText(e),
      }
    }
  } finally {
    if (seq === sendSeq) {
      sending.value = false
      if (didSend) emit('sent')
    }
  }
}

/** dry-run：只调 match-test 做匹配判定，不写日志、不渲染、不触发外呼 */
const dryRunning = ref(false)

const dryResult = ref<{
  matches: boolean
  would_be_selected: boolean
  reason: string
  candidates: { example_id: string; example_name: string; is_default: boolean; score: number[] | null; selected: boolean }[]
  candidates_truncated: boolean
} | null>(null)

/*
 * 逐条判定：直接消费后端 match-test 的 `conditions`。
 * 前端不再复刻算子（checkDryCond / resolveDryBodyActual 已删除），只经
 * `utils/tryDryRows.mapConditionsToDryRows` 做字段改名；权威结论仍以后端为准。
 * conditions 缺失（老后端 / 请求失败）或本模板无生效条件时整块隐藏。
 */
type DryGroup = 'headers' | 'query' | 'body' | 'path'
const dryRows = ref<MappedDryRow[]>([])
const dryCondLoaded = ref(false)
/** 本次 dry-run 请求体是否为合法 JSON：body 行仅此时给红/绿，否则中性灰（S1 收敛） */
const dryBodyParseOk = ref(false)

/* 结论卡的三档语气：命中 / 被抢先 / 不命中。颜色只由 CSS 变量 --dry-accent
 * 驱动（见 .dry-result），图标与文案在这里定，不在模板里写条件链。 */
const dryTone = computed(() => {
  const r = dryResult.value
  if (!r) return 'is-miss'
  if (r.would_be_selected) return 'is-hit'
  return r.matches ? 'is-preempted' : 'is-miss'
})
const dryIcon = computed(() =>
  dryTone.value === 'is-hit' ? CircleCheckFilled : dryTone.value === 'is-preempted' ? Warning : InfoFilled,
)
const dryTitle = computed(() => {
  const r = dryResult.value
  if (!r) return ''
  return r.would_be_selected
    ? t('try.dryHitCurrent')
    : r.matches ? t('try.dryPreempted') : t('try.dryMissCurrent')
})
/** reason 只在能提供额外信息时显示：被抢先（要说出被谁抢）或逐条判定没渲染。
 *  命中的逐条判定已把每条条件的实况列出来，再补一句 reason 就是重复。 */
const dryReasonText = computed(() => {
  const r = dryResult.value
  if (!r?.reason) return ''
  return r.matches || !dryCondLoaded.value ? r.reason : ''
})

const DRY_GROUP_KEY: Record<DryGroup, string> = {
  headers: 'try.groupHeaders', query: 'try.groupQuery', body: 'try.groupBody', path: 'try.groupPath',
}
function dryGroupLabel(group: DryGroup): string {
  return t(DRY_GROUP_KEY[group])
}
const DRY_OP_KEY: Record<string, string> = {
  equalTo: 'try.opEqual', notEqual: 'try.opNotEqual', contains: 'try.opContains', notContains: 'try.opNotContains',
  matches: 'try.opMatches', absent: 'try.opAbsent', exists: 'try.opExists',
}
function dryOpLabel(r: MappedDryRow): string {
  const opKey = DRY_OP_KEY[r.operator]
  const label = opKey ? t(opKey) : r.operator
  return (r.operator === 'absent' || r.operator === 'exists') ? label : `${label} ${r.expected}`
}
/** 算子短标签（op 与 expected 分列展示用） */
function dryOpShort(operator: string): string {
  const key = DRY_OP_KEY[operator]
  return key ? t(key) : operator
}
/** 行 title：完整回显（实际值超长省略时悬浮可见） */
function dryRowTitle(r: MappedDryRow): string {
  return t('try.dryRowTitle', {
    group: dryGroupLabel(r.group),
    key: r.key,
    op: dryOpLabel(r),
    actual: r.actual === null ? t('try.missing') : r.actual,
  })
}
/**
 * 精确度三元的 title 说明。三维度与后端 _example_match_score 同口径
 * （backend/app/services/mock_router.py）：条件总数（any 模式下为命中数）、
 * 强约束数（equalTo/matches）、值总长度——都越大越优先。
 * 不解释就是三个没来源的数字，用户既看不懂也没法据此改条件。
 */
function scoreTip(score: number[] | null): string {
  // null 与空数组都要判：空数组是 truthy，只判 !score 会拼出
  // "条件 undefined · 强 undefined · 值长度 undefined"（后端目前只发 null
  // 或非空数组，但契约不该靠"目前"兜底）。
  if (!score || !score.length) return t('try.dryNoHit')
  return t('try.dryScoreTip', { cond: score[0], strong: score[1], len: score[2] })
}
async function onDryRun() {
  if (!props.projectId || !props.apiId || !props.exampleId) return
  const eid = props.exampleId
  dryRunning.value = true
  dryResult.value = null
  dryRows.value = []
  dryCondLoaded.value = false
  dryBodyParseOk.value = false
  try {
    // 预判与真实发送共用同一条变量解析链：变量未定义时两者都被拦下
    const ctx = await resolveCtx('dry')
    if (!ctx) return
    if (blockOnHeaderInjection(ctx, 'dry')) return
    // form-data 的正文由后端按行组装（与真跑 FormData 同字段集）；
    // urlencoded 仍发序列化串（既有语义不动）。
    const rows = effectiveBodyRows(ctx).map((r) => ({
      key: r.key,
      value: r.value ?? '',
      enabled: r.enabled !== false,
      type: r.type === 'file' ? 'file' : 'text',
    }))
    // GET/HEAD 不带正文：真跑的 fetch 对这两个方法不发 body，预判若照发，
    // 后端匹配到的字段集与真跑不同 → 同一份输入两条路给相反结论。
    const method = (ctx.method || 'GET').toUpperCase()
    const sendsBody = !['GET', 'HEAD'].includes(method)
    const { data } = await matchTestExample(props.projectId, props.apiId, eid, {
      method: ctx.method || 'GET',
      headers: sanitizeClientHeaders(ctx.headers),
      query: { ...(ctx.query || {}) },
      body: sendsBody ? ctx.body || null : null,
      path: ctx.path || '/',
      body_format: sendsBody ? ctx.body_format ?? null : null,
      body_rows: sendsBody && ctx.body_format === 'form_data' ? rows : null,
    })
    dryResult.value = {
      matches: data.matches,
      would_be_selected: data.would_be_selected,
      reason: (data as any).reason || '',
      candidates: (data as any).candidates || [],
      candidates_truncated: data.candidates_truncated === true,
    }
    if (sendsBody) {
      try {
        JSON.parse(String(ctx.body ?? ''))
        dryBodyParseOk.value = true
      } catch {
        dryBodyParseOk.value = false
      }
    } else {
      dryBodyParseOk.value = false
    }
    // 逐条判定直接消费后端 conditions（不再另拉条件快照、不再前端算算子）
    dryRows.value = mapConditionsToDryRows(data.conditions, {
      errorText: dryConditionErrorText,
    })
    dryCondLoaded.value = dryRows.value.length > 0
  } finally {
    dryRunning.value = false
  }
}

/** conditions 里的变量错误转成行内文案；非变量错误回退后端代码。 */
function dryConditionErrorText(row: BackendConditionRow): string {
  const names = (row.missing ?? []).join(t('common.sep.list'))
  if (row.error === 'variable_undefined') return t('try.varUndefined', { names })
  if (row.error === 'bad_expr') return t('try.varBadExpr', { names: names || row.raw })
  return row.error || ''
}

/** 前置/后置失败体解析一次，两个 computed 共用（原来标题那个又 parse 了一遍）。 */
const stepsFailedBody = computed<{ error?: unknown; message_key?: unknown } | null>(() => {
  const body = sendResult.value?.body
  if (!body) return null
  try {
    const parsed = JSON.parse(body)
    return parsed && typeof parsed === 'object' ? parsed : null
  } catch { return null } // 非 JSON 体不处理
})

/** 响应 JSON 的 error 为 pre/post_steps_failed 时横条提示并给日志入口 */
const stepsFailedKind = computed<'pre' | 'post' | null>(() => {
  const e = stepsFailedBody.value?.error
  if (e === 'pre_steps_failed') return 'pre'
  if (e === 'post_steps_failed') return 'post'
  return null
})
function jumpToLogs() {
  if (!props.projectId) return
  open.value = false
  router.push({ name: 'workbench-logs', params: { id: props.projectId } })
}
/**
 * 失败横条标题提进 computed，模板只剩单绑定。
 *
 * i18n：优先用后端 `message_key`（mock.py 的 pre/post_steps_failed
 * 错误体已带），让它成为单一真相 —— 本组件原来硬编码 t('try.preFailed')，
 * 与后端 message、errors.mock.* 三份说法各不相同（后端那句多「到数据银行
 * 试运行对应操作」，这里多了错误码）。现在：有键且当前语言译了 → 用键；
 * 否则回落到本地文案（保住「含错误码」这个诊断信息）。
 */
const stepsFailedTitle = computed(() => {
  const k = stepsFailedBody.value?.message_key
  if (typeof k === 'string' && hasKeyInCurrentLocale(k)) return t(k)
  return stepsFailedKind.value === 'post' ? t('try.postFailed') : t('try.preFailed')
})

/**
 * 后端在响应头里给了 `X-Mock-Example-Id`（命中的响应模板），此前只用了
 * `X-Mock-Api-Id`，于是只跳到接口、还要用户自己再找那条模板。
 * 工作台的选中模板由 `?exampleId=` 承载（见 utils/workbenchMemory.ts）。
 */
const router = useRouter()
function jumpToHit() {
  const hit = sendResult.value
  if (!hit?.hitApiId || !props.projectId) return
  open.value = false
  router.push({
    name: 'workbench-api',
    params: { id: props.projectId, apiId: hit.hitApiId },
    query: hit.hitExampleId ? { exampleId: String(hit.hitExampleId) } : {},
  })
}

type StatusBand = 'ok' | 'redirect' | 'warn' | 'error' | 'unknown'
/** 状态码分档只写一份：结果卡挂 class（soft 底 + 语义文字色，过 AA），
    历史行仍用色值内联背景（小色块，白字）。两者的阈值必须同源。 */
function statusBand(code: number): StatusBand {
  if (code >= 200 && code < 300) return 'ok'
  if (code >= 300 && code < 400) return 'redirect'
  if (code >= 400 && code < 500) return 'warn'
  if (code >= 500) return 'error'
  return 'unknown'
}
const STATUS_COLORS: Record<StatusBand, string> = {
  ok: '#67c23a', redirect: '#409eff', warn: '#e6a23c', error: '#f56c6c', unknown: '#909399',
}
function statusColor(code: number): string { return STATUS_COLORS[statusBand(code)] }

/**
 * 卸载时回收 objectURL。**必须**有：一次页面里可能开几十次「试一试」，
 * 而单次资源可达 11MB，漏掉就是几十 MB 常驻（浏览器直到刷新才回收）。
 *
 * 这条路径的**回收纪律**（换入/清空/卸载三处都在回收）由 `createBlobSlot`
 * 承担并被单测覆盖；这里只负责「卸载时把槽位 dispose 掉」这一个接线动作。
 */
onBeforeUnmount(() => {
  blobSlot.dispose()
  /*
   * ⚠️ resize 监听已由 useDrawerSize 自己在 onUnmounted 里摘掉，
   * 这里不要再 removeEventListener('resize', onWinResize) —— 那个函数
   * 随 drawerSize 重构一起删了。留着会 TS 编译不过。
   */
})
</script>

<style scoped>
/*
 * 抽屉 body 曾是普通文档流，
 * 内容总高不到一屏时底部留下 300px 空白，而请求卡里的编辑器又被
 * 定死 260px。现在内容列做 flex 列，请求卡吃满剩余高度（编辑器随卡片变高），
 * 动作条 / 结果 / 历史按内容高度排在卡片下方；窗口过矮时卡片有 min-height
 * 兜底，超出部分仍由 drawer body 滚动。
 * ⚠️ 用自有包裹层而不是 :deep(.el-drawer__body)：el-drawer 的内容是
 * teleport 出去的，scoped 的祖先选择器命中不到（实测 display 仍是 block）。
 */
.try-body {
  display: flex;
  flex-direction: column;
  min-height: 100%;
  width: 100%;
  max-width: 100%;
  min-width: 0;
  box-sizing: border-box;
  padding-bottom: 56px;
}
/* ⚠️ trc-card 是子组件（TryRequestCard）的根节点，不带本组件的 scoped 属性，
   裸 `.trc-card` 匹配不到（实测 computed flex 仍是 `0 1 auto`，卡片不涨、
   抽屉底部照样留空）—— 必须从自有包裹层走 :deep。 */
.try-body :deep(.trc-card) {
  flex: 1 1 auto;
  min-height: 420px;
}
.try-body :deep(.sse-timeline),
.try-body :deep(.ws-console) {
  flex: 1 1 auto;
  min-height: 0;
}
.try-body--graphql :deep(.trc-card) {
  min-height: 320px;
}
.action-bar,
.dry-result,
.send-result,
.try-history {
  flex: none;
}
.action-bar {
  margin: 14px 0 8px;
  display: flex;
  justify-content: flex-end;
}
.gql-builder {
  flex: none;
  display: flex;
  flex-direction: column;
  gap: 6px;
  margin-bottom: 10px;
  padding: 8px 10px;
  border: 1px solid var(--mp-color-border);
  border-radius: var(--mp-radius-md);
  background: var(--mp-color-bg-soft);
}
.gql-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  flex-wrap: wrap;
}
.gql-title {
  font-size: 12px;
  font-weight: 600;
  color: var(--mp-color-text-primary);
}
.gql-op-wrap {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
}
.gql-op {
  width: 170px;
  max-width: 100%;
}
.gql-field {
  display: flex;
  flex-direction: column;
  gap: 4px;
  min-width: 0;
}
.gql-label {
  font-size: 11px;
  font-weight: 600;
  letter-spacing: 0.04em;
  color: var(--mp-color-text-secondary);
}
.gql-row {
  display: grid;
  grid-template-columns: minmax(0, 1.35fr) minmax(0, 1fr);
  gap: 8px;
  align-items: stretch;
}
.gql-builder :deep(.el-input__inner),
.gql-builder :deep(.el-textarea__inner) {
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 12px;
}
.gql-builder :deep(.el-textarea__inner) {
  line-height: 18px;
  padding: 5px 8px;
}
@media (max-width: 520px) {
  .gql-row {
    grid-template-columns: minmax(0, 1fr);
  }
}
.gql-error {
  margin: 0;
  font-size: 12px;
  line-height: 1.5;
  color: var(--mp-color-danger);
}
.match-alert { margin-top: 8px; }
/* 外呼风险提示与 dry-run 结果 */
.try-risk, .dry-result { margin-bottom: 8px; }
.dry-truncated {
  margin: 8px 0 0;
  font-size: 12px;
  line-height: 1.5;
  /* 走主题警告色：浅色 #805500 / 深色 #d9a441。 */
  color: var(--mp-color-warning);
}
/*
 * 外呼风险提示的字色由 theme.css 的全局 el-alert 皮肤统一给：
 * warning 文字/图标 = --mp-color-warning，浅色 soft 底上 5.69:1。
 * 原先这里局部写死 #8a5a00 / #b45309，是全局决策未落地前的临时补丁。
 */
/* 粘贴导入弹窗 */
.imp-desc { font-size: 12px; color: var(--mp-color-text-secondary); margin-bottom: 8px; line-height: 1.5; }
.imp-bar { display: flex; align-items: center; gap: 8px; margin: 8px 0; }
.imp-preview { border: 1px solid var(--mp-color-border-light); border-radius: 4px; padding: 8px 10px; margin-bottom: 8px; }
.imp-row { display: flex; gap: 8px; font-size: 12px; padding: 2px 0; }
.imp-k { flex: 0 0 64px; color: var(--mp-color-text-secondary); }
.imp-v { flex: 1; color: var(--mp-color-text-primary); word-break: break-all; }
.imp-body { font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; max-height: 120px; overflow: auto; white-space: pre-wrap; }
.imp-warn { margin-bottom: 6px; }
.imp-footer { display: flex; align-items: center; gap: 8px; }
.imp-foot-hint { flex: 1 1 auto; min-width: 0; font-size: 12px; color: var(--mp-color-text-secondary); text-align: left; line-height: 1.5; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.imp-foot-btns { flex-shrink: 0; display: flex; gap: 8px; align-items: center; }
.imp-foot-btns .el-button { white-space: nowrap; flex-shrink: 0; margin-left: 0; }
.nowrap-btn { white-space: nowrap; flex-shrink: 0; }
/*
 * ===== 仅匹配结论卡 =====
 * 三档语气只切换 --dry-accent / --dry-accent-soft，组件其余部分不感知状态。
 * 卡片保持单一边框、不做整块染色，也不加左/上缘彩条 —— 那条「一侧粗色边」
 * 是最典型的 AI 味装饰；结论语气由图标 + 标题 + 胶囊三重信号表达（不靠颜色
 * 也能读懂），颜色只是辅助通道。
 */
.dry-result {
  --dry-accent: var(--mp-color-primary);
  --dry-accent-soft: var(--mp-color-primary-soft);
  padding: 10px 12px 12px;
  border: 1px solid var(--mp-color-border-light);
  border-radius: var(--mp-radius-md);
  background: var(--mp-color-bg-card);
  box-shadow: var(--mp-shadow-sm);
}
.dry-result.is-hit { --dry-accent: var(--mp-color-success); --dry-accent-soft: var(--mp-color-success-soft); }
.dry-result.is-preempted { --dry-accent: var(--mp-color-warning); --dry-accent-soft: var(--mp-color-warning-soft); }
/* miss 保持中性蓝（与旧 el-alert 的 info 同义）：不命中是一次正常判定，
   不是错误，不该用危险色。 */
.dry-head { display: flex; align-items: center; gap: 8px; }
.dry-head-icon { flex: none; font-size: 16px; color: var(--dry-accent); }
.dry-title { margin: 0; font-size: 13px; font-weight: 600; line-height: 18px; color: var(--mp-color-text-primary); }
.dry-reason { margin: 6px 0 0; font-size: 12px; line-height: 1.5; color: var(--mp-color-text-secondary); }
/* 段与段之间用虚线分隔：同一张卡里三块信息各自的归属靠它划清 */
.dry-block { margin-top: 10px; padding-top: 8px; border-top: 1px dashed var(--mp-color-border-light); }
.dry-block-title {
  margin-bottom: 4px;
  font-size: 11px;
  font-weight: 600;
  letter-spacing: 0.04em;
  color: var(--mp-color-text-secondary);
}

/* 候选模板：选中行高亮 + 实心箭头；未选中行留白但保留同宽标记列，
   名字列与分数列因此上下对齐。 */
.dry-cands { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 2px; }
.dry-cand {
  display: grid;
  grid-template-columns: 14px minmax(0, 1fr) auto;
  align-items: center;
  gap: 4px;
  padding: 1px 4px;
  border-radius: var(--mp-radius-sm);
  font-size: 12px;
  line-height: 20px;
  color: var(--mp-color-text-secondary);
}
.dry-cand.is-selected { background: var(--dry-accent-soft); color: var(--mp-color-text-primary); font-weight: 600; }
.dry-cand-mark { font-size: 10px; line-height: 1; text-align: center; color: var(--dry-accent); }
.dry-cand-name { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.dry-cand-default { font-weight: 400; color: var(--mp-color-text-secondary); }
.dry-cand-score { margin-left: 8px; font-variant-numeric: tabular-nums; white-space: nowrap; }

/* 逐条判定：四列等宽对齐。旧版每行内联 5 个 span，长值一出现列就错位。 */
.dry-cond-table { display: flex; flex-direction: column; gap: 2px; }
.dry-cond-head,
.dry-row {
  display: grid;
  grid-template-columns: 56px minmax(0, 1.15fr) minmax(0, 0.95fr) minmax(0, 1fr);
  align-items: center;
  gap: 8px;
}
.dry-cond-head {
  padding: 0 4px 2px;
  font-size: 11px;
  color: var(--mp-color-text-secondary);
}
.dry-row { padding: 3px 4px; border-radius: var(--mp-radius-sm); font-size: 12px; }
.dry-row:hover { background: var(--mp-color-bg-soft); }
.dry-verdict { display: flex; min-width: 0; }
.dry-pill {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  box-sizing: border-box;
  min-width: 44px;
  height: 18px;
  padding: 0 6px;
  border: 1px solid var(--mp-color-border-light);
  border-radius: 9px;
  background: var(--mp-color-bg-soft);
  font-size: 11px;
  font-weight: 600;
  white-space: nowrap;
}
/* 胶囊底色统一用 bg-soft，不叠语义色淡底：深色下 danger-soft 会把底抬亮，
   11px 红字落到 4.19:1（合格线 4.5）。语义色只放文字，实算两档都过：
   浅色 success 5.39 / danger 5.04，深色 success 7.01 / danger 4.64。 */
.dry-pill.is-hit { color: var(--mp-color-success); }
.dry-pill.is-miss { color: var(--mp-color-danger); }
.dry-pill.is-info { color: var(--mp-color-text-secondary); }
.dry-row-key { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-weight: 500; color: var(--mp-color-text-regular); }
.dry-row-expected { display: flex; align-items: baseline; gap: 4px; min-width: 0; color: var(--mp-color-text-secondary); }
.dry-row-op { flex: none; }
.dry-row-expected-val {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 11.5px;
  color: var(--mp-color-text-regular);
}
.dry-row-actual {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  box-sizing: border-box;
  padding: 0 6px;
  border: 1px solid var(--mp-color-border-light);
  border-radius: 3px;
  background: var(--mp-color-bg-soft);
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 11.5px;
  line-height: 18px;
  color: var(--mp-color-text-primary);
}
.dry-row-actual.is-missing { color: var(--mp-color-text-secondary); font-style: italic; }
/* ⚠️ flex-wrap 必须是 wrap：下面 .try-risk 的 flex-basis 是 100%（要独占一行），
   nowrap 下它换不了行，只能被同排 4 个 flex-shrink:0 的按钮挤成一条缝 —— 实测
   1024–1440px（含常见笔记本 1366/1440）下警告内容盒只有 35–114px 宽、逐字竖排，
   安全警告在最该被读到的时刻读不到。按钮改为换行而不是横向滚动。 */
.action-bar { display: flex; gap: 8px; align-items: center; flex-wrap: wrap; overflow-x: auto; }
.action-bar .el-button { white-space: nowrap; flex-shrink: 0; }
.action-bar .try-risk { flex: 1 1 100%; }
/* 历史试跑 */
.try-history { margin-top: 10px; border-top: 1px dashed var(--mp-color-border-light); padding-top: 8px; }
.th-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  font-size: 13px;
  font-weight: 600;
  padding: 2px 0;
}
/* 只有「展开/收起」是控件；标题行本身可读不可点（≤3 条时连按钮都不渲染） */
.th-title { color: var(--mp-color-text-primary); }
.th-toggle {
  flex: none;
  padding: 0;
  border: 0;
  background: none;
  font: inherit;
  font-size: 12px;
  font-weight: 400;
  color: var(--mp-color-primary);
  cursor: pointer;
}
.th-toggle:hover { text-decoration: underline; }
.th-toggle:focus-visible { outline: 2px solid var(--mp-color-primary); outline-offset: 2px; border-radius: 3px; }
.th-list { margin-top: 6px; }
.th-row {
  display: flex;
  align-items: center;
  gap: 6px;
  font-size: 12px;
  padding: 4px 0;
  border-bottom: 1px solid var(--mp-color-border-light);
}
.th-method { font-weight: 700; color: var(--mp-color-text-regular); flex-shrink: 0; }
.th-path { flex: 1; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--mp-color-text-regular); }
.th-status { color: #fff; border-radius: 3px; padding: 0 5px; font-size: 11px; flex-shrink: 0; }
.th-meta { color: var(--mp-color-text-secondary); flex-shrink: 0; }
.th-ops { flex-shrink: 0; }
/*
 * ===== 发送结果卡 =====
 * 结论头（状态 / 耗时 / 类型 / 命中胶囊 + 右侧操作）→ 请求地址 → 分区块。
 * 响应头与响应体都用「标题行 + 右侧收起」的折叠块，层级一致可扫读；
 * 边框只留 1px 全边框，不做单边彩条（side-tab 反模式）。
 */
.send-result {
  margin-top: 12px;
  padding: 10px 12px 12px;
  border: 1px solid var(--mp-color-border-light);
  border-radius: var(--mp-radius-md);
  background: var(--mp-color-bg-card);
  box-shadow: var(--mp-shadow-sm);
}
.sr-head {
  display: flex;
  align-items: center;
  gap: 8px;
  /* 抽屉变窄时**整项换行**，而不是把「经 X 命中」这类中文压成两行：
     子项一律不收缩（flex: 0 0 auto），文字不折行（white-space: nowrap），
     放不下就整体换到下一行 —— 否则行高不随折行撑开，会叠字。 */
  flex-wrap: wrap;
  row-gap: 4px;
  margin-bottom: 6px;
}
.sr-head > * { flex: 0 0 auto; }
/* 状态徽标：soft 底 + 语义文字色。旧版是实心 statusColor 背景 + 白字，
   四个档位只有 2.3–3.2:1；soft 档浅色 5.0+、深色 4.6+。 */
.sr-status {
  display: inline-flex;
  align-items: center;
  height: 18px;
  padding: 0 8px;
  border: 1px solid var(--mp-color-border-light);
  border-radius: 4px;
  font-size: 12px;
  font-weight: 600;
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
  color: var(--mp-color-text-regular);
  background: var(--mp-color-bg-soft);
}
.sr-status.is-ok { color: var(--mp-color-success); background: var(--mp-color-success-soft); border-color: transparent; }
.sr-status.is-redirect { color: var(--mp-color-primary); background: var(--mp-color-primary-soft); border-color: transparent; }
.sr-status.is-warn { color: var(--mp-color-warning); background: var(--mp-color-warning-soft); border-color: transparent; }
.sr-status.is-error { color: var(--mp-color-danger); background: var(--mp-color-danger-soft); border-color: transparent; }
.sr-meta {
  font-size: 12px;
  color: var(--mp-color-text-secondary);
  white-space: nowrap;
}
/* 元信息胶囊：命中规则 / 响应格式共用一套皮肤（el-tag 的 info 档在明暗
   两套主题下是两种外观，浅色蓝字、深色深底，与本卡其它胶囊不成体系） */
.sr-hit,
.sr-chip {
  display: inline-flex;
  align-items: center;
  height: 18px;
  padding: 0 8px;
  border: 1px solid var(--mp-color-border-light);
  border-radius: 999px;
  background: var(--mp-color-bg-soft);
  color: var(--mp-color-text-secondary);
  font-size: 11px;
  line-height: 1;
  white-space: nowrap;
}
.sr-head-actions {
  display: inline-flex;
  align-items: center;
  gap: 2px;
  margin-left: auto;
}
/* 请求地址：标签 + 单行等宽条，归入响应元信息 */
.sr-url-row {
  display: flex;
  align-items: center;
  gap: 8px;
  margin-bottom: 6px;
}
.sr-url-label {
  flex: none;
  font-size: 11px;
  font-weight: 600;
  letter-spacing: 0.04em;
  color: var(--mp-color-text-secondary);
}
.sr-url {
  flex: 1;
  min-width: 0;
  margin: 0;
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
  font-size: 11px;
  color: var(--mp-color-text-secondary);
  background: var(--mp-color-bg-soft);
  border: 1px solid var(--mp-color-border-light);
  border-radius: 3px;
  padding: 3px 6px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
/* 上游快照引用行：与 .sr-meta 同一字号/字色（响应元信息行），
   但它可能有多条引用，所以允许折行而不是省略号截断。 */
.sr-upstream {
  font-size: 12px;
  color: var(--mp-color-text-secondary);
  line-height: 1.6;
  margin: 0 0 6px;
  word-break: break-word;
}
/* 分区块：与仅匹配结论卡的 .dry-block 同一分隔语言（上缘虚线） */
.sr-block {
  margin-top: 10px;
  padding-top: 8px;
  border-top: 1px dashed var(--mp-color-border-light);
}
.sr-block-head {
  display: flex;
  align-items: center;
  gap: 6px;
  width: 100%;
  padding: 0;
  border: 0;
  background: none;
  font: inherit;
  color: inherit;
  text-align: left;
  cursor: pointer;
}
.sr-block-head:focus-visible {
  outline: 2px solid var(--mp-color-primary);
  outline-offset: 2px;
  border-radius: 3px;
}
.sr-block-title {
  font-size: 11px;
  font-weight: 600;
  letter-spacing: 0.04em;
  color: var(--mp-color-text-secondary);
}
.sr-block-toggle {
  margin-left: auto;
  font-size: 12px;
  color: var(--mp-color-primary);
  white-space: nowrap;
}
.sr-headers-table {
  width: 100%;
  border-collapse: collapse;
  font-size: 12px;
  margin: 6px 0 0;
}
.sr-headers-table td {
  border-top: 1px solid var(--mp-color-border-light);
  padding: 3px 4px;
  word-break: break-all;
}
.sr-h-key { color: var(--mp-color-text-regular); font-weight: 500; width: 35%; }
.sr-h-val {
  color: var(--mp-color-text-primary);
  font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace;
}
.sr-body-size { color: var(--mp-color-text-secondary); font-size: 11px; }
.sr-body {
  background: var(--code-bg);
  color: var(--code-text);
  padding: 10px 12px;
  border-radius: 4px;
  font-size: 12.5px;
  white-space: pre-wrap;
  word-break: break-word;
  margin: 4px 0 0;
  max-height: 320px;
  overflow: auto;
}
/* 试运行响应体：与日志/预览同一树组件，深色底 */
/* 只留间距：底色/边框/圆角/内距/滚动都由 BodyPreviewBox 统一提供 */
.sr-body-wrap { margin: 4px 0 0; }
/* 任务 11（B5）：二进制与跳转两种通道的呈现 */
.sr-blob-img {
  max-width: 100%;
  max-height: 320px;
  object-fit: contain;
  border: 1px solid var(--mp-color-border-light, #eef0f3);
  border-radius: 4px;
  background: var(--mp-color-bg-card);
  display: block;
  margin: 6px 0 0;
}
.sr-blob-tip {
  font-size: 12px;
  color: var(--mp-color-text-secondary);
  margin: 6px 0 0;
  line-height: 1.6;
  word-break: break-all;
}
.sr-blob-tip a {
  color: var(--el-color-primary, #409eff);
  margin-left: 4px;
}
</style>
