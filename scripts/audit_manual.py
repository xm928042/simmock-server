#!/usr/bin/env python3
"""手册-前端-AI 规范卡三方对账。任一断裂 exit 1 并报文件:行。"""
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
MANUAL_ZH = ROOT / "docs" / "user-manual.md"
MANUAL_EN = ROOT / "docs" / "user-manual.en.md"
AI_GUIDE_DIR = ROOT / "docs" / "ai-guide"
fails = []


def extract_anchors(path: Path) -> set[str]:
    if not path.exists():
        fails.append(f"缺少手册文件：{path.relative_to(ROOT)}")
        return set()
    content = path.read_text(encoding="utf-8")
    heads = re.findall(r"^#{2,3} (.+?)[（(]([a-z0-9-]+)[）)]\s*$", content, re.M)
    return {slug for _, slug in heads}


anchors_zh = extract_anchors(MANUAL_ZH)
anchors_en = extract_anchors(MANUAL_EN)
required_anchors = [
    "quickstart",
    "recipes",
    "template-syntax",
    "expressions",
    "data-bank",
    "preview-pane",
    "ai-assist",
    "multi-protocol",
    "ai-assistant-capability",
    "ai-assistant-scope",
]
for need in required_anchors:
    if need not in anchors_zh:
        fails.append(f"docs/user-manual.md: 缺少必需锚点 `{need}`")
    if need not in anchors_en:
        fails.append(f"docs/user-manual.en.md: 缺少必需锚点 `{need}`")

# 前端静态 anchor="slug" 检查（从 ManualDrawer.vue 与 manualSlug.ts 读取别名）
static_used = set()
dynamic_hints = []
aliases = {}
for alias_source in [
    ROOT / "frontend" / "src" / "utils" / "manualSlug.ts",
    ROOT / "frontend" / "src" / "components" / "workbench" / "ManualDrawer.vue",
]:
    if alias_source.exists():
        _m = re.search(
            r"ANCHOR_ALIASES[^=]*=\s*\{([^}]*)\}",
            alias_source.read_text(encoding="utf-8", errors="ignore"),
        )
        if _m:
            aliases.update(dict(re.findall(r"['\"]([^'\"]+)['\"]\s*:\s*['\"]([^'\"]+)['\"]", _m.group(1))))

for p in sorted((ROOT / "frontend" / "src").rglob("*.vue")):
    t = p.read_text(encoding="utf-8", errors="ignore")
    static_used.update(re.findall(r'(?<![-\w:])anchor="([^"]+)"', t))
    for m in re.finditer(r':\s*anchor\s*=\s*["\']([^"\']+)["\']', t):
        ln = t.count("\n", 0, m.start()) + 1
        dynamic_hints.append(f"{p.relative_to(ROOT)}:{ln} :anchor=\"{m.group(1)}\"")

for lang_label, anchors in [("user-manual.md", anchors_zh), ("user-manual.en.md", anchors_en)]:
    missing = {aliases.get(a, a) for a in static_used} - anchors
    for a in sorted(missing):
        fails.append(f"frontend: anchor {a} 在 {lang_label} 中无对应 heading")

# AI 指导规范卡完整性检查
required_guides = [
    "template-syntax.md",
    "protocol-graphql.md",
    "protocol-sse.md",
    "protocol-ws.md",
    "protocol-grpc.md",
    "workflow-orchestration.md",
    "log-diagnosis.md",
    "data-bank-and-steps.md",
]
for name in required_guides:
    gp = AI_GUIDE_DIR / name
    if not gp.exists() or not gp.read_text(encoding="utf-8").strip():
        fails.append(f"docs/ai-guide/{name}: 文件缺失或为空")

if dynamic_hints:
    print("HINT: 动态 :anchor= 需人工核对（只提示，不判失败）：")
    print("\n".join(f"  {h}" for h in dynamic_hints))
print("\n".join(fails) if fails else "OK: 手册-前端-AI规范卡三方对账通过")
sys.exit(1 if fails else 0)
