/**
 * English catalog.
 *
 * Typed as `MessageSchema`: a missing or misspelled key fails `vue-tsc`.
 * Extra keys are caught by `scripts/locales-parity.test.mts`.
 */
import type { MessageSchema } from './zh-CN.ts'
import common from './en/common.ts'
import auth from './en/auth.ts'
import shell from './en/shell.ts'
import projects from './en/projects.ts'
import errors from './en/errors.ts'
import settings from './en/settings.ts'
import users from './en/users.ts'
import logs from './en/logs.ts'
import audit from './en/audit.ts'
import assets from './en/assets.ts'
import workbench from './en/workbench.ts'
import tryit from './en/try.ts'
import bankOp from './en/bankOp.ts'
import exampleEditor from './en/exampleEditor.ts'
import dataBank from './en/dataBank.ts'
import pickBox from './en/pickBox.ts'
import projectVars from './en/projectVars.ts'
import apiDetail from './en/apiDetail.ts'
import importRequest from './en/importRequest.ts'
import apiSteps from './en/apiSteps.ts'
import assetLibrary from './en/assetLibrary.ts'
import matchOps from './en/matchOps.ts'
import matchCond from './en/matchCond.ts'
import captureTargets from './en/captureTargets.ts'
import pickRule from './en/pickRule.ts'
import opCaptureRules from './en/opCaptureRules.ts'
import bankWriteGuard from './en/bankWriteGuard.ts'
import snippetMenu from './en/snippetMenu.ts'
import jsonTree from './en/jsonTree.ts'
import jsonError from './en/jsonError.ts'
import bodyKvRows from './en/bodyKvRows.ts'
import tplProvider from './en/tplProvider.ts'
import tplCompletion from './en/tplCompletion.ts'
import assetPicker from './en/assetPicker.ts'
import varInput from './en/varInput.ts'
import aiSqlPanel from './en/aiSqlPanel.ts'
import codeFormat from './en/codeFormat.ts'
import sqlFormat from './en/sqlFormat.ts'
import stepTestFormat from './en/stepTestFormat.ts'
import auditDiff from './en/auditDiff.ts'
import systemSettingsDraft from './en/systemSettingsDraft.ts'
import preferences from './en/preferences.ts'
import tryRequestCard from './en/tryRequestCard.ts'
import notFound from './en/notFound.ts'
import varSource from './en/varSource.ts'

import aiAssistant from './en/aiAssistant.ts'
import teamConsole from './en/teamConsole.ts'
import aiWorkflow from './en/aiWorkflow.ts'

const en: MessageSchema = {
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

export default en
