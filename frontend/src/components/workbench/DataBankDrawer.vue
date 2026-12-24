<!--
  数据银行抽屉：操作资产 / 变量 两位一体管理（数据源在项目设置，AI 配置在个人/系统设置）。
  数据银行 = 平台统一的变量与操作管理中心：
  操作：db_query（只读 SELECT）/ http_request，配置 JSONPath 捕获规则，
  试运行可直接调试并预览捕获出的银行变量
  变量：两个子面板 —— 「全局变量」是项目级（`${vars.global.变量名}`）、
  「接口变量」是按接口查的接口级（`${vars.interface.变量名}`）。
  「编辑操作」弹窗是独立组件 BankOpDialog（前后置步骤行的 ✏️ 复用同一份
  表单，且不要连带开抽屉，见该组件头注）
-->
<template>
  <el-drawer
    class="db-drawer"
    :model-value="visible"
    :title="t('dataBank.title')"
    :size="drawerSize"
    :destroy-on-close="false"
    @update:model-value="$emit('update:visible', $event)"
    @open="onOpen"
  >
    <el-tabs ref="tabsRef" v-model="activeTab">
      
      <!-- ============ 操作 ============ -->
      <el-tab-pane :label="t('dataBank.tabOps', { n: opTotal })" name="operations">
        <!--
          操作查询栏：list_operations 改成**服务端分页 + 服务端
          筛选**后，查询变成显式动作 —— 改输入框不发请求，点「查询」才发并回第 1 页。
          两条理由：① 与五页 .mp-query 口径一致（ProjectVarsView 的注释逐条写了
          「改字不查」：自动查会让用户搞不清当前列表对应哪组条件）；② 服务端分页下
          每敲一个字母打一次接口，而 total 还是上一轮的。
          「新建操作」从上方 toolbar 挪到此处：它与查询同属**列表数据**的动作
          （照 ProjectVarsView「新建变量放查询栏右侧」的同一条裁决），plain 与
          primary 的「查询」区分开。readonly 门禁照旧（不渲染，不是禁用）。
        -->
        <div class="db-filter db-filter-ops">
          <el-input
            v-model="opKeyword"
            :placeholder="t('dataBank.opSearchPH')"
            clearable
            size="small"
            class="db-filter-kw"
            @keyup.enter="onQueryOps"
          />
          <el-select v-model="opTypeFilter" :placeholder="t('dataBank.typeAll')" clearable size="small" class="db-filter-type">
            <el-option :label="t('dataBank.typeDbQuery')" value="db_query" />
            <el-option :label="t('dataBank.typeHttp')" value="http_request" />
          </el-select>
          <div class="db-filter-acts">
            <el-button size="small" type="primary" :icon="Search" @click="onQueryOps">{{ t('dataBank.query') }}</el-button>
            <el-button v-if="!readonly" size="small" type="primary" plain :icon="Plus" @click="openOpDialog()">
              {{ t('dataBank.newOp') }}
            </el-button>
          </div>
        </div>
        <div class="db-table-scroll db-scroll-ops">
          <el-table ref="tableRef" class="db-ops-table" :data="operations" size="small" border
            :row-class-name="opRowClassName">
          <el-table-column prop="name" :label="t('dataBank.colName')" min-width="120" resizable />
          <el-table-column :label="t('dataBank.colType')" width="110" resizable>
            <template #default="{ row }">
              <el-tag size="small" :type="row.op_type === 'db_query' ? 'success' : 'warning'">
                {{ row.op_type === 'db_query' ? t('dataBank.typeDbQuery') : t('dataBank.typeHttp') }}
              </el-tag>
              <el-tag v-if="row.is_write" size="small" type="danger">{{ t('dataBank.writeTag') }}</el-tag>
            </template>
          </el-table-column>
          <!--
            目标：与变量表的「值」列同一条理由弃用 show-overflow-tooltip
            （EP 默认浮层把换行压成空格、长 SQL 被裁）。这里额外给一枚「放大查看」
            一条 SQL/URL 可能几百字符，单元格与浮层都看不全，而操作表原来**只有**
          -->
          <el-table-column :label="t('dataBank.colTarget')" min-width="200" resizable>
            <template #default="{ row }">
              <span v-if="row.op_type === 'db_query' ? row.sql_text : row.http_url"
                class="db-cell-link" :title="t('dataBank.cellClickExpand')"
                @click="openExpandCell(row, 'target', row.op_type === 'db_query' ? row.sql_text : row.http_url)">
                {{ row.op_type === 'db_query' ? row.sql_text : row.http_url }}
              </span>
              <span v-else class="db-empty">—</span>
            </template>
          </el-table-column>
          <el-table-column :label="t('dataBank.colCapture')" width="70" resizable>
            <template #default="{ row }">{{ t('dataBank.captureItems', { n: (row.capture_rules || []).length }) }}</template>
          </el-table-column>
          <!--
            备注：编辑弹窗里一直有这一栏，列表上看不到
            ＝「写了备注却以为没存」。列位与变量表一致（倒数第二列、操作列之前），
            两张表同一个位置放同一语义，扫读时不用重新找。show-overflow-tooltip：
            备注最长 500 字，截断但悬浮能看全，不把表撑宽。
          -->
          <!--
            备注：同一条理由，且备注最长 500 字 —— 截断后想看全
            只能去编辑弹窗，而它本来就是只读信息，不该为"看一眼"开一个编辑表单。
          -->
          <el-table-column prop="description" :label="t('dataBank.colNotes')" min-width="160" resizable>
            <template #default="{ row }">
              <span v-if="row.description" class="db-cell-link"
                :title="t('dataBank.cellClickExpand')"
                @click="openExpandCell(row, 'description', row.description)">{{ row.description }}</span>
              <span v-else class="db-empty">—</span>
            </template>
          </el-table-column>
          <!--
            操作列：放大按钮移除 —— 目标列单元格本身可点开
            同一个放大弹窗（同一个字段、同一份实现），操作列再放一枚是重复
            入口。宽度 190 → 150：三枚 30px 按钮（运行/编辑/删除）+ 两处
            6px 间距 = 102，加单元格左右 padding 后 150 留有余量。
          -->
          <el-table-column :label="t('dataBank.colActions')" width="150" fixed="right" align="center" resizable>
            <template #default="{ row }">
              <div class="ai-ops">
                <el-tooltip :content="t('dataBank.run')" placement="top">
                  <button type="button" class="ai-op" :class="{ loading: runningId === row.id }"
                    :disabled="runningId === row.id" @click="onRunOp(row)">
                    <el-icon v-if="runningId !== row.id" :size="18"><video-play /></el-icon>
                  </button>
                </el-tooltip>
                <el-tooltip v-if="!readonly" :content="t('dataBank.edit')" placement="top">
                  <button type="button" class="ai-op" @click="openOpDialog(row)">
                    <el-icon :size="18"><edit /></el-icon>
                  </button>
                </el-tooltip>
                <el-tooltip v-if="!readonly" :content="t('dataBank.del')" placement="top">
                  <button type="button" class="ai-op is-danger" @click="onDeleteOp(row)">
                    <el-icon :size="18"><delete /></el-icon>
                  </button>
                </el-tooltip>
              </div>
            </template>
          </el-table-column>
          </el-table>
        </div>

        <!-- 操作分页器：total 是**筛选后**的总数（服务端 count），故直接驱动分页器；
             别用 items.length —— 那是当页条数，翻页时会自己变小。 -->
        <div class="db-pager">
          <el-pagination
            layout="prev, pager, next, sizes"
            :total="opTotal"
            :page-size="opPageSize"
            :page-sizes="[20, 50, 100, 200]"
            :current-page="opPage"
            @current-change="onOpPageChange"
            @size-change="onOpSizeChange"
          />
        </div>

        <!-- 试运行结果 -->
        <el-dialog v-model="runResultVisible" :title="t('dataBank.runResultTitle')" width="640px" append-to-body :close-on-click-modal="false">
          <template v-if="runResult && runResultView">
            <div class="db-run-capture">
              <strong>{{ t('dataBank.capturedVars') }}</strong>
              <el-tag v-for="(v, k) in runResult.capture" :key="k" size="small" class="db-cap-tag">
                {{ k }} = {{ JSON.stringify(v) }}
              </el-tag>
              <span v-if="!Object.keys(runResult.capture || {}).length" class="db-hint">{{ t('dataBank.noCaptured') }}</span>
              <!-- 区分"真的没捕获到"与"预算耗尽、根本没跑" -->
              <span v-if="(runResult.capture_skipped || 0) > 0" class="db-hint">
                {{ t('dataBank.captureSkipped', { n: runResult.capture_skipped }) }}
              </span>
            </div>
            <!-- 状态摘要：措辞与前后置步骤的步骤预览头一致（成功 + 状态 + 耗时） -->
            <div class="db-run-head">
              <span class="db-run-op">{{ runResultView.opName }}</span>
              <span class="db-run-status is-ok">{{ t('dataBank.runOk') }}</span>
              <span class="db-run-detail">{{ runResultView.status }}</span>
              <span class="db-run-ms">{{ runResultView.ms }}ms</span>
            </div>
            <body-preview-box :text="runResultView.body" :format="runResultView.kind" />
            <p v-if="runResultView.truncated" class="db-run-truncated">{{ t('dataBank.runTruncated') }}</p>
            <!--
              静默落库的反馈：
              本抽屉的 ▶「运行」在接口页打开时会把接口级变量**立即写库**，而按钮
              tooltip 只写「试运行」、上面的「捕获的银行变量」也不区分是否落库
              与操作编辑弹窗那句「只在本弹窗内预览，不写全局变量」语义相反。
              用**结果面的一行**而不是 ElMessage：这个结果是常驻弹窗，toast 会
              先消失、用户回头再看这块就又没有线索了。
            -->
            <p v-if="runResultView.writeNote" class="db-run-write">{{ runResultView.writeNote }}</p>
          </template>
        </el-dialog>
      </el-tab-pane>

      <!-- ============ 变量 ============ -->
      <el-tab-pane :label="t('dataBank.tabVars')" name="variables" lazy>
        <!--
          变量按作用域分两级：全局（项目内，scope=global）/
          接口（绑定具体接口，scope=interface）。各自带查询栏。
        -->
        <el-tabs v-model="varSubTab" class="db-subtabs">
          <!-- 全局变量：现有 bank_variables。筛选走**服务端**（keyword/source 进 where，
               防 >200 条时前端筛漏），见 script 的 loadVariables；**不是**前端筛。 -->
          <el-tab-pane :label="t('dataBank.tabGlobal')" name="global">
            <!-- 全局变量：服务端分页 + 显式查询（与操作列表同口径，见那边的注释）。
                 ⚠️ 筛选仍在服务端：keyword/source 进 where。不能前端筛 —— 服务端分页
                 后前端只拿到当前这一页，筛它等于「只在第 1 页里搜」，用户搜一个确实
                 存在却排在第 20 条之后的变量会看到空列表（后端 docstring 明文禁止）。 -->
            <div class="db-filter db-filter-vars">
              <el-input v-model="varKeyword" :placeholder="t('dataBank.varSearchPH')" clearable size="small" class="db-filter-kw"
                @keyup.enter="onQueryVars" />
              <el-select v-model="varSourceFilter" :placeholder="t('dataBank.sourceAll')" clearable size="small" class="db-filter-type">
                <el-option v-for="o in varSourceOptions" :key="o.value" :label="o.label" :value="o.value" />
              </el-select>
              <div class="db-filter-acts">
                <el-button size="small" type="primary" :icon="Search" @click="onQueryVars">{{ t('dataBank.query') }}</el-button>
                <!-- 「新建变量」从外层 toolbar 挪到此处：与查询同属列表数据的动作。 -->
                <el-button v-if="!readonly" size="small" type="primary" plain :icon="Plus" @click="openVarDialog()">
                  {{ t('dataBank.newVar') }}
                </el-button>
              </div>
            </div>
            <!-- 有分页器之后不再需要「显示前 N 条」截断提示：翻页就能看到剩下的。 -->
            <div class="db-hint db-var-count">
              {{ (varKeyword || varSourceFilter) ? t('dataBank.countMatch', { n: varTotal }) : t('dataBank.countTotal', { n: varTotal }) }}
            </div>
            <div class="db-table-scroll db-scroll-vars">
              <el-table class="db-vars-table" :data="variables" size="small" border>
              <el-table-column prop="name" :label="t('dataBank.colVarName')" min-width="140" />
              <el-table-column :label="t('dataBank.colSource')" width="90">
                <template #default="{ row }">{{ sourceLabel(row.source) }}</template>
              </el-table-column>
              <!--
                值列：**点击值本身**打开放大窗口，弃用悬浮层。
                悬浮层（el-tooltip）的三个问题：多行值与 850 字符长值仍要靠着
                窗口边缘才看得全、被 popper 的 max-width 截断、以及"看一眼而已"
                也要等 150ms。放大窗口本来就有（openExpandValue + CodeExpandDialog，
                与操作表的「目标」列同一个弹窗），只是值列一直挂在 tooltip 上没接入口。
                ⚠️ 空值不挂点击：弹个空框是噪音。
              -->
              <el-table-column prop="value" :label="t('dataBank.colValue')" min-width="200">
                <template #default="{ row }">
                  <span v-if="row.value" class="db-cell-text db-cell-clickable"
                    :title="t('dataBank.cellClickExpand')" @click="openExpandValue(row)">{{ row.value }}</span>
                  <span v-else class="db-empty">—</span>
                </template>
              </el-table-column>
              <el-table-column :label="t('dataBank.colRefs')" width="90">
                <template #default="{ row }">
                  <span v-if="varUseCount(row.name)">{{ t('dataBank.refCount', { n: varUseCount(row.name) }) }}</span>
                  <span v-else class="db-empty">0</span>
                </template>
              </el-table-column>
              <!--
                备注列：原先只挂 show-overflow-tooltip，
                长备注（最长 500 字）看不全也复制不了。改成与操作表备注列一致：
                点文字放大查看；空备注显示 —（列位稳定，不因空值塌掉）。
              -->
              <el-table-column :label="t('dataBank.colNotes')" min-width="160" resizable>
                <template #default="{ row }">
                  <span v-if="row.description" class="db-cell-link"
                    :title="t('dataBank.cellClickExpand')"
                    @click="openExpandCell(row, 'description', row.description)">{{ row.description }}</span>
                  <span v-else class="db-empty">—</span>
                </template>
              </el-table-column>
              <!--
                操作列：放大按钮移除 —— 值单元格本身可点开放大
                弹窗（同一个字段、同一份实现），按钮是重复入口。宽度 150 →
                110：两枚 30px 按钮（编辑/删除）+ 一处 6px 间距 = 66，与接口
                变量表的操作列同宽。
              -->
              <el-table-column :label="t('dataBank.colActions')" width="110" fixed="right" align="center">
                <template #default="{ row }">
                  <div class="ai-ops">
                    <el-tooltip v-if="!readonly" :content="t('dataBank.edit')" placement="top">
                      <button type="button" class="ai-op" @click="openVarDialog(row)">
                        <el-icon :size="18"><edit /></el-icon>
                      </button>
                    </el-tooltip>
                    <el-tooltip v-if="!readonly" :content="t('dataBank.del')" placement="top">
                      <button type="button" class="ai-op is-danger" @click="onDeleteVar(row)">
                        <el-icon :size="18"><delete /></el-icon>
                      </button>
                    </el-tooltip>
                  </div>
                </template>
              </el-table-column>
              </el-table>
            </div>
          <!-- 变量分页器：与操作列表同款，varTotal 是筛选后总数。 -->
          <div class="db-pager">
            <el-pagination
              layout="prev, pager, next, sizes"
              :total="varTotal"
              :page-size="varPageSize"
              :page-sizes="[20, 50, 100, 200]"
              :current-page="varPage"
              @current-change="onVarPageChange"
              @size-change="onVarSizeChange"
            />
          </div>
        </el-tab-pane>

          <!--
            接口变量：**服务端分页 + 显式查询**。
            与全局变量是同一个端点（`scope=interface` + `api_id`），见 api/bank.ts
            顶部说明。三个筛选（接口/变量名/页码）全部进后端 where
            ⚠️ 不能前端筛：服务端分页下前端只拿到当前这一页，前端 includes 等于
            「只在第 1 页里搜」，用户搜一个确实存在却排在第 20 条之后的变量会看到
            空列表（后端 list_variables docstring 明文禁止的形态）。
          -->
          <el-tab-pane :label="t('dataBank.tabInterface')" name="interface" lazy>
            <div class="db-filter db-filter-iface">
              <!-- 接口下拉是**必选**的：接口级变量的身份是 (api, name) 两元组，
                   没有 api 就无从查起（后端 scope=interface 不带 api_id 直接 400）。
                   所以这里不发"全部接口"那种请求，未选时列表空着并给出提示。 -->
              <el-select v-model="ifaceApiFilter" :placeholder="t('dataBank.pickApiPH')" clearable filterable
                size="small" class="db-filter-api" @change="onQueryIfaceVars">
                <el-option v-for="a in apiOptions" :key="a.id" :label="a.label" :value="a.id" />
              </el-select>
              <el-input v-model="ifaceKeyword" :placeholder="t('dataBank.varSearchPH')" clearable size="small" class="db-filter-kw"
                @keyup.enter="onQueryIfaceVars" />
              <div class="db-filter-acts">
                <el-button size="small" type="primary" :icon="Search" @click="onQueryIfaceVars">{{ t('dataBank.query') }}</el-button>
                <el-button v-if="!readonly" size="small" type="primary" plain :icon="Plus" @click="openIfaceVarDialog()">
                  {{ t('dataBank.newVar') }}
                </el-button>
              </div>
            </div>
            <div class="db-hint db-var-count">
              {{ !ifaceApiFilter ? t('dataBank.pickApiHint') : (ifaceKeyword ? t('dataBank.countMatch', { n: ifaceTotal }) : t('dataBank.countTotal', { n: ifaceTotal })) }}
            </div>
            <div class="db-table-scroll db-scroll-iface">
              <el-table class="db-iface-table" :data="interfaceVars" size="small" border>
              <el-table-column :label="t('dataBank.colApi')" min-width="140" show-overflow-tooltip>
                <template #default="{ row }">
                  <span :title="row.api_name || row.api_id || undefined">
                    {{ row.api_name || (row.api_id != null ? `#${shortId(row.api_id)}` : '—') }}
                  </span>
                </template>
              </el-table-column>
              <el-table-column prop="name" :label="t('dataBank.colVarName')" min-width="140" />
              <!--
                值列：**点击值本身**打开放大窗口，弃用悬浮层。
                悬浮层（el-tooltip）的三个问题：多行值与 850 字符长值仍要靠着
                窗口边缘才看得全、被 popper 的 max-width 截断、以及"看一眼而已"
                也要等 150ms。放大窗口本来就有（openExpandValue + CodeExpandDialog，
                与操作表的「目标」列同一个弹窗），只是值列一直挂在 tooltip 上没接入口。
                ⚠️ 空值不挂点击：弹个空框是噪音。
              -->
              <el-table-column prop="value" :label="t('dataBank.colValue')" min-width="200">
                <template #default="{ row }">
                  <span v-if="row.value" class="db-cell-text db-cell-clickable"
                    :title="t('dataBank.cellClickExpand')" @click="openExpandValue(row)">{{ row.value }}</span>
                  <span v-else class="db-empty">—</span>
                </template>
              </el-table-column>
              <el-table-column :label="t('dataBank.colSource')" width="90">
                <template #default="{ row }">{{ sourceLabel(row.source) }}</template>
              </el-table-column>
              <!-- 变的"，所以与项目变量页同款给「更新时间」（formatTime + utcTitle）。 -->
              <el-table-column :label="t('dataBank.colUpdatedAt')" width="170">
                <template #default="{ row }">
                  <span v-if="row.updated_at" :title="utcTitle(row.updated_at)">{{ formatTime(row.updated_at) }}</span>
                  <span v-else class="db-empty">—</span>
                </template>
              </el-table-column>
              <!--
                备注列：同全局变量表 —— 点文字放大，
                空备注显示。接口变量也有备注（编辑弹窗里同一字段）。
              -->
              <el-table-column :label="t('dataBank.colNotes')" min-width="140" resizable>
                <template #default="{ row }">
                  <span v-if="row.description" class="db-cell-link"
                    :title="t('dataBank.cellClickExpand')"
                    @click="openExpandCell(row, 'description', row.description)">{{ row.description }}</span>
                  <span v-else class="db-empty">—</span>
                </template>
              </el-table-column>
              <el-table-column :label="t('dataBank.colActions')" width="110" fixed="right" align="center">
                <template #default="{ row }">
                  <div class="ai-ops">
                    <el-tooltip v-if="!readonly" :content="t('dataBank.edit')" placement="top">
                      <button type="button" class="ai-op" @click="openVarDialog(row)">
                        <el-icon :size="18"><edit /></el-icon>
                      </button>
                    </el-tooltip>
                    <el-tooltip v-if="!readonly" :content="t('dataBank.del')" placement="top">
                      <button type="button" class="ai-op is-danger" @click="onDeleteVar(row)">
                        <el-icon :size="18"><delete /></el-icon>
                      </button>
                    </el-tooltip>
                  </div>
                </template>
              </el-table-column>
              <template #empty>
                <div class="db-iface-empty">
                  {{ !ifaceApiFilter ? t('dataBank.emptyPickApi') : (ifaceKeyword ? t('dataBank.emptyNoMatch') : t('dataBank.emptyNoVars')) }}
                </div>
              </template>
              </el-table>
            </div>
            <!-- 接口变量分页器：与全局/操作列表同款，ifaceTotal 是筛选后总数。 -->
            <div class="db-pager">
              <el-pagination
                layout="prev, pager, next, sizes"
                :total="ifaceTotal"
                :page-size="ifacePageSize"
                :page-sizes="[20, 50, 100, 200]"
                :current-page="ifacePage"
                @current-change="onIfacePageChange"
                @size-change="onIfaceSizeChange"
              />
            </div>
          </el-tab-pane>
        </el-tabs>
      </el-tab-pane>
    </el-tabs>

    
    <!--
      操作编辑弹窗：独立组件，抽屉与前后置步骤行共用（见 BankOpDialog 头注）。
      常驻挂载、不用 v-if：v-if 会把已填一半的表单连同生成中的 AI 任务一起丢掉。
      不再传 lastRun —— 弹窗里变量行的求值样例改成**自动取自本弹窗
      自己的试运行结果**（preview 端点），「跨操作串味」这个隐患从根上没了。
    -->
    <bank-op-dialog
      v-model="opDialogVisible"
      :project-id="props.projectId"
      :readonly="readonly"
      :op="opDialogTarget"
      :api-id="props.apiId"
      :draft="opDialogDraft"
      @draft-consumed="onDraftConsumed"
      @saved="onOpSaved"
      @vars-written="onVarsWritten"
    />

    <!--
      值放大查看：复用 CodeExpandDialog。readonly —— 它是查看器不是编辑器，
      真要改走上面那个「编辑」弹窗（那里有校验）。
    -->
    <code-expand-dialog
      v-model="expandValueVisible"
      v-model:text="expandValueText"
      :title="expandValueTitle"
      :format="expandValueFormat"
      storage-key="simmock:db-var-value-wrap"
      readonly
    />

    <!-- 变量编辑对话框 -->
    <el-dialog v-model="varDialogVisible" :title="varForm.id ? t('dataBank.varDlgEdit') : t('dataBank.varDlgNew')" width="480px" append-to-body :close-on-click-modal="false">
      <el-form :model="varForm" label-width="80px" size="small">
        <el-form-item :label="t('dataBank.varNameLabel')" required>
          <el-input v-model="varForm.name" :placeholder="t('dataBank.varNamePH')" maxlength="100" />
        </el-form-item>
        <el-form-item :label="t('dataBank.varValueLabel')">
          <var-text-area
            :model-value="varForm.value ?? ''"
            :rows="3"
            :project-id="props.projectId"
            :api-id="varForm.scope === 'interface' ? (varForm.api_id || props.apiId || null) : (props.apiId ?? null)"
            scene="bank_var"
            @update:model-value="varForm.value = $event"
          />
        </el-form-item>
        <!-- 接口级变量必须选接口（后端硬校验：scope='interface' 不带 api_id → 400）。
             只在 scope='interface' 时出现 —— 全局变量弹窗里摆一个用不上的接口下拉，
             用户会以为"选了就是接口变量"。 -->
        <el-form-item v-if="varForm.scope === 'interface'" :label="t('dataBank.varApiLabel')" required>
          <el-select v-model="varForm.api_id" :placeholder="t('dataBank.pickApiPH')" filterable size="small" style="width: 100%">
            <el-option v-for="a in apiOptions" :key="a.id" :label="a.label" :value="a.id" />
          </el-select>
        </el-form-item>
        <el-form-item :label="t('dataBank.varNotesLabel')">
          <el-input v-model="varForm.description" type="textarea" :rows="2" maxlength="500" />
        </el-form-item>
      </el-form>
      <template #footer>
        <el-button size="small" @click="varDialogVisible = false" :icon="Close">{{ t('dataBank.cancel') }}</el-button>
        <el-button size="small" type="primary" :loading="saving" @click="onSaveVar" :icon="Check">{{ t('dataBank.save') }}</el-button>
      </template>
    </el-dialog>

    <batch-var-editor-dialog
      v-model:visible="batchVarVisible"
      :project-id="props.projectId"
      :scope="batchVarScope"
      :default-api-id="batchVarApiId"
      :api-options="apiOptions"
      @saved="onBatchVarsSaved"
    />
  </el-drawer>
</template>

<script setup lang="ts">
import { computed, nextTick, onMounted, onUnmounted, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import { useTableColumnResize } from '@/utils/useContainerNarrow'
import { useDrawerSize } from '@/composables/useDrawerSize'
import { ElMessage } from 'element-plus'
import { approveOperationRun } from '@/utils/bankWriteGuard'
import { confirmAction } from '@/utils/confirm'
import { Check, Close, Delete, Edit, Plus, Search, VideoPlay } from '@/components/icons'
import {
  PAGE_SIZE,
  createVariable,
  deleteOperation,
  deleteVariable,
  listOperations,
  listVariables,
  getBankUsage,
  getOperation,
  runOperation,
  updateVariable,
  type BankOperation,
  type BankUsage,
  type BankVariable,
  type OperationRunResult,
} from '@/api/bank'
import { listApis } from '@/api/apis'
import { formatTime, utcTitle } from '@/utils/datetime'
import { sourceLabel, sourceOptions } from '@/utils/varSource'
import { shortId } from '@/utils/shortId'
import BankOpDialog from './BankOpDialog.vue'
import BatchVarEditorDialog from './BatchVarEditorDialog.vue'
import CodeExpandDialog from '@/components/common/CodeExpandDialog.vue'
import VarTextArea from './VarTextArea.vue'
import { useAssistantOverlay } from '@/composables/useAssistantOverlay'
import {
  deletedResourceIds,
  lastResourceIdInPage, onAssistantApplied, shouldAutoOpenBankOp, shouldReloadBankOps,
  shouldRefreshBankApiOptions,
  shouldReloadBankVariables,
  type AssistantAppliedDetail,
} from '@/utils/assistantApplied'
import { useAssistantPageBridgeStore } from '@/stores/assistantPageBridge'
import { useAssistantHandoffStore, type BankOpHandoffPayload } from '@/stores/assistantHandoff.ts'
import { isBankOpHandoffStillCurrent, planBankOpHandoffConsume } from '@/utils/bankOpHandoffConsume.ts'
import BodyPreviewBox from '@/components/common/BodyPreviewBox.vue'
import { buildStepTestResult, type StepTestResult } from '@/utils/stepTestFormat'

const { t } = useI18n()

const props = defineProps<{
  visible: boolean
  projectId: string
  /** 只读（公开项目访客）：隐藏新建/编辑/删除/激活，测试连接与试运行照常用 */
  readonly?: boolean
  /**
   * 当前接口 id。
   *
   * **同一个 prop 服务抽屉里所有需要 api 上下文的地方**，不按挂载点写 if 分支
   * 抽屉今天有两个挂载点 —— ExampleEditor（接口页，
   * 传 `props.modelValue?.api_id`）与 WorkbenchView（全局入口，不传 → 降级）。
   * 「按挂载点分支」的做法会让同一份组件在两条路径上有两套行为，而其中一套
   * 永远没有测试盯着。
   *
   * 消费点：①「运行」按钮（试运行时把 api_id 透传给后端 → 写接口级变量）；
   * ② 下面挂的 BankOpDialog（写入按钮的落库层级与文案）；
   * ③ 接口变量 Tab 的默认筛选（打开即查当前接口的接口级变量）。
   */
  apiId?: string | null
}>()

const emit = defineEmits<{
  (e: 'update:visible', v: boolean): void
  /** 任何资产变更后通知父级（例：前置步骤下拉需要刷新） */
  (e: 'changed'): void
}>()

useAssistantOverlay(() => props.visible, 'data-bank')

const activeTab = ref('operations')
/**
 * 抽屉宽度：桌面 64%，窄屏（<900px）95%。
 * 从写死 size="64%" 改为 useDrawerSize —— 64% 在 390px 视口下
 * 只有 250px，而这是全仓最宽的抽屉（三个 Tab + 两张表 + 分页），
 * 250px 下完全不可用。
 * ⚠️ 下面 tabsRef 的注释写着"宽度随抽屉（size=64%）变"，那句已过时：
 * 桌面仍是 64%，但窄屏不再是 64% —— 列宽拖拽的收缩逻辑靠
 * useContainerNarrow 感知真实容器宽，不受影响。
 */
const drawerSize = useDrawerSize('64%', '95%')
/** 抽屉内容容器：宽度随抽屉宽变，列宽拖拽后要能重新收缩 */
const tabsRef = ref<HTMLElement>()
const tableRef = ref<any>(null)
useTableColumnResize(tabsRef, tableRef)
const operations = ref<BankOperation[]>([])
const variables = ref<BankVariable[]>([])
const saving = ref(false)
const testingId = ref<string | null>(null)
const runningId = ref<string | null>(null)
/**
 * 引用计数（操作被哪些模板引用 / 变量被引用次数）。**必须在 reload 之前声明**
 * reload 读 usage.value，const 晚声明会 TDZ（目前无同步路径才没炸，属潜在雷）。
 */
const usage = ref<BankUsage | null>(null)
function varUseCount(name: string): number {
  return usage.value?.variables.find((v) => v.name === name)?.used_by_count || 0
}

// 查询栏 + 服务端分页----
// 操作：筛选与分页都在**服务端**（list_operations 的 page/page_size/keyword/op_type）。
// ⚠️ 不要改回前端筛：服务端分页后前端手里只有当前这一页，筛它等于「只在第 1 页里
//    搜」，而分页器上的 total 还是未筛前的数 —— 用户搜一个确实存在的操作却看到空
//    列表，正是后端 docstring 明文禁止的形态。四字段 OR 的转义也在服务端（like.py）。
// 查询是**显式**的：改输入框不自动发请求，点「查询」才发并回第 1 页（与五页
// .mp-query 口径一致）。回车等同于「查询」（输入框里敲完按回车是肌肉记忆）。
const opKeyword = ref('')
const opTypeFilter = ref<'db_query' | 'http_request' | ''>('')
/** 服务端分页：page 从 1 起；opTotal 是**筛选后**总数，驱动分页器（不是 items.length） */
const opPage = ref(1)
const opPageSize = ref(PAGE_SIZE)
const opTotal = ref(0)
function onQueryOps() {
  opPage.value = 1
  void reload()
}
/**
 * 只拉操作列表（翻页 / 切页长走这条）。
 *
 * ⚠️ 刻意**不发** `getBankUsage`：那个端点要扫全项目 Api + ApiExample + 逐条正则扫
 * response_body + 全量 BankOperation/BankVariable（见后端 bank_usage），耗时随模板数
 * 线性增长。翻页是纯"看下一页"的动作，为它跑一遍全项目扫描是浪费 ——
 * 实测：连续点 2、3、4 页，每页都多背一个最重的请求。
 * bank-usage 的语义是"引用看板"，该在**数据可能变了**的时候刷新（开抽屉 / 建 / 删 /
 * 写入变量），那几条路仍走 reload()。
 */
let opsListSeq = 0
async function reloadOpsOnly() {
  // 任何手动刷新/查询/翻页都先清掉旧高亮（notes §3「刷新清高亮」；P3-4）。
  // flushAppliedBatch 在 await reload() 之后会重新设置新高亮，不受影响。
  clearOpHighlight()
  // ⚠️ 独立 opsListSeq 只守操作列表翻页/刷新，不碰 opSeq（避免顶掉 reload() 的 bank-usage）。
  const listSeq = ++opsListSeq
  try {
    let target = opPage.value
    let r = await listOperations(props.projectId, {
      page: target,
      pageSize: opPageSize.value,
      keyword: opKeyword.value.trim() || undefined,
      opType: opTypeFilter.value || undefined,
    })
    if (listSeq !== opsListSeq) return
    if (r.data.items.length === 0 && target > 1) {
      target -= 1
      r = await listOperations(props.projectId, {
        page: target,
        pageSize: opPageSize.value,
        keyword: opKeyword.value.trim() || undefined,
        opType: opTypeFilter.value || undefined,
      })
      if (listSeq !== opsListSeq) return
    }
    operations.value = r.data.items
    opTotal.value = r.data.total
    opPage.value = Math.min(target, Math.max(1, Math.ceil(r.data.total / opPageSize.value)))
  } catch { /* 主列表失败已由 axios 拦截器提示 */ }
}
function onOpPageChange(p: number) {
  opPage.value = p
  void reloadOpsOnly()
}
function onOpSizeChange(size: number) {
  opPageSize.value = size
  opPage.value = 1
  void reloadOpsOnly()
}

// 变量：全局 / 接口 两个子列表
const varSubTab = ref('global')
// 全局变量筛选：走后端（keyword/source 进 where）。⚠️ 不能前端筛 —— 服务端分页下
// 前端只拿到**当前这一页**，前端 includes 会让「搜一个确实存在、却排在第 20 条之后
// 的变量」显示空列表，正是后端 docstring 明文禁止的形态。
const varKeyword = ref('')
const varSourceFilter = ref('')
/** 服务端分页：与操作列表同口径（显式查询，见 onQueryVars） */
const varPage = ref(1)
const varPageSize = ref(PAGE_SIZE)
/** 筛选后总数，驱动分页器 */
const varTotal = ref(0)
function onQueryVars() {
  varPage.value = 1
  void loadVariables()
}
function onVarPageChange(p: number) {
  varPage.value = p
  void loadVariables()
}
function onVarSizeChange(size: number) {
  varPageSize.value = size
  varPage.value = 1
  void loadVariables()
}
// 「手动 / 自动写入」两项、空库也有。前端 distinct 在项目没有回写变量时下拉只剩
// 「手动」，筛选失效——与 backend list_variable_sources、ProjectVarsView 同源。
const varSourceOptions = sourceOptions()
// 变量列表加载（自带代际号防竞态：reload 与翻页/切页长会并发触发，先发后至丢弃旧响应）。
let varSeq = 0
async function loadVariables() {
  const seq = ++varSeq
  try {
    const vars = await listVariables(props.projectId, {
      page: varPage.value,
      pageSize: varPageSize.value,
      keyword: varKeyword.value.trim() || undefined,
      source: varSourceFilter.value || undefined,
    })
    if (seq === varSeq) {
      variables.value = vars.data.items
      varTotal.value = vars.data.total
      // 末页夹逼：删完最后一条后 total 变 0 → 页码回 1。
      // ⚠️ 这里**不**做"空页退一页再拉"：loadVariables 的调用方（翻页/查询）传的就是
      //    用户刚点的页码，那时数据不会凭空变少；真会变少的是 reload() 那条路，而它
      //    由调用方先退一页再进来（见 onDeleteVar）。
      varPage.value = Math.min(varPage.value, Math.max(1, Math.ceil(vars.data.total / varPageSize.value)))
    }
  } catch { /* 拦截器已提示 */ }
}
// 二轮：原来这里是 watch([varKeyword, varSourceFilter]) + 300ms 防抖
// 自动查询。改成显式查询后整段删除 —— 「改字不发请求」正是现在的预期（点「查询」
// 或回车才发），留着 watch 会把显式查询变回自动查询，用户又搞不清列表对应哪组条件。

// 接口变量----
// 与全局变量**同一个端点**：listVariables({ scope: 'interface', apiId })。
// 三条筛选全进后端（见模板注释），所以这里照全局变量的口径：显式查询 + 服务端分页。
const ifaceKeyword = ref('')
// ⚠️ 类型里必须有 undefined：el-select 的 clearable 清空时 emit 的是 **undefined**
//    （EP 的 DEFAULT_VALUE_ON_CLEAR，不是空串），只按 '' 判会让"清空接口"走进
//    「带 scope=interface 但不带 api_id」的请求 → 后端 400。
// 初值取传入的接口上下文：从接口页打开抽屉时挂载点已经
// 带着当前接口（ExampleEditor 传 `modelValue.api_id`），接口变量 Tab 的
// 「默认查询」就是它 —— 不预置的话用户切到本 Tab 看到的是空列表 + "先选接口"，
// 明明当前就在某个接口的上下文里。工作台全局入口不传 apiId → 仍为 ''（必须手选）。
const ifaceApiFilter = ref<string | undefined>(props.apiId ?? '')
const ifacePage = ref(1)
const ifacePageSize = ref(PAGE_SIZE)
/** 筛选后总数，驱动分页器（与 varTotal/opTotal 同口径） */
const ifaceTotal = ref(0)
/** 当前页的接口变量（行的形状就是 BankVariable，它本就有 api_id/api_name）。 */
const interfaceVars = ref<BankVariable[]>([])
/** 接口下拉数据源：项目下的接口列表（既有端点 listApis，不新开接口）。 */
const apiOptions = ref<{ id: string; label: string }[]>([])
function apiLabel(a: { name?: string | null; method: string; path: string }) {
  // 与后端 `_api_label_of` / bank_usage 同口径（name or path），再带上方法
  // 消歧义（同名不同方法的两个接口在下拉里必须分得出来）。
  return a.name ? `${a.name}（${a.method} ${a.path}）` : `${a.method} ${a.path}`
}
function onQueryIfaceVars() {
  ifacePage.value = 1
  void loadInterfaceVars()
}
function onIfacePageChange(p: number) {
  ifacePage.value = p
  void loadInterfaceVars()
}
function onIfaceSizeChange(size: number) {
  ifacePageSize.value = size
  ifacePage.value = 1
  void loadInterfaceVars()
}
// 代际号：切接口/翻页/查询会并发触发，先发后至会把新接口的列表覆盖成旧接口的
// （与 loadVariables 的 varSeq、reload 的 opSeq 同款）。
let ifaceSeq = 0
async function loadInterfaceVars() {
  const apiId = ifaceApiFilter.value
  if (!apiId) {
    // 未选接口：不发请求（后端对 scope=interface 不带 api_id 是 400，
    ifaceSeq++
    interfaceVars.value = []
    ifaceTotal.value = 0
    return
  }
  const seq = ++ifaceSeq
  try {
    const r = await listVariables(props.projectId, {
      page: ifacePage.value,
      pageSize: ifacePageSize.value,
      keyword: ifaceKeyword.value.trim() || undefined,
      scope: 'interface',
      apiId,
    })
    if (seq === ifaceSeq) {
      interfaceVars.value = r.data.items ?? []
      ifaceTotal.value = r.data.total
      // 末页夹逼：删完最后一条后 total 变 0 → 页码回 1（与 loadVariables 同款）
      ifacePage.value = Math.min(ifacePage.value, Math.max(1, Math.ceil(r.data.total / ifacePageSize.value)))
    }
  } catch { /* 拦截器已提示 */ }
}
// 操作列表 + 引用看板的代际号（reload 可被 onOpen/onOpSaved/onSaveVar/onDeleteVar/
// onVarsWritten 多处触发，先发后至会让旧响应覆盖新响应——删完立刻新建，删除的 reload
// 回来会把已删的行复活）。每次取号、赋值前比对，只认最新一次。变量列表的竞态由
// loadVariables 内的 varSeq 各自负责。
let opSeq = 0
async function reload() {
  const seq = ++opSeq
  // ⚠️ 来源下拉不再请求后端：选项是固定枚举，见 varSourceOptions 注释。
  // 接口下拉的数据源同样是"次要数据"：拉失败只是下拉空着，不挡列表。
  // 一次拉全量：后端默认 20/页，接口多的项目会被截断，而下拉里少一个接口就意味着
  // 那个接口下的变量**在界面上永远看不见**（本 Tab 的入口就是先选接口）。
  // 传 page_size 上界 200（与分页器档位、后端 le=200 一致）。
  listApis(props.projectId, 200)
    .then((r) => {
      if (seq !== opSeq) return
      apiOptions.value = (r.data.items ?? []).map((a) => ({ id: a.id, label: apiLabel(a) }))
    })
    .catch(() => { /* 下拉留空，不弹错打扰 */ })
  // 接口变量列表也**纳入 await**：原先它是 fire-and-forget，
  // 于是 `await reload()` 返回时 `ifaceTotal` 还是上一次的旧值 —— 调用方（onSaveVar
  // 要按总数跳末页）读到的是过期数字。loadInterfaceVars 用自己的 ifaceSeq，与这里的
  // opSeq 无关，纳入 await 不影响代际号语义。
  const ifaceP = loadInterfaceVars()
  // 操作与变量两个列表并行拉；reloadOpsOnly 内部自带空页退页逻辑（见那边的注释），
  // 且**不自己取代际号** —— 否则会把本函数持有的 seq 顶过期，后面 bank-usage 的
  // `seq === opSeq` 就永远不成立，那处会静默不刷新。
  const opsP = reloadOpsOnly()
  const varsP = loadVariables()
  await Promise.all([opsP, varsP, ifaceP])
  try {
    const u = await getBankUsage(props.projectId)
    if (seq === opSeq) usage.value = u.data
  } catch { /* 看板失败不挡主列表 */ }
}
function onOpen() {
  reload().catch(() => {/* axios 拦截器已提示 */})
  // 抽屉可能在 handoff 写入后才挂载（WorkbenchView 的 v-if）：open 事件与挂载
  // 都要接一次待消费草稿；busy 门保证重复调用不会开两次弹窗。
  void consumePendingHandoff()
}

// AI 写操作完成后：刷新列表 / 高亮新记录 / 定位打开----
// TaskStepCard 对每个可见的 bank_op 完成步骤逐条广播。同一轮同步广播用
// queueMicrotask 合并成一批：每批只 await reload() 一次，避免批量 N 条打
// N 次列表/引用看板请求。多实例（WorkbenchView 与 ExampleEditor 各挂一个
// 抽屉）只有 visible 且项目匹配的实例处理，隐藏实例零处理。
const pageBridge = useAssistantPageBridgeStore()
const highlightOpId = ref<string | null>(null)
let highlightTimer: ReturnType<typeof setTimeout> | null = null
let appliedQueue: AssistantAppliedDetail[] = []
let appliedFlushScheduled = false
/* 关窗/切项目/卸载/新批次都会 ++：await 回来的旧响应不得再改状态或弹窗。各通道独立计数。 */
let appliedEpoch = 0
let varsEpoch = 0
let apiOptionsEpoch = 0
let stopAssistantApplied: (() => void) | null = null

function clearOpHighlight(): void {
  if (highlightTimer != null) {
    clearTimeout(highlightTimer)
    highlightTimer = null
  }
  highlightOpId.value = null
}

/** 关抽屉 / 切项目 / 卸载：清高亮、timer、待处理队列并作废各通道在途批次。 */
function resetAppliedState(): void {
  appliedEpoch += 1
  varsEpoch += 1
  apiOptionsEpoch += 1
  appliedQueue = []
  appliedFlushScheduled = false
  varsReloadScheduled = false
  apiOptionsReloadScheduled = false
  apiOptionsReloadIfaceVars = false
  clearOpHighlight()
}

/**
 * 变量事件合并成一次刷新：同一批 create/update 多个变量只拉一次。
 * 只重拉两个变量列表，不切页签、不高亮、不打开弹窗（那是操作事件的语义）。
 *
 * ⚠️ loadVariables/loadInterfaceVars 在「页码被夹到末页以内」时只改页码、
 * 不回拉；AI 删掉末页最后一条后会出现「表格空但 total>0」。这里补一次
 * 重拉，每次 await 后复检独立 varsEpoch 与上下文。
 */
async function reloadVariablesAfterAssistant(projectId: string, epoch: number): Promise<void> {
  await loadVariables()
  if (epoch !== varsEpoch || !props.visible || props.projectId !== projectId) return
  if (variables.value.length === 0 && varTotal.value > 0) {
    await loadVariables()
    if (epoch !== varsEpoch || !props.visible || props.projectId !== projectId) return
  }
  await loadInterfaceVars()
  if (epoch !== varsEpoch || !props.visible || props.projectId !== projectId) return
  if (ifaceApiFilter.value && interfaceVars.value.length === 0 && ifaceTotal.value > 0) {
    await loadInterfaceVars()
  }
}

let varsReloadScheduled = false
function scheduleVarsReload(): void {
  if (varsReloadScheduled) return
  varsReloadScheduled = true
  const epoch = varsEpoch
  const pid = props.projectId
  queueMicrotask(() => {
    varsReloadScheduled = false
    // 卸载/关窗/切项目都会作废 varsEpoch：卸载后 props.visible 不会再变 false，
    // 只查 visible 会让微任务继续发两次请求。
    if (epoch !== varsEpoch || !props.visible || props.projectId !== pid) return
    const runEpoch = ++varsEpoch
    void reloadVariablesAfterAssistant(pid, runEpoch)
  })
}

let apiOptionsReloadScheduled = false
let apiOptionsReloadIfaceVars = false
function scheduleBankApiOptionsReload(detail: AssistantAppliedDetail): void {
  if (detail.action === 'delete') {
    apiOptionsReloadIfaceVars = true
    if (detail.resource_kind === 'api' && typeof ifaceApiFilter.value === 'string' && ifaceApiFilter.value !== '') {
      if (deletedResourceIds(detail).includes(ifaceApiFilter.value)) {
        ifaceApiFilter.value = ''
      }
    }
  }
  if (apiOptionsReloadScheduled) return
  apiOptionsReloadScheduled = true
  const epoch = apiOptionsEpoch
  const pid = props.projectId
  queueMicrotask(() => {
    const needIfaceVars = apiOptionsReloadIfaceVars
    apiOptionsReloadScheduled = false
    apiOptionsReloadIfaceVars = false
    if (epoch !== apiOptionsEpoch || !props.visible || props.projectId !== pid) return
    const runEpoch = ++apiOptionsEpoch
    void reloadBankApiOptionsAfterAssistant(pid, runEpoch, needIfaceVars)
  })
}

async function reloadBankApiOptionsAfterAssistant(
  projectId: string,
  epoch: number,
  needIfaceVars: boolean,
): Promise<void> {
  try {
    const r = await listApis(projectId, 200)
    if (epoch !== apiOptionsEpoch || !props.visible || props.projectId !== projectId) return
    apiOptions.value = (r.data.items ?? []).map((a) => ({ id: a.id, label: apiLabel(a) }))
    if (
      needIfaceVars
      && typeof ifaceApiFilter.value === 'string'
      && ifaceApiFilter.value !== ''
      && r.data.total <= (r.data.items ?? []).length
      && !apiOptions.value.some((a) => a.id === ifaceApiFilter.value)
    ) {
      ifaceApiFilter.value = ''
    }
  } catch {
    /* 下拉刷新失败不打断当前列表 */
  }
  if (!needIfaceVars) return
  if (epoch !== apiOptionsEpoch || !props.visible || props.projectId !== projectId) return
  await loadInterfaceVars()
  if (
    epoch === apiOptionsEpoch
    && props.visible
    && props.projectId === projectId
    && ifaceApiFilter.value
    && interfaceVars.value.length === 0
    && ifaceTotal.value > 0
  ) {
    await loadInterfaceVars()
  }
}

function handleAssistantApplied(detail: AssistantAppliedDetail): void {
  // 变量与操作是两条独立链路：变量不得复用操作的切页/高亮/自动打开。
  if (shouldReloadBankVariables(detail, props.projectId)) {
    if (props.visible) scheduleVarsReload()
    return
  }
  if (shouldRefreshBankApiOptions(detail, props.projectId)) {
    if (props.visible) scheduleBankApiOptionsReload(detail)
    return
  }
  // 先过项目/类别/动作过滤，再判可见：隐藏实例不得抢走可见实例的事件。
  if (!shouldReloadBankOps(detail, props.projectId)) return
  if (!props.visible) return
  appliedQueue.push(detail)
  if (appliedFlushScheduled) return
  appliedFlushScheduled = true
  queueMicrotask(() => { void flushAppliedBatch() })
}

async function flushAppliedBatch(): Promise<void> {
  appliedFlushScheduled = false
  if (appliedQueue.length === 0) return
  const batch = appliedQueue.splice(0)
  if (!props.visible) return
  const projectId = props.projectId
  const epoch = ++appliedEpoch
  // 纯 delete 批次不切页：用户可能正在变量页看别的数据，列表 reload 已足够
  // 移除被删行；create/update 才需要把焦点带到操作列表（高亮/自动打开）。
  if (batch.some((item) => item.action !== 'delete')) activeTab.value = 'operations'
  await reload()
  // reload 期间可能关窗/切项目/又来了新批次：旧批次不得再动 UI。
  if (epoch !== appliedEpoch || !props.visible || props.projectId !== projectId) return
  const ids = batch
    .map((item) => item.resource_id)
    .filter((id): id is string => typeof id === 'string' && id.length > 0)
  // P2-1：先求「命中当前页」的集合，再取其中最后一条。不能只看最后一条
  // 事件——批量里 update（在当前页）后面跟一个 create（不在当前页）时，
  // 前者会被漏掉高亮。
  const hitId = lastResourceIdInPage(ids, operations.value.map((op) => op.id))
  if (hitId != null) {
    // 命中当前页：只高亮 3s，不自动打开（用户可能正看着列表）。
    highlightOpId.value = hitId
    if (highlightTimer != null) clearTimeout(highlightTimer)
    highlightTimer = setTimeout(() => {
      highlightOpId.value = null
      highlightTimer = null
    }, 3000)
    return
  }
  // 当前页无命中（被筛选/分页挡掉）：仅单条 create 才 getOperation 取完整
  // 行后打开编辑弹窗；update / 批量 / 只读 / dirty 一律不打开。
  if (batch.length !== 1) return
  const detail = batch[0]
  if (!shouldAutoOpenBankOp(detail, {
    projectId,
    visible: props.visible,
    readonly: !!props.readonly,
    dirty: pageBridge.hasDirtyOverlay(),
    inCurrentPage: false,
    batchSize: batch.length,
  })) return
  await openAppliedBankOp(detail.resource_id as string, projectId, epoch)
}

async function openAppliedBankOp(id: string, projectId: string, epoch: number): Promise<void> {
  try {
    const { data } = await getOperation(projectId, id)
    if (epoch !== appliedEpoch || !props.visible || props.projectId !== projectId) return
    openOpDialog(data)
  } catch {
    if (epoch !== appliedEpoch || !props.visible || props.projectId !== projectId) return
    ElMessage.error(t('dataBank.handoffOpUnavailable'))
  }
}

/** el-table 行类：刷新后命中的那条高亮 3s（样式在非 scoped `.db-drawer` 块）。 */
function opRowClassName({ row }: { row: BankOperation }): string {
  return highlightOpId.value != null && row.id === highlightOpId.value ? 'db-row-highlight' : ''
}

// 组件用 v-if 挂载时抽屉已处于打开态，open 事件不会触发——挂载即加载
onMounted(() => {
  onOpen()
  stopAssistantApplied = onAssistantApplied(handleAssistantApplied)
})
onUnmounted(() => {
  stopAssistantApplied?.()
  stopAssistantApplied = null
  resetAppliedState()
})

// ---- 操作 ----
const opDialogVisible = ref(false)
/** 弹窗要编辑的行；null = 新建（新建/编辑走同一个弹窗，靠它区分标题与提交） */
const opDialogTarget = ref<BankOperation | null>(null)

// 统一 AI 助手入口：消费一次性 handoff----
const handoff = useAssistantHandoffStore()
/**
 * 交给 BankOpDialog 的一次性草稿。
 *
 * 不能直接把 `handoff.pending` 绑给弹窗：弹窗消费完只会 emit `draft-consumed`，
 * 不能回写 store；父级收到后再清本地 prop 与 store，才能保证「只消费一次」。
 */
const opDialogDraft = ref<BankOpHandoffPayload | null>(null)
/**
 * 消费进行中：正在 `getOperation`，或 draft 已交给弹窗但尚未收到
 * `draft-consumed`（含覆盖确认框未决）。串行化门，见
 * `utils/bankOpHandoffConsume.ts` 的注释与 review G2。
 */
const handoffBusy = ref(false)
/** 抽屉关闭 / 切项目后作废迟到的 `getOperation` 响应。 */
let handoffEpoch = 0
/** 内部「关→开」切换目标时置位：关闭 watcher 不把它当用户取消。 */
let reopeningForDraft = false

/**
 * 打开操作弹窗（编辑行或新建）。
 *
 * `draft` 是 AI 卡片的一次性草稿：只在 handoff 消费路径传入。
 * 弹窗已打开时**必须关→开**：BankOpDialog 只在 `modelValue` 变化时重拉详情/
 * 重置表单，仅换 `props.op` 会让新草稿落在上一条操作的表单上（跨操作串味）。
 */
function openOpDialog(row?: BankOperation, draft?: BankOpHandoffPayload | null) {
  if (props.readonly) return
  opDialogTarget.value = row || null
  opDialogDraft.value = draft ?? null
  if (opDialogVisible.value) {
    reopeningForDraft = true
    opDialogVisible.value = false
    void nextTick(() => {
      reopeningForDraft = false
      opDialogVisible.value = true
    })
    return
  }
  opDialogVisible.value = true
}

/**
 * 弹窗消费完 draft（含用户取消覆盖确认）：释放串行化门。
 *
 * 先清本地 prop，避免关闭再打开时 BankOpDialog 把同一份 draft 再消费一遍；
 * 再检查排队中的下一份 handoff（确认框未决期间到达的新 draft 一直留在 store）。
 */
function onDraftConsumed() {
  opDialogDraft.value = null
  handoffBusy.value = false
  if (handoff.pending) queueMicrotask(() => { void consumePendingHandoff() })
}

/**
 * 消费 store 里的一次性 handoff（仅限本项目）。
 *
 * 成功路径（brief Interfaces）：切到「操作」Tab → 有 `operation_id` 先用
 * `getOperation` 取完整行（列表行是掩码值，不能直接回填）→ `openOpDialog(row, draft)`
 * → 从 store 清掉（一次性内存跳转）。
 *
 * 失败面：`getOperation` 403/404 → `ElMessage.error` + 清 handoff + 不打开弹窗；
 * 抽屉不碰会话记录，卡片原样保留。
 *
 * 串行化：busy 期间新 handoff 一律不消费、不替换 prop。
 * 确认框未决时替换 prop 会让两份 draft 并发消费，旧确认结果把新草稿 SQL 写回。
 */
async function consumePendingHandoff() {
  const decision = planBankOpHandoffConsume({
    visible: props.visible,
    drawerProjectId: props.projectId,
    readonly: !!props.readonly,
    busy: handoffBusy.value,
    pending: handoff.pending,
  })
  if (decision.action !== 'consume') return

  const draft = decision.draft
  const epoch = ++handoffEpoch
  handoffBusy.value = true
  /** 只有真正把 draft 交给弹窗才把 busy 的所有权转给 draft-consumed / 关闭事件。 */
  let committed = false
  try {
    let row: BankOperation | undefined
    if (draft.operation_id != null) {
      try {
        const { data } = await getOperation(props.projectId, draft.operation_id)
        if (epoch !== handoffEpoch || !stillCurrent(draft)) return
        row = data
      } catch {
        if (epoch !== handoffEpoch || !stillCurrent(draft)) return
        // 403/404（或网络失败）：目标操作打不开，明确提示并丢弃这次 handoff。
        ElMessage.error(t('dataBank.handoffOpUnavailable'))
        handoff.clearBankOpDraft()
        return
      }
    }
    // await 期间可能来了更新的 handoff：不消费旧的，也不误清新的一份。
    // 只读态也可能在 await 期间确定下来（WorkbenchView 的成员列表晚到）：
    // 不能先清 store 再发现弹窗打不开，否则 handoff 会静默丢失。
    if (epoch !== handoffEpoch || !stillCurrent(draft) || props.readonly) return
    handoff.consumeBankOpDraft()
    activeTab.value = 'operations'
    committed = true
    openOpDialog(row, draft)
  } finally {
    if (!committed) {
      handoffBusy.value = false
      // 等 getOperation 期间 pending 被替换成新的一份 → 接着消费最新的；
      // 但若只是用户关窗/切项目导致失效，同一份 pending 留着，等下次打开再处理。
      const latest = handoff.pending
      if (latest && latest !== draft) queueMicrotask(() => { void consumePendingHandoff() })
    }
  }
}

/** `getOperation` 返回后复核：抽屉仍可见、项目未切、pending 仍是这一份。 */
function stillCurrent(draft: BankOpHandoffPayload): boolean {
  return isBankOpHandoffStillCurrent({
    pending: handoff.pending,
    draft,
    visible: props.visible,
    drawerProjectId: props.projectId,
  })
}

watch(() => props.visible, (visible) => {
  if (visible) {
    void consumePendingHandoff()
    return
  }
  // 抽屉关闭：一次性草稿未消费就关闭 = 丢弃；迟到的 getOperation 不得再开弹窗。
  handoffEpoch += 1
  opDialogDraft.value = null
  handoffBusy.value = false
  opDialogVisible.value = false
  // 关抽屉同时清高亮/timer/待处理队列，并作废在途刷新批次。
  resetAppliedState()
})

watch(() => props.projectId, () => {
  // 切项目：上一项目的行/草稿绝不能留在弹窗里（保存会写到新项目名下）。
  handoffEpoch += 1
  opDialogDraft.value = null
  handoffBusy.value = false
  opDialogVisible.value = false
  // 上一项目的高亮/队列/在途批次不得跨项目生效。
  resetAppliedState()
  if (handoff.pending) queueMicrotask(() => { void consumePendingHandoff() })
})

watch(opDialogVisible, (open) => {
  if (open || reopeningForDraft) return
  // 用户关闭弹窗：未消费的 draft 随关闭丢弃（与「草稿行未保存即关闭」同口径）。
  handoffEpoch += 1
  opDialogDraft.value = null
  handoffBusy.value = false
})

watch(() => props.readonly, (readonly) => {
  // WorkbenchView 挂载时成员列表还没回来，canEditProject 可能是 false：
  // 此时 handoff 必须留在 store，权限确认可编辑后补一次消费。
  if (!readonly) void consumePendingHandoff()
})

// 新 handoff 到达（同项目）：抽屉已可见时无需父级再开一次。
watch(() => handoff.pending, () => { void consumePendingHandoff() })

/** 保存成功后由弹窗抛出：刷新列表并通知父级（步骤下拉要跟着变） */
function onOpSaved() {
  reload().catch(() => {/* 拦截器已提示 */})
  emit('changed')
}

/** BankOpDialog「写入变量」（无接口上下文时渲染成「写入全局」）成功后触发（仅在实际有写入时）：刷新列表，
 *  让用户切到「变量」Tab 立刻看到新写入的变量 + 更新引用计数/来源选项，不必关抽屉重开。
 *  ⚠️ 先清筛选再 reload：刚写入的变量来源是「自动写入」、名字也未必匹配当前关键字，
 *     带着旧筛选 reload 会把它筛掉，用户切过去什么也看不到→以为没写进去（与本函数意图矛盾）。 */
function onVarsWritten() {
  varKeyword.value = ''
  varSourceFilter.value = ''
  // 清筛选后回第 1 页：新写入的变量按 id 排在最后，留在第 3 页照样看不到它。
  varPage.value = 1
  reload().catch(() => {/* 拦截器已提示 */})
}

async function onDeleteOp(row: BankOperation) {
  if (props.readonly) return
  if (!(await confirmAction(t('dataBank.deleteOpConfirm', { name: row.name }), t('dataBank.deleteConfirmTitle')))) return
  await deleteOperation(props.projectId, row.id)
  ElMessage.success(t('dataBank.deleted'))
  // 删的是当前页最后一条 → 先退一页再 reload，否则这一页已经不存在了
  // 另有一道在 reload 里：拿到空页就退一页再拉一次（见 reload 的注释）。
  if (operations.value.length <= 1 && opPage.value > 1) opPage.value -= 1
  await reload()
  emit('changed')
}

const runResultVisible = ref(false)
const runResult = ref<OperationRunResult | null>(null)
/** 展示用视图模型：kind/status/body/truncated 由 stepTestFormat 统一判定
 *  （与前后置步骤的步骤预览同一条代码路径，响应体分形逻辑不允许两处各写一遍） */
const runResultView = ref<StepTestResult | null>(null)

/** 试运行前先过统一入口：参数化操作采集 ctx → 写操作再过红框闸门 */
// 采集 ctx 与红框闸门都抽到 utils/bankWriteGuard，与前后置步骤的
// 「试运行这一步」共用同一份实现（破坏性路径不允许两处各写一遍）


async function onRunOp(row: BankOperation) {
  const approval = await approveOperationRun(props.projectId, row, props.apiId ?? undefined)
  if (!approval) return
  runningId.value = row.id
  const t0 = performance.now()
  try {
    const { data } = await runOperation(props.projectId, row.id, {
      request_ctx: approval.requestCtx,
      // api_id 透传（4 路径矩阵第 3 行）：抽屉由接口页打开时这里带值 → 后端写
      // 接口级变量；由 WorkbenchView 打开时不带 → 降级预览。**不勾
      // write_project_vars**：这条路径只想看结果，不该动项目级共享变量。
      api_id: props.apiId ?? undefined,
    })
    const ms = Math.round(performance.now() - t0)
    runResult.value = data
    runResultView.value = buildStepTestResult(row, -1, ms, data)
    runResultVisible.value = true
  } finally {
    runningId.value = null
  }
}

// ---- 变量 ----
const varDialogVisible = ref(false)
const varForm = ref<Partial<BankVariable> & { id?: string }>({})
const batchVarVisible = ref(false)
const batchVarScope = ref<'global' | 'interface'>('global')
const batchVarApiId = ref<string | null>(null)

function openVarDialog(row?: BankVariable) {
  if (row) {
    varForm.value = {
      id: row.id, name: row.name, value: row.value, description: row.description,
      scope: row.scope, api_id: row.api_id,
    }
    varDialogVisible.value = true
  } else {
    batchVarScope.value = 'global'
    batchVarApiId.value = null
    batchVarVisible.value = true
  }
}

function openIfaceVarDialog() {
  if (props.readonly) return
  batchVarScope.value = 'interface'
  batchVarApiId.value = ifaceApiFilter.value || props.apiId || null
  batchVarVisible.value = true
}

async function onBatchVarsSaved(_created: BankVariable[], apiId: string | null) {
  varKeyword.value = ''
  varSourceFilter.value = ''
  ifaceKeyword.value = ''
  if (apiId) ifaceApiFilter.value = apiId
  await reload()
  if (apiId) {
    const last = Math.max(1, Math.ceil(ifaceTotal.value / ifacePageSize.value))
    if (ifacePage.value !== last) {
      ifacePage.value = last
      await loadInterfaceVars()
    }
  } else {
    const last = Math.max(1, Math.ceil(varTotal.value / varPageSize.value))
    if (varPage.value !== last) {
      varPage.value = last
      await loadVariables()
    }
  }
  emit('changed')
}

async function onSaveVar() {
  if (props.readonly) return
  const f = varForm.value
  // 接口级变量没选接口 → 后端 400。这里先拦，报错文案是用户能懂的那句。
  if (f.scope === 'interface' && !f.api_id) {
    ElMessage.warning(t('dataBank.ifaceVarNeedsApi'))
    return
  }
  saving.value = true
  try {
    // 先取出 id 再判：直接用 `!f.id` 分支会让 TS 丢掉 `f.id` 的非空收窄
    // （vue-tsc 报 TS2345），而这个 id 要当 number 传给 updateVariable。
    const existingId = f.id
    if (existingId) await updateVariable(props.projectId, existingId, f as Partial<BankVariable>)
    else await createVariable(props.projectId, f as Partial<BankVariable>)
    const isCreate = !existingId
    ElMessage.success(t('dataBank.varSaved'))
    varDialogVisible.value = false
    // 接口 Tab 只清关键词、**不动接口筛选** —— 接口是这一屏的上下文（用户在"某接口
    // 的列表"上操作），把它清掉会让刚保存的变量连同整个列表一起消失。
    varKeyword.value = ''
    varSourceFilter.value = ''
    ifaceKeyword.value = ''
    // 页码策略：
    //
    // 原注释写的是"回第 1 页：新变量按 id 排在最后，留在后面的页照样看不到它"
    // —— **理由与动作正好相反**：那句话本身就在说"回第 1 页没用"。列表按 id
    // **升序**，新建的变量排在最末，回第 1 页恰恰是**看不到它**的那一页。
    // 用户最初的反馈"接口变量展示不出来"，有一半就是这个：建完看不见，以为没存上。
    //
    // **新建 → reload 回来后按新 total 算末页，显式再拉一次。**
    //
    //    真机打回**，两个原因：
    //    ① 哨兵取 `Number.MAX_SAFE_INTEGER`，而后端 `page` 是 `le=MAX_PAGE`
    //       （1e6）→ **422**；这里的 catch 是静默的，于是每次保存变量都弹一条
    //       "参数不能大于：page（1000000）"的错误 toast。
    //    ② 更根本：**夹逼发生在取完数据之后，不会重拉**。页码被改成 2，表格还是
    //       第 1 页的内容 —— 页码与内容对不上，新变量照样看不见。
    //       既有夹逼是给"删除后回退"设计的（调用方先自己退一页再进来），
    //       当"自动跳末页"用是错的。
    //    所以这里必须**自己算、自己拉**，不能借道夹逼。
    //
    // **编辑 → 不动页码**：行还在原处，跳页只会让人丢失位置。
    await reload()
    if (isCreate) {
      if (f.scope === 'interface') {
        const last = Math.max(1, Math.ceil(ifaceTotal.value / ifacePageSize.value))
        if (ifacePage.value !== last) {
          ifacePage.value = last
          await loadInterfaceVars()
        }
      } else {
        const last = Math.max(1, Math.ceil(varTotal.value / varPageSize.value))
        if (varPage.value !== last) {
          varPage.value = last
          await loadVariables()
        }
      }
    }
    emit('changed')
  } finally {
    saving.value = false
  }
}

const expandValueVisible = ref(false)
const expandValueTitle = ref('')
const expandValueText = ref('')
/** 放大弹窗按哪种规则格式化。变量值可能是 JSON；操作的目标列是 SQL/URL、备注是纯文本。 */
const expandValueFormat = ref<'json' | 'xml' | 'html' | 'text' | 'sql'>('json')
/**
 * 打开值放大弹窗。**直接显示 row.value，不另拉接口** —— 本抽屉的 listVariables
 * 走的是明文（不传 masked），手里就是真值；ProjectVarsView 那边要先 ensurePlaintext
 * 是因为它的列表默认掩码，两条路径的前提不同，别照抄那段。
 */
function openExpandValue(row: BankVariable) {
  expandValueTitle.value = t('dataBank.expandValueTitle', { name: row.name })
  expandValueText.value = row.value ?? ''
  expandValueFormat.value = 'json'
  expandValueVisible.value = true
}

/**
 * 打开任意单元格的放大查看。
 *
 * ⚠️ 与变量值的放大**共用同一个弹窗**（CodeExpandDialog 是单例挂载的），靠
 * expandValueFormat 区分格式化规则：SQL 走 sqlFormat、URL/备注是纯文本
 * （format='text' 时格式化按钮不渲染 —— 去首尾空白没意义）。
 * ⚠️ 只读：这里改了 text 不写回操作，要改走「编辑」弹窗。
 */
/** 放大查看的字段枚举（与显示文案解耦：以前直接比 `column === '目标'`，改语言就断） */
const EXPAND_FIELD_KEY: Record<'target' | 'description', string> = {
  target: 'dataBank.colTarget',
  description: 'dataBank.colNotes',
}
function openExpandCell(
  row: { name: string; op_type?: BankOperation['op_type'] },
  field: 'target' | 'description',
  text: string | null | undefined,
) {
  const isSql = row.op_type === 'db_query' && field === 'target'
  expandValueTitle.value = t('dataBank.expandTitle', { field: t(EXPAND_FIELD_KEY[field]), name: row.name })
  expandValueText.value = text ?? ''
  expandValueFormat.value = isSql ? 'sql' : 'text'
  expandValueVisible.value = true
}

async function onDeleteVar(row: BankVariable) {
  if (props.readonly) return
  if (!(await confirmAction(t('dataBank.deleteVarConfirm', { name: row.name }), t('dataBank.deleteConfirmTitle')))) return
  await deleteVariable(props.projectId, row.id)
  ElMessage.success(t('dataBank.deleted'))
  // 删的是当前页最后一条 → 先退一页（理由同 onDeleteOp）。
  // 两个子 Tab 各有自己的分页状态：接口级行只动 ifacePage，项目级行只动 varPage
  // （判据用行的 scope，不看当前在哪个 Tab —— 同一个弹窗/删除入口两处共用）。
  if (row.scope === 'interface') {
    if (interfaceVars.value.length <= 1 && ifacePage.value > 1) ifacePage.value -= 1
  } else if (variables.value.length <= 1 && varPage.value > 1) {
    varPage.value -= 1
  }
  await reload()
  emit('changed')
}

</script>

<style scoped>
/* 查询栏：抽屉内紧凑一行（不套 .mp-* 全屏骨架，那是五页专用）。
   关键词输入占主要宽度、类型/来源下拉定宽。 */
.db-filter {
  display: flex;
  align-items: center;
  gap: 8px;
  /* 窄抽屉下**换行**，而不是把关键词输入框挤到 0。 */
  flex-wrap: wrap;
  margin-bottom: 10px;
}
.db-filter-kw {
  flex: 1;
  /* 下限是**换行的触发器**：`min-width: 0` 的语义是"允许被压到 0"，那正是挤压的
     成因本身。给 140px 下限后，一行塞不下就换行，输入框不再消失。 */
  min-width: 140px;
  max-width: 320px;
}
.db-filter-type {
  width: 140px;
}
/* 接口下拉：比来源/类型宽（接口名 + 方法 + 路径拼出来的标签长），
   与关键词输入框同排时仍给它固定宽度，避免挤压输入框。 */
.db-filter-api {
  width: 240px;
}
/* 值列单元格：单行截断（不放纵表格行高），完整内容交给悬浮浮层与放大弹窗 */
.db-cell-text {
  display: block;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
/*
 * 可点击的值单元格：cursor + hover 底色给出"这里能点"的 affordance。
 * 原来靠 tooltip 看完整值，现在点开是放大窗口（openExpandValue → CodeExpandDialog）。
 */
.db-cell-clickable { cursor: pointer; border-radius: 3px; }
.db-cell-clickable:hover { background: rgba(64, 158, 255, 0.12); text-decoration: underline; text-decoration-style: dotted; }
/*
 * 可点击放大的单元格。
 * 下虚线 + pointer 明示"这里能点开看全"—— 只改颜色不够，用户不知道截断的文本可点。
 */
.db-cell-link {
  display: block;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  cursor: pointer;
  border-bottom: 1px dashed transparent;
}
.db-cell-link:hover {
  border-bottom-color: var(--el-color-primary);
  color: var(--el-color-primary);
}
/* 值放大弹窗的代码框高度：抽屉里弹窗默认偏矮，长值一屏看不完就要滚，
   固定成 60vh（照 ProjectVarsView 的 .vars-expand-input）。 */
.db-expand-input {
  min-height: 60vh;
}
/* 查询栏右侧动作区：查询（primary）+ 新建（plain）推到行尾，
   与输入框/下拉同一行、同一高度（都是 size="small"）。 */
.db-filter-acts {
  display: flex;
  align-items: center;
  gap: 8px;
  margin-left: auto;
}
/* 分页器：抽屉内右对齐（不套 .mp-pager 全屏骨架，那是五页专用）。
   sizes 档位与五页一致（[20, 50, 100, 200]），后端 page_size 上界也是 200。 */
.db-pager {
  display: flex;
  justify-content: flex-end;
  margin-top: 10px;
}
/* 变量二级 Tab（全局/接口）：压扁头部下边距，让查询栏与表格更贴近 */
.db-subtabs :deep(.el-tabs__header) {
  margin-bottom: 10px;
}
.db-iface-empty {
  padding: 24px 0;
  font-size: 12px;
  color: var(--el-text-color-secondary);
}
.db-var-count {
  margin-bottom: 8px;
}
.db-hint {
  font-size: 12px;
  color: var(--el-text-color-secondary);
}
.db-empty {
  font-size: 12px;
  color: var(--el-text-color-placeholder);
}
/* 状态摘要行：与步骤预览头同款措辞与配色 */
.db-run-head {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
  margin: 8px 0 6px;
  font-size: 12px;
}
.db-run-op { color: var(--mp-color-text-primary); font-weight: 600; }
.db-run-status.is-ok { color: var(--mp-chip-get); }
.db-run-detail, .db-run-ms { color: var(--mp-color-text-secondary); }
.db-run-ms { margin-left: auto; }
.db-run-truncated { margin: 4px 0 0; font-size: 11px; color: var(--mp-chip-template); }
/* 落库反馈（与 ApiStepsPane 的 .ad-steps-preview-write 同一套口径：信息色、
   与截断提示同级显眼度）——两处措辞由 stepTestFormat.writeNoteOf 单点产出，
   所以这里只负责"看得见"。 */
.db-run-write { margin: 6px 0 0; font-size: 12px; color: var(--el-color-primary); }
.db-run-capture {
  margin-bottom: 8px;
}
.db-cap-tag {
  margin: 2px 4px 2px 0;
}

/* AI 配置操作列：18px 图标按钮组（hover 高亮，单行居中） */
.ai-ops {
  display: inline-flex;
  align-items: center;
  gap: 6px;
}
.ai-op {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 30px;
  height: 30px;
  border: 1px solid var(--el-border-color-lighter);
  border-radius: 6px;
  background: var(--mp-color-bg-card);
  color: var(--el-color-primary);
  cursor: pointer;
  transition:
    background-color 150ms var(--mp-ease-out, cubic-bezier(0.23, 1, 0.32, 1)),
    border-color 150ms var(--mp-ease-out, cubic-bezier(0.23, 1, 0.32, 1)),
    color 150ms var(--mp-ease-out, cubic-bezier(0.23, 1, 0.32, 1)),
    transform 150ms var(--mp-ease-out, cubic-bezier(0.23, 1, 0.32, 1));
}
.ai-op:active:not(:disabled) {
  transform: scale(0.96);
}
.ai-op:hover {
  border-color: var(--el-color-primary);
  background: var(--el-color-primary-light-9);
}
.ai-op.is-success {
  color: var(--el-color-success);
}
.ai-op.is-success:hover {
  border-color: var(--el-color-success);
  background: var(--el-color-success-light-9);
}
/* 删除按钮与同排其它图标按钮同色（中性），红色留给悬停——
   与全站删除图标口径一致（theme.css 的 .mp-icon-danger 注释） */
.ai-op.is-danger:hover {
  border-color: var(--el-color-danger);
  background: var(--el-color-danger-light-9);
}
.ai-op:disabled {
  opacity: 0.5;
  cursor: not-allowed;
}
</style>

<!--
  一屏布局。
  ⚠️⚠️ 这个块**刻意不加 scoped**，是全文件唯一一个非 scoped 样式块。原因：
  el-drawer 的默认插槽经 Teleport 挂到 <body> 下，不在本组件的 DOM 树里，
  scoped 会给每条规则编译成 `[data-v-x] .el-drawer__body`，而 Teleport 出去的
  节点不带这个 data-v 属性 → **一条都匹配不上**。实测症状：抽屉内容被
  overflow:hidden 裁掉，但分页器仍在 y≈1157px（屏幕外），因为 flex 链从未生效，
  元素只是被裁、没被压回来。theme.css 里 `.el-drawer .el-table__header th`
  走的是同一条路（全局 + 裸后代选择器）。
  链条：.el-drawer__body（flex column）→ .el-tabs → .el-tabs__content →
  .el-tab-pane → [查询栏固定 / .db-table-scroll 吃掉剩余高度 / 分页器沉底]
  思路与五页 .mp-page 一致（theme.css 的 max-height 注释里有实测数据），但抽屉
  **不套 .mp-page** —— page-style.test.mts 钉死「恰有 6 个页面接入 .mp-page」。
  ⚠️ 一律用 `.db-drawer` 开头限定：非 scoped 会泄到全站每个 el-drawer
  （变量编辑弹窗、试运行结果等也是 el-dialog 但不受影响，drawer 只有这一个）。
-->
<style>
.db-drawer .el-drawer__body {
  display: flex;
  flex-direction: column;
  overflow: hidden;
}
/* EP 的 tabs 默认不是 flex 容器，不改这条 flex:1 传不到 content 里 */
.db-drawer .el-tabs {
  display: flex;
  flex-direction: column;
  flex: 1 1 auto;
  min-height: 0;
}
.db-drawer .el-tabs__header {
  flex: 0 0 auto;
}
.db-drawer .el-tabs__content {
  flex: 1 1 auto;
  min-height: 0;
  overflow: hidden;
}
.db-drawer .el-tab-pane {
  display: flex;
  flex-direction: column;
  min-height: 0;
  height: 100%;
}
/* 表格滚动区：吃掉剩余高度，把分页器推到抽屉底部。
   ⚠️ min-height:0 不能省 —— flex 子项默认 min-height:auto，「内容更高也不收缩」，
      表格会把抽屉顶高、分页器被推出屏幕外，正是要修的那个形态。 */
.db-drawer .db-table-scroll {
  flex: 1 1 auto;
  min-height: 0;
  overflow: auto;
  overscroll-behavior-x: contain;
}
/*
 * AI 新建/更新后刷新列表，命中行高亮 3s（class 由 row-class-name
 * 返回）。必须在非 scoped 块 —— 表格经 el-drawer 的 Teleport 挂到 body 下，
 * scoped 的 data-v 属性到不了那儿。
 * ⚠️ 不写 `.el-table__row`：EP 官方 CSS 没有这个独立类名（只有
 * `--striped` 变体），ep-class-names 守卫会把它判成漏写字符。
 */
.db-drawer .db-row-highlight td.el-table__cell {
  background-color: var(--el-color-primary-light-9);
  transition: background-color 0.3s ease;
}
</style>
