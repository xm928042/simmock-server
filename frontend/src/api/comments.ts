/* 项目协作评论。 */
import type { AxiosResponse } from 'axios'
import api from './client'

export interface ProjectComment {
  id: string
  project_id: string
  api_id: string | null
  example_id: string | null
  user_id: string | null
  username: string | null
  /** 作者当前昵称；为空（没设/已注销）时回退 username 显示 */
  display_name: string | null
  /** 作者头像 URL；为空时前端首字母兜底 */
  avatar_url: string | null
  body: string
  created_at: string
  can_delete?: boolean
  /** 评论图片 id；读取走受成员校验的 commentImagePath()。 */
  image_ids?: string[]
}

export async function listComments(
  projectId: string,
  params: { api_id?: string; example_id?: string } = {},
): Promise<AxiosResponse<ProjectComment[]>> {
  const res = await api.get<{ items: ProjectComment[] }>(`/api/projects/${projectId}/comments`, {
    params,
  })
  return { ...res, data: res.data?.items ?? [] }
}

export async function createComment(
  projectId: string,
  payload: { body: string; api_id?: string; example_id?: string },
): Promise<AxiosResponse<ProjectComment>> {
  const res = await api.post<{ comment: ProjectComment }>(
    `/api/projects/${projectId}/comments`,
    payload,
  )
  return { ...res, data: res.data.comment }
}

/**
 * 带图片评论：先创建评论文本，再逐张上传二进制图片到 `/images` 端点。
 */
export async function createCommentWithImages(
  projectId: string,
  payload: { body: string; api_id?: string; example_id?: string },
  files: Blob[],
): Promise<AxiosResponse<ProjectComment>> {
  const created = await createComment(projectId, payload)
  const comment = created.data
  const imageIds: string[] = [...(comment.image_ids ?? [])]
  for (const blob of files) {
    const imgRes = await api.post<{ image: { id: string } }>(
      `/api/projects/${projectId}/comments/${comment.id}/images`,
      blob,
      {
        headers: {
          'Content-Type': blob.type || 'image/webp',
        },
      },
    )
    if (imgRes.data?.image?.id) {
      imageIds.push(imgRes.data.image.id)
    }
  }
  return {
    ...created,
    data: {
      ...comment,
      image_ids: imageIds,
    },
  }
}

/** 评论图片读取地址（需要 Bearer；展示层用 axios 拉 Blob 转 objectURL）。 */
export function commentImagePath(
  projectId: string,
  imageId: string,
  thumb = false,
): string {
  return `/api/projects/${projectId}/comment-images/${imageId}${thumb ? '?thumb=true' : ''}`
}

export function deleteComment(projectId: string, commentId: string) {
  return api.delete<{ deleted: boolean; id: string }>(
    `/api/projects/${projectId}/comments/${commentId}`,
  )
}
