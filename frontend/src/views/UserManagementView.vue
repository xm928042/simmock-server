<!--
  用户管理 - 列表 + 新建 + 重置密码 + 删除
  设计取舍：
  仅 admin 可访问；路由守卫已挡住普通用户，这里再加 v-if 兜底
  表格列：ID / 用户名 / 姓名 / 角色 / 创建时间 / 操作（重置密码 / 删除）
  「重置密码」是管理员动作，无需旧密码；「修改自己密码」走 AppShell 下拉
  「删除」二次确认，并禁止删自己（按钮置灰 + tooltip）
  密码 input 下方有实时强度提示组件
-->
<template>
  <app-shell>
    <!--
      ★ 统一列表页骨架 .mp-*（theme.css，五页共用）。
      本页原来是「页头塞满搜索+角色+状态+三个按钮 + 独立 .um-batchbar + 表格」，
      标题还是 <h2>（其余四页是 h1）—— 五页里唯一一个标题层级都不同的。
      现改为页头 / 查询栏 / 操作栏 / 表格 / 分页五段式，整页一个外框。
      ⚠️ 页面描述已移除
      原来那行「当前已有 N 个账号」由查询栏上方的计数条承担。
    -->
    <div class="mp-page" ref="pageRef">
      <div class="mp-sec mp-head">
        <h1 class="mp-title">{{ t('users.title') }}</h1>
        <div class="mp-head-r" />
      </div>

      <!--
        查询栏：用户名 / 角色 / 状态 + 查询 / 重置 / 新建用户。
        ⚠️ 原来这五个控件全在页头右侧、逐个 style="width:170px" 定宽硬凑，
           窄屏只能横向溢出。现由 .mp-grid 的 auto-fit 栅格接管列宽。
        ⚠️ Enter 统一由 <form @submit.prevent> 兜住（原来只有 kw 那个框挂了
           @keyup.enter，角色/状态下拉里回车不会查）。
      -->
      <div class="mp-sec mp-query">
        <form class="mp-query-body" @submit.prevent="onQuery">
          <div class="mp-grid mp-grid-fixed mp-grid--4">
            <div class="mp-fld">
              <span class="mp-fld-l">{{ t('users.fieldUsername') }}</span>
              <el-input
                v-model="kw"
                :placeholder="t('users.fieldUsername') + ' / ' + t('users.fieldDisplayName')"
                clearable
                class="page-filter-input"
              >
                <template #prefix>
                  <el-icon><search /></el-icon>
                </template>
              </el-input>
            </div>
            <div class="mp-fld">
              <span class="mp-fld-l">{{ t('users.fieldRole') }}</span>
              <el-select v-model="roleFilter" :placeholder="t('users.all')" clearable class="page-filter-input">
                <el-option :label="t('users.adminTag')" value="admin" />
                <el-option :label="t('users.normalTag')" value="normal" />
              </el-select>
            </div>
            <div class="mp-fld">
              <span class="mp-fld-l">{{ t('users.fieldStatus') }}</span>
              <el-select v-model="statusFilter" :placeholder="t('users.all')" clearable class="page-filter-input">
                <el-option :label="t('users.normalStatusTag')" value="normal" />
                <el-option :label="t('users.disabledTag')" value="disabled" />
              </el-select>
            </div>
          <!--
            ⚠️ 按钮是栅格最后一项。只剩「查询/重置」两个，但仍保留 --wide
            （占 2 列）：5 列档 3 筛选项 + 2 列 = 5 满行；4 列档 --wide 的 span
            已降到 1 列（见 theme.css 1199 档），3 + 1 = 4 也满行。
            「新建用户」移到列表操作栏。
          -->
          <div class="mp-acts">
            <el-button type="primary" :loading="loading" @click="onQuery">
              <el-icon><search /></el-icon><span>{{ t('common.action.search') }}</span>
            </el-button>
            <el-button @click="onResetFilters">
              <el-icon><refresh-left /></el-icon><span>{{ t('common.action.reset') }}</span>
            </el-button>
          </div>
        </div>
      </form>
      </div>

      <!--
        列表操作栏（统一骨架 .mp-bar）：选中计数 + 批量操作。
        ⚠️ 「当前已有 N 个账号」原来在页头副标题里，描述行删除后挪到这里。
        ⚠️ 批量四枚按钮原来用 size="small"（24px），与查询栏按钮不等高；
           现在统一由 theme.css 的容器查询分档给高度（L 32 / M 30 / XS 28）。
      -->
      <div ref="barRef" class="mp-sec mp-bar">
        <div class="mp-bar-l">
          <i18n-t keypath="users.totalAccounts" tag="span" class="mp-sel">
            <template #n><b>{{ total }}</b></template>
          </i18n-t>
          <i18n-t keypath="users.selectedCount" tag="span" class="mp-sel">
            <template #n>
              <el-button
                link
                type="primary"
                :icon="CircleCheck"
                :disabled="selectedCount === 0"
                class="um-batchcount-num"
                @click="selectedVisible = true"
              >{{ selectedCount }}</el-button>
            </template>
          </i18n-t>
          <el-button v-if="selectedCount > 0" link type="primary" @click="clearSelection">
            <el-icon><close /></el-icon><span>{{ t('users.clear') }}</span>
          </el-button>
          <el-button :disabled="selectedCount === 0" @click="openBatchResetDialog">
            <el-icon><key /></el-icon><span>{{ t('users.batchReset') }}</span>
          </el-button>
          <el-button
            :disabled="batchDisableForbidden !== ''"
            :title="batchDisableForbidden"
            @click="onBatchDisableAsk"
          ><el-icon><lock /></el-icon><span>{{ t('users.batchDisable') }}</span></el-button>
          <el-button
            :disabled="batchDeleteForbidden !== ''"
            :title="batchDeleteForbidden"
            @click="onBatchDeleteAsk"
          ><el-icon><delete /></el-icon><span>{{ t('users.batchDelete') }}</span></el-button>
          <!--
            新增类按钮归操作行**左侧**，
            与计数 / 批量操作同组；右侧（.mp-bar-r）不再单挂一个主按钮
            那会让它在窄屏压到批量按钮上（用户截图：新建用户盖住批量禁用）。
            ⚠️ 顺序放在批量操作之后：批量按钮作用于「已选中的行」，新增作用于
            整张表，视觉上从"对选中做什么"收尾到"造一条新的"。
          -->
          <el-button type="primary" plain @click="openCreateDialog">
            <el-icon><plus /></el-icon><span>{{ t('users.newUser') }}</span>
          </el-button>
        </div>
      </div>

      <!-- 表格外包 .mp-tbl-scroll：列宽保持自然宽度，窄屏横向滚而不被裁 -->
      <div v-loading="loading" class="mp-sec mp-tbl-scroll">

      <el-table
        ref="tableRef"
        :data="rows"
        stripe
        :empty-text="t('users.empty')"
        size="small"
        class="um-table"
        row-key="id"
        @selection-change="onSelectionChange"
      >
        <el-table-column type="selection" width="44" :selectable="selectable" :reserve-selection="true" :resizable="false" />
        <!--
          #（行号）列。两处都踩过坑，根因分别是：
          1) 不带 :index 时 el-table 返回「当前页 data 数组内的下标」，服务端分页下
             每页都从 1 重来，行号不连贯 —— 用 makeRowIndex 传入分页状态算出全局行号。
          2) 列宽放不下数字会逐字换行：.cell 左右 padding 占 24px，原来 width="44"
             只剩 20px 内容区，3 位数（26.4px）就换行。行号改成全局后上界从
             page_size(≤200) 变成「总条数」，本表 2004 条 → 4 位数；给到 96px
             （内容区 72px）覆盖到 7 位数，即百万用户量级，与 ID 列同标准。
        -->
        <el-table-column type="index" label="#" min-width="64" :index="rowIndex" :resizable="false" />
        <!--
          ID 列宽度是量出来的，不是拍的：
          Element Plus 的 .cell 左右各 12px padding，占掉 24px。原来 width="50"
          只剩 26px 内容区，而 4 位数（"6086"）实测要 35.2px → 溢出换行成两行。
          之前一直没暴露，是因为 ID 两位数（最大 19）只要 ~19px；灌了 2000 条测试
          数据把自增 ID 顶到 8000 才现形。
          96px → 内容区 72px。逐位数实测（页内注入真实字体量得）：
          4 位 35.2px / 6 位 52.8px / 7 位 58px / 8 位 70.3px。
          7 位 ID = 百万用户量级（1,000,000），余量 14px，跨平台字体度量差异
          （Windows 雅黑 vs macOS 系统字体，约 4%）也吃得下，够稳。
          8 位只剩 1.7px 余量，属于「能显示但别指望」，真到那个量级再调。
          ID 只增不减，宽度一次给够，免得灌数据后又要返工。
        -->
        <el-table-column prop="id" label="ID" width="116" resizable>
          <template #default="{ row }"><ShortId :id="row.id" /></template>
        </el-table-column>
        <!--
          用户名 / 姓名：用户名最长 50 字符（后端 String(50) 约束），实测 13 字符的拼音账号
          就要 114px 列宽，50 字符的账号列宽根本不可能容下，因此一律 ellipsis + 悬浮
          显示全文（show-overflow-tooltip 是本仓库既有约定，15 处在用）。
          姓名实测 5 字中文名需 96px，原 min-width=70 的内容区只剩 46px，连 4 字名
          （48px）都放不下，故提到 96。两列都是 min-width，窗口宽时自动吸收余量。
        -->
        <el-table-column prop="username" :label="t('users.fieldUsername')" min-width="110" show-overflow-tooltip resizable>
          <template #default="{ row }">
            <span class="um-name">{{ row.username }}</span>
            <el-tag v-if="row.id === authStore.user?.id" size="small" type="info" class="um-me-tag">{{ t('users.meTag') }}</el-tag>
          </template>
        </el-table-column>
        <el-table-column prop="display_name" :label="t('users.fieldDisplayName')" min-width="80" show-overflow-tooltip resizable>
          <template #default="{ row }">
            <span v-if="row.display_name">{{ row.display_name }}</span>
            <span v-else class="um-empty">—</span>
          </template>
        </el-table-column>
        <!--
          角色 / 状态 / 创建时间：由定宽（width=）改为弹性列（min-width=），
          （min-width 列）在容器宽于各列地板之和时按份吸收余量——宽屏下这三列
          跟着用户名/姓名一起伸展填满，不再只有两列文本被拉宽、其余钉死；
          窄屏时各自回到地板宽度（90/76/174 都是实测内容下限，标签与日期
          不会被挤坏），表格由 .mp-tbl-scroll 横滚。
          地板值的实测依据（改 min-width 时原样保留，它们是「内容放得下的最窄值」）：
          角色 4 字「普通用户」tag ≈ 64px + cell padding 24 = 88 → 90；
          状态 3 字「已禁用」tag ≈ 52px + 24 = 76 → 76（贴着下限，别再压）；
          创建时间见下方注释（174）。
        -->
        <el-table-column :label="t('users.fieldRole')" min-width="84" resizable>
          <template #default="{ row }">
            <el-tag v-if="row.is_admin" type="warning" size="small">{{ t('users.adminTag') }}</el-tag>
            <el-tag v-else type="info" size="small" effect="plain">{{ t('users.normalTag') }}</el-tag>
          </template>
        </el-table-column>
        <el-table-column :label="t('users.fieldStatus')" min-width="70" resizable>
          <template #default="{ row }">
            <el-tag v-if="row.is_disabled" type="danger" size="small">{{ t('users.disabledTag') }}</el-tag>
            <el-tag v-else type="success" size="small" effect="plain">{{ t('users.normalStatusTag') }}</el-tag>
          </template>
        </el-table-column>
        <!--
          创建时间：保持完整「YYYY-MM-DD HH:mm:ss」不缩写 —— 它是全站 formatTime
          统一口径的一部分（utils/datetime.ts 明确说统一是为了横向对照、不让人猜年份），
          单表缩写会让这一列和日志//成员列表对不上。
          宽度按实测下限给：最长的 "23:50:24" 文本约 144px，加 24px padding
          下限 168px，这里给 174px 留 6px 余量。show-overflow-tooltip 兜底，
          极端窄窗口下变省略号 + 悬浮全文，而不是把文字挤进操作列。
          width=174 改 min-width=174（弹性列，随窗口伸缩，见上方
          角色/状态注释）；174 仍是地板，窄屏不会被压窄到截断日期。
        -->
        <el-table-column prop="created_at" :label="t('users.fieldCreatedAt')" min-width="174" show-overflow-tooltip resizable>
          <template #default="{ row }">
            <span class="um-nowrap">{{ formatTime(row.created_at) }}</span>
          </template>
        </el-table-column>
        <!--
          操作列 width="390"：
          用户明确要求「按钮保持一行 + 横向滚动到达」，不接受窄屏把 4 个按钮折成
          2~4 行（行高参差、扫读困难）。390px 是 4 个 small 按钮（编辑/重置密码/
          启用/删除）一行的实测宽度；九列之和 1180px，容器更窄时表格由
          .mp-tbl-scroll 横向滚，滚到即见操作列，不裁不折。
          历史：曾改 min-width="200" 让 EP 当弹性列收缩、配合 theme.css ≤1200px
          放开 white-space 折行——那正是用户否掉的方案，已删除。
        -->
        <!--
          操作列：图标按钮。列宽 390 → 160：四个文字按钮（编辑/重置密码/
          启用/禁用/删除）当年要 390px 才不折行，是整表溢出最重的一列。
          四枚 30×30 图标 = 4×30 + 3×4 gap = 132，加 .cell 的 24px 内距 = 156。
          ⚠️ 「禁用」和「删除」有业务门禁（disableForbidden/deleteForbidden），
          不可点时**不加 disabled 属性** —— disabled 不派发 mouseenter，
          解释原因的那个 tooltip 就永远弹不出来。改用 .is-disabled 类，
          点击在模板里短路。
        -->
        <el-table-column :label="t('users.colOps')" width="160" align="center" class-name="um-ops-cell" resizable>
          <template #default="{ row }">
            <div class="mp-ops">
              <el-tooltip :content="t('users.editUser')" placement="top">
                <button type="button" class="mp-op" :aria-label="t('users.editUser')" @click="openEditDialog(row)">
                  <el-icon :size="18"><Edit /></el-icon>
                </button>
              </el-tooltip>
              <el-tooltip :content="t('users.resetPassword')" placement="top">
                <button type="button" class="mp-op" :aria-label="t('users.resetPassword')" @click="openResetDialog(row)">
                  <el-icon :size="18"><Key /></el-icon>
                </button>
              </el-tooltip>
              <el-tooltip
                :content="disableForbidden(row) || (row.is_disabled ? t('users.enableUser') : t('users.disableUser'))"
                placement="top"
              >
                <span class="mp-op-wrap">
                  <button
                    type="button"
                    class="mp-op"
                    :class="{ 'is-disabled': disableForbidden(row) !== '' }"
                    :aria-label="row.is_disabled ? t('users.enableUser') : t('users.disableUser')"
                    :aria-disabled="disableForbidden(row) !== ''"
                    @click="disableForbidden(row) === '' && onToggleDisableAsk(row)"
                  >
                    <el-icon :size="18">
                      <Unlock v-if="row.is_disabled" />
                      <Lock v-else />
                    </el-icon>
                  </button>
                </span>
              </el-tooltip>
              <el-tooltip
                :content="deleteForbidden(row) || t('users.deleteUser')"
                placement="top"
              >
                <span class="mp-op-wrap">
                  <button
                    type="button"
                    class="mp-op is-danger"
                    :class="{ 'is-disabled': deleteForbidden(row) !== '' }"
                    :aria-label="t('users.deleteUser')"
                    :aria-disabled="deleteForbidden(row) !== ''"
                    @click="deleteForbidden(row) === '' && onDeleteAsk(row)"
                  >
                    <el-icon :size="18"><Delete /></el-icon>
                  </button>
                </span>
              </el-tooltip>
            </div>
          </template>
        </el-table-column>
      </el-table>
      </div>

      <!-- 分页走全局 .mp-pager；layout 去掉 total（操作栏已有「共 N 个账号」） -->
      <div class="mp-sec mp-pager">
        <el-pagination
          v-model:current-page="page"
          v-model:page-size="pageSize"
          :page-sizes="[20, 50, 100, 200]"
          :total="total"
          layout="prev, pager, next, sizes"
          @current-change="load"
          @size-change="onSizeChange"
        />
      </div>
    </div>

    <!-- 新建用户 -->
    <el-dialog v-model="createVisible" :title="t('users.createTitle')" width="460px">
      <el-form
        ref="createFormRef"
        :model="createForm"
        :rules="createRules"
        label-position="top"
        @keyup.enter="onCreate"
      >
        <el-form-item :label="t('users.fieldUsername')" prop="username">
          <el-input v-model="createForm.username" :placeholder="t('users.usernamePlaceholder')" />
        </el-form-item>
        <el-form-item :label="t('users.fieldDisplayName')" prop="display_name">
          <el-input
            v-model="createForm.display_name"
            :placeholder="t('users.displayNamePlaceholder')"
            maxlength="100"
            show-word-limit
          />
        </el-form-item>
        <el-form-item :label="t('users.fieldInitialPassword')" prop="password">
          <el-input
            v-no-space v-model="createForm.password"
            type="password"
            show-password
            :placeholder="t('users.passwordRulePlaceholder')"
            maxlength="128"
          />
          <password-strength :value="createForm.password" />
        </el-form-item>
        <el-form-item prop="is_admin">
          <el-switch v-model="createForm.is_admin" />
          <span class="um-switch-tip">{{ t('users.makeAdminTip') }}</span>
        </el-form-item>
      </el-form>
      <template #footer>
        <el-button @click="createVisible = false" :icon="Close">{{ t('common.action.cancel') }}</el-button>
        <el-button type="primary" :loading="createLoading" @click="onCreate" :icon="Plus">{{ t('users.create') }}</el-button>
      </template>
    </el-dialog>

    <!-- 重置密码 -->
    <el-dialog v-model="resetVisible" :title="t('users.resetTitle', { name: resetTarget?.username })" width="460px">
      <el-form
        ref="resetFormRef"
        :model="resetForm"
        :rules="resetRules"
        label-position="top"
        @keyup.enter="onReset"
      >
        <el-form-item :label="t('users.fieldNewPassword')" prop="new_password">
          <el-input
            v-no-space v-model="resetForm.new_password"
            type="password"
            show-password
            :placeholder="t('users.passwordRulePlaceholder')"
            maxlength="128"
          />
          <password-strength :value="resetForm.new_password" />
        </el-form-item>
        <el-form-item :label="t('users.fieldConfirmPassword')" prop="confirm_password">
          <el-input v-no-space v-model="resetForm.confirm_password" type="password" show-password maxlength="128" />
        </el-form-item>
      </el-form>
      <template #footer>
        <el-button @click="resetVisible = false" :icon="Close">{{ t('common.action.cancel') }}</el-button>
        <el-button type="primary" :loading="resetLoading" @click="onReset" :icon="Check">{{ t('common.action.submit') }}</el-button>
      </template>
    </el-dialog>

    <!-- 批量结果明细：成功数 + 逐条失败原因 -->
    <el-dialog v-model="batchResultVisible" :title="t('users.batchResultTitle')" width="520px">
      <p>{{ t('users.batchResultSummary', { ok: batchResult.success, failed: batchResult.failed.length }) }}</p>
      <el-table :data="batchResult.failed" :empty-text="t('users.none')" max-height="300">
        <el-table-column :label="t('users.colUser')" min-width="140">
          <template #default="{ row }">
            <span :title="row.username || row.user_id">{{ row.username || shortId(row.user_id) }}</span>
          </template>
        </el-table-column>
        <el-table-column prop="message" :label="t('users.colReason')" min-width="200" />
      </el-table>
      <template #footer>
        <el-button type="primary" @click="batchResultVisible = false" :icon="Check">{{ t('users.gotIt') }}</el-button>
      </template>
    </el-dialog>
    <!-- 批量重置密码 -->
    <el-dialog v-model="batchResetVisible" :title="t('users.batchResetTitle')" width="460px">      <p class="um-batchreset-tip">
        {{ t('users.batchResetTip', { n: selectedCount, names: batchResetNames }) }}
      </p>
      <el-form
        ref="batchResetFormRef"
        :model="batchResetForm"
        :rules="batchResetRules"
        label-position="top"
        @keyup.enter="onBatchReset"
      >
        <el-form-item :label="t('users.fieldNewPassword')" prop="new_password">
          <el-input
            v-no-space v-model="batchResetForm.new_password"
            type="password"
            show-password
            :placeholder="t('users.passwordRulePlaceholder')"
            maxlength="128"
          />
          <password-strength :value="batchResetForm.new_password" />
        </el-form-item>
        <el-form-item :label="t('users.fieldConfirmPassword')" prop="confirm_password">
          <el-input v-no-space v-model="batchResetForm.confirm_password" type="password" show-password maxlength="128" />
        </el-form-item>
      </el-form>
      <template #footer>
        <el-button @click="batchResetVisible = false" :icon="Close">{{ t('common.action.cancel') }}</el-button>
        <el-button type="primary" :loading="batchResetLoading" @click="onBatchReset" :icon="Check">{{ t('common.action.submit') }}</el-button>
      </template>
    </el-dialog>

    <!-- 已选清单：点“已选 N 个”查看，可逐个取消勾选 -->
    <el-dialog v-model="selectedVisible" :title="t('users.selectedTitle')" width="640px">
      <el-table :data="selectedList" :empty-text="t('users.noSelected')" max-height="360">
        <!-- 行号列：本表不分页，el-table 的页内下标就是全局行号，无需 :index。
             列宽 96px 理由见主表 # 列注释（.cell padding 吃掉 24px，数字放不下会逐字换行）。 -->
        <el-table-column type="index" label="#" width="96" />
        <el-table-column prop="username" :label="t('users.fieldUsername')" min-width="120" />
        <el-table-column prop="display_name" :label="t('users.fieldDisplayName')" min-width="100">
          <template #default="{ row }">
            <span v-if="row.display_name">{{ row.display_name }}</span>
            <span v-else class="um-empty">—</span>
          </template>
        </el-table-column>
        <el-table-column :label="t('users.fieldRole')" width="90">
          <template #default="{ row }">
            <el-tag v-if="row.is_admin" type="warning" size="small">{{ t('users.adminTag') }}</el-tag>
            <el-tag v-else type="info" size="small" effect="plain">{{ t('users.normalTag') }}</el-tag>
          </template>
        </el-table-column>
        <el-table-column :label="t('users.colOps')" width="72" align="center">
          <template #default="{ row }">
            <div class="mp-ops">
              <el-tooltip :content="t('users.remove')" placement="top">
                <button type="button" class="mp-op is-danger" :aria-label="t('users.remove')" @click="unselectUser(row.id)">
                  <el-icon :size="17"><Delete /></el-icon>
                </button>
              </el-tooltip>
            </div>
          </template>
        </el-table-column>
      </el-table>
      <template #footer>
        <el-button @click="clearSelection" :icon="Close">{{ t('users.clear') }}</el-button>
        <el-button type="primary" @click="selectedVisible = false" :icon="Close">{{ t('users.close') }}</el-button>
      </template>
    </el-dialog>

    <el-dialog
      v-model="editVisible"
      :title="t('users.editTitle', { name: editTarget?.username })"
      width="460px"
    >
      <el-form
        ref="editFormRef"
        :model="editForm"
        :rules="editRules"
        label-position="top"
      >
        <el-form-item :label="t('users.fieldUsername')">
          <!-- 仅展示，不允许修改：用户名是登录账号 -->
          <el-input :model-value="editTarget?.username" disabled />
        </el-form-item>
        <el-form-item :label="t('users.fieldDisplayName')" prop="display_name">
          <el-input
            v-model="editForm.display_name"
            :placeholder="t('users.displayNameEditPlaceholder')"
            maxlength="100"
            show-word-limit
          />
        </el-form-item>
        <el-form-item :label="t('users.fieldRole')" prop="is_admin">
          <el-switch v-model="editForm.is_admin" :disabled="isEditingSelf" />
          <span class="um-switch-tip">
            {{ editForm.is_admin ? t('users.adminRoleTip') : t('users.normalRoleTip') }}
            <template v-if="isEditingSelf">{{ t('users.selfAdminLockTip') }}</template>
          </span>
        </el-form-item>
      </el-form>
      <template #footer>
        <el-button @click="editVisible = false" :icon="Close">{{ t('common.action.cancel') }}</el-button>
        <el-button type="primary" :loading="editLoading" @click="onEdit" :icon="Check">{{ t('common.action.save') }}</el-button>
      </template>
    </el-dialog>
  </app-shell>
</template>

<script setup lang="ts">
import { computed, nextTick, onMounted, reactive, ref } from 'vue'
import { useScrollHint } from '@/composables/useScrollHint'
import { useTableColumnResize } from '@/utils/useContainerNarrow'
import { ElMessage, type FormInstance, type FormRules } from 'element-plus'
import { useI18n } from 'vue-i18n'
import { Check, CircleCheck, Close, Delete, Edit, Key, Lock, Plus, RefreshLeft, Search, Unlock } from '@/components/icons'

import AppShell from '@/components/AppShell.vue'
import PasswordStrength from '@/components/PasswordStrength.vue'
import ShortId from '@/components/common/ShortId.vue'
import { confirmAction } from '@/utils/confirm'
import { shortId } from '@/utils/shortId'
import { validatePassword } from '@/utils/passwordRules'
import { displayNameError } from '@/utils/profileRules'
import { formatTime } from '@/utils/datetime'
import { makeRowIndex } from '@/utils/rowIndex'
import {
  adminResetPassword,
  adminUpdateUser,
  batchUsers,
  createUser,
  deleteUser,
  listUsers,
  type UserBatchResult,
  type UserBrief,
} from '@/api/auth'
import { useAuthStore } from '@/stores/auth'
import { useAssistantOverlay } from '@/composables/useAssistantOverlay'

const { t } = useI18n()
const authStore = useAuthStore()

/* ---------- 列表（服务端筛选：关键词用户名/姓名 + 角色 + 分页） ---------- */
const loading = ref(false)
const rows = ref<UserBrief[]>([])
const kw = ref('')
/* 窄屏下工具条横向溢出时，useScrollHint 会加 .mp-bar--scrollable，
   theme.css 用 mask 做右端渐隐。不加这个，按钮能滚但用户不知道要滚。 */
const barRef = ref<HTMLElement | null>(null)
const syncBarHint = useScrollHint(barRef)
const roleFilter = ref<'' | 'admin' | 'normal'>('')
const statusFilter = ref<'' | 'normal' | 'disabled'>('')
const page = ref(1)
const pageSize = ref(20)
/** 容器窄于 1185 时藏「创建时间」列 —— 断点 = 藏掉它之后剩余列最小宽之和 + 5px 余量 */
/** `.mp-page` 卡片自身的 ref —— 容器宽度变化的观察目标（见 useContainerNarrow.ts） */
const pageRef = ref<HTMLElement>()
/** 主表 ref：容器宽度变化后让 EP 重算列宽（它的 observer 挂在表格自己身上，
    而表格被 min-width 钉住，容器单独变宽时不触发） */
const tableRef = ref<any>(null)
/*
 * 列集合不再随宽度藏起来了。这里只保留容器观察：
 * 宽度一变就补挂新列把手、重算 min-width、让 EP 重新算列宽。
 */
useTableColumnResize(pageRef, tableRef)
const total = ref(0)

/** # 列行号：把 el-table 的页内下标换算成跨页连续的全局行号 */
const rowIndex = makeRowIndex(
  () => page.value,
  () => pageSize.value,
)

onMounted(load)

let loadSeq = 0
async function load() {
  const seq = ++loadSeq
  loading.value = true
  try {
    const q = kw.value.trim()
    const res = await listUsers({
      ...(q ? { q } : {}),
      ...(roleFilter.value === 'admin'
        ? { is_admin: true }
        : roleFilter.value === 'normal' ? { is_admin: false } : {}),
      ...(statusFilter.value === 'disabled'
        ? { is_disabled: true }
        : statusFilter.value === 'normal' ? { is_disabled: false } : {}),
      page: page.value,
      page_size: pageSize.value,
    })
    if (seq !== loadSeq) return
    rows.value = res.data.items
    total.value = res.data.total
    // 用本页新鲜数据刷新缓存里的同 id 记录，避免批量操作读到过期状态
    for (const r of rows.value) {
      if (selectedMap.value.has(r.id)) selectedMap.value.set(r.id, r)
    }
    // 按缓存回显本页勾选（reserve-selection 之外的双保险）
    await nextTick()
    if (seq !== loadSeq) return
    syncCheckedFromCache()
    // 当前页因删除变空时自动退一页（第一页除外）
    if (rows.value.length === 0 && page.value > 1) {
      page.value -= 1
      await load()
    }
  } finally {
    if (seq === loadSeq) loading.value = false
  }
}

/** 改筛选条件后从第一页查 */
function onQuery() {
  page.value = 1
  load()
}

/** 切换每页条数后从第一页查 */
function onSizeChange() {
  page.value = 1
  load()
}

function onResetFilters() {
  kw.value = ''
  roleFilter.value = ''
  statusFilter.value = ''
  onQuery()
}

/* ---------- 禁用 / 启用（非删除，保留数据；不能禁用自己） ---------- */
/** 禁用按钮的禁用原因（空串=可点）：自己 / 管理员（须先降级）/ 已禁用态走启用不受限 */
function disableForbidden(row: UserBrief): string {
  if (row.is_disabled) return ''
  if (row.id === authStore.user?.id) return t('users.cannotDisableSelf')
  if (row.is_admin) return t('users.mustDemoteToDisable')
  return ''
}
/** 删除按钮的禁用原因（空串=可点） */
function deleteForbidden(row: UserBrief): string {
  if (row.id === authStore.user?.id) return t('users.cannotDeleteSelf')
  if (row.is_admin) return t('users.mustDemoteToDelete')
  return ''
}
async function onToggleDisableAsk(row: UserBrief) {
  if (disableForbidden(row) !== '') return
  const ok = await confirmAction(
    row.is_disabled
      ? t('users.enableConfirm', { name: row.username })
      : t('users.disableConfirm', { name: row.username }),
    t('users.confirmTitle'),
  )
  if (ok) await onToggleDisable(row)
}
async function onToggleDisable(row: UserBrief) {
  try {
    await adminUpdateUser(row.id, { is_disabled: !row.is_disabled })
    ElMessage.success(row.is_disabled ? t('users.enabledUser', { name: row.username }) : t('users.disabledUser', { name: row.username }))
    await load()
  } catch {
    /* 拦截器已提示（如不能禁用自己） */
  }
}

/* ---------- 选择（跨页缓存：翻页/筛选后仍保留勾选；自己不可勾选） ---------- */
/** 全选集缓存（翻页/筛选后仍保留），key 为用户 id */
const selectedMap = ref(new Map<string, UserBrief>())
const selectedCount = computed(() => selectedMap.value.size)
const selectedList = computed(() => [...selectedMap.value.values()])
/** 勾选中含管理员时整组禁用批量删/禁（须先降级；重置密码不受影响） */
const hasSelectedAdmin = computed(() => selectedList.value.some(r => r.is_admin))
const batchDeleteForbidden = computed(() => {
  if (selectedCount.value === 0) return t('users.selectFirst')
  if (hasSelectedAdmin.value) return t('users.selectedHasAdmin')
  return ''
})
const batchDisableForbidden = computed(() => {
  if (selectedCount.value === 0) return t('users.selectFirst')
  if (hasSelectedAdmin.value) return t('users.selectedHasAdmin')
  return ''
})

function selectable(row: UserBrief) {
  return row.id !== authStore.user?.id
}
/**
 * 合并本页勾选变化进缓存（无论事件给的是本页还是全量选中都正确）：
 * 本页出现但未被选中的从缓存剔除，选中的并入缓存。
 */
function onSelectionChange(pageSelected: UserBrief[]) {
  const pageIds = new Set(rows.value.map(r => r.id))
  const checked = new Set(pageSelected.map(r => r.id))
  for (const id of pageIds) {
    if (checked.has(id)) {
      const row = rows.value.find(r => r.id === id)
      if (row) selectedMap.value.set(id, row)
    } else {
      selectedMap.value.delete(id)
    }
  }
  // 事件若带回全量选中（含其它页），一并并入，避免 reserve-selection 内外不一致
  for (const r of pageSelected) {
    if (!pageIds.has(r.id)) selectedMap.value.set(r.id, r)
  }
}
function clearSelection() {
  selectedMap.value.clear()
  tableRef.value?.clearSelection?.()
}
/** 按缓存回显本页勾选（翻页/查询/单条操作后回显用；双向同步） */
function syncCheckedFromCache() {
  if (!tableRef.value?.toggleRowSelection) return
  for (const r of rows.value) {
    tableRef.value.toggleRowSelection(r, selectedMap.value.has(r.id))
  }
}
/** 已选列表里逐个取消勾选 */
function unselectUser(id: string) {
  selectedMap.value.delete(id)
  const row = rows.value.find(r => r.id === id)
  if (row) tableRef.value?.toggleRowSelection(row, false)
}
const selectedVisible = ref(false)

/* ---------- 批量操作（统一单接口，一次请求处理全部选中） ---------- */
/** 批量结果 toast：成功计数 + 逐条失败原因（用户名：原因） */
const BATCH_DONE_KEY: Record<'delete' | 'disable' | 'reset', string> = {
  delete: 'users.batchDoneDelete',
  disable: 'users.batchDoneDisable',
  reset: 'users.batchDoneReset',
}
function toastBatchResult(verb: keyof typeof BATCH_DONE_KEY, res: UserBatchResult) {
  if (res.failed.length === 0) {
    ElMessage.success(t(BATCH_DONE_KEY[verb], { n: res.success }))
  } else {
    batchResult.value = { verb, success: res.success, failed: res.failed }
    batchResultVisible.value = true
  }
}
/** 批量结果明细（成功数 + 逐条失败原因） */
const batchResultVisible = ref(false)
const batchResult = ref<{ verb: string; success: number; failed: { user_id?: string; username?: string | null; message: string }[] }>({
  verb: '',
  success: 0,
  failed: [],
})
async function onBatchDeleteAsk() {
  if (batchDeleteForbidden.value !== '') return
  const targets = [...selectedList.value]
  const names = targets.map(r => r.username).join(t('common.sep.list'))
  const ok = await confirmAction(
    t('users.batchDeleteConfirm', { n: targets.length, names }),
    t('users.batchDeleteTitle'),
  )
  if (!ok) return
  try {
    const { data } = await batchUsers('delete', targets.map(r => r.id))
    clearSelection()
    await load()
    toastBatchResult('delete', data)
  } catch {
    /* 拦截器已提示 */
  }
}

async function onBatchDisableAsk() {
  if (batchDisableForbidden.value !== '') return
  const targets = [...selectedList.value]
  const ok = await confirmAction(
    t('users.batchDisableConfirm', { n: targets.length }),
    t('users.batchDisableTitle'),
  )
  if (!ok) return
  try {
    const { data } = await batchUsers('disable', targets.map(r => r.id))
    clearSelection()
    await load()
    toastBatchResult('disable', data)
  } catch {
    /* 拦截器已提示 */
  }
}

/* ---------- 批量重置密码（一次输入新密码，应用到全部选中用户） ---------- */
const batchResetVisible = ref(false)
const batchResetLoading = ref(false)
const batchResetFormRef = ref<FormInstance>()
const batchResetForm = reactive({ new_password: '', confirm_password: '' })
const batchResetRules: FormRules = {
  new_password: [
    { required: true, message: t('users.enterNewPassword'), trigger: 'blur' },
    {
      validator: (_r, v: string, cb) => {
        const err = validatePassword(v)
        if (err) cb(new Error(err))
        else cb()
      },
      trigger: 'blur',
    },
  ],
  confirm_password: [
    { required: true, message: t('users.enterNewPasswordAgain'), trigger: 'blur' },
    {
      validator: (_r, v: string, cb) => {
        if (v !== batchResetForm.new_password) cb(new Error(t('users.passwordMismatch')))
        else cb()
      },
      trigger: 'blur',
    },
  ],
}
const batchResetNames = computed(() => {
  const names = selectedList.value.map(r => r.username)
  const sep = t('common.sep.list')
  return names.length <= 5 ? names.join(sep) : names.slice(0, 5).join(sep) + t('users.moreNames')
})
function openBatchResetDialog() {
  if (selectedMap.value.size === 0) return
  batchResetForm.new_password = ''
  batchResetForm.confirm_password = ''
  batchResetVisible.value = true
}
async function onBatchReset() {
  if (!batchResetFormRef.value) return
  const valid = await batchResetFormRef.value.validate().catch(() => false)
  if (!valid) return
  batchResetLoading.value = true
  const targets = [...selectedList.value]
  try {
    const { data } = await batchUsers(
      'reset_password',
      targets.map(r => r.id),
      batchResetForm.new_password,
    )
    batchResetVisible.value = false
    clearSelection()
    toastBatchResult('reset', data)
  } catch {
    /* 拦截器已提示 */
  } finally {
    batchResetLoading.value = false
  }
}

/* ---------- 新建 ---------- */
const createVisible = ref(false)
const createLoading = ref(false)
const createFormRef = ref<FormInstance>()
const createForm = reactive({
  username: '',
  display_name: '',
  password: '',
  is_admin: false,
})
const createRules: FormRules = {
  username: [
    { required: true, message: t('users.enterUsername'), trigger: 'blur' },
    { min: 1, max: 50, message: t('users.usernameLength'), trigger: 'blur' },
  ],
  display_name: [
    // 起昵称必填（会显示在评论、操作日志、侧边栏），与后端同口径
    {
      validator: (_r, v: string, cb) => {
        const err = displayNameError(v)
        if (err) cb(new Error(t(err === 'empty' ? 'users.enterDisplayName' : 'users.max100')))
        else cb()
      },
      trigger: 'blur',
    },
  ],
  password: [
    { required: true, message: t('users.enterInitialPassword'), trigger: 'blur' },
    {
      // 集中策略：长度 8-128 + 大写 + 小写 + 数字
      validator: (_r, v: string, cb) => {
        const err = validatePassword(v)
        if (err) cb(new Error(err))
        else cb()
      },
      trigger: 'blur',
    },
  ],
}
function openCreateDialog() {
  createForm.username = ''
  createForm.display_name = ''
  createForm.password = ''
  createForm.is_admin = false
  createVisible.value = true
}
async function onCreate() {
  if (!createFormRef.value) return
  const valid = await createFormRef.value.validate().catch(() => false)
  if (!valid) return
  createLoading.value = true
  try {
    await createUser(
      createForm.username,
      createForm.password,
      createForm.display_name.trim(),
      createForm.is_admin,
    )
    ElMessage.success(t('users.created', { name: createForm.username }))
    createVisible.value = false
    await load()
  } finally {
    createLoading.value = false
  }
}

/* ---------- 重置密码 ---------- */
const resetVisible = ref(false)
const resetLoading = ref(false)
const resetFormRef = ref<FormInstance>()
const resetTarget = ref<UserBrief | null>(null)
const resetForm = reactive({ new_password: '', confirm_password: '' })
const resetRules: FormRules = {
  new_password: [
    { required: true, message: t('users.enterNewPassword'), trigger: 'blur' },
    {
      validator: (_r, v: string, cb) => {
        const err = validatePassword(v)
        if (err) cb(new Error(err))
        else cb()
      },
      trigger: 'blur',
    },
  ],
  confirm_password: [
    { required: true, message: t('users.enterNewPasswordAgain'), trigger: 'blur' },
    {
      validator: (_r, v: string, cb) => {
        if (v !== resetForm.new_password) cb(new Error(t('users.passwordMismatch')))
        else cb()
      },
      trigger: 'blur',
    },
  ],
}
function openResetDialog(row: UserBrief) {
  resetTarget.value = row
  resetForm.new_password = ''
  resetForm.confirm_password = ''
  resetVisible.value = true
}
async function onReset() {
  if (!resetFormRef.value || !resetTarget.value) return
  const valid = await resetFormRef.value.validate().catch(() => false)
  if (!valid) return
  resetLoading.value = true
  try {
    await adminResetPassword(resetTarget.value.id, resetForm.new_password)
    ElMessage.success(t('users.resetDone', { name: resetTarget.value.username }))
    resetVisible.value = false
  } finally {
    resetLoading.value = false
  }
}

/* ---------- 删除（物理删除，连带其项目；先中央弹窗确认） ---------- */
async function onDeleteAsk(row: UserBrief) {
  if (deleteForbidden(row) !== '') return
  const ok = await confirmAction(t('users.deleteConfirm', { name: row.username }), t('users.deleteTitle'))
  if (ok) await onDelete(row)
}
async function onDelete(row: UserBrief) {
  await deleteUser(row.id)
  ElMessage.success(t('users.deleted', { name: row.username }))
  selectedMap.value.delete(row.id)
  await load()
}

/* ---------- 编辑用户（姓名 / 角色） ---------- */
const editVisible = ref(false)
const editLoading = ref(false)
const editFormRef = ref<FormInstance>()
const editTarget = ref<UserBrief | null>(null)
const editForm = reactive({
  display_name: '' as string,
  is_admin: false,
})
const editRules: FormRules = {
  display_name: [
    // 起昵称必填（会显示在评论、操作日志、侧边栏），与后端同口径
    {
      validator: (_r, v: string, cb) => {
        const err = displayNameError(v)
        if (err) cb(new Error(t(err === 'empty' ? 'users.enterDisplayName' : 'users.max100')))
        else cb()
      },
      trigger: 'blur',
    },
  ],
}
// 当前编辑的是不是登录者自己（用于禁用"取消管理员"开关）
const isEditingSelf = computed(
  () => editTarget.value?.id === authStore.user?.id,
)

function openEditDialog(row: UserBrief) {
  editTarget.value = row
  editForm.display_name = row.display_name ?? ''
  editForm.is_admin = !!row.is_admin
  editVisible.value = true
}

async function onEdit() {
  if (!editFormRef.value || !editTarget.value) return
  const valid = await editFormRef.value.validate().catch(() => false)
  if (!valid) return

  editLoading.value = true
  try {
    // 构造 patch：昵称必填（1-100 字符），前端已按与后端同口径校验
    const payload: { display_name?: string; is_admin?: boolean } = {
      display_name: editForm.display_name.trim(),
    }
    // 自己编辑自己时禁用了开关，不下发 is_admin 字段，避免触发后端 400
    if (!isEditingSelf.value) {
      payload.is_admin = editForm.is_admin
    }
    await adminUpdateUser(editTarget.value.id, payload)
    ElMessage.success(t('users.updated', { name: editTarget.value.username }))
    editVisible.value = false
    await load()
  } finally {
    editLoading.value = false
  }
}
useAssistantOverlay(() => createVisible.value || resetVisible.value || batchResultVisible.value || batchResetVisible.value || selectedVisible.value || editVisible.value, 'user-dialog')
</script>

<style scoped>
/*
 * 三轮：.user-mgmt / .um-head / .um-title / .um-actions /
 * .um-batchbar / .um-batchcount / .um-pagination 已随 .mp-* 骨架删除。
 * 它们原本各管一段（页头 flex、批量条、分页上边框），现在这五段全由
 * theme.css 的 .mp-head / .mp-bar / .mp-pager 承担，五页共用一份。
 * ⚠️ 标题从 <h2> 改成 <h1 class="mp-title">：本页曾是五页里唯一一个用 h2 的，
 * 标题层级与其余四页不同（屏幕阅读器与大纲导航会读成下级标题）。
 * ⚠️ 原 .um-batchcount-num 保留（计数那枚 link 按钮的紧凑内距还要用）。
 */

/*
 * .um-batchcount-num 的 height/line-height 覆盖**已删**。
 * 原来这里写死 height:20px 想让计数「跟别页齐平」，但它是 scoped 样式，
 * 特异度高于 theme.css 的 `.mp-sel .el-button.is-link`（16px）—— 结果这一页
 * 的计数被撑到 20px、.mp-sel 那行跟着变 20px，而其余四页是 17px，
 * 用户管理反而是五页里唯一不对齐的（用户反馈）。
 * 高度现在统一由 theme.css 的那两条规则管（.mp-sel 内 16px、被 inline-flex
 * 兜到 17px），本页不再自带一份。
 */
.um-batchreset-tip {
  margin: 0 0 12px;
  font-size: 13px;
  color: var(--mp-color-text-regular);
}

.um-name {
  font-weight: 500;
  color: var(--mp-color-text-primary);
}
.um-me-tag {
  margin-left: 8px;
}

.um-empty {
  color: var(--mp-color-text-secondary);
}
.um-nowrap {
  white-space: nowrap;
}

/* 操作列 4 个按钮默认一行排开。
   ⚠️ 窄容器下放开换行的规则在 theme.css（全局）：scoped 样式里
      `@container` 与 `:deep()` 的组合编译不出来，实测该规则完全没生效
      （容器 1141 时白Space 仍是 nowrap、删除按钮仍被裁 31px）。 */
.um-table :deep(.um-ops-cell .cell) { white-space: nowrap; }

.um-switch-tip {
  margin-left: 10px;
  color: var(--mp-color-text-secondary);
  font-size: 12.5px;
}
</style>
