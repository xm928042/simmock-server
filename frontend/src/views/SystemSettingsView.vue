<!--
  系统设置 - 仅系统管理员可访问（路由守卫 requiresAdmin + 本页 v-if 兜底）

  分组卡片渲染后端 SETTING_DEFS 注册项：
  - bool → 开关；int → 数字输入；str → 文本输入
  - 环境变量强制项（source=env）开关置灰
-->
<template>
  <app-shell>
    <section v-if="auth.user?.is_super_admin ?? auth.user?.is_admin" ref="rootRef" class="sys-settings set-page">
      <header class="mp-page-head mp-sec ss-head">
        <div class="ss-title">
          <h1 class="mp-title">{{ t('settings.title') }}</h1>
        </div>
      </header>

      <!-- 每个后端分组一个 Tab + AI 配置 Tab：模块多了一页放不下时按 Tab 切，不再整页堆叠 -->
      <el-tabs v-model="activeTab" class="ss-tabs mp-card-tabs" @tab-change="onTabChange">
        <el-tab-pane
          v-for="g in groups"
          :key="g.name"
          :label="g.label"
          :name="g.name"
          lazy
        >
          <el-card class="ss-card" shadow="never">
            <div v-if="isOutboundGroup(g)" class="ss-outbound-rules" :class="{ 'is-open': outboundRulesOpen }">
              <button
                type="button" class="ss-outbound-rules-head"
                :aria-expanded="outboundRulesOpen"
                @click="outboundRulesOpen = !outboundRulesOpen"
              >
                <el-icon class="ss-outbound-rules-icon"><InfoFilled /></el-icon>
                <span class="ss-outbound-rules-title">{{ t('settings.outboundBannerTitle') }}</span>
                <el-icon class="ss-outbound-rules-caret"><ArrowRight /></el-icon>
              </button>
              <div v-show="outboundRulesOpen" class="ss-outbound-rules-body">
                {{ t('settings.outboundBannerDesc') }}
              </div>
            </div>
            <template v-for="it in g.items" :key="it.key">
            <div v-if="showSettingRow(it)" class="ss-row">
              <div class="ss-row-main">
                <div class="ss-row-label mp-item-name">
                  {{ it.label_en && currentLocale === 'en' ? it.label_en : it.label }}
                  <el-tag size="small" :type="sourceTag(it)">{{ sourceText(it) }}</el-tag>
                  <el-tag v-if="isDirty(it)" size="small" type="warning" effect="plain">{{ t('settings.unsaved') }}</el-tag>
                  <el-tooltip
                    v-if="it.key === 'outbound_allow_private' && it.effective === true"
                    :content="t('settings.privateNetTip')"
                    placement="top"
                    :show-after="150"
                  >
                    <span class="ss-warn-dot" :aria-label="t('settings.privateNetAria')"><el-icon><WarningFilled /></el-icon></span>
                  </el-tooltip>
                </div>
                <div class="ss-row-desc mp-item-desc">{{ it.description_en && currentLocale === 'en' ? it.description_en : it.description }}</div>
              </div>
              <div class="ss-ctrl">
                <el-tooltip
                  v-if="it.type === 'bool'"
                  :disabled="!(it.source === 'env' && it.effective === true)"
                  :content="t('settings.envLocked')"
                  placement="top"
                >
                  <el-switch
                    :model-value="boolDraft(it)"
                    :disabled="switching || isEnvLocked(it)"
                    @update:modelValue="(v: boolean) => setDraft(it.key, v ? 'true' : 'false')"
                  />
                </el-tooltip>
                <el-input
                  v-else-if="it.type === 'int' && unitOf(it.key)"
                  :model-value="draftOf(it)"
                  :disabled="switching"
                  class="ss-unit ss-field"
                  @update:modelValue="(v: string) => setDraft(it.key, v)"
                >
                  <template #append>{{ unitOf(it.key) }}</template>
                </el-input>
                <el-input-number
                  v-else-if="it.type === 'int'"
                  :model-value="intDraft(it)"
                  :min="it.min ?? undefined"
                  :max="it.max ?? undefined"
                  :disabled="switching"
                  controls-position="right"
                  class="ss-field"
                  @update:modelValue="(v: number | undefined) => setDraft(it.key, v == null ? '' : String(v))"
                />
                <el-select
                  v-else-if="it.type === 'backend'"
                  :model-value="draftOf(it)"
                  :disabled="switching"
                  class="ss-field"
                  @update:modelValue="(v: string) => setDraft(it.key, v)"
                >
                  <el-option :label="t('settings.backendDb')" value="db" />
                  <el-option :label="t('settings.backendLocal')" value="local" />
                  <el-option :label="t('settings.backendS3')" value="s3" />
                </el-select>
                <el-input
                  v-else-if="it.key !== 'login_rate_limit'"
                  :model-value="draftOf(it)"
                  :placeholder="placeholderOf(it)"
                  :disabled="switching"
                  class="ss-field"
                  @update:modelValue="(v: string) => setDraft(it.key, v)"
                />
                <!-- 限流：双根拼框（次数后缀 + 独立下拉，接缝压边），后端仍存 N/second|minute|hour。
                     次数与单位写的是**同一个**草稿键 `N/unit`，保存时合成一个 PUT ——
                     不会拆成「改了单位次数没跟上」的两段式。 -->
                <div v-else class="ss-rate">
                  <el-input
                    :model-value="rateCount(it)"
                    :disabled="switching"
                    class="ss-rate-count"
                    @update:modelValue="(v: string) => setRateCount(it, v)"
                  >
                    <template #suffix><span class="ss-rate-ci">{{ t('settings.rateCountSuffix') }}</span></template>
                  </el-input>
                  <el-select
                    :model-value="rateUnit(it)"
                    :disabled="switching"
                    class="ss-rate-unit"
                    @update:modelValue="(u: string) => setRateUnit(it, u)"
                  >
                    <el-option :label="t('settings.unitSecond')" value="second" />
                    <el-option :label="t('settings.unitMinute')" value="minute" />
                    <el-option :label="t('settings.unitHour')" value="hour" />
                  </el-select>
                </div>
              </div>
            </div>
            </template>
            <!--
              S3 凭据：access/secret 走独立加密端点、不属于
              SETTING_DEFS，故不能由上面的通用行渲染。仅当任一后端选了
              s3（含未保存草稿）时展示——S3 配置与凭据必须同屏，
              否则管理员配了 endpoint/bucket 却找不到填密钥的地方。
            -->
            <div v-if="g.name === '存储' && s3Active" class="ss-row">
              <div class="ss-row-main">
                <div class="ss-row-label mp-item-name">
                  {{ t('settings.storageCredentials') }}
                  <el-tag size="small" :type="storageCred?.has_credentials ? 'success' : 'info'">
                    {{ storageCred?.has_credentials ? t('settings.configured') : t('settings.unconfigured') }}
                  </el-tag>
                </div>
                <div class="ss-row-desc mp-item-desc">{{ t('settings.storageCredentialsDesc') }}</div>
              </div>
              <div class="ss-ctrl">
                <el-button size="small" @click="openStorageCred" :icon="Setting">{{ t('settings.manage') }}</el-button>
              </div>
            </div>
            <!-- 出站禁止名单始终可见（同时拦截公网与内网）；出站允许名单仅在允许内网打开后展示（草稿即时生效）。 -->
            <div v-if="isOutboundGroup(g)" class="ss-row">
              <div class="ss-row-main">
                <div class="ss-row-label mp-item-name">{{ t('settings.denylistName') }}</div>
                <div class="ss-row-desc mp-item-desc">{{ t('settings.allowlistCount', { n: denylistCount }) }}</div>
              </div>
              <div class="ss-ctrl">
                <el-button size="small" @click="openListDialog('outbound_denylist')" :icon="Setting">{{ t('settings.manage') }}</el-button>
              </div>
            </div>
            <div v-if="g.name === '出站安全' && outboundPrivateAllowed" class="ss-row">
              <div class="ss-row-main">
                <div class="ss-row-label mp-item-name">{{ t('settings.allowlistName') }}</div>
                <div class="ss-row-desc mp-item-desc">{{ t('settings.allowlistCount', { n: allowlistCount }) }}</div>
              </div>
              <div class="ss-ctrl">
                <el-button size="small" @click="openListDialog('outbound_allowlist')" :icon="Setting">{{ t('settings.manage') }}</el-button>
              </div>
            </div>
            <!--
              每 Tab 一条操作条。
              只提交**本 Tab** 改过的项 —— 跨 Tab 攒着一起存会让用户不知道
              刚才那下保存到底存了哪些。
            -->
            <div class="ss-actions">
              <span class="ss-actions-tip">
                {{ dirtyOf(g).length ? t('settings.dirtyCount', { n: dirtyOf(g).length }) : t('settings.noChanges') }}
              </span>
              <el-button size="small" :disabled="dirtyOf(g).length === 0" @click="resetTab(g)" :icon="RefreshLeft">{{ t('common.action.reset') }}</el-button>
              <el-button
                size="small"
                type="primary"
                :loading="switching"
                :disabled="dirtyOf(g).length === 0"
                @click="onSaveTab(g)"
                :icon="Check"
              >{{ t('common.action.save') }}</el-button>
            </div>
          </el-card>
        </el-tab-pane>
        <el-tab-pane :label="t('settings.tabAi')" name="providers" lazy>
          <el-card class="ss-card" shadow="never">
            <!--
              那行字号较大），下面那行描述保留。
              ⚠️ .ss-row-main 必须留着：.ss-row 是 justify-content:space-between，
              只剩 .ss-ctrl 一个子项时按钮会落到**左侧起点**而不是右侧。
            -->
            <div class="ss-row">
              <div class="ss-row-main">
                <div class="ss-row-desc">{{ t('settings.providersIntro') }}</div>
              </div>
              <div class="ss-ctrl">
                <el-button size="small" type="primary" @click="provDialogVisible = true; provForm = { api_format: 'openai_chat', is_enabled: true, supports_vision: false, default_timeout_s: 600, default_max_tokens: undefined, default_context_window: undefined }" :icon="Plus">{{ t('settings.newProvider') }}</el-button>
              </div>
            </div>
        <div class="ss-list-scroll">
          <!--
            列表展示一致 —— 同一套 .mp-cfg-* 卡片（数据源列表也共用）。
            系统侧独有能力保留为卡片内控件：默认全员开关、授权人数入口。
          -->
          <div class="mp-cfg-list">
            <div
              v-for="row in providers"
              :key="row.id"
              class="mp-cfg-card"
              :class="{ 'is-default': row.is_default, 'is-off': !row.is_enabled }"
            >
              <div class="mp-cfg-top">
                <span class="mp-cfg-dot" :class="{ on: row.is_enabled }" aria-hidden="true"></span>
                <span class="mp-cfg-name" :title="row.name">{{ row.name }}</span>
                <el-tag v-if="row.is_default" size="small" type="success">{{ t('common.state.default') }}</el-tag>
                <el-tag v-if="!row.is_enabled" size="small" type="info">{{ t('settings.disabled') }}</el-tag>
                <el-tag size="small" :type="row.has_hosted_key ? 'success' : 'warning'">{{ row.has_hosted_key ? t('settings.configured') : t('settings.unconfigured') }}</el-tag>
                <span class="mp-cfg-spacer"></span>
                <el-tooltip :content="t('settings.defaultAllHint')" placement="top" :show-after="150">
                  <label class="mp-cfg-switch">
                    <span>{{ t('settings.colDefaultAll') }}</span>
                    <el-switch
                      size="small"
                      :model-value="!!row.default_all"
                      :loading="defaultAllSaving.has(row.id)"
                      @update:modelValue="(v: boolean) => onToggleDefaultAll(row, v)"
                    />
                  </label>
                </el-tooltip>
                <label class="mp-cfg-switch">
                  <span>{{ t('common.state.enabled') }}</span>
                  <el-switch
                    size="small"
                    :model-value="row.is_enabled"
                    :loading="provEnabledSaving.has(row.id)"
                    @update:modelValue="(v: boolean) => onToggleProvEnabled(row, v)"
                  />
                </label>
                <span class="mp-cfg-actions">
                  <!--
                    「设为默认」始终渲染：默认项置灰而不是消失 —— v-if 会让
                    这一格塌掉，与个人中心同一口径。
                  -->
                  <el-button
                    link type="success" size="small" :icon="Check"
                    :disabled="row.is_default || !row.is_enabled"
                    @click="onSetDefaultProv(row)"
                  >{{ t('common.action.setDefault') }}</el-button>
                  <!--
                    个人授权入口始终渲染同一个按钮：默认全员只切换 disabled，
                    不再在 el-button / span 之间互换 —— 两者宽度与行高不同，
                    切换时会把右侧操作图标整体推移。
                    默认全员已覆盖所有用户，入口保留但禁用，位置固定。
                  -->
                  <el-tooltip
                    :content="row.default_all ? t('settings.grantDefaultAllHint') : t('settings.grantManageHint')"
                    placement="top" :show-after="300"
                  >
                    <span class="mp-cfg-btn-wrap">
                      <el-button
                        link type="primary" size="small" :icon="Key"
                        :disabled="row.default_all"
                        @click="openAiGrantDialog(row)"
                      >{{ t('settings.grantCount', { n: row.user_grant_count }) }}</el-button>
                    </span>
                  </el-tooltip>
                  <el-tooltip :content="t('common.action.edit')" placement="top" :show-after="300">
                    <el-button link type="primary" size="small" :icon="Edit" :aria-label="t('common.action.edit')" @click="openProvDialog(row)" />
                  </el-tooltip>
                  <el-tooltip :content="t('settings.test')" placement="top" :show-after="300">
                    <el-button link size="small" :icon="Connection" :aria-label="t('settings.test')" @click="onTestProv(row)" />
                  </el-tooltip>
                  <el-tooltip :content="t('common.action.delete')" placement="top" :show-after="300">
                    <el-button class="mp-icon-danger" link size="small" :icon="Delete" :aria-label="t('common.action.delete')" @click="onDeleteProv(row)" />
                  </el-tooltip>
                </span>
              </div>
              <div class="mp-cfg-meta" :title="`${row.model} · ${row.base_url} · ${provProto(row.api_format)}`">
                <span class="mp-cfg-meta-model">{{ row.model }}</span>
                <span class="mp-cfg-meta-sep" aria-hidden="true">·</span>
                <span class="mp-cfg-meta-item mp-cfg-meta-url">{{ row.base_url }}</span>
                <span class="mp-cfg-meta-sep" aria-hidden="true">·</span>
                <span class="mp-cfg-meta-fixed">{{ provProto(row.api_format) }}</span>
              </div>
            </div>
            <el-empty v-if="!providers.length" :description="t('settings.providersEmpty')" :image-size="72" />
          </div>
        </div>
          </el-card>
        </el-tab-pane>
        <el-tab-pane :label="t('settings.tabDs')" name="dspresets" lazy>
          <el-card class="ss-card" shadow="never">
            <!--
              改用同一套 .mp-cfg-* 卡片列表；最多加一个查询筛选。
              筛选纯客户端（预设量级很小），覆盖名称/类型/地址/库/用户/备注。
            -->
            <div class="ss-row">
              <div class="ss-row-main">
                <div class="ss-row-desc">{{ t('settings.dsPresetsIntro') }}</div>
              </div>
              <div class="ds-preset-tools">
                <el-input
                  v-model="dsPresetQuery"
                  class="ds-preset-filter"
                  :placeholder="t('settings.presetFilterPlaceholder')"
                  :prefix-icon="Search"
                  clearable
                  size="small"
                />
                <el-button size="small" type="primary" @click="openDsProvDialog()" :icon="Plus">{{ t('settings.newPreset') }}</el-button>
              </div>
            </div>
            <div class="ss-list-scroll">
              <div class="mp-cfg-list">
                <div v-for="row in filteredDsPresets" :key="row.id" class="mp-cfg-card">
                  <div class="mp-cfg-top">
                    <span class="mp-cfg-dot" :class="{ on: row.is_enabled }" aria-hidden="true"></span>
                    <span class="mp-cfg-name" :title="row.name">{{ row.name }}</span>
                    <el-tooltip v-if="row.last_test_at" :content="formatTime(row.last_test_at)" placement="top">
                      <el-tag size="small" :type="row.last_test_ok ? 'success' : 'danger'">{{ row.last_test_ok ? t('settings.presetTested') : t('settings.presetUntested') }}</el-tag>
                    </el-tooltip>
                    <el-tag v-else size="small" type="info">{{ t('settings.presetUntested') }}</el-tag>
                    <el-tag v-if="dsPresetNoPassword(row)" size="small" type="danger">{{ t('settings.presetNoPassword') }}</el-tag>
                    <span class="mp-cfg-spacer"></span>
                    <label class="mp-cfg-switch">
                      <span>{{ t('settings.enabled') }}</span>
                      <el-switch
                        size="small"
                        :model-value="row.is_enabled"
                        @change="(v: boolean) => onToggleDsPreset(row, v)"
                      />
                    </label>
                    <span class="mp-cfg-actions">
                      <el-tooltip :content="t('settings.presetTest')" placement="top" :show-after="300">
                        <el-button link size="small" :icon="Connection" :loading="testingDsPresetId === row.id" :aria-label="t('settings.presetTest')" @click="onTestDsProv(row)" />
                      </el-tooltip>
                      <el-tooltip :content="t('common.action.edit')" placement="top" :show-after="300">
                        <el-button link type="primary" size="small" :icon="Edit" :aria-label="t('common.action.edit')" @click="openDsProvDialog(row)" />
                      </el-tooltip>
                      <el-button link type="primary" size="small" :icon="Key" @click="openGrantDialog(row)">{{ t('settings.grant') }}</el-button>
                      <el-tooltip :content="t('common.action.delete')" placement="top" :show-after="300">
                        <el-button class="mp-icon-danger" link size="small" :icon="Delete" :aria-label="t('common.action.delete')" @click="onDeleteDsProv(row)" />
                      </el-tooltip>
                    </span>
                  </div>
                  <div class="mp-cfg-meta" :title="dsPresetMeta(row)">
                    <span class="mp-cfg-meta-fixed">{{ dbTypeLabel(row.db_type) }}</span>
                    <span class="mp-cfg-meta-sep" aria-hidden="true">·</span>
                    <span class="mp-cfg-meta-item mp-cfg-meta-url">{{ row.host }}:{{ row.port ?? '—' }}</span>
                    <template v-if="row.database_name">
                      <span class="mp-cfg-meta-sep" aria-hidden="true">·</span>
                      <span class="mp-cfg-meta-item mp-cfg-meta-db">{{ row.database_name }}</span>
                    </template>
                    <template v-if="row.username">
                      <span class="mp-cfg-meta-sep" aria-hidden="true">·</span>
                      <span class="mp-cfg-meta-fixed">{{ row.username }}</span>
                    </template>
                    <template v-if="row.remark">
                      <span class="mp-cfg-meta-sep" aria-hidden="true">·</span>
                      <span class="mp-cfg-meta-item mp-cfg-meta-desc">{{ row.remark }}</span>
                    </template>
                  </div>
                </div>
                <el-empty
                  v-if="!filteredDsPresets.length"
                  :description="dsPresetQuery.trim() ? t('settings.presetFilterEmpty') : t('settings.presetEmpty')"
                  :image-size="72"
                />
              </div>
            </div>
          </el-card>
        </el-tab-pane>
      </el-tabs>
      <!--
        AI 个人授权：从配置卡片的「N 人」打开，
        服务商由卡片固定，不再需要独立页签里的服务商下拉。
      -->
      <el-dialog
        v-model="aiGrantVisible"
        class="grant-dialog"
        :title="t('settings.aiGrantDialogTitle', { name: aiGrantProviderName })"
        width="min(880px, 92vw)"
        append-to-body
      >
        <p class="grant-intro">{{ t('settings.aiGrantsIntro') }}</p>
        <div class="grant-query">
          <el-input
            v-model="grantQuery"
            :placeholder="t('settings.grantUserSearch')"
            clearable
            size="small"
            style="width: 200px"
            @keyup.enter="onGrantQuery"
            @clear="onGrantQuery"
          />
          <el-select
            v-model="grantProjectFilter"
            :placeholder="t('settings.grantProjectFilter')"
            clearable
            filterable
            size="small"
            style="width: 190px"
            @change="onGrantQuery"
          >
            <el-option v-for="p in projectOptions" :key="p.id" :value="p.id" :label="p.name" />
          </el-select>
          <el-select
            v-model="grantStatusFilter"
            size="small"
            style="width: 130px"
            @change="onGrantQuery"
          >
            <!-- 用 'all' 哨兵而不是 null：EP 的 select 把 null 当「未选择」，
                 会退回显示 placeholder 而不是「全部状态」。 -->
            <el-option value="all" :label="t('settings.grantStatusAll')" />
            <el-option value="no" :label="t('settings.grantStatusNo')" />
            <el-option value="yes" :label="t('settings.grantStatusYes')" />
          </el-select>
          <el-button size="small" type="primary" @click="onGrantQuery" :icon="Search">{{ t('settings.query') }}</el-button>
        </div>
        <div class="grant-toolbar">
          <el-button size="small" :disabled="!grantRows.length" @click="selectGrantPage" :icon="Check">{{ t('settings.selectPage') }}</el-button>
          <el-button size="small" :disabled="!grantSelection.length" @click="clearGrantSelection" :icon="Close">{{ t('settings.clearSelection') }}</el-button>
          <el-button size="small" type="primary" :disabled="!selectedToGrant.length || grantSaving" @click="onBatchGrant" :icon="Key">
            {{ t('settings.batchGrant') }}
          </el-button>
          <el-button size="small" :disabled="!selectedToRevoke.length || grantSaving" @click="onBatchRevoke" :icon="Close">
            {{ t('settings.batchRevoke') }}
          </el-button>
          <span class="grant-selected">{{ t('settings.selectedCount', { n: grantSelection.length }) }}</span>
        </div>
        <div class="ss-tbl-scroll">
          <el-table
            ref="grantTableRef"
            :data="grantRows"
            size="small"
            v-loading="grantLoading"
            max-height="360"
            :tooltip-options="{ popperClass: 'grant-cell-tip' }"
            @selection-change="(rows: AIGrantCandidate[]) => (grantSelection = rows)"
          >
            <el-table-column type="selection" width="44" />
            <el-table-column :label="t('settings.colUser')" min-width="170" show-overflow-tooltip>
              <template #default="{ row }">
                {{ row.username }}<span v-if="row.display_name" class="grant-un">（{{ row.display_name }}）</span>
              </template>
            </el-table-column>
            <el-table-column :label="t('settings.colProjects')" min-width="200" show-overflow-tooltip>
              <template #default="{ row }">
                <span v-if="row.project_names?.length">{{ row.project_names.join(t('projects.ai.modelSep')) }}</span>
                <span v-else class="grant-un">{{ t('settings.noProjects') }}</span>
              </template>
            </el-table-column>
            <el-table-column :label="t('settings.colGrantState')" width="110">
              <template #default="{ row }">
                <el-tag v-if="row.granted" size="small" type="success">{{ t('settings.granted') }}</el-tag>
                <span v-else class="grant-un">{{ t('settings.ungranted') }}</span>
              </template>
            </el-table-column>
            <el-table-column :label="t('settings.colGrantedAt')" width="160" show-overflow-tooltip>
              <template #default="{ row }">{{ row.granted_at ? formatTime(row.granted_at) : '—' }}</template>
            </el-table-column>
            <el-table-column :label="t('settings.colOps')" width="84" align="center">
              <template #default="{ row }">
                <div class="mp-ops">
                  <el-tooltip :content="row.granted ? t('settings.revoke') : t('settings.grant')" placement="top">
                    <button
                      v-if="!row.granted"
                      type="button"
                      class="mp-op"
                      :class="{ 'is-disabled': grantSaving }"
                      :disabled="grantSaving"
                      :aria-label="t('settings.grant')"
                      @click="onGrantUser(row)"
                    >
                      <el-icon :size="17"><Key /></el-icon>
                    </button>
                    <button
                      v-else
                      type="button"
                      class="mp-op is-danger"
                      :class="{ 'is-disabled': grantSaving }"
                      :disabled="grantSaving"
                      :aria-label="t('settings.revoke')"
                      @click="onRevokeUser(row)"
                    >
                      <el-icon :size="17"><Close /></el-icon>
                    </button>
                  </el-tooltip>
                </div>
              </template>
            </el-table-column>
          </el-table>
        </div>
        <div class="grant-pager">
          <el-pagination
            v-model:current-page="grantPage"
            v-model:page-size="grantPageSize"
            :total="grantTotal"
            :page-sizes="[10, 20, 50]"
            layout="total, sizes, prev, pager, next"
            size="small"
            @current-change="loadGrantCandidates"
            @size-change="onGrantSizeChange"
          />
        </div>
        <template #footer>
          <el-button size="small" @click="aiGrantVisible = false" :icon="Close">{{ t('common.action.close') }}</el-button>
        </template>
      </el-dialog>
      <el-dialog v-model="provDialogVisible" :title="provForm.id ? t('settings.dialogEditProvider') : t('settings.dialogNewProvider')" width="520px" append-to-body class="mp-form-dialog">
        <el-form :model="provForm" label-width="90px" size="small">
          <el-form-item :label="t('settings.fieldName')" required>
            <el-input v-model="provForm.name" maxlength="100" />
          </el-form-item>
          <el-form-item :label="t('settings.fieldProtocol')" required>
            <el-select v-model="provForm.api_format" style="width: 100%">
              <el-option :label="t('settings.protocolOpenaiOption')" value="openai_chat" />
              <el-option :label="t('settings.protocolAnthropicOption')" value="anthropic" />
              <el-option :label="t('settings.protocolResponsesOption')" value="openai_responses" />
            </el-select>
          </el-form-item>
          <el-form-item :label="t('settings.fieldApiUrl')" required>
            <el-input v-model="provForm.base_url" placeholder="https://api.example.com/v1" />
            <span class="ss-hint">{{ t('settings.versionHint') }}</span>
          </el-form-item>
          <el-form-item :label="t('settings.fieldModel')" required>
            <el-input v-model="provForm.model" />
          </el-form-item>
          <el-form-item :label="t('settings.fieldVision')">
            <el-checkbox v-model="provForm.supports_vision" />
            <span class="ss-hint">{{ t('settings.visionHint') }}</span>
          </el-form-item>
          <el-form-item :label="t('settings.fieldApiKey')">
            <el-input v-model="provForm.api_key" type="password" show-password autocomplete="new-password"
              :placeholder="t('settings.keyPlaceholder')" />
            <span class="ss-hint">{{ t('settings.keyHint') }}</span>
          </el-form-item>
          <el-form-item :label="t('settings.fieldTimeout')">
            <el-input-number v-model="provForm.default_timeout_s" :min="5" :max="600" />
          </el-form-item>
          <!--
            Token预算：与个人级 AI 配置同义同源（同一张 AIConfig 表）。
            留空 = **不限制**（用模型自己的输出上限）。填了就把生成压到那个数。
          -->
          <el-form-item :label="t('settings.fieldBudget')">
            <el-input-number v-model="provForm.default_max_tokens" :min="256" :max="200000"
              :step="1000" controls-position="right" :placeholder="t('settings.budgetEmpty')" />
            <span class="ss-hint ss-hint-inline">{{ t('settings.budgetEmpty') }}</span>
          </el-form-item>
          <el-form-item :label="t('settings.fieldContextWindow')">
            <el-input-number v-model="provForm.default_context_window" :min="4096" :max="2000000"
              :step="8192" controls-position="right" :placeholder="t('settings.contextWindowEmpty')" />
            <span class="ss-hint">{{ t('settings.contextWindowHint') }}</span>
          </el-form-item>
          <el-form-item :label="t('settings.fieldProxy')">
            <el-input v-model="provForm.default_proxy_url" :placeholder="t('settings.proxyPlaceholder')" />
          </el-form-item>
          <el-form-item :label="t('settings.fieldEnabled')">
            <el-switch v-model="provForm.is_enabled" />
          </el-form-item>
          <el-form-item :label="t('common.field.notes')">
            <el-input v-model="provForm.remark" type="textarea" :rows="2" maxlength="500" />
          </el-form-item>
        </el-form>
        <template #footer>
          <el-button
            v-if="provForm.id && provEditingHasKey"
            size="small" :loading="provSaving" @click="onClearProvKey"
            :icon="Delete"
          >{{ t('settings.clearHostedKey') }}</el-button>
          <el-button size="small" @click="provDialogVisible = false" :icon="Close">{{ t('common.action.cancel') }}</el-button>
          <el-button size="small" type="primary" :loading="provSaving" @click="onSaveProv" :icon="Check">{{ t('common.action.save') }}</el-button>
        </template>
      </el-dialog>
      <el-dialog v-model="provTestVisible" :title="t('settings.testDialogTitle')" width="440px" append-to-body>
        <el-form label-width="90px" size="small">
          <el-form-item :label="t('settings.keySource')">
            <el-radio-group v-model="provTestMode">
              <el-radio value="stored" :disabled="!provTestHasKey">{{ t('settings.useStoredKey') }}</el-radio>
              <el-radio value="input">{{ t('settings.useInputKey') }}</el-radio>
            </el-radio-group>
          </el-form-item>
          <el-form-item v-if="provTestMode === 'input'" label="API Key" required>
            <el-input v-model="provTestKey" type="password" show-password :placeholder="t('settings.testKeyPlaceholder')" />
          </el-form-item>
          <el-alert v-else-if="!provTestHasKey" type="warning" :closable="false" show-icon
            :title="t('settings.noHostedKeyAlert')" />
          <div class="ss-row-desc">{{ t('settings.testCostHint') }}</div>
        </el-form>
        <template #footer>
          <el-button size="small" @click="provTestVisible = false" :icon="Close">{{ t('common.action.cancel') }}</el-button>
          <el-button size="small" type="primary" :loading="provSaving" :disabled="provTestMode === 'stored' && !provTestHasKey" @click="onDoTestProv" :icon="Connection">{{ t('settings.test') }}</el-button>
        </template>
      </el-dialog>
      <el-dialog v-model="dsProvDialogVisible" :title="dsProvForm.id ? t('settings.dialogEditPreset') : t('settings.dialogNewPreset')" width="720px" append-to-body class="mp-form-dialog">
        <el-form ref="dsProvFormRef" :model="dsProvForm" :rules="dsProvRules" :validate-on-rule-change="false" label-width="90px" size="small" class="mp-form-grid">
          <el-form-item :label="t('settings.fieldName')" prop="name" required class="is-full">
            <el-input v-model="dsProvForm.name" maxlength="100" :placeholder="t('settings.presetNamePlaceholder')" />
          </el-form-item>
          <el-form-item :label="t('settings.fieldType')" prop="db_type" required :class="{ 'is-full': dsProvForm.db_type === 'sqlite' }">
            <el-select v-model="dsProvForm.db_type" style="width: 100%" @change="onDsProvTypeChange">
              <el-option label="MySQL" value="mysql" />
              <el-option label="PostgreSQL" value="postgres" />
              <el-option :label="t('settings.typeSqlite')" value="sqlite" />
              <el-option :label="t('settings.typeRedis')" value="redis" />
            </el-select>
          </el-form-item>
          <el-form-item v-if="dsProvForm.db_type !== 'sqlite'" :label="t('settings.fieldPort')" prop="port" required>
            <el-input-number v-model="dsProvForm.port" :min="1" :max="65535" />
          </el-form-item>
          <el-form-item :label="t('settings.fieldHost')" prop="host" required class="is-full">
            <el-input v-model="dsProvForm.host" placeholder="127.0.0.1" />
          </el-form-item>
          <el-form-item :label="dsProvForm.db_type === 'redis' ? t('settings.fieldDbIndex') : t('settings.fieldDatabase')" prop="database_name" required :class="{ 'is-full': dsProvForm.db_type === 'sqlite' }">
            <el-input v-model="dsProvForm.database_name" :placeholder="dsProvDatabasePlaceholder" />
          </el-form-item>
          <el-form-item v-if="dsProvForm.db_type !== 'sqlite'" :label="t('settings.fieldUser')" prop="username" :required="dsProvForm.db_type !== 'redis'">
            <el-input v-model="dsProvForm.username" :placeholder="dsProvUsernamePlaceholder" />
          </el-form-item>
          <el-form-item v-if="dsProvForm.db_type !== 'sqlite'" :label="t('settings.fieldPassword')" prop="password" :required="dsProvPasswordRequired" class="is-full">
            <el-input v-model="dsProvForm.password" type="password" show-password autocomplete="new-password"
              :placeholder="dsProvPasswordPlaceholder" />
            <span class="ss-hint">{{ t('settings.presetPasswordHint') }}</span>
          </el-form-item>
          <el-form-item :label="t('settings.fieldEnabled')">
            <el-switch v-model="dsProvForm.is_enabled" />
          </el-form-item>
          <!-- 启用与「清除已存密码」同排两列；新建态没有清除项，右半格留空是栅格预期，
               不把启用撑成整行，避免新建/编辑两态的行高与字段位置跳动。 -->
          <!-- label 用「密码」而非「清除已存密码」：90px label 放不下后者（英文必折行），
               清除语义由复选框文案承载，label 只负责标识字段归属。 -->
          <!-- MySQL / PostgreSQL 密码必填，不存在「清除后无密码」的合法状态，所以
               清除项只在 Redis（密码可选）的编辑态出现。 -->
          <el-form-item v-if="dsProvForm.id && dsProvForm.db_type === 'redis'" :label="t('settings.fieldPassword')">
            <el-checkbox v-model="dsProvForm.clear_password" :disabled="!dsProvRowHasPassword">{{ t('settings.clearPassword') }}</el-checkbox>
          </el-form-item>
          <el-form-item :label="t('common.field.notes')" class="is-full">
            <el-input v-model="dsProvForm.remark" type="textarea" :rows="2" maxlength="500" :placeholder="t('settings.presetRemarkPlaceholder')" />
          </el-form-item>
        </el-form>
        <template #footer>
          <el-button size="small" @click="dsProvDialogVisible = false" :icon="Close">{{ t('common.action.cancel') }}</el-button>
          <el-button size="small" type="primary" :loading="dsProvSaving" @click="onSaveDsProv" :icon="Check">{{ t('common.action.save') }}</el-button>
        </template>
      </el-dialog>
      <!-- 授权管理：已授权项目列表 + 按名称搜索批量授权 -->
      <el-dialog v-model="grantVisible" class="grant-dialog" :title="t('settings.grantTitle', { name: grantTargetName })" width="640px" append-to-body>
        <div style="display: flex; gap: 8px; margin-bottom: 12px">
          <el-input
            v-model="grantSearch"
            :placeholder="t('settings.grantSearchPlaceholder')"
            clearable
            size="small"
            style="flex: 1; min-width: 0"
            @keyup.enter="onGrantSearch"
            @clear="onGrantSearch"
          />
          <!-- 已授权/未授权筛选：纯客户端过滤候选列表（列表不重复请求服务端） -->
          <el-select
            v-model="dsGrantStatusFilter"
            size="small"
            style="width: 130px; flex: none"
            :placeholder="t('settings.grantStatusAll')"
            :aria-label="t('settings.colStatus')"
          >
            <el-option :value="null" :label="t('settings.grantStatusAll')" />
            <el-option :value="false" :label="t('settings.grantStatusNo')" />
            <el-option :value="true" :label="t('settings.grantStatusYes')" />
          </el-select>
        </div>
        <el-alert v-if="grantPresetRow && !grantPresetRow.is_enabled" type="warning" :closable="false" show-icon
          :title="t('settings.grantPresetDisabledWarn')" style="margin-bottom: 8px" />
        <el-alert v-if="grantPresetRow && !grantPresetRow.has_password && (grantPresetRow.db_type === 'mysql' || grantPresetRow.db_type === 'postgres')" type="warning" :closable="false" show-icon
          :title="t('settings.grantPresetNoPasswordWarn')" style="margin-bottom: 8px" />
        <el-alert v-if="grantPresetRow && !grantPresetRow.last_test_ok" type="info" :closable="false" show-icon
          :title="t('settings.grantPresetUntestedWarn')" style="margin-bottom: 8px" />
        <el-table :data="grantVisibleRows" size="small" max-height="260" :empty-text="t('settings.noMatchProjects')">
          <el-table-column prop="name" :label="t('settings.colProject')" min-width="160" />
          <el-table-column prop="code" :label="t('settings.colCode')" min-width="120" />
          <el-table-column :label="t('settings.colStatus')" width="100">
            <template #default="{ row }">
              <el-tag v-if="grantedIds.has(row.id)" size="small" type="success">{{ t('settings.granted') }}</el-tag>
              <span v-else class="grant-un">{{ t('settings.ungranted') }}</span>
            </template>
          </el-table-column>
          <el-table-column :label="t('settings.colOps')" width="84" align="center">
            <template #default="{ row }">
              <!-- 操作列图标化：弹窗表格与服务端列表页同一口径，文案进 tooltip / aria-label。 -->
              <div class="mp-ops">
                <el-tooltip :content="grantedIds.has(row.id) ? t('settings.revoke') : t('settings.grant')" placement="top">
                  <button
                    v-if="!grantedIds.has(row.id)"
                    type="button"
                    class="mp-op"
                    :class="{ 'is-disabled': grantSaving }"
                    :disabled="grantSaving"
                    :aria-label="t('settings.grant')"
                    @click="onGrantOne(row)"
                  >
                    <el-icon :size="17"><Key /></el-icon>
                  </button>
                  <button
                    v-else
                    type="button"
                    class="mp-op is-danger"
                    :class="{ 'is-disabled': grantSaving }"
                    :disabled="grantSaving"
                    :aria-label="t('settings.revoke')"
                    @click="onRevokeOne(row)"
                  >
                    <el-icon :size="17"><Close /></el-icon>
                  </button>
                </el-tooltip>
              </div>
            </template>
          </el-table-column>
        </el-table>
        <div class="grant-hint">{{ t('settings.grantHintDs') }}</div>
        <template #footer>
          <el-button size="small" @click="grantVisible = false" :icon="Close">{{ t('settings.close') }}</el-button>
        </template>
      </el-dialog>
      <!-- 统一出站允许/禁止名单共享弹窗（支持 IP/域名/CIDR 及可选 :端口；禁止 /0 通配） -->
      <el-dialog v-model="allowVisible" :title="allowDialogTitle" width="580px" class="egress-list-dialog" append-to-body @open="openAllow">
        <div class="allow-hint">{{ allowDialogHint }}</div>
        <el-table :data="allowRows" size="small" max-height="260" :empty-text="t('settings.noEntries')">
          <el-table-column :label="t('settings.colValue')" min-width="220">
            <template #default="{ row, $index }">
              <el-input
                v-model="allowRows[$index]"
                size="small"
                :placeholder="t('settings.valuePlaceholder')"
                :class="{ 'allow-bad': allowEntryError(row) }"
              />
            </template>
          </el-table-column>
          <el-table-column :label="t('settings.colType')" width="90">
            <template #default="{ row }">
              <el-tooltip :content="allowEntryError(row)" placement="top" :disabled="!allowEntryError(row)">
                <el-tag size="small" :type="allowTypeTag(row)">{{ allowEntryType(row) }}</el-tag>
              </el-tooltip>
            </template>
          </el-table-column>
          <el-table-column :label="t('settings.colOps')" width="70" align="center">
            <template #default="{ $index }">
              <div class="mp-ops">
                <el-tooltip :content="t('common.action.delete')" placement="top">
                  <button type="button" class="mp-op is-danger" :aria-label="t('common.action.delete')" @click="removeAllow($index)">
                    <el-icon :size="17"><Delete /></el-icon>
                  </button>
                </el-tooltip>
              </div>
            </template>
          </el-table-column>
        </el-table>
        <div class="allow-add">
          <el-input
            v-model="allowNew"
            size="small"
            :placeholder="t('settings.addPlaceholder')"
            @keyup.enter="addAllow"
          />
          <el-button size="small" :disabled="!allowNewParts.length || !!allowNewError" @click="addAllow" :icon="Plus">{{ t('settings.add') }}</el-button>
        </div>
        <div v-if="allowNewError" class="allow-err">{{ allowNewError }}</div>
        <div v-if="allowInvalidCount > 0" class="allow-err">{{ t('settings.invalidCount', { n: allowInvalidCount }) }}</div>
        <template #footer>
          <el-button size="small" @click="allowVisible = false" :icon="Close">{{ t('common.action.cancel') }}</el-button>
          <el-button size="small" type="primary" :loading="allowSaving" :disabled="allowInvalidCount > 0" @click="onSaveAllow" :icon="Check">{{ t('common.action.save') }}</el-button>
        </template>
      </el-dialog>
      <!-- S3 凭据：只写不回显；两项同时为空 = 清除。 -->
      <el-dialog v-model="credDialogVisible" :title="t('settings.storageCredentials')" width="440px" append-to-body>
        <div class="allow-hint">{{ t('settings.storageCredentialsHint') }}</div>
        <el-form label-position="top">
          <el-form-item :label="t('settings.storageAccessKey')">
            <el-input
              v-model="credForm.access_key"
              type="password"
              show-password
              autocomplete="new-password"
              :placeholder="t('settings.storageAccessKeyPlaceholder')"
            />
          </el-form-item>
          <el-form-item :label="t('settings.storageSecretKey')">
            <el-input
              v-model="credForm.secret_key"
              type="password"
              show-password
              autocomplete="new-password"
              :placeholder="t('settings.storageSecretKeyPlaceholder')"
            />
          </el-form-item>
        </el-form>
        <template #footer>
          <el-button size="small" @click="credDialogVisible = false" :icon="Close">{{ t('common.action.cancel') }}</el-button>
          <el-button size="small" type="primary" :loading="credSaving" @click="onSaveStorageCred" :icon="Check">{{ t('common.action.save') }}</el-button>
        </template>
      </el-dialog>
    </section>
  </app-shell>
</template>

<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, reactive, ref, watch } from 'vue'
import { onBeforeRouteLeave } from 'vue-router'
import { ArrowRight, Check, Close, Connection, Delete, Edit, InfoFilled, Key, Plus, RefreshLeft, Search, Setting, WarningFilled } from '@/components/icons'
import { ElMessage, ElMessageBox, type FormInstance, type FormRules } from 'element-plus'
import { useI18n } from 'vue-i18n'
import { currentLocale } from '@/locales/index.ts'
import AppShell from '@/components/AppShell.vue'
import { useAuthStore } from '@/stores/auth'
import { useAssistantStore } from '@/stores/assistant'
import { loadStoredToken } from '@/api/client'
import {
  fetchStorageCredentials,
  fetchSystemSettings,
  updateStorageCredentials,
  updateSystemSetting,
  type StorageCredentialsState,
  type SystemSettingItem,
} from '@/api/systemSettings'
import {
  createAIProvider,
  createDSPreset,
  deleteAIProvider,
  deleteDSPreset,
  grantAIUsers,
  grantDSPreset,
  listAIGrantCandidates,
  listAIProviders,
  listDSGrants,
  listDSPresets,
  revokeAIUsers,
  revokeDSGrant,
  setDefaultAIProvider,
  testDSPreset,
  testAIProvider,
  updateAIProvider,
  updateDSPreset,
  type AIGrantCandidate,
  type AIProvider,
  type AIProviderPayload,
  type DSPreset,
  type DSPresetPayload,
} from '@/api/aiProviders'
import { confirmAction } from '@/utils/confirm'
import { dsPresetNeedsPassword, dsPresetPasswordRequired } from '@/utils/dsPresetPassword'
import { filterGrantCandidates } from '@/utils/grantFilter'
import { specificErrorText, userFacingErrorText } from '@/utils/errorText'
import { formatTime } from '@/utils/datetime'
import {
  boolDraft as draftBool,
  describeSkip,
  dirtyOf as draftDirtyOf,
  draftOf as rawDraftOf,
  intDraft as draftInt,
  isDirty as draftIsDirty,
  isEnvLocked,
  parseRate,
  planTabSave,
  rateCount as draftRateCount,
  rateUnit as draftRateUnit,
  setRateCount as applyRateCount,
  setRateUnit as applyRateUnit,
} from '@/utils/systemSettingsDraft'
import { listProjects } from '@/api/projects'
import { useAssistantOverlay } from '@/composables/useAssistantOverlay'

const { t } = useI18n()

/** 按当前语言取设置项文案；后端未提供英文时退回中文（`label_en` 为空串也算未提供）。 */
function labelOf(it: SystemSettingItem): string {
  return currentLocale.value === 'en' && it.label_en ? it.label_en : it.label
}

/** 输入框提示同理。后端 `placeholder_en` 缺省时等于 `placeholder`（中文）。 */
function placeholderOf(it: SystemSettingItem): string {
  return currentLocale.value === 'en' && it.placeholder_en ? it.placeholder_en : (it.placeholder ?? '')
}
const auth = useAuthStore()
/** 保存 AI 图片总开关后主动刷新助手配置：已打开的面板要立刻隐藏/恢复贴图入口。 */
const assistantStore = useAssistantStore()
const loading = ref(false)
const switching = ref(false)
const settings = ref<SystemSettingItem[]>([])

/*
 * 存储后端：type='backend' 渲染为下拉；S3 相关项与凭据行只在
 * 任一后端选了 s3 时展示。
 *
 * 判据用**草稿 ∪ 库值**：用户把下拉切到 s3 但还没点保存时，S3 字段必须
 * 立即出现（否则要保存一次才看得见，等于多一步）。反过来切回 db/local 时
 * 草稿仍是 s3 之前的值，字段收起。
 */
const S3_KEYS = new Set([
  'storage_s3_endpoint',
  'storage_s3_bucket',
  'storage_s3_region',
  'storage_s3_path_prefix',
])
const BACKEND_KEYS = ['avatar_storage_backend', 'asset_storage_backend', 'ai_image_storage_backend'] as const
/* AI 图片设置已并入「存储」Tab：总开关关闭时，块内其余行隐藏。 */
const AI_IMAGE_KEYS = new Set([
  'ai_image_enabled',
  'ai_image_storage_backend',
  'ai_image_retention_days',
  'ai_image_cleanup_interval_h',
  'ai_image_cleanup_batch',
  'ai_image_per_message_max',
  'ai_image_per_request_max',
  'ai_image_session_quota_mb',
  'ai_image_user_quota_mb',
])

/** 任一存储后端（头像/资源/AI 图片；草稿优先）当前是否选了 s3。 */
const s3Active = computed(() =>
  BACKEND_KEYS.some((key) => {
    const it = settings.value.find((s) => s.key === key)
    return !!it && draftOf(it) === 's3'
  }),
)

/** 设置行是否可见：outbound_allowlist/denylist 由专用弹窗行接管；S3 四项仅在 s3 生效时展示。
 *  脏项永远可见——否则用户改了 S3 字段又切回 db/local 时，字段消失但
 *  「N 项未保存」仍把它算进去，用户找不到是哪一项。 */
function showSettingRow(it: SystemSettingItem): boolean {
  if (it.key === 'outbound_allowlist' || it.key === 'outbound_denylist') return false
  if (S3_KEYS.has(it.key)) return s3Active.value || isDirty(it)
  // AI 图片：总开关关闭时块内其余项不生效，直接隐藏；
  // 脏项例外——与 S3 同理，否则「N 项未保存」会找不到对应行。
  if (AI_IMAGE_KEYS.has(it.key) && it.key !== 'ai_image_enabled') {
    return aiImageEnabled.value || isDirty(it)
  }
  return true
}

/** 用 ASCII 设置键定位「出站安全」分组（英文界面用 group_en，避免重复硬编码中文分组名触发 CJK 棘轮）。 */
const isOutboundGroup = (g: { items: SystemSettingItem[] }) =>
  g.items.some((it) => it.key === 'outbound_allow_private')

/** S3 凭据状态（只回 has_credentials，密文永不出接口）。 */
const storageCred = ref<StorageCredentialsState | null>(null)
const credDialogVisible = ref(false)
const credSaving = ref(false)
const credForm = reactive({ access_key: '', secret_key: '' })

async function loadStorageCredentials() {
  try {
    storageCred.value = (await fetchStorageCredentials()).data
  } catch {
    // 凭据端点异常不阻塞设置页（其它设置照常可改）；状态显示为未配置
    storageCred.value = { has_credentials: false }
  }
}

function openStorageCred() {
  credForm.access_key = ''
  credForm.secret_key = ''
  credDialogVisible.value = true
}

async function onSaveStorageCred() {
  if (credSaving.value) return
  const access = credForm.access_key.trim()
  const secret = credForm.secret_key.trim()
  if (!!access !== !!secret) {
    ElMessage.error(t('settings.credentialsPairRequired'))
    return
  }
  credSaving.value = true
  try {
    storageCred.value = (await updateStorageCredentials(access, secret)).data
    credDialogVisible.value = false
    if (access) ElMessage.success(t('settings.credentialsSaved'))
    else ElMessage.success(t('settings.credentialsCleared'))
  } catch (e: any) {
    ElMessage.error(specificErrorText(e) || t('settings.saveFailed'))
  } finally {
    credSaving.value = false
  }
}

/** 当前 Tab：默认第一个后端分组；后端新增分组自动成为新 Tab */
const activeTab = ref('')
/*
 * 所有 Tab 共用一个 .el-tabs__content：切换时复位滚动位置，否则会串用上一个
 * Tab 的位置。
 */
const rootRef = ref<HTMLElement | null>(null)
watch(activeTab, () => {
  nextTick(() => {
    rootRef.value?.querySelector<HTMLElement>('.el-tabs__content')?.scrollTo({ top: 0 })
  })
})

/*
 * 全部 Tab 锁一屏：表单型 Tab 在小分辨率/高缩放下
 * 同样会把整页撑高，统一由卡片内容区自身滚动；表格型 Tab 仍由
 * .ss-tbl-scroll 内部滚。见下方 <style> 的一屏高度链。
 */

/**
 * 分组：Tab 的 `name` 仍用后端中文原值（`activeTab` 与之比对，且后端分组是
 * 稳定标识），**显示的 label 走当前语言**。双语都从后端拿（`group` /
 * `group_en`），前端不维护第二张分组译名表 —— 新增分组时漏译会比漏一个
 * label 更显眼，而两张表必然漂移。
 */
const groups = computed(() => {
  const order: string[] = []
  const map = new Map<string, SystemSettingItem[]>()
  for (const it of settings.value) {
    if (!map.has(it.group)) {
      map.set(it.group, [])
      order.push(it.group)
    }
    map.get(it.group)!.push(it)
  }
  return order.map((name) => ({
    name,
    label: currentLocale.value === 'en' ? (map.get(name)![0].group_en ?? name) : name,
    items: map.get(name)!,
  }))
})

function sourceTag(it: SystemSettingItem) {
  return it.source === 'db' ? 'success' : it.source === 'env' ? 'warning' : 'info'
}
function sourceText(it: SystemSettingItem) {
  return it.source === 'db' ? t('settings.sourceDb') : it.source === 'env' ? t('settings.sourceEnv') : t('settings.sourceDefault')
}

/** 草稿：key → 用户本次输入的字符串。控件唯一真值来源，只在 setDraft 被写。 */
const drafts = ref<Record<string, string>>({})
/** 模板用的薄壳：把 ref 摊平传给纯函数（逻辑与断言都在 util 里） */
const draftOf = (it: SystemSettingItem) => rawDraftOf(it, drafts.value)
const boolDraft = (it: SystemSettingItem) => draftBool(it, drafts.value)
const intDraft = (it: SystemSettingItem) => draftInt(it, drafts.value)
const rateCount = (it: SystemSettingItem) => draftRateCount(it, drafts.value)
const rateUnit = (it: SystemSettingItem) => draftRateUnit(it, drafts.value)
function setDraft(key: string, v: string) {
  drafts.value[key] = v
}
function setRateCount(it: SystemSettingItem, v: string) {
  drafts.value = applyRateCount(it, drafts.value, v)
}
function setRateUnit(it: SystemSettingItem, u: string) {
  drafts.value = applyRateUnit(it, drafts.value, u)
}

async function loadSettingsOnly() {
  loading.value = true
  try {
    const s = await fetchSystemSettings()
    settings.value = s.data.settings
    drafts.value = {}
    if (!groups.value.some((g) => g.name === activeTab.value)) {
      activeTab.value = groups.value[0]?.name ?? 'providers'
    }
    // prevTab 与 activeTab 对齐：load() 可能把 Tab 拨到第一个分组，
    // 不同步的话 onTabChange 的回滚会指向一个已经不存在的 Tab。
    prevTab.value = activeTab.value
  } catch (e: any) {
    ElMessage.error(specificErrorText(e) || t('settings.loadFailed'))
  } finally {
    loading.value = false
  }
}

async function load() {
  const [, provRes, dsRes] = await Promise.allSettled([
    loadSettingsOnly(),
    listAIProviders(),
    listDSPresets(),
  ])
  providers.value = provRes.status === 'fulfilled' ? provRes.value.data : []
  dsPresets.value = dsRes.status === 'fulfilled' ? dsRes.value.data : []
}

// ---- AI 配置 ----
const providers = ref<AIProvider[]>([])
const provDialogVisible = ref(false)
const provSaving = ref(false)
const provForm = ref<Partial<AIProviderPayload> & { id?: string }>({})
const provTestVisible = ref(false)
const provTestKey = ref('')
const provTestId = ref('')
/** 测试 Key 来源：stored=用已存托管 Key（不传 Key），input=本次输入 */
const provTestMode = ref<'stored' | 'input'>('input')
const provTestHasKey = ref(false)
/** 编辑态是否有托管 Key（清除按钮显隐用；Key 本体永不回显） */
const provEditingHasKey = ref(false)

function provProto(fmt?: string) {
  if (fmt === 'anthropic') return 'Anthropic'
  if (fmt === 'openai_responses') return 'Responses'
  return t('settings.protocolOpenai')
}

function openProvDialog(row?: AIProvider) {
  if (row) {
    // Key 永不回显：编辑态清空 Key 框，留空提交表示不轮换
    const { has_hosted_key: _hk, ...rest } = row
    provForm.value = {
      ...rest,
      default_timeout_s: row.default_timeout_s ?? 600,
      default_max_tokens: row.default_max_tokens ?? undefined,
      default_context_window: row.default_context_window ?? undefined,
      default_proxy_url: row.default_proxy_url ?? '',
      api_key: '',
    }
    provEditingHasKey.value = !!row.has_hosted_key
  } else {
    provForm.value = {
      api_format: 'openai_chat',
      is_enabled: true,
      supports_vision: false,
      default_timeout_s: 600,
      default_max_tokens: undefined,
      default_context_window: undefined,
    }
    provEditingHasKey.value = false
  }
  provDialogVisible.value = true
}

/** 行内启停：与《个人中心 → 个人 AI 配置》卡片同一交互（partial update，失败回滚） */
const provEnabledSaving = reactive(new Set<string>())

async function onToggleProvEnabled(row: AIProvider, value: boolean) {
  const prev = row.is_enabled
  row.is_enabled = value
  provEnabledSaving.add(row.id)
  try {
    await updateAIProvider(row.id, { is_enabled: value })
    ElMessage.success(value ? t('settings.providerEnabledMsg') : t('settings.providerDisabledMsg'))
    providers.value = (await listAIProviders()).data
  } catch (e: unknown) {
    row.is_enabled = prev
    ElMessage.error(specificErrorText(e) || t('settings.saveFailed'))
  } finally {
    provEnabledSaving.delete(row.id)
  }
}

/** 默认全员开关：只发这一个字段（后端 partial update），失败回滚避免界面说谎 */
const defaultAllSaving = reactive(new Set<string>())

async function onToggleDefaultAll(row: AIProvider, value: boolean) {
  const prev = !!row.default_all
  row.default_all = value
  defaultAllSaving.add(row.id)
  try {
    await updateAIProvider(row.id, { default_all: value })
    ElMessage.success(t('settings.defaultAllSaved'))
  } catch (e: unknown) {
    row.default_all = prev
    ElMessage.error(specificErrorText(e) || t('settings.defaultAllFailed'))
  } finally {
    defaultAllSaving.delete(row.id)
  }
}

/** 设为系统默认：后端强制单条默认，成功后重载列表拿到真实的 is_default。 */
async function onSetDefaultProv(row: AIProvider) {
  try {
    await setDefaultAIProvider(row.id)
    ElMessage.success(t('settings.defaultSet', { name: row.name }))
    providers.value = (await listAIProviders()).data
  } catch (e: unknown) {
    ElMessage.error(specificErrorText(e) || t('settings.defaultSetFailed'))
  }
}

async function onSaveProv() {
  provSaving.value = true
  try {
    const f = provForm.value
    // 显式白名单组装：不把 id/has_hosted_key 等回显字段发给后端；api_key 有填才发（写-only）
    const payload: Record<string, unknown> = {
      name: f.name,
      api_format: f.api_format,
      base_url: f.base_url,
      model: f.model,
      default_timeout_s: f.default_timeout_s ?? 600,
      // token 预算与上下文窗口：空串/未填 → null（后端按"清空=回落默认"处理）。
      // ⚠️ 不能省：这个页面是显式白名单组装，漏一个字段就等于界面上能填但保存无效。
      default_max_tokens: f.default_max_tokens ?? null,
      default_context_window: f.default_context_window ?? null,
      default_proxy_url: (f.default_proxy_url || '').trim() || null,
      is_enabled: f.is_enabled ?? true,
      supports_vision: f.supports_vision ?? false,
      remark: f.remark,
    }
    if (((f.api_key as string | undefined) || '').trim()) {
      payload.api_key = ((f.api_key as string) || '').trim()
    }
    if (f.id) {
      await updateAIProvider(f.id, payload)
    } else {
      await createAIProvider(payload as unknown as AIProviderPayload)
    }
    ElMessage.success(t('settings.saved'))
    provDialogVisible.value = false
    providers.value = (await listAIProviders()).data
  } finally {
    provSaving.value = false
  }
}

/** 清除托管 Key：转为无 Key 配置（被授项目将无法使用该 Key，需二次确认；空串语义后端支持） */
async function onClearProvKey() {
  const f = provForm.value
  if (!f.id) return
  const ok = await confirmAction(
    t('settings.clearKeyConfirm'),
    t('settings.clearKeyTitle'),
  )
  if (!ok) return
  provSaving.value = true
  try {
    await updateAIProvider(f.id, { api_key: '' })
    ElMessage.success(t('settings.clearedKey'))
    provEditingHasKey.value = false
    provForm.value.api_key = ''
    provDialogVisible.value = false
    providers.value = (await listAIProviders()).data
  } catch (e: unknown) {
    ElMessage.error(specificErrorText(e) || t('settings.clearFailed'))
  } finally {
    provSaving.value = false
  }
}

async function onDeleteProv(row: AIProvider) {
  if (!(await confirmAction(t('settings.deleteConfirm', { name: row.name }), t('settings.deleteTitle')))) return
  const { data } = await deleteAIProvider(row.id)
  ElMessage.success(t('settings.deletedDetail', { revoked: data.revoked_users, defaults: data.was_default ? 1 : 0 }))
  providers.value = (await listAIProviders()).data
  // 授权弹窗跟着配置走：删掉的正是弹窗当前配置时直接关掉，避免残留旧数据。
  if (grantProviderId.value === row.id) aiGrantVisible.value = false
}

function onTestProv(row: AIProvider) {
  provTestId.value = row.id
  provTestKey.value = ''
  // 有托管 Key 默认用已存 Key 测；未配置只能本次输入
  provTestHasKey.value = !!row.has_hosted_key
  provTestMode.value = row.has_hosted_key ? 'stored' : 'input'
  provTestVisible.value = true
}

async function onDoTestProv() {
  const key = provTestMode.value === 'stored' ? undefined : provTestKey.value.trim()
  if (provTestMode.value === 'input' && !key) {
    ElMessage.warning(t('settings.keyRequired'))
    return
  }
  provSaving.value = true
  try {
    const { data } = await testAIProvider(provTestId.value, key)
    if (data.ok) ElMessage.success(t('settings.testOk', { url: data.url }))
    else ElMessageBox.alert(data.detail || t('settings.testFailed'), t('settings.testAlertTitle'), { type: 'error' })
  } finally {
    provSaving.value = false
  }
}

/** int 型配置的框内单位（秒/分钟）；无单位走数字步进器 */
function unitOf(key: string): string {
  if (key === 'jwt_expires_min') return t('settings.unitMinute')
  return ''
}

/** 次数输入转整数：非法/越界回 undefined（上限沿用原步进器 100000） */
function toCount(v: string): number | undefined {
  const n = Math.floor(Number(v))
  if (!Number.isFinite(n) || n > 100000) return undefined
  return n
}

/*
 * 草稿模型
 *
 * 原实现每个控件的 @change 直接 PUT 单个 key，存完 load() 全量回读。三个毛病：
 * 1. 改错立即生效，没有反悔的机会；
 * 2. 一屏改多项就是 N 次 PUT + N 次全量 GET，浪费且慢；
 * 3. 半路失败时 load() 把用户**正在输入的其它项**一起冲掉。
 *
 * 现在 drafts 是所有类型的唯一真值来源，控件只写草稿、不发请求；
 * 「脏」= 有草稿且与库里值不同；保存按 Tab 分组串行提交。
 *
 * 纯逻辑（脏判定 / 限流双控件合成 / 提交前校验）都在
 * `utils/systemSettingsDraft.ts`，那里有 node 断言钉住。
 * 下面这些只是把 drafts 的 ref 传进去的薄壳。
 */

/** 某项是否有未保存改动（env 锁定项永不算脏）。 */
function isDirty(it: SystemSettingItem): boolean {
  return draftIsDirty(it, drafts.value)
}

/** 某 Tab 内所有脏项。 */
function dirtyOf(g: { items: SystemSettingItem[] }): SystemSettingItem[] {
  return draftDirtyOf(g.items, drafts.value)
}

function anyDirty(): boolean {
  return settings.value.some(isDirty)
}

/** 丢弃某 Tab 的草稿（不碰库里值）。 */
function resetTab(g: { items: SystemSettingItem[] }) {
  for (const it of dirtyOf(g)) delete drafts.value[it.key]
}

/**
 * 保存某 Tab 的脏项。**串行**而不是 Promise.all：
 * 每项独立 PUT，任意一项失败都不该让已成功的项被回滚（它们已经落库了）。
 */
async function onSaveTab(g: { items: SystemSettingItem[] }) {
  const plan = planTabSave(g.items, drafts.value)
  if (!plan.length || switching.value) return
  switching.value = true
  const failed: string[] = []
  const savedKeys: string[] = []
  let ok = 0
  try {
    for (const step of plan) {
      if (step.kind === 'skip') {
        // 前端就能判定的非法值：根本不发请求（发出去注定 4xx，
        // 提示还会从「这里填错了」退化成「后端说不行」）
        failed.push(describeSkip(step.item, drafts.value[step.item.key] ?? ''))
        continue
      }
      try {
        await updateSystemSetting(step.item.key, step.value)
        delete drafts.value[step.item.key]
        ok++
        savedKeys.push(step.item.key)
      } catch (e: any) {
        failed.push(t('settings.stepFailed', { label: step.item.label, message: specificErrorText(e) || t('settings.saveFailed') }))
      }
    }
    // 保留因前端校验跳过或 PUT 失败未落库的草稿，不被 loadSettingsOnly() 清空（G-4）
    const unsavedDrafts = { ...drafts.value }
    // 回读库里的真实值（成功项的值变了，env 生效值也可能被环境刷新）；保持 switching 锁定防在途改稿（G-F1）
    await loadSettingsOnly()
    if (Object.keys(unsavedDrafts).length) {
      drafts.value = { ...drafts.value, ...unsavedDrafts }
    }
  } finally {
    switching.value = false
  }
  // 面板若已打开过，配置不会自己再取：这里推一次，关闭开关后贴图入口与
  // 在途粘贴会立即收拾干净（AiAssistantDock 的 watch + ingest 硬门负责）。
  if (savedKeys.includes('ai_image_enabled') && assistantStore.config !== null) {
    void assistantStore.refreshConfig().catch(() => { /* 失败保持旧值，重开面板会再刷 */ })
  }
  if (!failed.length) {
    ElMessage.success(t('settings.savedCount', { n: ok }))
  } else {
    ElMessage.error(t('settings.partialSaved', { ok, failed: failed.length, list: failed.join(t('common.sep.semicolon')) }))
  }
}

/**
 * 切 Tab 前拦一道。
 *
 * ⚠️ 这里**不能**用 `activeTab.value` 去反查「切走前是哪个 Tab」：
 * el-tabs 的 `setCurrentName` 是先 emit `tab-change`、父组件的 activeTab
 * **已经**是新值了，于是 `groups.find(g => g.name === activeTab.value)`
 * 拿到的是新 Tab（没有脏项），弹窗里会出现「「」有未保存的修改」——
 * 实测踩过。所以 prevTab 只在本函数里、且**仅在确认切换后**才更新，
 * 它的值天然等于「用户当前所处的 Tab」，不依赖 emit 顺序。
 */
const prevTab = ref('')

/** 有未保存改动时先确认；确认放弃则清空全部草稿。返回是否继续切换。 */
async function discardDraftsIfConfirmed(): Promise<boolean> {
  if (!anyDirty()) return true
  const names = settings.value.filter(isDirty).map((it) => labelOf(it))
  const ok = await confirmAction(
    t('settings.unsavedSwitch', { names: names.join(t('common.sep.list')) }),
    t('settings.unsavedTitle'),
  )
  if (!ok) return false
  // 用户确认放弃：清掉全部脏项，免得离开拦截反复弹
  for (const it of settings.value.filter(isDirty)) delete drafts.value[it.key]
  return true
}

async function onTabChange(next: string) {
  if (await discardDraftsIfConfirmed()) {
    prevTab.value = next
    return
  }
  // 回滚 Tab。el-tabs 此刻已经把高亮移到新 Tab 了，改回 prevTab 即可；
  // 下一个 tick 再兜一次，覆盖「父组件 v-model 尚未提交」的时序。
  activeTab.value = prevTab.value
  nextTick(() => { activeTab.value = prevTab.value })
}

onMounted(() => {
  load()
  loadStorageCredentials()
})

/** 离开页面前拦一道（路由离开 / 关闭标签页都走这里）。 */
function installLeaveGuards() {
  onBeforeRouteLeave(async () => {
    if (!loadStoredToken() || !anyDirty()) return true
    return await confirmAction(t('settings.leaveConfirm'), t('settings.unsavedTitle'))
  })
  const onBeforeUnload = (e: BeforeUnloadEvent) => {
    // token 已清空（如 401 失效跳转 /login）时不拦截卸载，避免滞留死循环（G-7）
    if (!loadStoredToken() || !anyDirty()) return
    e.preventDefault()
    e.returnValue = ''
  }
  window.addEventListener('beforeunload', onBeforeUnload)
  onBeforeUnmount(() => window.removeEventListener('beforeunload', onBeforeUnload))
}

installLeaveGuards()

// ---- 数据源 ----
const dsPresets = ref<DSPreset[]>([])
/* 预设筛选：与《项目设置 → 数据源》卡片列表对齐后，仅保留一个查询框 */
const dsPresetQuery = ref('')
/** 行内测试 loading：与项目设置的数据源卡片同口径（按行转圈） */
const testingDsPresetId = ref<string | null>(null)
const filteredDsPresets = computed(() => {
  const q = dsPresetQuery.value.trim().toLowerCase()
  if (!q) return dsPresets.value
  return dsPresets.value.filter((row) => {
    const hay = [
      row.name, row.db_type, row.host, String(row.port ?? ''),
      row.database_name, row.username, row.remark ?? '',
    ]
    return hay.some((v) => String(v ?? '').toLowerCase().includes(q))
  })
})
/** 库类型展示：与《项目设置 → 数据源》同口径 */
function dbTypeLabel(t?: string) {
  const map: Record<string, string> = {
    mysql: 'MySQL',
    postgres: 'PostgreSQL',
    sqlite: 'SQLite',
    redis: 'Redis',
  }
  return map[t || ''] || t || '—'
}
/** 悬停看全：卡片元信息行单行省略，和项目设置的卡片同一处理 */
function dsPresetMeta(row: DSPreset) {
  return [dbTypeLabel(row.db_type), `${row.host}:${row.port ?? '—'}`, row.database_name, row.username, row.remark]
    .filter(Boolean)
    .join(' · ')
}
/** 密码型库未配密码：项目设置卡片同款警示标签 */
function dsPresetNoPassword(row: DSPreset) {
  return !row.has_password && (row.db_type === 'mysql' || row.db_type === 'postgres')
}
const dsProvDialogVisible = ref(false)
const dsProvSaving = ref(false)
const dsProvForm = ref<Partial<DSPresetPayload> & { id?: string }>({})
const dsProvFormRef = ref<FormInstance>()
/** 编辑态：当前预设是否已有托管密码（决定占位与「清除密码」是否可用） */
const dsProvRowHasPassword = ref(false)

/** 与项目设置的数据源表单同口径：切换类型时带出该类型的默认端口。 */
const DS_PROV_DEFAULT_PORTS: Record<string, number | undefined> = { mysql: 3306, postgres: 5432, redis: 6379, sqlite: undefined }

function onDsProvTypeChange() {
  const dbType = dsProvForm.value.db_type || 'mysql'
  dsProvForm.value.port = DS_PROV_DEFAULT_PORTS[dbType]
  /* 切到密码必填类型时「清除已存密码」不再有合法含义（MySQL / PostgreSQL
     必须始终有密码），顺手清掉标记，避免隐藏的复选框继续参与保存。 */
  if (dsPresetNeedsPassword(dbType)) dsProvForm.value.clear_password = false
  // 端口/库/用户/密码随类型显隐并重置默认值，先清掉旧红字再按新类型校验
  nextTick(() => dsProvFormRef.value?.clearValidate(['port', 'database_name', 'username', 'password']))
}

const dsProvDatabasePlaceholder = computed(() =>
  dsProvForm.value.db_type === 'redis'
    ? t('settings.presetDbIndexPlaceholder')
    : dsProvForm.value.db_type === 'sqlite'
      ? t('settings.presetSqlitePathPlaceholder')
      : t('settings.presetDatabasePlaceholder'),
)
const dsProvUsernamePlaceholder = computed(() =>
  dsProvForm.value.db_type === 'redis'
    ? t('settings.presetRedisUserPlaceholder')
    : t('settings.presetUserPlaceholder'),
)

// 必填口径对齐《项目设置 → 数据源》：端口（非 sqlite）、数据库名（sqlite 填文件路径）、
// 用户名（非 redis 必填，redis 无密码可留空）都必填，空值在表单层拦下，不依赖后端 422。
/* 密码必填判据：MySQL / PostgreSQL 必填；编辑已有托管密码的预设时留空=保持。
   db_type 在 Partial 表单里可能是 undefined（新建默认 mysql），按空串处理 → 不要求。 */
const dsProvNeedsPassword = computed(() => dsPresetNeedsPassword(dsProvForm.value.db_type ?? ''))
const dsProvPasswordRequired = computed(() =>
  dsPresetPasswordRequired(dsProvForm.value.db_type ?? '', dsProvRowHasPassword.value))

const dsProvRules = computed<FormRules>(() => ({
  name: [{ required: true, whitespace: true, message: t('settings.presetRequiredName'), trigger: 'blur' }],
  db_type: [{ required: true, message: t('settings.presetRequiredType'), trigger: 'change' }],
  host: [{ required: true, whitespace: true, message: t('settings.presetRequiredHost'), trigger: 'blur' }],
  port: [{ required: true, message: t('settings.presetRequiredPort'), trigger: 'change' }],
  database_name: [{
    required: true,
    whitespace: true,
    message: dsProvForm.value.db_type === 'redis' ? t('settings.presetRequiredDbIndex') : t('settings.presetRequiredDatabase'),
    trigger: 'blur',
  }],
  username: [{
    required: dsProvForm.value.db_type !== 'redis',
    whitespace: true,
    message: t('settings.presetRequiredUser'),
    trigger: 'blur',
  }],
  /* MySQL / PostgreSQL 必须有密码；编辑已有托管密码的预设时留空=保持，不拦。 */
  password: [{
    required: dsProvPasswordRequired.value,
    message: t('settings.presetRequiredPassword'),
    trigger: 'blur',
  }],
}))

const dsProvPasswordPlaceholder = computed(() => {
  if (dsProvRowHasPassword.value) return t('settings.presetPasswordPlaceholder')
  if (dsProvPasswordRequired.value) return t('settings.presetPasswordRequiredPlaceholder')
  return t('settings.presetPasswordEmptyPlaceholder')
})

function openDsProvDialog(row?: DSPreset) {
  dsProvRowHasPassword.value = !!row?.has_password
  dsProvForm.value = row
    ? {
        id: row.id, name: row.name, db_type: row.db_type, host: row.host, port: row.port,
        database_name: row.database_name, username: row.username, is_enabled: row.is_enabled,
        sort_order: row.sort_order, remark: row.remark,
        password: '', clear_password: false,
      }
    : { db_type: 'mysql', host: '127.0.0.1', port: 3306, is_enabled: true, password: '', clear_password: false }
  dsProvDialogVisible.value = true
  nextTick(() => dsProvFormRef.value?.clearValidate())
}

async function reloadDsPresets() {
  dsPresets.value = (await listDSPresets()).data
}

async function onSaveDsProv() {
  const valid = await dsProvFormRef.value?.validate().catch(() => false)
  if (!valid) return
  dsProvSaving.value = true
  try {
    const f = dsProvForm.value
    const { password, clear_password, ...rest } = f
    const payload = { ...rest } as DSPresetPayload
    if (clear_password) payload.clear_password = true
    if (password) payload.password = password
    if (f.id) await updateDSPreset(f.id, payload)
    else await createDSPreset(payload)
    ElMessage.success(t('settings.presetSaved'))
    dsProvDialogVisible.value = false
    await reloadDsPresets()
  } finally {
    dsProvSaving.value = false
  }
}

/** 行内启停：与《项目设置 → 数据源》卡片同一交互（开关 + 状态圆点） */
async function onToggleDsPreset(row: DSPreset, v: boolean) {
  await updateDSPreset(row.id, { is_enabled: v })
  ElMessage.success(v ? t('settings.presetEnabledMsg') : t('settings.presetDisabledMsg'))
  await reloadDsPresets()
}

/** 行内联通测试：只用已托管密码；密码型库未配密码时提示先去编辑。 */
async function onTestDsProv(row: DSPreset) {
  const needsPassword = row.db_type === 'mysql' || row.db_type === 'postgres'
  if (needsPassword && !row.has_password) {
    ElMessage.warning(t('settings.presetTestNoPassword'))
    return
  }
  testingDsPresetId.value = row.id
  try {
    const { data } = await testDSPreset(row.id)
    if (data.ok) ElMessage.success(t('settings.presetTestOk'))
    else ElMessage.error(t('settings.presetTestFail', { detail: JSON.stringify(data.detail) }))
    await reloadDsPresets()
  } finally {
    testingDsPresetId.value = null
  }
}

async function onDeleteDsProv(row: DSPreset) {
  if (!(await confirmAction(t('settings.presetDeleteConfirm', { name: row.name }), t('settings.deleteTitle')))) return
  const { data } = await deleteDSPreset(row.id)
  ElMessage.success(t('settings.presetDeleteResult', {
    rows: data.removed_rows,
    ops: data.cleared_operations,
    defaults: data.cleared_project_defaults,
    grants: data.removed_grants,
  }))
  await reloadDsPresets()
}

// ---- 数据源预设授权（项目维度，保留） ----
const grantVisible = ref(false)
const grantTargetId = ref('')
const grantTargetName = ref('')
const grantPresetRow = ref<DSPreset | null>(null)
const grantSearch = ref('')
const dsGrantStatusFilter = ref<boolean | null>(null)
const grantCandidates = ref<{ id: string; name: string; code: string }[]>([])
const grantedIds = ref<Set<string>>(new Set())
/** 表格实际渲染的行：候选列表按「全部 / 已授权 / 未授权」过滤（纯客户端，
 *  授权/撤销后 refreshGrants 重拉两份数据，筛选结果自动跟着变）。 */
const grantVisibleRows = computed(() =>
  filterGrantCandidates(grantCandidates.value, grantedIds.value, dsGrantStatusFilter.value))
const grantSaving = ref(false)
let dsGrantSeq = 0
let dsSearchSeq = 0

async function openGrantDialog(row: DSPreset) {
  dsGrantSeq += 1
  dsSearchSeq += 1
  grantTargetId.value = row.id
  grantTargetName.value = row.name
  grantPresetRow.value = row
  grantSearch.value = ''
  dsGrantStatusFilter.value = null
  grantedIds.value = new Set()
  grantCandidates.value = []
  grantVisible.value = true
  await refreshGrants()
}
async function refreshGrants() {
  const targetId = grantTargetId.value
  if (!targetId) return
  const seq = ++dsGrantSeq
  const grants = (await listDSGrants(targetId)).data
  if (seq !== dsGrantSeq || grantTargetId.value !== targetId || !grantVisible.value) return
  grantedIds.value = new Set(grants.map((g) => g.project_id))
  await onGrantSearch()
}
async function onGrantSearch() {
  const targetId = grantTargetId.value
  const seq = ++dsSearchSeq
  const { data } = await listProjects({
    search: grantSearch.value.trim() || undefined, page_size: 50,
  })
  if (seq !== dsSearchSeq || grantTargetId.value !== targetId || !grantVisible.value) return
  grantCandidates.value = (data.items ?? data ?? []).map((p: { id: string; name: string; code: string }) => ({
    id: p.id, name: p.name, code: p.code,
  }))
}
async function onGrantOne(row: { id: string; name: string }) {
  grantSaving.value = true
  try {
    await grantDSPreset(grantTargetId.value, [row.id])
    ElMessage.success(t('settings.grantedProject', { name: row.name }))
    await refreshGrants()
  } finally {
    grantSaving.value = false
  }
}
async function onRevokeOne(row: { id: string; name: string }) {
  // 二次确认：撤销授权会删掉项目里的系统数据源并解绑操作（设计选项 A）
  const ok = await confirmAction(
    t('settings.revokeConfirm', {
      name: row.name,
      target: grantTargetName.value,
      detail: t('settings.revokeDetailDs'),
    }),
    t('settings.revokeTitle'),
  )
  if (!ok) return
  grantSaving.value = true
  try {
    const res = await revokeDSGrant(grantTargetId.value, row.id)
    const data = res.data
    ElMessage.success(t('settings.revokedDetail', {
      rows: data.removed_rows, ops: data.cleared_operations,
    }))
    await refreshGrants()
  } finally {
    grantSaving.value = false
  }
}

// AI 个人授权 ----
/** 弹窗绑定哪份系统配置；空表示未打开过。 */
const grantProviderId = ref<string | null>(null)
const aiGrantVisible = ref(false)
const aiGrantProviderName = computed(
  () => providers.value.find((p) => p.id === grantProviderId.value)?.name ?? '',
)
const grantQuery = ref('')
const grantProjectFilter = ref<string | null>(null)
const grantStatusFilter = ref<'all' | 'yes' | 'no'>('all')
const projectOptions = ref<{ id: string; name: string }[]>([])
const grantRows = ref<AIGrantCandidate[]>([])
const grantSelection = ref<AIGrantCandidate[]>([])
const grantLoading = ref(false)
const grantPage = ref(1)
const grantPageSize = ref(20)
const grantTotal = ref(0)
const grantTableRef = ref<{
  toggleRowSelection: (row: AIGrantCandidate, selected: boolean) => void
  clearSelection: () => void
} | null>(null)

const selectedToGrant = computed(() => grantSelection.value.filter((r) => !r.granted))
const selectedToRevoke = computed(() => grantSelection.value.filter((r) => r.granted))

async function ensureProjectOptions() {
  if (projectOptions.value.length) return
  try {
    const { data } = await listProjects({ page_size: 200 })
    const items = (data.items ?? data ?? []) as { id: string; name: string }[]
    projectOptions.value = items.map((p) => ({ id: p.id, name: p.name }))
  } catch {
    projectOptions.value = []
  }
}

let grantLoadSeq = 0
async function loadGrantCandidates() {
  const seq = ++grantLoadSeq
  if (grantProviderId.value == null) {
    grantRows.value = []
    grantTotal.value = 0
    return
  }
  grantLoading.value = true
  try {
    const { data } = await listAIGrantCandidates(grantProviderId.value, {
      q: grantQuery.value.trim() || undefined,
      project_id: grantProjectFilter.value,
      granted:
        grantStatusFilter.value === 'all'
          ? undefined
          : grantStatusFilter.value === 'yes',
      page: grantPage.value,
      page_size: grantPageSize.value,
    })
    if (seq !== grantLoadSeq) return
    grantRows.value = data.items
    grantTotal.value = data.total
  } catch (e: unknown) {
    if (seq !== grantLoadSeq) return
    grantRows.value = []
    grantTotal.value = 0
    // 静默清空会让「请求失败」看起来像「没有候选用户」，管理员据此以为
    // 大家都已授权 / 无人可授。必须把失败说出来。
    ElMessage.error(specificErrorText(e) || t('settings.loadFailed'))
  } finally {
    if (seq === grantLoadSeq) grantLoading.value = false
  }
}

/** 打开弹窗前补齐项目筛选项并加载候选用户。 */
async function ensureAiGrantLoaded() {
  await ensureProjectOptions()
  if (grantProviderId.value == null) return
  await loadGrantCandidates()
}

function onGrantQuery() {
  grantPage.value = 1
  grantTableRef.value?.clearSelection()
  void loadGrantCandidates()
}
function onGrantSizeChange() {
  grantPage.value = 1
  void loadGrantCandidates()
}
function selectGrantPage() {
  for (const row of grantRows.value) {
    grantTableRef.value?.toggleRowSelection(row, true)
  }
}
function clearGrantSelection() {
  grantTableRef.value?.clearSelection()
}

async function openAiGrantDialog(row: AIProvider) {
  grantProviderId.value = row.id
  grantQuery.value = ''
  grantProjectFilter.value = null
  grantStatusFilter.value = 'all'
  grantPage.value = 1
  grantTableRef.value?.clearSelection()
  aiGrantVisible.value = true
  await ensureAiGrantLoaded()
}

async function refreshProvidersAndGrants() {
  providers.value = (await listAIProviders()).data
  await loadGrantCandidates()
}

async function onGrantUser(row: AIGrantCandidate) {
  if (grantProviderId.value == null) return
  grantSaving.value = true
  try {
    await grantAIUsers(grantProviderId.value, [row.user_id])
    ElMessage.success(t('settings.userGranted', { name: row.username }))
    await refreshProvidersAndGrants()
  } catch (e: unknown) {
    ElMessage.error(specificErrorText(e) || t('settings.grantFailed'))
  } finally {
    grantSaving.value = false
  }
}
async function onRevokeUser(row: AIGrantCandidate) {
  if (grantProviderId.value == null) return
  // 单条撤销同样要确认：批量撤销有确认、单条却没有，误点一下对方立刻失去
  // 系统 Key 权限。
  const ok = await confirmAction(
    t('settings.revokeUserConfirm', { name: row.username }),
    t('settings.revokeUserTitle'),
  )
  if (!ok) return
  grantSaving.value = true
  try {
    await revokeAIUsers(grantProviderId.value, [row.user_id])
    ElMessage.success(t('settings.userRevoked'))
    await refreshProvidersAndGrants()
  } catch (e: unknown) {
    ElMessage.error(specificErrorText(e) || t('settings.revokeFailed'))
  } finally {
    grantSaving.value = false
  }
}

async function onBatchGrant() {
  if (grantProviderId.value == null || !selectedToGrant.value.length) return
  grantSaving.value = true
  try {
    await grantAIUsers(
      grantProviderId.value,
      selectedToGrant.value.map((r) => r.user_id),
    )
    ElMessage.success(t('settings.batchGranted', { n: selectedToGrant.value.length }))
    await refreshProvidersAndGrants()
  } catch (e: unknown) {
    ElMessage.error(specificErrorText(e) || t('settings.grantFailed'))
  } finally {
    grantSaving.value = false
  }
}

async function onBatchRevoke() {
  if (grantProviderId.value == null || !selectedToRevoke.value.length) return
  const ok = await confirmAction(
    t('settings.batchRevokeConfirm', { n: selectedToRevoke.value.length }),
    t('settings.batchRevokeTitle'),
  )
  if (!ok) return
  grantSaving.value = true
  try {
    await revokeAIUsers(
      grantProviderId.value,
      selectedToRevoke.value.map((r) => r.user_id),
    )
    ElMessage.success(t('settings.batchRevoked', { n: selectedToRevoke.value.length }))
    await refreshProvidersAndGrants()
  } catch (e: unknown) {
    ElMessage.error(specificErrorText(e) || t('settings.revokeFailed'))
  } finally {
    grantSaving.value = false
  }
}

// ---- 统一出站允许/禁止名单（出站安全共享弹窗） ----
const allowVisible = ref(false)
/* 出站判定规则说明默认收起：页首常驻整块说明太抢视觉（用户反馈）。 */
const outboundRulesOpen = ref(false)
const allowSaving = ref(false)
const allowRows = ref<string[]>([])
const allowNew = ref('')
const allowTargetKey = ref<'outbound_allowlist' | 'outbound_denylist'>('outbound_allowlist')

function settingOf(key: string): SystemSettingItem | undefined {
  return settings.value.find((s) => s.key === key)
}
/** 总开关当前值：草稿优先（切开关未保存也要立即显隐允许名单行），否则取生效值（含环境变量） */
const outboundPrivateAllowed = computed(() => {
  const it = settingOf('outbound_allow_private')
  return it ? boolDraft(it) : false
})
/** AI 图片总开关：草稿优先；配置未加载时回落 true（与后端默认一致）。 */
const aiImageEnabled = computed(() => {
  const it = settingOf('ai_image_enabled')
  return it ? boolDraft(it) : true
})
function splitAllowlist(text: string): string[] {
  return text.replace(/，/g, ',').split(',').map((s) => s.trim()).filter(Boolean)
}
const allowlistRaw = computed(() => String(settingOf('outbound_allowlist')?.effective ?? ''))
const denylistRaw = computed(() => String(settingOf('outbound_denylist')?.effective ?? ''))
const allowlistCount = computed(() => splitAllowlist(allowlistRaw.value).length)
const denylistCount = computed(() => splitAllowlist(denylistRaw.value).length)
const allowDialogTitle = computed(() =>
  allowTargetKey.value === 'outbound_denylist' ? t('settings.denyTitle') : t('settings.allowTitle'),
)
const allowDialogHint = computed(() =>
  allowTargetKey.value === 'outbound_denylist' ? t('settings.denyHint') : t('settings.allowHint'),
)

function openListDialog(key: 'outbound_allowlist' | 'outbound_denylist') {
  allowTargetKey.value = key
  allowVisible.value = true
}

/** 后端 parse_outbound_entry_struct 的前端镜像（支持 IP/CIDR/域名 + 可选 :端口，禁止 /0 通配） */
const ALLOW_DOMAIN_RE = /^(?!-)[A-Za-z0-9-]{1,63}(?<!-)(?:\.(?!-)[A-Za-z0-9-]{1,63}(?<!-))*$/
function isIPv4Addr(v: string): boolean {
  const parts = v.split('.')
  if (parts.length !== 4) return false
  return parts.every((p) => {
    if (!/^\d{1,3}$/.test(p)) return false
    if (p.length > 1 && p.startsWith('0')) return false
    return Number(p) <= 255
  })
}
/** 浏览器 URL 解析器做 IPv6 判定（兼容非规范压缩写法，如 2001:0db8::1 / ::ffff:127.0.0.1） */
function isIPv6Addr(v: string): boolean {
  if (!v.includes(':')) return false
  try {
    const u = new URL(`http://[${v}]/`)
    return u.hostname.startsWith('[') && u.hostname.endsWith(']')
  } catch {
    return false
  }
}
function checkCidrEntry(v: string): '' | 'bad' | 'wildcard' {
  const i = v.lastIndexOf('/')
  if (i < 0) return 'bad'
  const prefixRaw = v.slice(i + 1)
  if (!/^\d{1,3}$/.test(prefixRaw)) return 'bad'
  const n = Number(prefixRaw)
  const addr = v.slice(0, i)
  if (isIPv4Addr(addr)) {
    if (n === 0) return 'wildcard'
    return n >= 1 && n <= 32 ? '' : 'bad'
  }
  if (isIPv6Addr(addr)) {
    if (n === 0) return 'wildcard'
    return n >= 1 && n <= 128 ? '' : 'bad'
  }
  return 'bad'
}
function splitEntryHostPort(raw: string): { host: string; portErr: boolean; bracketed: boolean } {
  const s = (raw || '').trim()
  if (s.startsWith('[')) {
    const closeIdx = s.indexOf(']')
    if (closeIdx < 0) return { host: s, portErr: true, bracketed: true }
    const inner = s.slice(1, closeIdx)
    const rest = s.slice(closeIdx + 1)
    if (!rest) return { host: inner, portErr: false, bracketed: true }
    if (!rest.startsWith(':')) return { host: inner, portErr: true, bracketed: true }
    const pStr = rest.slice(1)
    if (!/^[1-9]\d{0,4}$/.test(pStr)) return { host: inner, portErr: true, bracketed: true }
    const p = Number(pStr)
    return { host: inner, portErr: p < 1 || p > 65535, bracketed: true }
  }
  const colonCount = (s.match(/:/g) || []).length
  if (colonCount === 1) {
    const idx = s.lastIndexOf(':')
    const pStr = s.slice(idx + 1)
    if (!/^[1-9]\d{0,4}$/.test(pStr)) return { host: s.slice(0, idx), portErr: true, bracketed: false }
    const p = Number(pStr)
    return { host: s.slice(0, idx), portErr: p < 1 || p > 65535, bracketed: false }
  }
  return { host: s, portErr: false, bracketed: false }
}
/** 单条目校验：返回 '' 表示合法，否则为原因（与后端同口径） */
function allowEntryError(raw: string): string {
  const trimmed = (raw || '').trim()
  if (!trimmed) return t('settings.allowEmpty')
  if (trimmed.includes('://')) return t('settings.allowHasScheme')
  const { host, portErr, bracketed } = splitEntryHostPort(trimmed)
  if (portErr) return t('settings.allowBadPort')
  const v = host.replace(/\.+$/, '')
  if (!v) return t('settings.allowEmpty')
  if (v.length > 253) return t('settings.allowTooLong')
  if (v.includes('/')) {
    const res = checkCidrEntry(v)
    if (res === 'wildcard') return t('settings.allowWildcardCidr')
    if (res === 'bad') return t('settings.allowBadCidr')
    if (bracketed && !v.includes(':')) return t('settings.allowBadCidr')
    return ''
  }
  if (isIPv6Addr(v)) return ''
  if (bracketed) return t('settings.allowBadIp')
  if (isIPv4Addr(v)) return ''
  if (/^[0-9.]+$/.test(v)) return t('settings.allowBadIp')
  if (ALLOW_DOMAIN_RE.test(v)) return ''
  return t('settings.allowBadEntry')
}
type AllowKind = 'invalid' | 'ip' | 'cidr' | 'domain'
function allowEntryKind(raw: string): AllowKind {
  if (allowEntryError(raw)) return 'invalid'
  const { host } = splitEntryHostPort(raw)
  const v = host.replace(/\.+$/, '')
  if (v.includes('/')) return 'cidr'
  if (isIPv4Addr(v) || isIPv6Addr(v)) return 'ip'
  return 'domain'
}
const ALLOW_KIND_KEY: Record<AllowKind, string> = {
  invalid: 'settings.kindInvalid',
  ip: 'settings.kindIp',
  cidr: 'settings.kindCidr',
  domain: 'settings.kindDomain',
}
function allowEntryType(raw: string): string {
  return t(ALLOW_KIND_KEY[allowEntryKind(raw)])
}
function allowTypeTag(raw: string): 'success' | 'info' | 'warning' | 'danger' {
  const kind = allowEntryKind(raw)
  if (kind === 'ip') return 'info'
  if (kind === 'cidr') return 'warning'
  if (kind === 'domain') return 'success'
  return 'danger'
}
const allowInvalidCount = computed(() => allowRows.value.filter((r) => allowEntryError(r)).length)
const allowNewParts = computed(() => splitAllowlist(allowNew.value))
/** 新增框校验：切分后逐段求 allowEntryError（空段跳过）；有任一非法才置灰，报错精确到段 */
const allowNewError = computed(() => {
  const bad = allowNewParts.value.find((p) => allowEntryError(p))
  return bad === undefined ? '' : t('settings.allowNewError', { entry: bad, reason: allowEntryError(bad) })
})

function openAllow() {
  const raw = allowTargetKey.value === 'outbound_denylist' ? denylistRaw.value : allowlistRaw.value
  allowRows.value = splitAllowlist(raw)
  allowNew.value = ''
}
function addAllow() {
  const parts = splitAllowlist(allowNew.value)
  if (!parts.length) return
  const bad = parts.find((p) => allowEntryError(p))
  if (bad) {
    ElMessage.warning(t('settings.allowBadEntryMsg', { reason: allowEntryError(bad) }))
    return
  }
  const seen = new Set(allowRows.value.map((r) => r.toLowerCase()))
  for (const p of parts) {
    if (seen.has(p.toLowerCase())) continue
    seen.add(p.toLowerCase())
    allowRows.value.push(p)
  }
  allowNew.value = ''
}
function removeAllow(i: number) {
  allowRows.value.splice(i, 1)
}
async function onSaveAllow() {
  if (allowInvalidCount.value > 0) return
  allowSaving.value = true
  const targetKey = allowTargetKey.value
  // 保留其它未保存草稿（例如管理员刚打开「允许出站访问内网」尚未点底部保存时不应丢失）
  const preservedDrafts = { ...drafts.value }
  delete preservedDrafts[targetKey]
  try {
    await updateSystemSetting(targetKey, allowRows.value.join(','))
    allowVisible.value = false
    await load()
    drafts.value = preservedDrafts
    const savedCount = targetKey === 'outbound_denylist' ? denylistCount.value : allowlistCount.value
    ElMessage.success(
      targetKey === 'outbound_denylist'
        ? t('settings.denySaved', { n: savedCount })
        : t('settings.allowSaved', { n: savedCount }),
    )
  } catch (e: unknown) {
    const msg = userFacingErrorText(e)
    ElMessage.error(msg || t('settings.saveFailed'))
  } finally {
    allowSaving.value = false
  }
}
useAssistantOverlay(() => provDialogVisible.value || provTestVisible.value || dsProvDialogVisible.value || aiGrantVisible.value || grantVisible.value || allowVisible.value, 'settings-dialog')
</script>

<style scoped>
.sys-settings {
  flex: 1;
  display: flex;
  flex-direction: column;
  min-height: 0;
  /* 52px = .app-main 上下 padding(28+24)，与 .mp-page / 项目设置同口径。
     全部 Tab 锁一屏：表单型 Tab 在小分辨率/高缩放下也会撑高整页。 */
  max-height: calc(100vh - 52px);
  /* ⚠️ 原来这里是 padding: 16px 20px，叠在 .app-main 的 28px 32px 之上
   * → 实际 52px，比项目设置宽出一圈。「两页长得不一样」的一半原因。
   * 现在两页都吃 .app-main 的 32px。 */
  /* 容器查询基准：量**本页自己的宽度**，不是视口。左侧栏收起/展开时
     内容宽度变了而视口没变，用视口断点会判错（同 WorkbenchView 的 .mp-page）。 */
  container-type: inline-size;
  container-name: ss-page;
}
/* 页头规格搬去 theme.css 的 .mp-page-head（与项目设置共用），此处只留布局。 */
.ss-head {
  flex: none;
}
/*
 * 统一出站安全规则提示：默认收起成一行，点击展开。
 * 原先是整块浅灰卡片常驻在页首，信息量大但视觉重量也大（用户反馈“太突兀”）。
 * 现在只保留标题行 + 展开箭头，规则正文按需展开；视觉上是一条安静的分隔说明。
 */
.ss-outbound-rules {
  margin-bottom: 8px;
  border-bottom: 1px solid var(--el-border-color-lighter);
}
.ss-outbound-rules-head {
  display: flex;
  align-items: center;
  gap: 8px;
  width: 100%;
  padding: 8px 0;
  border: 0;
  background: none;
  text-align: left;
  cursor: pointer;
  color: var(--el-text-color-secondary);
  font-size: 12px;
  line-height: 1.5;
}
.ss-outbound-rules-icon {
  flex: none;
  color: var(--el-color-primary);
  font-size: 14px;
}
.ss-outbound-rules-title {
  font-weight: 600;
  color: var(--el-text-color-regular);
}
.ss-outbound-rules-caret {
  margin-left: auto;
  font-size: 12px;
  transition: transform 0.15s ease;
}
.ss-outbound-rules.is-open .ss-outbound-rules-caret {
  transform: rotate(90deg);
}
.ss-outbound-rules-head:hover .ss-outbound-rules-title {
  color: var(--el-color-primary);
}
.ss-outbound-rules-head:focus-visible {
  outline: 2px solid var(--el-color-primary);
  outline-offset: 2px;
  border-radius: 4px;
}
.ss-outbound-rules-body {
  padding: 0 0 10px 22px;
  font-size: 12px;
  line-height: 1.6;
  color: var(--el-text-color-secondary);
}

/* 卡片化后 ss-card 只是内容容器：外观全部透明（卡片外壳已是 .set-page），
   内边距也清零（左右内距由 theme.css 的 .set-page .el-tabs__content 提供）。 */
.ss-card {
  margin-bottom: 0;
  border: 0;
  background: transparent;
  box-shadow: none;
  border-radius: 0;
}
.ss-card :deep(.el-card__body) {
  padding: 0;
}
/*
 * 全部 Tab：锁一屏，内容在卡片内滚 ----------
 * 用户实测：AI 配置 63 行、数据源 30 行时整页 1453~1648px；
 * 随后的截图反馈表明表单型 Tab 在其它分辨率下同样会撑高整页。
 * 故**所有 Tab** 锁根卡片一屏，并把 tabs/content/pane/card/body 打通成
 * 可收缩纵向 flex：表格型 Tab 由 .ss-tbl-scroll 内部滚，表单型 Tab 由
 * 卡片内容区自身滚（底部操作条随内容可达）。
 */
.sys-settings .ss-tabs {
  flex: 1;
  flex-direction: column;
  min-height: 0;
}
.sys-settings :deep(.el-tabs__content) {
  flex: 1;
  min-height: 0;
  /* 正常高度不滚；极矮视口/高缩放下作为兜底，避免底部内容不可达。 */
  overflow-x: hidden;
  overflow-y: auto;
}
.sys-settings :deep(.el-tab-pane) {
  height: 100%;
  display: flex;
  flex-direction: column;
  min-height: 0;
}
.sys-settings .ss-card {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
}
.sys-settings .ss-card :deep(.el-card__body) {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
  /* 兜底：极矮视口 / 高缩放下，说明+筛选+分页栏这些静态区本身就超过卡片
     可用高度（实测 683×384 时授权 Tab 分页器被顶出卡片并被 el-card 的
     overflow:hidden 裁掉）。此时让卡片内容区整体内滚，保证分页器可达；
     正常高度下无溢出、不出现滚动条。 */
  overflow-y: auto;
}
/* 表格滚动容器：照 .mp-tbl-scroll 的口径——吃剩余高度、超出自身滚。
   顶部说明/查询/工具栏保持自然高度，分页栏留在卡片底部。
   120px 是极矮视口下的可见下限（与个人中心 AI Tab 的列表下限同口径）：
   若允许缩到 0，表格连一行都看不见、变成「空白卡片」。 */
.ss-tbl-scroll,
.ss-list-scroll {
  flex: 1 1 auto;
  min-height: 120px;
  overflow: auto;
}
/* hint 与输入框同排（原先独占一行，把那一项撑高一倍）。
   ⚠️ 这条留 scoped 没问题：hint 是弹窗**内部**的元素，dialog 虽 Teleport 出去，
      但 EP 会把 dialog 的内容渲染在 .el-dialog 里、且继承不到 data-v —— 实测
      .ss-hint-inline 在 scoped 下**不生效**，所以也挪到下面的非 scoped 块了。 */
.ss-row {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 16px;
  padding: 8px 0;
}
/*
 * ⚠️ 这条是 补的，之前根本没有 —— 于是 .ss-row-main 作为 flex 子项
 * 带着默认的 `min-width: auto`，在左侧栏展开（内容变窄）时被 .ss-ctrl 的
 * 固定 300px 挤到接近 0 宽，中文逐字换行成一根竖线。
 * `flex: 1` 抢剩余空间，`min-width: 0` 允许它被压到 0 而不是撑破 flex。
 */
.ss-row-main {
  flex: 1;
  min-width: 0;
}
.ss-row + .ss-row {
  border-top: 1px solid var(--mp-color-border-light);
}
/* 字号/字重/颜色走 theme.css 的 .mp-item-name / .mp-item-desc，
   这里只保留「标签与 tag、警告图标同一行」的布局。 */
.ss-row-label {
  display: flex;
  align-items: center;
  gap: 8px;
}
.ss-row-desc {
  display: block;
  /*
   * ⚠️ 必须显式给字号：不写就继承 Element Plus 的 14px，而同一张卡里的表头与
   * 表格都是 12px（size="small"）—— 说明文字比正文还大，读起来像另一套组件。
   * 用户实测截图指出（AI 配置 / 数据源两个 Tab 都有）。
   */
  font-size: 12px;
  color: var(--el-text-color-secondary);
  line-height: 1.6;
}
.ss-warn-dot {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 18px;
  height: 18px;
  border-radius: 50%;
  color: var(--mp-color-warning);
  font-size: 14px;
  line-height: 1;
  cursor: help;
  vertical-align: middle;
}
.ss-warn-dot:hover {
  background: var(--mp-color-warning-soft);
  background: color-mix(in srgb, var(--mp-color-warning) 12%, transparent);
}
.ss-ctrl {
  width: 300px;
  flex-shrink: 0;
  display: flex;
  justify-content: flex-end;
  padding-top: 2px;
}
/*
 * 控件统一占满控件列（最高 220px，与改造前的固定宽度一致）。
 * 原先四个控件写死 style="width:220px"、限流双框写死 149+72，
 * 助手停靠把控件列压窄时只能溢出；改为 class 后由列宽统一决定。
 */
.ss-field {
  width: 220px;
  max-width: 100%;
}
/* 数据源 Tab 工具区：查询框 + 新建预设 */
.ds-preset-tools {
  flex: none;
  display: flex;
  align-items: flex-start;
  gap: 8px;
  padding-top: 2px;
}
.ds-preset-filter {
  width: 220px;
}
.ss-rate {
  display: flex;
  align-items: center;
  justify-content: flex-end;
  /* 与改造前的 inline 宽度逐像素一致：149（次数）+ 72（单位）- 1（接缝压边）。 */
  width: 220px;
  max-width: 100%;
}
/* 限流双根：次数框吃剩余宽度，单位下拉固定 72px；控件列变窄时整组等比收缩，
   「次数 + 单位」仍拼成一个框，不会把单位挤到下一行。 */
.ss-rate-count {
  flex: 1 1 auto;
  min-width: 0;
}
.ss-rate-unit {
  flex: 0 0 72px;
  margin-left: -1px;
}

/* 每 Tab 底部操作条 .ss-actions / .ss-actions-tip 已提炼到 theme.css 作全局共用类。 */
.ss-rate-ci {
  color: var(--el-text-color-regular);
  font-size: 14px;
  white-space: nowrap;
}
/* 双根拼框：去相邻圆角，接缝压边 */
.ss-rate-count :deep(.el-input__wrapper) {
  border-top-right-radius: 0;
  border-bottom-right-radius: 0;
}
.ss-rate-unit :deep(.el-select__wrapper) {
  border-top-left-radius: 0;
  border-bottom-left-radius: 0;
}
/* 聚焦整框变蓝：两段都刷整圈，接缝叠成一条蓝线（统一用 --el-color-primary：
   select 子树没有 --el-input-focus-border-color，未定义会整条作废；该变量本就指向 primary） */
.ss-unit:focus-within :deep(.el-input__wrapper),
.ss-unit:focus-within :deep(.el-input-group__append),
.ss-rate:focus-within .ss-rate-count :deep(.el-input__wrapper),
.ss-rate:focus-within .ss-rate-unit :deep(.el-select__wrapper) {
  box-shadow: 0 0 0 1px var(--el-color-primary) inset;
}
/* 表单内辅助说明：同系统次级文本 */
.ss-hint {
  font-size: 12px;
  color: var(--mp-color-text-secondary);
  line-height: 1.5;
}
.preset-password-hint {
  margin-bottom: 12px;
}
/* 授权 dialog */
.grant-un {
  font-size: 12px;
  color: var(--mp-color-text-secondary);
}
.grant-hint {
  margin-top: 12px;
  font-size: 12px;
  color: var(--mp-color-text-secondary);
  line-height: 1.5;
}
/* AI 个人授权弹窗：说明 / 查询栏 / 批量工具条 / 分页 */
.grant-intro {
  margin: 0 0 12px;
  font-size: 12px;
  color: var(--mp-color-text-secondary);
  line-height: 1.6;
}
.grant-query {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px;
  margin: 12px 0;
}
.grant-toolbar {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 8px;
  margin-bottom: 8px;
}
.grant-selected {
  margin-left: auto;
  font-size: 12px;
  color: var(--mp-color-text-secondary);
}
.grant-pager {
  display: flex;
  justify-content: flex-end;
  margin-top: 12px;
}
/* 白名单抽屉：说明、新增行、非法提示、非法输入红框 */
.allow-hint {
  margin-bottom: 8px;
  font-size: 12px;
  color: var(--mp-color-text-secondary);
  line-height: 1.5;
}
.allow-add {
  display: flex;
  gap: 8px;
  margin-top: 12px;
}
.allow-err {
  margin-top: 6px;
  font-size: 12px;
  color: var(--mp-color-danger);
  line-height: 1.5;
}
.allow-bad :deep(.el-input__wrapper) {
  box-shadow: 0 0 0 1px var(--el-color-danger) inset;
}
/*
 * 容器变窄（助手停靠 420px / 侧栏展开）时的控件列分级 ----------
 * 此前 760px 一刀切成「说明在上、控件在下」。1440 屏打开助手后
 * 本页容器约 724px，于是每一行都塌成两段——开关/输入框掉到说明下方并靠左，
 * 整页像布局坏掉。改为三档：
 * ≥901：控件列 300px（原样）；
 * 521–900：控件列按 34% 收窄（下限 180px），行保持左右结构；
 * ≤520：才上下堆叠，控件左对齐并占满整行。
 * ⚠️ 查询必须写在 .ss-ctrl 基础规则之后：同特异度按源序取后者，旧代码把
 * `@container (max-width:760px) .ss-ctrl{width:100%}` 放在 `width:300px`
 * 之前，width:100% 从来没生效过（开关因此停在行左而不是行右）。
 */
@container ss-page (max-width: 900px) {
  .ss-ctrl {
    width: clamp(180px, 34%, 300px);
  }
}
@container ss-page (max-width: 520px) {
  .ss-row {
    flex-direction: column;
    align-items: stretch;
  }
  .ss-ctrl {
    width: 100%;
    justify-content: flex-start;
  }
  .ds-preset-tools {
    width: 100%;
    flex-wrap: wrap;
  }
  .ds-preset-filter {
    flex: 1 1 160px;
    width: auto;
  }
}
</style>

<!--
  非 scoped 样式块。
  ⚠️ 这个块刻意不加 scoped：provDialog / dsProvDialog 都带 `append-to-body`，
  内容经 Teleport 挂到 <body> 下，scoped 编译出的 [data-v-x] 选择器匹配不到。
  弹窗限高的通用规则已抽到 theme.css 的 `.mp-form-dialog`（两个弹窗共用）。
  `.ss-hint-inline`：Token 预算的 hint 与输入框同排，原先独占一行把该项撑高近一倍。
-->
<style>
.ss-hint-inline {
  margin-left: 8px;
  white-space: nowrap;
}
/* 授权表单元格浮层（tooltip-options 指向本类，本表所有溢出列共用）。
   项目多的账号拼起来是上千像素：不封顶就是一条横贯整屏、压住侧边栏的
   单行浮层，窗口再窄就直接出屏。封 420px 让它按词换行成可读的多行块。
   留 56px 而不是 32px：max-width 作用在 content-box，popper 还有 22px
   左右内距 + 2px 边框，窄屏下贴边会被滚动条压掉。
   ⚠️ 必须留在非 scoped 块：该浮层由 EP 在表格内部 render() 出来，
      不带本组件的 [data-v-x] 属性，scoped 选择器匹配不到。 */
.grant-cell-tip {
  max-width: min(420px, calc(100vw - 56px));
}
</style>
