# Showcase assets

`docs/showcase/assets/` 是 README 里界面演示素材的唯一来源：8 个 GIF、12 张截图和 `manifest.json`。
全部素材从真实运行的系统录制，不使用合成图或伪造数据。

## 前置条件

1. 服务已启动：项目根目录执行 `./dev-start.sh`（前端 `:5173`、后端 `:8000`、MySQL `:13306`）。
2. 后端可用管理员登录（默认 `admin / SimMockDev!2026`）。
3. 录制账号能创建项目、接口、Stub、SQLite 数据源和数据银行操作。
4. 本机装有 Playwright（`frontend/node_modules`，`npm install` 后自带 Chromium 与 ffmpeg）。
5. 构建依赖：Node ≥ 18、Python 3.13 环境里的 Pillow，以及可用的 CJK 字体。
   `run.sh` 启动时会预检 node / Playwright / ffmpeg / Pillow / 字体，缺失会直接报出是哪一项。

平台说明：本仓库只在 **macOS** 上实测过。Linux（含 CI）需要：

- 把 `ffmpeg` 放进 `PATH`（Playwright 的 macOS 缓存目录不存在；`build_assets.find_ffmpeg` 会回退到 PATH）；
- 安装 CJK 字体：`fonts-noto-cjk` 或 `fonts-wqy-zenhei`；
- 西文字体建议安装 `fonts-dejavu`（多数发行版默认已带）。

## 一键重跑

```bash
scripts/showcase/run.sh
```

脚本依次执行：

1. 预检本机依赖（node / Playwright / ffmpeg / Pillow / 字体）。
2. `scripts/showcase/seed_demo.py`：幂等创建中英双语展示项目（`showcase-zh-orders` / `showcase-en-orders`）、目录、接口、Stub、SQLite 数据源、数据银行操作与变量，并补足调用日志。
   SQLite 文件写在 `scripts/showcase/.work/`；若系统设置 `sqlite_data_dir` 非空，路径必须落在该目录内，否则直接失败。
3. 校验 `seed.json`：两种语言都存在，且数据银行操作 `executed=true`（4xx 会记录 `bank.error` 并让脚本失败，不会录出空变量表）。
4. `record.mjs --check` 与 `scenes.test.mjs`：录制前先自检 seed 与场景定义。
5. `scripts/showcase/record.mjs --lang zh|en`：用 Playwright 录制 4 个场景（webm）与 6 张截图（png）。
6. `scripts/showcase/build_assets.py`：抽帧、加字幕、组装 GIF、生成 `manifest.json`。
7. `pytest scripts/showcase --noconftest`：素材引用、体积、首帧与构建逻辑的回归测试。

也可以分步执行，用 `--lang`、`--only`、`--seed`、`--out` 控制范围。

## 产物

```
docs/showcase/assets/
├── manifest.json          # 每个素材的 path / size / frames / caption / degraded
├── zh/
│   ├── hero.gif ...
│   └── shots/shot-*.png
└── en/
    ├── hero.gif ...
    └── shots/shot-*.png
```

`manifest.json` 中 `degraded: true` 表示该场景压不到 4MB，已改为同名 `.png` 静态图；README 需按
manifest 引用 `.png`。每语言最多允许 1 个降级场景，超出会直接失败。

## 体积门禁

| 类型 | 上限 |
|------|------|
| 单个 GIF | 4 MB |
| 单张截图 | 500 KB |
| 全部素材合计 | 25 MB |

构建时会自动降档（帧率 10 → 8 → 6 → 5，分辨率 1200x750 → 720x450）；仍超限才降级为静态图。
不要通过删截图或手改 manifest 绕过门禁。

## 清理

`scripts/showcase/.work/` 是录制与构建的临时目录（webm、抽帧、seed.json），不提交到版本库。
需要重新录制时直接删除该目录即可。
