"""模板工具接口的并发探针：目标接口成败分布 + 无关 DB 接口延迟（双轨采样）。

    cd backend && .venv/bin/python ../scripts/concurrency_probe.py --n 20 --placeholders 3000

⚠️ 必须用 `127.0.0.1` 而不是 `localhost`：macOS 系统代理会把 localhost 的
httpx 请求劫持成 502（`trust_env=True` 时），表现为全量 JSONDecodeError，
很容易误读成"服务被打挂"。
"""
import argparse
import asyncio
import time
import httpx

from app.security import create_access_token

BASE = "http://127.0.0.1:8000"



def pct(xs, p):
    if not xs:
        return 0.0
    xs = sorted(xs)
    k = min(len(xs) - 1, int(round((p / 100) * (len(xs) - 1))))
    return xs[k]


async def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--n", type=int, default=20)
    ap.add_argument("--placeholders", type=int, default=3000)
    ap.add_argument("--poll-ms", type=int, default=100)
    ap.add_argument("--user", default="zxw", help="签发 token 用的用户名")
    ap.add_argument("--project-id", type=int, default=2, help="预览要读变量的项目 id")
    args = ap.parse_args()

    token = create_access_token(args.user)
    headers = {"Authorization": f"Bearer {token}"}
    tpl = "${faker.name()}" * args.placeholders
    print(f"并发={args.n}  模板={len(tpl)//1024} KB / {args.placeholders} 占位符  项目={args.project_id}")

    limits = httpx.Limits(max_connections=args.n + 8, max_keepalive_connections=args.n + 8)
    timeout = httpx.Timeout(40.0)
    poll_lat, poll_err = [], []

    async def poll(stop: asyncio.Event, client: httpx.AsyncClient):
        while not stop.is_set():
            t0 = time.perf_counter()
            try:
                r = await client.get(f"{BASE}/api/projects", headers=headers)
                poll_lat.append((time.perf_counter() - t0) * 1000)
                if r.status_code != 200:
                    poll_err.append(r.status_code)
            except Exception as e:
                poll_lat.append((time.perf_counter() - t0) * 1000)
                poll_err.append(type(e).__name__)
            await asyncio.sleep(args.poll_ms / 1000)

    async def one(client: httpx.AsyncClient, i: int):
        t0 = time.perf_counter()
        try:
            r = await client.post(
                f"{BASE}/api/template/preview",
                headers=headers,
                json={"template": tpl, "mode": "text",
                      "request": {"method": "GET", "path": "/"},
                      "project_id": args.project_id},
            )
            dt = (time.perf_counter() - t0) * 1000
            body = r.json()
            if r.status_code != 200:
                return ("http_" + str(r.status_code), dt, None)
            if body.get("ok"):
                return ("ok", dt, None)
            return ((body.get("error") or {}).get("code", "unknown"), dt, None)
        except Exception as e:
            return (type(e).__name__, (time.perf_counter() - t0) * 1000, None)

    async with httpx.AsyncClient(limits=limits, timeout=timeout, trust_env=False) as client:
        stop = asyncio.Event()
        pt = asyncio.create_task(poll(stop, client))
        await asyncio.sleep(0.3)
        t0 = time.perf_counter()
        results = await asyncio.gather(*(one(client, i) for i in range(args.n)))
        wall = time.perf_counter() - t0
        stop.set()
        await pt
        # 结束后探活
        try:
            alive = (await client.get(f"{BASE}/api/projects", headers=headers)).status_code
        except Exception as e:
            alive = type(e).__name__

    kinds = {}
    for k, _, _ in results:
        kinds[k] = kinds.get(k, 0) + 1
    lat = [d for _, d, _ in results]
    print(f"\n预览请求: 墙钟 {wall:.2f}s")
    print("  结果分布:", kinds)
    print(f"  延迟 p50={pct(lat,50):.0f}ms p95={pct(lat,95):.0f}ms max={max(lat):.0f}ms")
    print(f"\n并发轮询 /api/projects（每 {args.poll_ms}ms）: {len(poll_lat)} 次, 失败 {len(poll_err)}")
    print(f"  延迟 p50={pct(poll_lat,50):.0f}ms p95={pct(poll_lat,95):.0f}ms max={max(poll_lat) if poll_lat else 0:.0f}ms")
    print(f"  >1000ms 的次数: {sum(1 for x in poll_lat if x > 1000)}")
    print(f"\n结束后探活: {alive}")


asyncio.run(main())
