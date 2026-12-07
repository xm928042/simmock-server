/**
 * 中文目录（源语言 / 类型真源）。
 *
 * ⚠️ 不要写 `as const`：中文文案会变成字面量类型，英文无法赋不同字符串
 *（设计 §5.3）。`MessageSchema` 由这里推导，`en.ts` 用它做缺键编译检查。
 */
import common from './zh-CN/common.ts'
import auth from './zh-CN/auth.ts'
import shell from './zh-CN/shell.ts'
import projects from './zh-CN/projects.ts'
import errors from './zh-CN/errors.ts'
import settings from './zh-CN/settings.ts'
import users from './zh-CN/users.ts'
import logs from './zh-CN/logs.ts'
import audit from './zh-CN/audit.ts'
import assets from './zh-CN/assets.ts'
import workbench from './zh-CN/workbench.ts'
import tryit from './zh-CN/try.ts'
import bankOp from './zh-CN/bankOp.ts'
import exampleEditor from './zh-CN/exampleEditor.ts'
import dataBank from './zh-CN/dataBank.ts'
import pickBox from './zh-CN/pickBox.ts'
import projectVars from './zh-CN/projectVars.ts'
import apiDetail from './zh-CN/apiDetail.ts'
import importRequest from './zh-CN/importRequest.ts'
import apiSteps from './zh-CN/apiSteps.ts'
import assetLibrary from './zh-CN/assetLibrary.ts'
import matchOps from './zh-CN/matchOps.ts'
import matchCond from './zh-CN/matchCond.ts'
import captureTargets from './zh-CN/captureTargets.ts'
import pickRule from './zh-CN/pickRule.ts'
import opCaptureRules from './zh-CN/opCaptureRules.ts'
import bankWriteGuard from './zh-CN/bankWriteGuard.ts'
import snippetMenu from './zh-CN/snippetMenu.ts'
import jsonTree from './zh-CN/jsonTree.ts'
import jsonError from './zh-CN/jsonError.ts'
import bodyKvRows from './zh-CN/bodyKvRows.ts'
import tplProvider from './zh-CN/tplProvider.ts'
import tplCompletion from './zh-CN/tplCompletion.ts'
import assetPicker from './zh-CN/assetPicker.ts'
import varInput from './zh-CN/varInput.ts'
import aiSqlPanel from './zh-CN/aiSqlPanel.ts'
import codeFormat from './zh-CN/codeFormat.ts'
import sqlFormat from './zh-CN/sqlFormat.ts'
import stepTestFormat from './zh-CN/stepTestFormat.ts'
import auditDiff from './zh-CN/auditDiff.ts'
import systemSettingsDraft from './zh-CN/systemSettingsDraft.ts'
import preferences from './zh-CN/preferences.ts'
import tryRequestCard from './zh-CN/tryRequestCard.ts'
import notFound from './zh-CN/notFound.ts'
import varSource from './zh-CN/varSource.ts'

import aiAssistant from './zh-CN/aiAssistant.ts'
import teamConsole from './zh-CN/teamConsole.ts'
import aiWorkflow from './zh-CN/aiWorkflow.ts'

const zhCN = {
  notFound,
  varSource,
  common,
  auth,
  shell,
  projects,
  errors,
  settings,
  users,
  logs,
  audit,
  assets,
  workbench,
  try: tryit,
  bankOp,
  exampleEditor,
  dataBank,
  pickBox,
  projectVars,
  apiDetail,
  importRequest,
  apiSteps,
  assetLibrary,
  matchOps,
  matchCond,
  captureTargets,
  pickRule,
  opCaptureRules,
  bankWriteGuard,
  snippetMenu,
  jsonTree,
  jsonError,
  bodyKvRows,
  tplProvider,
  tplCompletion,
  assetPicker,
  varInput,
  aiSqlPanel,
  codeFormat,
  sqlFormat,
  stepTestFormat,
  auditDiff,
  systemSettingsDraft,
  preferences,
  tryRequestCard,
  aiAssistant,
  teamConsole,
  aiWorkflow,
}

export type MessageSchema = typeof zhCN
export default zhCN
