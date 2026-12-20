"""负载期间从 MySQL 侧量 `Threads_connected`，直接验证「DB 池是否被打满」。

    cd backend && .venv/bin/python ../scripts/concurrency_db_probe.py 20

池上限 = pool_size 5 + max_overflow 10 = 15，所以探针本身会占 1 条：
**峰值 16 = 打满**。改动的验收目标就是这个数字降下来。
"""
import asyncio
import sys
import time
import httpx
from sqlalchemy import text
from app.db import engine
from app.security import create_access_token

N = int(sys.argv[1]) if len(sys.argv) > 1 else 20
USER = sys.argv[2] if len(sys.argv) > 2 else "zxw"
PROJECT_ID = int(sys.argv[3]) if len(sys.argv) > 3 else 2

async def connections():
    async with engine.connect() as c:
        rows = (await c.execute(text(
            "SHOW GLOBAL STATUS LIKE 'Threads_connected'"))).all()
        return int(rows[0][1])

async def main():
    h = {"Authorization": f"Bearer {create_access_token(USER)}"}
    tpl = "${faker.name()}" * 3000
    peak, samples = 0, []
    async with httpx.AsyncClient(timeout=40, trust_env=False,
                                 limits=httpx.Limits(max_connections=N+8)) as c:
        base = await connections()
        print("空闲 Threads_connected:", base)
        stop = asyncio.Event()
        async def probe():
            while not stop.is_set():
                n = await connections()
                samples.append(n)
                await asyncio.sleep(0.15)
        p = asyncio.create_task(probe())
        results = await asyncio.gather(*(
            c.post("http://127.0.0.1:8000/api/template/preview", headers=h,
                   json={"template": tpl, "mode": "text", "project_id": 2,
                         "request": {"method": "GET", "path": "/"}})
            for _ in range(N)), return_exceptions=True)
        stop.set(); await p
        peak = max(samples) if samples else 0
    ok = sum(1 for r in results if not isinstance(r, Exception) and r.status_code == 200 and r.json().get("ok"))
    busy = sum(1 for r in results if not isinstance(r, Exception) and r.status_code == 200
               and not r.json().get("ok") and (r.json().get("error") or {}).get("code") == "render_busy")
    print(f"并发={N}  成功={ok}  render_busy={busy}")
    print(f"负载期 Threads_connected: 峰值={peak}  中位={sorted(samples)[len(samples)//2]}  采样={len(samples)}次")
    print(f"连接增量: 峰值-空闲 = {peak-base}")
asyncio.run(main())
