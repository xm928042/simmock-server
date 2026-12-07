/**
 * 三段式场景与压测计划接口封装（无版本路径）。
 */
import type { AxiosRequestConfig } from 'axios'
import api from './client'

export type ScenarioStepKind = 'api_call' | 'bank_op' | 'set_var' | 'delay'

export interface ScenarioStepSpec {
  id: string
  kind: ScenarioStepKind
  api_key?: string
  operation_key?: string
  override_body?: string
  var_name?: string
  value?: unknown
  delay_ms?: number
  extract?: Array<{ var: string; source: string; expr: string }>
  assertions?: unknown[]
}

export interface ScenarioRecord {
  id: string
  project_id: string
  scenario_key: string
  name: string
  description: string
  variables: Record<string, unknown>
  setup_steps: ScenarioStepSpec[]
  main_steps: ScenarioStepSpec[]
  teardown_steps: ScenarioStepSpec[]
  canonical_hash: string
  created_at: string
  updated_at: string
}

export interface ScenarioListResponse {
  items: ScenarioRecord[]
  total: number
  page: number
  page_size: number
}

export interface ScenarioMutationResponse {
  scenario: ScenarioRecord
  main_bank_ops_warning: string[]
}

export interface CreateScenarioPayload {
  scenario_key: string
  name: string
  description?: string
  variables?: Record<string, unknown>
  setup_steps?: ScenarioStepSpec[]
  main_steps?: ScenarioStepSpec[]
  teardown_steps?: ScenarioStepSpec[]
}

export interface PatchScenarioPayload {
  scenario_key?: string
  name?: string
  description?: string
  variables?: Record<string, unknown>
  setup_steps?: ScenarioStepSpec[]
  main_steps?: ScenarioStepSpec[]
  teardown_steps?: ScenarioStepSpec[]
}

export type LoadProfileMode = 'fixed_vu' | 'constant_rps' | 'ramping' | 'spike'

export interface LoadStageSpec {
  duration_sec: number
  target_rps?: number
  target_vus?: number
}

export interface LoadProfileSpec {
  mode: LoadProfileMode
  max_vus: number
  target_rps?: number
  duration_sec?: number
  stages?: LoadStageSpec[]
}

export type DatasetSharingMode = 'sequential' | 'random' | 'unique_once'

export interface DatasetBindingSpec {
  name: string
  asset_key: string
  sharing_mode: DatasetSharingMode
  has_header?: boolean
}

export type SlaOperator = 'lt' | 'lte' | 'gt' | 'gte' | 'eq'

export interface SlaRuleSpec {
  metric: string
  operator: SlaOperator
  threshold: number
  abort_on_breach?: boolean
}

export interface LoadPlanRecord {
  id: string
  project_id: string
  plan_key: string
  name: string
  scenario_id: string
  target_env_slug: string
  profile: LoadProfileSpec
  datasets: DatasetBindingSpec[]
  sla_rules: SlaRuleSpec[]
  push_report_to_server: boolean
  canonical_hash: string
  created_at: string
  updated_at: string
}

export interface LoadPlanListResponse {
  items: LoadPlanRecord[]
  total: number
  page: number
  page_size: number
}

export interface CreateLoadPlanPayload {
  plan_key: string
  name: string
  scenario_id: string
  target_env_slug: string
  profile: LoadProfileSpec
  datasets?: DatasetBindingSpec[]
  sla_rules?: SlaRuleSpec[]
  push_report_to_server?: boolean
}

export interface PatchLoadPlanPayload {
  plan_key?: string
  name?: string
  scenario_id?: string
  target_env_slug?: string
  profile?: LoadProfileSpec
  datasets?: DatasetBindingSpec[]
  sla_rules?: SlaRuleSpec[]
  push_report_to_server?: boolean
}

function projectBase(projectRef: string | number): string {
  return `/api/projects/${encodeURIComponent(String(projectRef))}`
}

export function listScenarios(
  projectRef: string | number,
  params?: { page?: number; page_size?: number; q?: string },
  config?: AxiosRequestConfig,
) {
  return api.get<ScenarioListResponse>(`${projectBase(projectRef)}/scenarios`, {
    ...config,
    params: params ? { ...params, ...(config?.params ?? {}) } : config?.params,
  })
}

export function createScenario(
  projectRef: string | number,
  payload: CreateScenarioPayload,
  config?: AxiosRequestConfig,
) {
  return api.post<ScenarioMutationResponse>(
    `${projectBase(projectRef)}/scenarios`,
    payload,
    config,
  )
}

export function getScenario(
  projectRef: string | number,
  scenarioId: string,
  config?: AxiosRequestConfig,
) {
  return api.get<ScenarioMutationResponse>(
    `${projectBase(projectRef)}/scenarios/${encodeURIComponent(scenarioId)}`,
    config,
  )
}

export function patchScenario(
  projectRef: string | number,
  scenarioId: string,
  payload: PatchScenarioPayload,
  config?: AxiosRequestConfig,
) {
  return api.patch<ScenarioMutationResponse>(
    `${projectBase(projectRef)}/scenarios/${encodeURIComponent(scenarioId)}`,
    payload,
    config,
  )
}

export function deleteScenario(
  projectRef: string | number,
  scenarioId: string,
  config?: AxiosRequestConfig,
) {
  return api.delete<{ ok: boolean; deleted_scenario_id: string }>(
    `${projectBase(projectRef)}/scenarios/${encodeURIComponent(scenarioId)}`,
    config,
  )
}

export function listLoadPlans(
  projectRef: string | number,
  params?: { page?: number; page_size?: number; q?: string; scenario_id?: string },
  config?: AxiosRequestConfig,
) {
  return api.get<LoadPlanListResponse>(`${projectBase(projectRef)}/load-plans`, {
    ...config,
    params: params ? { ...params, ...(config?.params ?? {}) } : config?.params,
  })
}

export function createLoadPlan(
  projectRef: string | number,
  payload: CreateLoadPlanPayload,
  config?: AxiosRequestConfig,
) {
  return api.post<{ load_plan: LoadPlanRecord }>(
    `${projectBase(projectRef)}/load-plans`,
    payload,
    config,
  )
}

export function getLoadPlan(
  projectRef: string | number,
  planId: string,
  config?: AxiosRequestConfig,
) {
  return api.get<{ load_plan: LoadPlanRecord }>(
    `${projectBase(projectRef)}/load-plans/${encodeURIComponent(planId)}`,
    config,
  )
}

export function patchLoadPlan(
  projectRef: string | number,
  planId: string,
  payload: PatchLoadPlanPayload,
  config?: AxiosRequestConfig,
) {
  return api.patch<{ load_plan: LoadPlanRecord }>(
    `${projectBase(projectRef)}/load-plans/${encodeURIComponent(planId)}`,
    payload,
    config,
  )
}

export function deleteLoadPlan(
  projectRef: string | number,
  planId: string,
  config?: AxiosRequestConfig,
) {
  return api.delete<{ ok: boolean; deleted_load_plan_id: string }>(
    `${projectBase(projectRef)}/load-plans/${encodeURIComponent(planId)}`,
    config,
  )
}
