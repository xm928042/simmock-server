/**
 * 响应模板预览字节获取与错误提取（UUID 字符串 ID 契约）。
 */
import api from './client'
import { blobErrorTextOf } from '@/utils/assetLibrary'
import { detailToUserText } from '@/utils/errorText'

export function exampleImageUrl(projectId: string, exampleId: string): string {
  return `/api/projects/${projectId}/examples/${exampleId}/image`
}

export function fetchExampleImage(projectId: string, exampleId: string, silent = true) {
  return api.get<Blob>(exampleImageUrl(projectId, exampleId), {
    responseType: 'blob',
    silent,
  })
}

export async function exampleImageErrorText(e: unknown, fallback: string): Promise<string> {
  return blobErrorTextOf(e, fallback, detailToUserText)
}
