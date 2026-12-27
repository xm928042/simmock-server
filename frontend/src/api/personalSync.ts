/**
 * Personal space sync summary API (`GET /api/personal/sync`).
 */
import api from './client'

export interface PersonalSpaceBankSetSummary {
  slug: string
  name: string
  description?: string
  is_builtin?: boolean
  variables?: unknown[]
  operations?: unknown[]
}

export interface PersonalSpaceEnvelope {
  requests: unknown[]
  environments: unknown[]
  bank: {
    datasources?: unknown[]
    sets: PersonalSpaceBankSetSummary[]
  }
  updated_at: string
}

export interface PersonalSyncPullResponse {
  space: PersonalSpaceEnvelope
  base_hashes: Record<string, string>
  revision: string
}

export function getPersonalSync() {
  return api.get<PersonalSyncPullResponse>('/api/personal/sync')
}
