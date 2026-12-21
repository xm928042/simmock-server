#!/usr/bin/env node
/**
 * SimMock 本地开发入口代理（默认监听 :5173）。
 *
 * 背景：Vite 开发服务器只支持 HTTP/1.1，无法承载 gRPC（HTTP/2 h2c）。
 * 为了让 SimMock / grpcurl 直接通过用户入口 `localhost:5173` 调试 gRPC Mock，
 * 本进程监听 FRONTEND_PORT，并按每条连接的首字节分流：
 *   - HTTP/2（h2c / gRPC，前缀 `PRI * HTTP/2.0...`）→ 内部 HTTP/2 服务转发到后端 Mock 网关（默认 127.0.0.1:8000）；
 *   - 其余（HTTP/1.1 页面、/api、/mock、SSE、Vite HMR WebSocket 等）→ 原始 TCP 透传到内部 Vite 端口。
 *
 * 零第三方依赖（仅 Node 内置 net/http2），由 dev-start.sh 自动拉起。
 *
 * 环境变量：
 *   PROXY_HOST / PROXY_PORT                     对外监听（默认 127.0.0.1:5173）
 *   VITE_HOST / VITE_INTERNAL_PORT              内部 Vite 实际端口（默认 127.0.0.1:5174）
 *   BACKEND_HOST / BACKEND_PORT                 后端 Mock 网关（默认 127.0.0.1:8000）
 */
import http2 from 'node:http2'
import net from 'node:net'

const PROXY_HOST = process.env.PROXY_HOST || '127.0.0.1'
const PROXY_PORT = Number(process.env.PROXY_PORT || 5173)
const VITE_HOST = process.env.VITE_HOST || '127.0.0.1'
const VITE_INTERNAL_PORT = Number(process.env.VITE_INTERNAL_PORT || 5174)
const BACKEND_HOST = process.env.BACKEND_HOST || '127.0.0.1'
const BACKEND_PORT = Number(process.env.BACKEND_PORT || 8000)

const H2_PREFACE = Buffer.from('PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n')
const HOP_BY_HOP = new Set([
  'connection',
  'keep-alive',
  'proxy-connection',
  'transfer-encoding',
  'upgrade',
  'host',
])

/** 原始 TCP 透传：连接上游后再回放已读取的首包并双向 pipe，避免 unshift 竞态。 */
function forwardRaw(socket, buffered, host, port) {
  socket.pause()
  const upstream = net.connect(port, host, () => {
    if (socket.destroyed) {
      upstream.destroy()
      return
    }
    if (buffered.length > 0) upstream.write(buffered)
    socket.pipe(upstream)
    upstream.pipe(socket)
    socket.resume()
  })
  upstream.on('error', () => socket.destroy())
  socket.on('close', () => upstream.destroy())
}

function respondGrpcUnavailable(stream, message) {
  if (stream.headersSent || stream.destroyed || stream.closed) return
  stream.respond({
    ':status': 200,
    'content-type': 'application/grpc',
    'grpc-status': '14',
    'grpc-message': encodeURIComponent(message),
  })
  stream.end()
}

/** 内部 h2c 服务：把每条 HTTP/2 stream 原样转发到后端 Mock 网关。 */
const h2Server = http2.createServer()

h2Server.on('session', (session) => {
  const upstream = http2.connect(`http://${BACKEND_HOST}:${BACKEND_PORT}`)
  // 无监听器时 session 错误会抛到主进程导致退出
  upstream.on('error', () => {
    try {
      session.close()
    } catch {
      /* ignore */
    }
  })
  session.on('error', () => {})
  session.on('close', () => {
    try {
      upstream.close()
    } catch {
      /* ignore */
    }
  })
  session.simmockUpstream = upstream
})

h2Server.on('stream', (stream, headers) => {
  stream.on('error', () => {})
  const upstream = stream.session?.simmockUpstream
  if (!upstream || upstream.closed || upstream.destroyed) {
    respondGrpcUnavailable(stream, 'backend mock gateway unavailable')
    return
  }

  const reqHeaders = {
    ':method': headers[':method'] || 'POST',
    ':path': headers[':path'] || '/',
    ':scheme': 'http',
  }
  if (headers[':authority']) reqHeaders[':authority'] = headers[':authority']
  for (const [key, value] of Object.entries(headers)) {
    if (key.startsWith(':') || HOP_BY_HOP.has(key)) continue
    reqHeaders[key] = value
  }

  const upReq = upstream.request(reqHeaders)
  let responded = false
  let upstreamEnded = false
  const trailers = {}

  upReq.on('response', (resHeaders) => {
    responded = true
    const outHeaders = {}
    for (const [key, value] of Object.entries(resHeaders)) {
      if (key === 'connection' || key === 'keep-alive' || key === 'transfer-encoding' || key === 'upgrade') {
        continue
      }
      outHeaders[key] = value
    }
    try {
      stream.respond(outHeaders, { waitForTrailers: true })
      stream.once('wantTrailers', () => {
        try {
          stream.sendTrailers(trailers)
        } catch {
          /* 客户端已断开 */
        }
      })
    } catch {
      /* 客户端已断开 */
    }
  })
  upReq.on('trailers', (value) => Object.assign(trailers, value))
  upReq.on('data', (chunk) => {
    if (!stream.write(chunk)) upReq.pause()
  })
  stream.on('drain', () => upReq.resume())
  upReq.on('end', () => {
    upstreamEnded = true
    try {
      stream.end()
    } catch {
      /* ignore */
    }
  })
  upReq.on('error', () => {
    if (!responded) respondGrpcUnavailable(stream, 'backend mock gateway request failed')
    else {
      try {
        stream.close(http2.constants.NGHTTP2_INTERNAL_ERROR)
      } catch {
        /* ignore */
      }
    }
  })

  stream.on('data', (chunk) => {
    if (!upReq.write(chunk)) stream.pause()
  })
  upReq.on('drain', () => stream.resume())
  stream.on('end', () => upReq.end())
  stream.on('close', () => {
    if (!upstreamEnded && !upReq.closed && !upReq.destroyed) {
      try {
        upReq.close()
      } catch {
        /* ignore */
      }
    }
  })
})

/** 对外入口：嗅探连接首包，HTTP/2 走 h2c 转发，其余全部透传给 Vite。 */
let h2InternalPort = 0

function handleEntryConnection(socket) {
  socket.on('error', () => {})
  let buffered = Buffer.alloc(0)
  let decided = false

  const decide = (protocol) => {
    if (decided) return
    decided = true
    clearTimeout(timer)
    socket.removeListener('data', onData)
    if (protocol === 'h2') {
      forwardRaw(socket, buffered, '127.0.0.1', h2InternalPort)
    } else {
      forwardRaw(socket, buffered, VITE_HOST, VITE_INTERNAL_PORT)
    }
  }

  const onData = (chunk) => {
    buffered = Buffer.concat([buffered, chunk])
    if (buffered.length > 0 && buffered[0] !== 0x50 /* 'P' */) {
      decide('http1')
      return
    }
    if (buffered.length >= H2_PREFACE.length) {
      decide(buffered.subarray(0, H2_PREFACE.length).equals(H2_PREFACE) ? 'h2' : 'http1')
      return
    }
    if (!H2_PREFACE.subarray(0, buffered.length).equals(buffered)) decide('http1')
  }

  const timer = setTimeout(() => {
    if (decided || socket.destroyed) return
    if (buffered.length > 0) decide('http1')
    else socket.destroy()
  }, 5000)
  timer.unref?.()

  socket.on('data', onData)
}

const entryServers = []

/** 在指定地址上监听入口端口；返回是否成功（失败原因由调用方决定是否致命）。 */
function listenEntry(host) {
  return new Promise((resolve) => {
    const srv = net.createServer(handleEntryConnection)
    const onError = (err) => resolve({ ok: false, err })
    srv.once('error', onError)
    srv.listen(PROXY_PORT, host, () => {
      srv.removeListener('error', onError)
      srv.on('error', () => {})
      entryServers.push(srv)
      resolve({ ok: true })
    })
  })
}

function shutdown() {
  for (const srv of entryServers) {
    try {
      srv.close()
    } catch {
      /* ignore */
    }
  }
  try {
    h2Server.close()
  } catch {
    /* ignore */
  }
  process.exit(0)
}
process.on('SIGINT', shutdown)
process.on('SIGTERM', shutdown)

h2Server.listen(0, '127.0.0.1', async () => {
  h2InternalPort = h2Server.address().port
  const primary = await listenEntry(PROXY_HOST)
  if (!primary.ok) {
    console.error(`[dev-proxy] listen ${PROXY_HOST}:${PROXY_PORT} failed: ${primary.err.message}`)
    process.exit(1)
  }
  // 部分桌面客户端 / Electron 的 `localhost` 可能优先解析到 ::1，因此顺带监听 IPv6 回环
  let extra = ''
  if (PROXY_HOST === '127.0.0.1') {
    const v6 = await listenEntry('::1')
    if (v6.ok) extra = ` + [::1]:${PROXY_PORT}`
  }
  console.log(
    `[dev-proxy] http://${PROXY_HOST}:${PROXY_PORT}${extra} -> vite ${VITE_HOST}:${VITE_INTERNAL_PORT} (HTTP/1.1) | gRPC h2c -> ${BACKEND_HOST}:${BACKEND_PORT}`,
  )
})
