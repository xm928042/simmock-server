/* 项目级 API Token（对齐 Rust 后端 `/api/projects/{ref}/tokens`）。 */
import api from './client'

export interface ProjectToken {
  id: string
  project_id: string
  name: string
  scopes: string
  expires_at: string | null
  revoked: boolean
  revoked_at?: string | null
  created_at: string
}

export interface ProjectTokenCreated extends ProjectToken {
  /** 明文 token，仅创建时返回一次 */
  raw: string
  plaintext_token?: string
}

function normalizeToken(raw: any): ProjectToken {
  return {
    ...raw,
    id: String(raw?.id ?? ''),
    project_id: String(raw?.project_id ?? ''),
    scopes: String(raw?.scopes ?? raw?.scope ?? 'read'),
    revoked: Boolean(raw?.revoked ?? raw?.revoked_at != null),
  }
}

export async function listProjectTokens(projectId: string) {
  const res = await api.get<{ items: ProjectToken[] } | ProjectToken[]>(
    `/api/projects/${encodeURIComponent(projectId)}/tokens`,
  )
  const raw = res.data as { items?: ProjectToken[] } | ProjectToken[]
  const items = (Array.isArray(raw) ? raw : (raw?.items ?? [])).map(normalizeToken)
  return { ...res, data: items }
}

export async function createProjectToken(
  projectId: string,
  payload: { name: string; scopes: 'read' | 'write'; expires_days: number | null },
) {
  const expiresAt = payload.expires_days && payload.expires_days > 0
    ? new Date(Date.now() + payload.expires_days * 86_400_000).toISOString()
    : null
  const res = await api.post<{ token: ProjectToken; plaintext_token: string } | ProjectTokenCreated>(
    `/api/projects/${encodeURIComponent(projectId)}/tokens`,
    {
      name: payload.name,
      scopes: payload.scopes,
      expires_at: expiresAt,
    },
  )
  const data = res.data as { token?: ProjectToken; plaintext_token?: string; raw?: string }
  const tok = normalizeToken(data?.token ?? data)
  const created: ProjectTokenCreated = {
    ...tok,
    raw: data?.plaintext_token ?? data?.raw ?? '',
    plaintext_token: data?.plaintext_token ?? data?.raw ?? '',
  }
  return { ...res, data: created }
}

export function revokeProjectToken(projectId: string, tokenId: string) {
  return api.delete(
    `/api/projects/${encodeURIComponent(projectId)}/tokens/${encodeURIComponent(tokenId)}`,
  )
}
