/**
 * gRPC `.proto` 文件下载工具、词法级动态裁剪与常驻入口契约测试。
 */
import { readFileSync } from 'node:fs'
import {
  buildProtoAssetEntries,
  buildProtoDownloadPlan,
  buildProtoZipFilename,
  buildProtoZipRootDir,
  buildProtoZipRootDirTemplate,
  buildSingleProtoFilename,
  buildStoredZipBytes,
  bundleSingleProtoWithDependencies,
  crc32,
  dedupeZipEntryPaths,
  defaultSelectedProtoIds,
  defaultSelectionState,
  extractProtoImports,
  formatProtoDownloadTimestamp,
  isDownloadableProtoAsset,
  isWellKnownProtoImport,
  matchesProtoAssetKey,
  normalizeProtoImportPath,
  prepareProtoDownloadBundle,
  pruneProtoSource,
  resolveProtoImportAsset,
  resolveTransitiveProtoDependencies,
  sanitizeZipEntryPath,
} from '../src/utils/protoDownload.ts'
import type { ApiItem } from '../src/api/apis.ts'
import type { Asset } from '../src/api/assets.ts'

let pass = 0
let fail = 0

function eq<T>(actual: T, expected: T, label: string) {
  const a = JSON.stringify(actual)
  const b = JSON.stringify(expected)
  if (a === b) {
    pass += 1
    console.log(`✓ ${label}`)
  } else {
    fail += 1
    console.error(`✗ ${label}\n    actual:   ${a}\n    expected: ${b}`)
  }
}

function yes(cond: unknown, label: string) {
  if (cond) {
    pass += 1
    console.log(`✓ ${label}`)
  } else {
    fail += 1
    console.error(`✗ ${label}`)
  }
}

function makeAsset(overrides: Partial<Asset> & Pick<Asset, 'id' | 'filename'>): Asset {
  return {
    project_id: 'p1',
    asset_key: overrides.filename.replace(/\.proto$/, '-proto'),
    relative_path: overrides.filename,
    kind: 'upload',
    name: overrides.filename,
    mime: 'text/plain',
    mime_type: 'text/plain',
    size_bytes: 128,
    url: null,
    delivery: 'attachment',
    width: null,
    height: null,
    ...overrides,
  }
}

function makeGrpcApi(overrides: Partial<ApiItem> & Pick<ApiItem, 'id' | 'path'>): ApiItem {
  return {
    project_id: 'p1',
    directory_id: null,
    protocol: 'grpc',
    method: 'POST',
    match_type: 'exact',
    priority: 0,
    name: overrides.path,
    ...overrides,
  }
}

/** 轻量 PKZIP STORE 解析器：验证签名、标志位、CRC32 与字节完整性。 */
function parseStoredZip(bytes: Uint8Array): { name: string; flags: number; content: string }[] {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength)
  const decoder = new TextDecoder('utf-8')

  const eocdOffset = bytes.byteLength - 22
  yes(eocdOffset >= 0 && view.getUint32(eocdOffset, true) === 0x06054b50, 'EOCD 签名正确')
  const totalEntries = view.getUint16(eocdOffset + 10, true)
  const cdSize = view.getUint32(eocdOffset + 12, true)
  const cdOffset = view.getUint32(eocdOffset + 16, true)
  yes(cdOffset + cdSize === eocdOffset, 'Central Directory 偏移与大小一致')

  const entries: { name: string; flags: number; content: string }[] = []
  let ptr = cdOffset
  for (let i = 0; i < totalEntries; i += 1) {
    yes(view.getUint32(ptr, true) === 0x02014b50, `CDH[${i}] 签名正确`)
    const flags = view.getUint16(ptr + 8, true)
    const method = view.getUint16(ptr + 10, true)
    const expectedCrc = view.getUint32(ptr + 16, true)
    const compSize = view.getUint32(ptr + 20, true)
    const uncompSize = view.getUint32(ptr + 24, true)
    const nameLen = view.getUint16(ptr + 28, true)
    const extraLen = view.getUint16(ptr + 30, true)
    const commentLen = view.getUint16(ptr + 32, true)
    const localOffset = view.getUint32(ptr + 42, true)
    const name = decoder.decode(bytes.subarray(ptr + 46, ptr + 46 + nameLen))

    eq(method, 0, `CDH[${i}] 为 STORE 无压缩模式`)
    eq(compSize, uncompSize, `CDH[${i}] 压缩前后长度一致`)

    yes(view.getUint32(localOffset, true) === 0x04034b50, `LFH[${i}] 签名正确`)
    const lfhNameLen = view.getUint16(localOffset + 26, true)
    const lfhExtraLen = view.getUint16(localOffset + 28, true)
    const dataStart = localOffset + 30 + lfhNameLen + lfhExtraLen
    const payload = bytes.subarray(dataStart, dataStart + uncompSize)
    eq(crc32(payload), expectedCrc, `条目 ${name} CRC32 校验一致`)

    entries.push({ name, flags, content: decoder.decode(payload) })
    ptr += 46 + nameLen + extraLen + commentLen
  }
  return entries
}

console.log('\n== 1) isDownloadableProtoAsset / matchesProtoAssetKey ==')
{
  yes(isDownloadableProtoAsset(makeAsset({ id: '1', filename: 'greeter.proto' })), '识别 .proto 上传文件')
  yes(
    isDownloadableProtoAsset(makeAsset({ id: '2', filename: 'schema.txt', mime_type: 'text/x-protobuf' })),
    '识别 MIME 含 proto 的上传文件',
  )
  yes(
    !isDownloadableProtoAsset(makeAsset({ id: '3', filename: 'remote.proto', kind: 'url', url: 'https://example.com/a.proto' })),
    '严格排除 kind === url 外链资产',
  )
  yes(
    !isDownloadableProtoAsset(makeAsset({ id: '4', filename: 'logo.png', mime_type: 'image/png' })),
    '排除非 proto 文件',
  )

  const asset = makeAsset({
    id: 'a1',
    filename: 'greeter.proto',
    asset_key: 'greeter-proto',
    relative_path: 'demo/greeter.proto',
    name: 'Greeter Schema',
  })
  yes(matchesProtoAssetKey(asset, 'greeter-proto'), '按 asset_key 匹配')
  yes(matchesProtoAssetKey(asset, 'greeter.proto'), '按 filename 匹配')
  yes(matchesProtoAssetKey(asset, 'demo/greeter.proto'), '按 relative_path 匹配')
  yes(matchesProtoAssetKey(asset, 'Greeter Schema'), '按 name 匹配')
  yes(!matchesProtoAssetKey(asset, '  '), '空 key 不匹配')
}

console.log('\n== 2) buildProtoAssetEntries / defaultSelectionState / buildProtoDownloadPlan ==')
{
  const common = makeAsset({ id: 'c', filename: 'common.proto', asset_key: 'common-proto' })
  const greeter = makeAsset({ id: 'g', filename: 'greeter.proto', asset_key: 'greeter-proto' })
  const remoteUrl = makeAsset({ id: 'u', filename: 'url.proto', kind: 'url', url: 'https://example.com/u.proto' })
  const png = makeAsset({ id: 'p', filename: 'a.png', mime_type: 'image/png' })

  const apis: ApiItem[] = [
    makeGrpcApi({
      id: 'api-1',
      path: '/demo.Greeter/SayHello',
      name: 'SayHello',
      grpc_spec: {
        proto_asset_key: 'greeter-proto',
        service: 'demo.Greeter',
        method_name: 'SayHello',
        call_type: 'unary',
        use_reflection: true,
      },
    }),
    makeGrpcApi({
      id: 'api-2',
      path: '/demo.Greeter/StreamHello',
      name: 'StreamHello',
      grpc_spec: {
        proto_asset_key: 'greeter-proto',
        service: 'demo.Greeter',
        method_name: 'StreamHello',
        call_type: 'server_streaming',
        use_reflection: false,
      },
    }),
    {
      ...makeGrpcApi({ id: 'http-1', path: '/users' }),
      protocol: 'http',
    },
  ]

  const entries = buildProtoAssetEntries([common, greeter, remoteUrl, png], apis, 'greeter-proto')
  eq(entries.map((e) => e.asset.id), ['g', 'c'], '过滤非可下载项并将当前接口 proto 置顶')
  eq(entries[0].isCurrent, true, 'greeter 标记为当前接口')
  eq(entries[0].apis.map((a) => a.label), ['demo.Greeter/SayHello', 'demo.Greeter/StreamHello'], '聚合关联 gRPC 接口')
  eq(entries[0].apis[0].service, 'demo.Greeter', '保留规范化 service 名')
  eq(entries[0].apis[0].methodName, 'SayHello', '保留规范化 methodName')
  eq(entries[1].apis.length, 0, 'common.proto 无直接绑定接口（公共依赖）')
  eq(defaultSelectedProtoIds(entries), ['g'], '兼容旧版默认预选当前接口 proto')

  eq(
    defaultSelectionState(entries, 'api-1'),
    { apiIds: ['api-1'], standaloneAssetIds: [] },
    '传入 currentApiId 时默认精准预选该单个接口',
  )
  eq(
    defaultSelectionState(entries, ''),
    { apiIds: ['api-1', 'api-2'], standaloneAssetIds: [] },
    '无 currentApiId 时回退预选当前 proto 的全部接口',
  )
  const singleOnly = buildProtoAssetEntries([common], [], '')
  eq(
    defaultSelectionState(singleOnly, ''),
    { apiIds: [], standaloneAssetIds: ['c'] },
    '项目仅 1 个公共 proto 时默认预选该文件',
  )

  const partialPlan = buildProtoDownloadPlan(entries, new Set(['api-1']), new Set())
  eq(partialPlan.length, 1, '只选 1 个接口时计划包含 1 个文件')
  eq(partialPlan[0].prune, true, '部分选中时标记 prune = true')
  eq(partialPlan[0].selectedApis.map((a) => a.methodName), ['SayHello'], '计划仅保留 SayHello')

  const fullPlan = buildProtoDownloadPlan(entries, new Set(['api-1', 'api-2']), new Set(['c']))
  eq(fullPlan.map((p) => ({ id: p.asset.id, prune: p.prune })), [
    { id: 'g', prune: false },
    { id: 'c', prune: false },
  ], '全选 greeter + 公共依赖 common 时均不裁剪')
}

console.log('\n== 3) pruneProtoSource 词法级动态裁剪 ==')
{
  const greeterSrc = `syntax = "proto3";
package demo;
import "common.proto";

message HelloRequest { string name = 1; }
message HelloReply { string message = 1; }

service Greeter {
  rpc SayHello (HelloRequest) returns (HelloReply);
  rpc StreamHello (HelloRequest) returns (stream HelloReply);
}
`
  const onlySay = pruneProtoSource(greeterSrc, [{ service: 'demo.Greeter', methodName: 'SayHello' }])
  eq(onlySay.pruned, true, '裁剪掉 StreamHello 时 pruned = true')
  eq(onlySay.matchedCount, 1, '命中 1 个 RPC')
  eq(onlySay.removedCount, 1, '移除 1 个 RPC')
  yes(onlySay.content.includes('syntax = "proto3";'), '保留 syntax')
  yes(onlySay.content.includes('package demo;'), '保留 package')
  yes(onlySay.content.includes('import "common.proto";'), '保留 import')
  yes(onlySay.content.includes('message HelloRequest'), '保留 message 定义')
  yes(onlySay.content.includes('rpc SayHello'), '保留选中的 SayHello')
  yes(!onlySay.content.includes('rpc StreamHello'), '剔除未选中的 StreamHello')

  const keepAll = pruneProtoSource(greeterSrc, [
    { service: 'demo.Greeter', methodName: 'SayHello' },
    { service: 'demo.Greeter', methodName: 'StreamHello' },
  ])
  eq(keepAll.pruned, false, '全选所有 RPC 时不修改源码')
  eq(keepAll.content, greeterSrc, '全选时逐字原样返回')

  const noMatch = pruneProtoSource(greeterSrc, [{ service: 'demo.Greeter', methodName: 'Missing' }])
  eq(noMatch.pruned, false, '无匹配目标时安全回退原源码')
  eq(noMatch.matchedCount, 0, '无匹配目标 matchedCount === 0')
  eq(noMatch.content, greeterSrc, '无匹配目标不产出空坏文件')

  // 嵌套 option 花括号、字符串含 ; / } / \"、注释假 rpc/service、多 service 移除空块、跨行 rpc
  const complexSrc = `syntax = "proto3";
package acme.v1;

// service FakeComment { rpc FakeMethod (Req) returns (Req); }
/* rpc BlockComment (Req) returns (Req); */

service Alpha {
  rpc KeepMe (
    Req
  ) returns (Resp) {
    option (google.api.http) = {
      post: "/items/{id};raw\\"}"
    };
  }
  rpc DropNested (Req) returns (Resp) {
    option (google.api.http) = {
      get: "/drop}"
    };
  }
}

service Beta {
  rpc OnlyDrop (Req) returns (Resp);
}
`
  const complexOut = pruneProtoSource(complexSrc, [{ service: 'acme.v1.Alpha', methodName: 'KeepMe' }])
  eq(complexOut.pruned, true, '复杂 .proto 正确触发裁剪')
  yes(complexOut.content.includes('rpc KeepMe'), '保留带嵌套 option 与转义字符串的 KeepMe')
  yes(complexOut.content.includes('post: "/items/{id};raw\\"}"'), 'KeepMe option 体完整保留')
  yes(!complexOut.content.includes('rpc DropNested'), '剔除带嵌套 option 的 DropNested')
  yes(!complexOut.content.includes('service Beta'), '移除所有 RPC 均未选的整个 Beta service 块')
  yes(complexOut.content.includes('// service FakeComment'), '保留注释内容不受误伤')

  // 无 package 的裸 service 名
  const noPkgSrc = `syntax = "proto3";
service Bare {
  rpc One (A) returns (B);
  rpc Two (A) returns (B);
}
`
  const noPkgOut = pruneProtoSource(noPkgSrc, [{ service: 'Bare', methodName: 'Two' }])
  eq(noPkgOut.pruned, true, '无 package 的裸 service 正常裁剪')
  yes(!noPkgOut.content.includes('rpc One') && noPkgOut.content.includes('rpc Two'), '仅保留 Bare.Two')
}

console.log('\n== 4) sanitizeZipEntryPath / dedupeZipEntryPaths / buildProtoZipFilename ==')
{
  eq(sanitizeZipEntryPath('../../etc/passwd', 'fallback.proto'), 'etc/passwd', '剥离 ../ 路径穿越')
  eq(sanitizeZipEntryPath('\\proto\\sub\\a.proto', 'fallback.proto'), 'proto/sub/a.proto', '反斜杠归一化并去前导斜杠')
  eq(sanitizeZipEntryPath('../..', 'safe.proto'), 'safe.proto', '全穿越段回退到 fallback 文件名')
  eq(sanitizeZipEntryPath('\u0000.\u0007', ''), 'file.proto', '控制字符清空后回退到 file.proto')

  eq(
    dedupeZipEntryPaths(['greeter.proto', 'Greeter.proto', 'greeter.proto', 'sub/a.proto', 'sub/a.proto']),
    ['greeter.proto', 'Greeter-2.proto', 'greeter-3.proto', 'sub/a.proto', 'sub/a-2.proto'],
    '大小写不敏感重名去重且保留目录',
  )
  const fixedNow = new Date(2026, 11, 21, 15, 8, 9)
  eq(formatProtoDownloadTimestamp(fixedNow), '20261221150809', '格式化本地 14 位时间戳 YYYYMMDDHHmmss')
  eq(
    buildSingleProtoFilename({
      projectCode: 'Ecommerce_Demo',
      apiName: 'Order ListOrders',
      fallbackFilename: 'order_service.proto',
      now: fixedNow,
    }),
    'ecommerce_demo-Order-ListOrders-20261221150809.proto',
    '单文件命名：project_code-api_name-time.proto',
  )
  eq(
    buildSingleProtoFilename({
      projectCode: 'Ecommerce_Demo',
      apiName: '查询订单列表',
      fallbackFilename: 'order_service.proto',
      now: fixedNow,
    }),
    'ecommerce_demo-查询订单列表-20261221150809.proto',
    '单文件命名保留中文接口名',
  )
  eq(
    buildSingleProtoFilename({
      projectCode: 'Ecommerce_Demo',
      apiName: '',
      fallbackFilename: 'demo/order/order_service.proto',
      now: fixedNow,
    }),
    'ecommerce_demo-order_service-20261221150809.proto',
    '无单接口名时回退 .proto 文件名主干',
  )
  eq(
    buildSingleProtoFilename({
      projectCode: '  ../!! ',
      apiName: '../../bad:name',
      fallbackFilename: 'a.proto',
      now: fixedNow,
    }),
    'project-bad-name-20261221150809.proto',
    '非法 projectCode 与 apiName 均清洗为安全文件名',
  )
  eq(
    buildProtoZipRootDir('proj-123', fixedNow),
    'proj-123-20261221150809-protos',
    'ZIP 根目录名：project_id-time-protos',
  )
  eq(
    buildProtoZipRootDir('  ../!! ', fixedNow),
    'project-20261221150809-protos',
    '非法 project_id 回退默认 ZIP 根目录名',
  )
  eq(
    buildProtoZipRootDirTemplate('proj-123'),
    'proj-123-time-protos',
    'ZIP 根目录提示模板不含跳变时间戳',
  )
  eq(
    buildProtoZipFilename('proj-123', fixedNow),
    'proj-123-20261221150809-protos.zip',
    'ZIP 文件名：project_id-time-protos.zip',
  )
  eq(
    buildProtoZipFilename('  ../!! ', fixedNow),
    'project-20261221150809-protos.zip',
    '非法 project_id 回退默认 ZIP 名',
  )
}

console.log('\n== 5) crc32 / buildStoredZipBytes 往返验证 ==')
{
  const enc = new TextEncoder()
  eq(crc32(enc.encode('123456789')), 0xcbf43926, 'CRC32 标准向量 123456789 === 0xcbf43926')

  const zipBytes = buildStoredZipBytes([
    { path: '../../demo/greeter.proto', data: enc.encode('syntax = "proto3";\nservice Greeter {}\n') },
    { path: '中文目录/common.proto', data: enc.encode('syntax = "proto3";\nmessage Meta { string id = 1; }\n') },
    { path: 'demo/Greeter.proto', data: enc.encode('syntax = "proto3";\n// duplicate case\n') },
  ])
  const parsed = parseStoredZip(zipBytes)
  eq(parsed.length, 3, 'ZIP 包含全部 3 个文件')
  eq(parsed.map((p) => p.name), ['demo/greeter.proto', '中文目录/common.proto', 'demo/Greeter-2.proto'], 'ZIP 内路径消毒且去重')
  yes((parsed[1].flags & 0x0800) !== 0, 'ZIP 声明 UTF-8 文件名标志 0x0800')
  eq(parsed[0].content, 'syntax = "proto3";\nservice Greeter {}\n', '第 1 个文件内容逐字一致')
  eq(parsed[1].content, 'syntax = "proto3";\nmessage Meta { string id = 1; }\n', '第 2 个中文路径文件内容逐字一致')
  eq(parsed[2].content, 'syntax = "proto3";\n// duplicate case\n', '第 3 个重名文件独立保留且内容一致')
}

console.log('\n== 6) import 解析与传递依赖收集 ==')
{
  eq(normalizeProtoImportPath('\\demo\\./sub/../common.proto'), 'demo/common.proto', '归一化反斜杠、./ 与内部 ..')
  eq(normalizeProtoImportPath('../../escape.proto'), '', '拒绝越界 .. 路径')
  eq(isWellKnownProtoImport('google/protobuf/timestamp.proto'), true, '识别 google/protobuf/* 为 well-known')
  eq(isWellKnownProtoImport('demo/common.proto'), false, '非 google/protobuf/* 不是 well-known')

  const importSample = `syntax = "proto3";
package demo.order;
// import "commented/ignored.proto";
/*
import "block/ignored.proto";
*/
import "demo/common.proto";
import public 'shared/public.proto';
import weak "shared/weak.proto";
import option "shared/opt.proto";
import "demo/common.proto";
import "./sub/../extra.proto";
import "../../escape.proto";

message Msg {
  string note = 1 [deprecated = true];
}
`
  eq(
    extractProtoImports(importSample),
    ['demo/common.proto', 'shared/public.proto', 'shared/weak.proto', 'shared/opt.proto', 'extra.proto'],
    '准确提取顶层 import（含 public/weak/option、单双引号、跳过注释与重复项）',
  )

  const orderAsset = makeAsset({
    id: 'order',
    filename: 'order_service.proto',
    relative_path: 'demo/order/order_service.proto',
  })
  const commonAsset = makeAsset({
    id: 'common',
    filename: 'common.proto',
    relative_path: 'demo/common.proto',
  })
  const localTypesAsset = makeAsset({
    id: 'types',
    filename: 'types.proto',
    relative_path: 'demo/order/types.proto',
  })
  const flatBaseAsset = makeAsset({
    id: 'flat',
    filename: 'meta.proto',
    relative_path: '',
  })
  const suffixAsset = makeAsset({
    id: 'suffix',
    filename: 'money.proto',
    relative_path: 'vendor/billing/money.proto',
  })
  const dupA = makeAsset({ id: 'da', filename: 'dup.proto', relative_path: 'a/dup.proto' })
  const dupB = makeAsset({ id: 'db', filename: 'dup.proto', relative_path: 'b/dup.proto' })
  const wktAsset = makeAsset({
    id: 'wkt',
    filename: 'timestamp.proto',
    relative_path: 'google/protobuf/timestamp.proto',
  })

  const pool = [orderAsset, commonAsset, localTypesAsset, flatBaseAsset, suffixAsset, dupA, dupB]
  eq(
    resolveProtoImportAsset('demo/common.proto', orderAsset, pool)?.zipPath,
    'demo/common.proto',
    '精确匹配 relative_path',
  )
  eq(
    resolveProtoImportAsset('types.proto', orderAsset, pool)?.asset.id,
    'types',
    '匹配相对于导入方目录的路径',
  )
  eq(
    resolveProtoImportAsset('billing/money.proto', orderAsset, pool)?.zipPath,
    'vendor/billing/money.proto',
    '唯一后缀匹配',
  )
  const flatMatch = resolveProtoImportAsset('nested/meta.proto', orderAsset, pool)
  eq(flatMatch?.asset.id, 'flat', '唯一 basename 兜底匹配')
  eq(flatMatch?.zipPath, 'nested/meta.proto', '无 relative_path 的兜底匹配使用 import 路径覆盖 zipPath')
  eq(resolveProtoImportAsset('dup.proto', orderAsset, pool), null, '歧义重名 basename 返回 null')
  eq(resolveProtoImportAsset('demo/order/order_service.proto', orderAsset, pool), null, '忽略自引用')

  // 复现用户场景：order_service.proto -> demo/common.proto + google/protobuf/timestamp.proto + 缺失依赖
  const userSources: Record<string, string> = {
    order: 'syntax = "proto3";\nimport "demo/common.proto";\nimport "google/protobuf/timestamp.proto";\nimport "external/missing.proto";\n',
    common: 'syntax = "proto3";\npackage demo.common;\nmessage Money { string currency = 1; }\n',
  }
  const userRes = await resolveTransitiveProtoDependencies(
    [orderAsset],
    [orderAsset, commonAsset],
    async (asset) => userSources[asset.id] || '',
  )
  eq(
    userRes.dependencies.map((d) => ({ id: d.asset.id, zipPath: d.zipPath, requiredBy: d.requiredBy })),
    [{ id: 'common', zipPath: 'demo/common.proto', requiredBy: ['demo/order/order_service.proto'] }],
    '自动附带 demo/common.proto 并保留目录结构',
  )
  eq(userRes.missingImports, ['external/missing.proto'], '忽略 well-known 类型并仅报告缺失外部依赖')

  // 上传了 well-known 文件时仍会匹配打包
  const withWkt = await resolveTransitiveProtoDependencies(
    [orderAsset],
    [orderAsset, commonAsset, wktAsset],
    async (asset) => userSources[asset.id] || '',
  )
  eq(
    withWkt.dependencies.map((d) => d.zipPath),
    ['demo/common.proto', 'google/protobuf/timestamp.proto'],
    '项目内上传了 google/protobuf/timestamp.proto 时正常匹配打包',
  )

  // 传递链 + 菱形 + 环（A -> B, C; B -> D, A; C -> D）与无 relative_path 覆盖
  const nodeA = makeAsset({ id: 'a', filename: 'a.proto', relative_path: 'pkg/a.proto' })
  const nodeB = makeAsset({ id: 'b', filename: 'b.proto', relative_path: 'pkg/b.proto' })
  const nodeC = makeAsset({ id: 'c', filename: 'c.proto', relative_path: 'pkg/c.proto' })
  const nodeD = makeAsset({ id: 'd', filename: 'd.proto', relative_path: '' })
  const graphSources: Record<string, string> = {
    a: 'import "pkg/b.proto";\nimport "pkg/c.proto";\n',
    b: 'import "nested/d.proto";\nimport "pkg/a.proto";\n',
    c: 'import "nested/d.proto";\n',
    d: 'import "pkg/b.proto";\n',
  }
  const graphRes = await resolveTransitiveProtoDependencies(
    [nodeA],
    [nodeA, nodeB, nodeC, nodeD],
    async (asset) => graphSources[asset.id] || '',
  )
  eq(
    graphRes.dependencies.map((d) => d.asset.id),
    ['d', 'b', 'c'],
    '传递、菱形与循环依赖 BFS 正常终止且不重复',
  )
  eq(graphRes.zipPathOverrides, { d: 'nested/d.proto' }, '无 relative_path 依赖记录 zipPathOverrides')
  eq(graphRes.missingImports, [], '全部依赖命中时 missingImports 为空')

  // 已主动勾选的依赖不重复出现在 dependencies 中
  const alreadySelected = await resolveTransitiveProtoDependencies(
    [orderAsset, commonAsset],
    [orderAsset, commonAsset],
    async (asset) => (asset.id === 'order' ? 'import "demo/common.proto";' : ''),
  )
  eq(alreadySelected.dependencies.length, 0, '已主选的依赖不重复加入 dependencies')
}

console.log('\n== 7) 单文件依赖内联 bundleSingleProtoWithDependencies ==')
{
  const orderAsset = makeAsset({
    id: 'order',
    filename: 'order_service.proto',
    relative_path: 'demo/order/order_service.proto',
  })
  const commonAsset = makeAsset({
    id: 'common',
    filename: 'common.proto',
    relative_path: 'demo/common.proto',
  })
  const commonSrc = `syntax = "proto3";
package demo.common;

message Money {
  string currency = 1;
  int64 units = 2;
  int32 nanos = 3;
}

message PageRequest {
  int32 page = 1;
  int32 page_size = 2;
}

message PageResponse {
  int32 page = 1;
  int32 page_size = 2;
  int32 total = 3;
}

message ErrorDetail {
  string code = 1;
  string message = 2;
}
`
  const orderSrc = `syntax = "proto3";
package demo.order;

import "demo/common.proto";

message OrderItem {
  string sku = 1;
  int32 quantity = 2;
  demo.common.Money unit_price = 3;
}

message Order {
  string id = 1;
  string customer_id = 2;
  repeated OrderItem items = 3;
  demo.common.Money total = 4;
  string status = 5;
}

message ListOrdersRequest {
  demo.common.PageRequest page = 1;
  string status = 2;
}

message ListOrdersResponse {
  repeated Order orders = 1;
  demo.common.PageResponse page = 2;
}

service OrderService {
  rpc CreateOrder (Order) returns (Order);
  rpc ListOrders (ListOrdersRequest) returns (ListOrdersResponse);
}
`
  const prunedOrder = pruneProtoSource(orderSrc, [{ service: 'demo.order.OrderService', methodName: 'ListOrders' }])
  yes(prunedOrder.pruned, '先裁剪为仅 ListOrders')
  const bundled = bundleSingleProtoWithDependencies(prunedOrder.content, orderAsset, [
    { asset: commonAsset, zipPath: 'demo/common.proto', source: commonSrc, importedAs: ['demo/common.proto'] },
  ])
  eq(bundled.inlined, true, 'order_service.proto + demo/common.proto 成功内联为单文件')
  eq(extractProtoImports(bundled.content), [], '内联后不再残留任何 import 语句')
  yes(bundled.content.includes('package demo.order;'), '保留主文件 package demo.order')
  yes(bundled.content.includes('message Money'), '内联 Money 定义')
  yes(bundled.content.includes('message PageRequest'), '内联 PageRequest 定义')
  yes(bundled.content.includes('message PageResponse'), '内联 PageResponse 定义')
  yes(bundled.content.includes('Money unit_price = 3;'), '改写 OrderItem.unit_price 类型引用')
  yes(bundled.content.includes('PageRequest page = 1;'), '改写 ListOrdersRequest.page 类型引用')
  yes(bundled.content.includes('PageResponse page = 2;'), '改写 ListOrdersResponse.page 类型引用')
  yes(bundled.content.includes('rpc ListOrders'), '保留所选 RPC ListOrders')
  yes(!bundled.content.includes('rpc CreateOrder'), '未选 RPC 仍保持裁剪')
  yes(bundled.content.includes('// Inlined from demo/common.proto'), '附带来源注释')

  // 跨包同前缀短引用、前导点、嵌套类型、map、oneof、rpc 与注释/字符串保护
  const depComplex = makeAsset({ id: 'dc', filename: 'types.proto', relative_path: 'demo/common/types.proto' })
  const mainComplex = makeAsset({ id: 'mc', filename: 'svc.proto', relative_path: 'demo/order/svc.proto' })
  const depComplexSrc = `syntax = "proto3";
package demo.common;

message Money {
  enum Unit {
    UNIT_UNSPECIFIED = 0;
  }
  string currency = 1;
}
`
  const mainComplexSrc = `syntax = "proto3";
package demo.order;

import "demo/common/types.proto";

// demo.common.Money in comment must stay untouched
message Wrapper {
  string note = 1 [deprecated = true];
  common.Money short_ref = 2;
  .demo.common.Money dot_ref = 3;
  demo.common.Money.Unit nested_ref = 4;
  map<string, demo.common.Money> price_map = 5;
  oneof payload {
    demo.common.Money money_choice = 6;
  }
}

service PriceSvc {
  rpc Quote (demo.common.Money) returns (stream .demo.common.Money);
}
`
  const complexBundled = bundleSingleProtoWithDependencies(mainComplexSrc, mainComplex, [
    { asset: depComplex, zipPath: 'demo/common/types.proto', source: depComplexSrc, importedAs: ['demo/common/types.proto'] },
  ])
  eq(complexBundled.inlined, true, '复杂跨包引用成功内联')
  yes(complexBundled.content.includes('// demo.common.Money in comment must stay untouched'), '注释不被误改写')
  yes(complexBundled.content.includes('Money short_ref = 2;'), '同前缀短引用 common.Money 正确改写')
  yes(complexBundled.content.includes('Money dot_ref = 3;'), '前导点引用 .demo.common.Money 正确改写')
  yes(complexBundled.content.includes('Money.Unit nested_ref = 4;'), '嵌套类型引用 demo.common.Money.Unit 正确改写')
  yes(complexBundled.content.includes('map<string, Money> price_map = 5;'), 'map 值类型引用正确改写')
  yes(complexBundled.content.includes('Money money_choice = 6;'), 'oneof 内类型引用正确改写')
  yes(complexBundled.content.includes('rpc Quote (Money) returns (stream Money);'), 'rpc 入参/出参类型引用正确改写')

  // 顶层 message 重名冲突：自动重命名为 <pkg>_<Name>
  const mainCollisionSrc = `syntax = "proto3";
package demo.order;
import "demo/common.proto";

message Meta {
  string local = 1;
}

message Envelope {
  Meta local_meta = 1;
  demo.common.Meta remote_meta = 2;
}
`
  const depCollisionSrc = `syntax = "proto3";
package demo.common;

message Meta {
  string shared = 1;
}
`
  const collisionBundled = bundleSingleProtoWithDependencies(mainCollisionSrc, orderAsset, [
    { asset: commonAsset, zipPath: 'demo/common.proto', source: depCollisionSrc, importedAs: ['demo/common.proto'] },
  ])
  eq(collisionBundled.inlined, true, '顶层 message 重名冲突时自动重命名并成功内联')
  yes(collisionBundled.content.includes('message demo_common_Meta'), '冲突依赖 message 重命名为 demo_common_Meta')
  yes(collisionBundled.content.includes('Meta local_meta = 1;'), '保留主文件 Meta 引用')
  yes(collisionBundled.content.includes('demo_common_Meta remote_meta = 2;'), '改写远端冲突类型引用')

  // 传递依赖 + 提升 well-known import
  const assetA = makeAsset({ id: 'a', filename: 'a.proto', relative_path: 'svc/a.proto' })
  const assetB = makeAsset({ id: 'b', filename: 'b.proto', relative_path: 'mid/b.proto' })
  const assetC = makeAsset({ id: 'c', filename: 'c.proto', relative_path: 'base/c.proto' })
  const srcA = `syntax = "proto3";
package svc;
import "mid/b.proto";
message Req { mid.Mid m = 1; }
`
  const srcB = `syntax = "proto3";
package mid;
import "base/c.proto";
import "google/protobuf/timestamp.proto";
message Mid {
  base.Base b = 1;
  google.protobuf.Timestamp ts = 2;
}
`
  const srcC = `syntax = "proto3";
package base;
message Base { string id = 1; }
`
  const multiBundled = bundleSingleProtoWithDependencies(srcA, assetA, [
    { asset: assetB, zipPath: 'mid/b.proto', source: srcB, importedAs: ['mid/b.proto'] },
    { asset: assetC, zipPath: 'base/c.proto', source: srcC, importedAs: ['base/c.proto'] },
  ])
  eq(multiBundled.inlined, true, '多跳传递依赖成功内联')
  eq(
    extractProtoImports(multiBundled.content),
    ['google/protobuf/timestamp.proto'],
    '传递依赖中的 google/protobuf/timestamp.proto 被提升至主文件',
  )
  yes(multiBundled.content.includes('Mid m = 1;') && multiBundled.content.includes('Base b = 1;'), '多跳类型引用全部改写')

  // 安全回退用例：proto2/proto3 混用、edition、extend、顶层 enum 值冲突
  const proto2Dep = 'syntax = "proto2";\npackage p2;\nmessage Old { optional string a = 1; }\n'
  eq(
    bundleSingleProtoWithDependencies(orderSrc, orderAsset, [
      { asset: commonAsset, zipPath: 'demo/common.proto', source: proto2Dep, importedAs: ['demo/common.proto'] },
    ]).fallbackReason,
    'syntax_mismatch',
    'proto2 与 proto3 混用时安全回退',
  )
  const editionMain = 'edition = "2023";\npackage ed;\nimport "demo/common.proto";\nmessage X {}\n'
  eq(
    bundleSingleProtoWithDependencies(editionMain, orderAsset, [
      { asset: commonAsset, zipPath: 'demo/common.proto', source: commonSrc, importedAs: ['demo/common.proto'] },
    ]).fallbackReason,
    'syntax_mismatch',
    'edition 语法安全回退',
  )
  const extendDep = 'syntax = "proto3";\npackage ex;\nextend Foo { string bar = 100; }\n'
  eq(
    bundleSingleProtoWithDependencies(orderSrc, orderAsset, [
      { asset: commonAsset, zipPath: 'demo/common.proto', source: extendDep, importedAs: ['demo/common.proto'] },
    ]).fallbackReason,
    'unsupported_extend',
    '含 extend 的依赖安全回退',
  )
  const enumMain = 'syntax = "proto3";\npackage m;\nimport "demo/common.proto";\nenum Status { UNKNOWN = 0; }\n'
  const enumDep = 'syntax = "proto3";\npackage d;\nenum Kind { UNKNOWN = 0; }\n'
  eq(
    bundleSingleProtoWithDependencies(enumMain, orderAsset, [
      { asset: commonAsset, zipPath: 'demo/common.proto', source: enumDep, importedAs: ['demo/common.proto'] },
    ]).fallbackReason,
    'enum_value_collision',
    '顶层 enum 值冲突安全回退',
  )
}

console.log('\n== 8) 批量下载统一内联 prepareProtoDownloadBundle ==')
{
  const commonAsset = makeAsset({ id: 'common', filename: 'common.proto', relative_path: 'demo/common.proto' })
  const orderAsset = makeAsset({ id: 'order', filename: 'order_service.proto', relative_path: 'demo/order/order_service.proto' })
  const invoiceAsset = makeAsset({ id: 'invoice', filename: 'invoice.proto', relative_path: 'billing/invoice.proto' })
  const ledgerAsset = makeAsset({ id: 'ledger', filename: 'ledger.proto', relative_path: 'billing/ledger.proto' })
  const userAsset = makeAsset({ id: 'user', filename: 'user_service.proto', relative_path: 'demo/user/user_service.proto' })
  const legacyDepAsset = makeAsset({ id: 'p2dep', filename: 'legacy.proto', relative_path: 'legacy/legacy.proto' })
  const legacySvcAsset = makeAsset({ id: 'p2svc', filename: 'legacy_svc.proto', relative_path: 'legacy/legacy_svc.proto' })

  const sources: Record<string, string> = {
    common: `syntax = "proto3";
package demo.common;
message Money { string currency = 1; int64 units = 2; }
message PageRequest { int32 page = 1; }
message PageResponse { int32 total = 1; }
`,
    order: `syntax = "proto3";
package demo.order;
import "demo/common.proto";
message Order { demo.common.Money total = 1; }
message ListOrdersRequest { demo.common.PageRequest page = 1; }
message ListOrdersResponse { repeated Order orders = 1; demo.common.PageResponse page = 2; }
service OrderService {
  rpc CreateOrder (Order) returns (Order);
  rpc ListOrders (ListOrdersRequest) returns (ListOrdersResponse);
}
`,
    invoice: `syntax = "proto3";
package billing;
import "demo/common.proto";
message Invoice { demo.common.Money amount = 1; }
service InvoiceService { rpc GetInvoice (Invoice) returns (Invoice); }
`,
    ledger: `syntax = "proto3";
package billing;
import "demo/common.proto";
message Balance { demo.common.Money available = 1; }
service LedgerService { rpc GetBalance (Balance) returns (Balance); }
`,
    user: `syntax = "proto3";
package demo.user;
message User { string id = 1; }
service UserService { rpc GetUser (User) returns (User); }
`,
    p2dep: `syntax = "proto2";
package legacy;
message OldMsg { optional string name = 1; }
`,
    p2svc: `syntax = "proto3";
package legacy;
import "legacy/legacy.proto";
message Wrap { legacy.OldMsg old = 1; }
`,
  }
  const allAssets = [commonAsset, orderAsset, invoiceAsset, ledgerAsset, userAsset, legacyDepAsset, legacySvcAsset]
  const load = async (asset: Asset) => sources[asset.id] || ''

  // 1) 批量下载多个依赖 common.proto 的服务（未勾 common.proto）
  const batchRes = await prepareProtoDownloadBundle(
    [
      {
        asset: orderAsset,
        prune: true,
        selectedApis: [{ id: 'a1', name: 'ListOrders', label: 'demo.order.OrderService/ListOrders', service: 'demo.order.OrderService', methodName: 'ListOrders', useReflection: false }],
      },
      { asset: invoiceAsset, prune: false, selectedApis: [] },
      { asset: ledgerAsset, prune: false, selectedApis: [] },
    ],
    allAssets,
    load,
  )
  eq(batchRes.fallbackDeps.length, 0, '批量内联后无需额外 fallback 依赖文件')
  eq(batchRes.inlinedDepPaths, ['demo/common.proto'], '记录被内联的依赖路径')
  eq(batchRes.files.every((f) => f.inlined), true, '批量 3 个文件全部完成内联')
  eq(extractProtoImports(batchRes.files[0].contentText || ''), [], 'order_service.proto 无 import 残留')
  eq(extractProtoImports(batchRes.files[1].contentText || ''), [], 'invoice.proto 无 import 残留')
  eq(extractProtoImports(batchRes.files[2].contentText || ''), [], 'ledger.proto 无 import 残留')
  yes(
    (batchRes.files[0].contentText || '').includes('rpc ListOrders')
      && !(batchRes.files[0].contentText || '').includes('rpc CreateOrder'),
    '批量内联同时保持 order_service.proto 的 RPC 裁剪',
  )

  // 2) 全选场景：即使 common.proto 本身也在主选列表，所有服务文件仍必须独立完成内联
  const selectAllRes = await prepareProtoDownloadBundle(
    [
      { asset: orderAsset, prune: false, selectedApis: [] },
      { asset: invoiceAsset, prune: false, selectedApis: [] },
      { asset: ledgerAsset, prune: false, selectedApis: [] },
      { asset: commonAsset, prune: false, selectedApis: [] },
      { asset: userAsset, prune: false, selectedApis: [] },
    ],
    allAssets,
    load,
  )
  const byId = new Map(selectAllRes.files.map((f) => [f.asset.id, f]))
  eq(byId.get('order')?.inlined, true, '全选时 order_service.proto 仍完成内联')
  eq(byId.get('invoice')?.inlined, true, '全选时 invoice.proto 仍完成内联')
  eq(byId.get('ledger')?.inlined, true, '全选时 ledger.proto 仍完成内联')
  eq(extractProtoImports(byId.get('invoice')?.contentText || ''), [], '全选时 invoice.proto 无 import 残留')
  eq(byId.get('common')?.inlined, false, 'common.proto 自身无依赖保持原样')
  eq(byId.get('common')?.contentText, null, 'common.proto 保持原字节')
  eq(byId.get('user')?.inlined, false, 'user_service.proto 无依赖保持原样')

  // 3) 混合批量：可内联文件照常内联，语法不兼容文件回退并带出 fallbackDeps
  const mixedRes = await prepareProtoDownloadBundle(
    [
      { asset: orderAsset, prune: false, selectedApis: [] },
      { asset: legacySvcAsset, prune: false, selectedApis: [] },
    ],
    allAssets,
    load,
  )
  eq(mixedRes.files[0].inlined, true, '混合批量中 order_service.proto 仍完成内联')
  eq(mixedRes.files[1].inlined, false, '混合批量中 proto2 依赖文件安全回退')
  eq(mixedRes.fallbackDeps.map((d) => d.asset.id), ['p2dep'], '回退文件的本地依赖进入 fallbackDeps')
}

console.log('\n== 9) 组件静态契约 ==')
{
  const read = (rel: string): string => readFileSync(new URL(`../${rel}`, import.meta.url), 'utf8')
  const dialogSrc = read('src/components/workbench/ProtoDownloadDialog.vue')
  const specBarSrc = read('src/components/workbench/GrpcSpecBar.vue')
  const tryCardSrc = read('src/components/workbench/TryGrpcCard.vue')
  const apiDetailSrc = read('src/views/ApiDetailView.vue')
  const tryRunnerSrc = read('src/components/workbench/TryRunner.vue')

  yes(dialogSrc.includes('fetchAssetBlob'), 'ProtoDownloadDialog 走带鉴权的 fetchAssetBlob')
  yes(dialogSrc.includes('prepareProtoDownloadBundle') && dialogSrc.includes('pdd-api-list'),
    'ProtoDownloadDialog 支持两级接口勾选与统一批量裁剪/内联')
  yes(dialogSrc.includes('pdd-dep-notice') && dialogSrc.includes('pdd-missing-notice'),
    'ProtoDownloadDialog 展示依赖与缺失提示')
  yes(dialogSrc.includes('buildSingleProtoFilename') && dialogSrc.includes('buildProtoZipRootDir(props.projectId'),
    'ProtoDownloadDialog 使用统一的单文件与 ZIP 命名规则')
  yes(!/\/api\/projects\/.*download=true/.test(dialogSrc), 'ProtoDownloadDialog 不拼接直链下载 URL')
  yes(!/#[0-9a-fA-F]{3,6}\b/.test(dialogSrc), 'ProtoDownloadDialog 不写死颜色字面量')
  yes(specBarSrc.includes('proto-download-dialog') && specBarSrc.includes('protocol.grpcDownloadProto'),
    'GrpcSpecBar 固定挂载 ProtoDownloadDialog 与下载按钮')
  yes(specBarSrc.includes(':current-api-id="props.currentApiId"'),
    'GrpcSpecBar 向 ProtoDownloadDialog 透传 current-api-id')
  yes(!/class="gsb-download-btn"[\s\S]{0,120}:disabled="[^"]*readonly/.test(specBarSrc),
    'GrpcSpecBar 下载按钮不受 readonly 禁用（viewer 可下载）')
  yes(!/class="gsb-download-btn"[\s\S]{0,120}useReflection/.test(specBarSrc),
    'GrpcSpecBar 下载按钮不受 use_reflection 控制')
  yes(tryCardSrc.includes('proto-download-dialog') && tryCardSrc.includes('protocol.grpcDownloadProto'),
    'TryGrpcCard 固定挂载 ProtoDownloadDialog 与下载按钮')
  yes(tryCardSrc.includes(':current-api-id="props.currentApiId"'),
    'TryGrpcCard 向 ProtoDownloadDialog 透传 current-api-id')
  yes(tryCardSrc.includes('protocol.tryGrpcProtoHintReflectionOff'),
    'TryGrpcCard 未开启反射时切换强化提示文案')
  yes(!/#[0-9a-fA-F]{3,6}\b/.test(tryCardSrc), 'TryGrpcCard 不写死颜色字面量')
  yes(apiDetailSrc.includes(':project-code="workbenchProjectCode"') && apiDetailSrc.includes(':current-api-id="apiId"'),
    'ApiDetailView 向 GrpcSpecBar 透传 project-code 与 current-api-id')
  yes(tryRunnerSrc.includes(':project-id="props.projectId || \'\'"') && tryRunnerSrc.includes(':current-api-id="props.apiId || \'\'"'),
    'TryRunner 向 TryGrpcCard 透传 project-id 与 current-api-id')
}

console.log(`\n${pass + fail} 条断言：${pass} 通过 / ${fail} 失败`)
if (fail > 0) process.exit(1)
console.log('全部通过')
