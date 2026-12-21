#!/usr/bin/env python3
"""SimMock 全仓命名审计 —— 单一真源。

任务：把仓库内所有 ``mockapi`` / ``mockplat`` 标识统一为 ``simmock``，
本脚本是「哪些文件还有旧名」的唯一判据：
- ``scan(root)`` 遍历 ``git ls-files`` 全部受管文件 + ``EXTRA_PATHS``
  （未入库的 ``backend/.env``），逐文件产出 ``FileReport``；
- 命中 spec 单条正则（大小写不敏感 + 词边界）即 FAIL，豁免目录除外；
- CLI 输出 JSON / markdown（一行一文件），有 FAIL 时退出码 1。

规则口径（spec「改名规则必须 sound」）：
  (?i)mock(?:api|plat)(?![A-Za-z0-9])
  - mockuser / mockpass（后随字母数字）不命中；
  - /mock/{code}（无 api/plat 后缀）不命中；
  - 大小写形态 MOCKAPI_ / mockapi- / mockapi: / mockapi. 全覆盖。
"""

from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
from dataclasses import dataclass, field
from pathlib import Path

TOKENS: tuple[re.Pattern[str], ...] = (
    re.compile(r"(?i)mock(?:api|plat)(?![A-Za-z0-9])"),
)
# 品牌旧名与旧技术标识分开：前者不随 ALLOWLIST_DIRS 放行，也不能被同一行
# 的真实工作目录路径洗白；后者继续按历史目录/精确行区间处理。
BRAND_TOKENS: tuple[re.Pattern[str], ...] = (
    re.compile(r"(?i)mockplat(?:from|form)(?![A-Za-z0-9])"),
)
PATH_BRAND_TOKEN = re.compile(r"(?i)Ww-MockPlat(?:from|form)(?![A-Za-z0-9])")

# 品牌命中的精确豁免：(路径, 行号, 完整行文本)。插入/改写任一字符都不再命中；
# 只用于负向断言、规则自述与「完整真实路径里恰好包含旧词形」的历史说明。
BRAND_LINE_EXEMPTIONS: tuple[tuple[str, int, str], ...] = ()

# 豁免目录：历史过程文档已归档到 tag archive/docs-2026-11 并移出主分支，
# 现行分支不再豁免任何目录（全仓受管文件均须通过命名审计）。
ALLOWLIST_DIRS: tuple[str, ...] = ()

# 行级豁免：(文件路径, 行首 1-based, 行尾 1-based) 区间内的旧名命中不判 FAIL。
# 只用于「语义上必须保留旧名」的位置，每条带理由；区间外一律照常 FAIL。
ALLOWED_TOKEN_RANGES: tuple[tuple[str, int, int, str], ...] = (
    # 本脚本 docstring 描述规则本身必须引用旧名
    ("scripts/simmock-naming-audit.py", 1, 60, "规则自述与精确路径豁免清单"),
)

# 不入库但必须被审计的文件（换名后 dev server 靠它起得来）。
EXTRA_PATHS: tuple[str, ...] = ("backend/.env",)

# 按扩展名跳过的二进制/生成物（报告里标注 skipped-binary）。
BINARY_SUFFIXES: frozenset[str] = frozenset(
    {".png", ".jpg", ".jpeg", ".gif", ".webp", ".ico", ".woff", ".woff2",
     ".ttf", ".eot", ".mp3", ".mp4", ".zip", ".gz", ".tar", ".pdf",
     ".pyc", ".so", ".dylib", ".bin", ".lockb"}
)

MAX_TEXT_BYTES = 2 * 1024 * 1024  # 超过按 skipped-binary 处理
MAX_RANGE_WIDTH = 200  # 行级豁免区间宽度上限；与 pytest 守卫同源


@dataclass
class FileReport:
    path: str
    hits: list[str] = field(default_factory=list)
    status: str = "PASS"  # PASS | FAIL
    reason: str = ""

    @property
    def exempted(self) -> bool:
        return any(self.path.startswith(d) for d in ALLOWLIST_DIRS)


def is_brand_hit(path: str, lineno: int, line: str) -> bool:
    """品牌旧名判据：剔除真实 Ww- 路径后仍有命中，且不是精确行文本豁免。"""
    if not any(
        pattern.search(PATH_BRAND_TOKEN.sub("", line)) for pattern in BRAND_TOKENS
    ):
        return False
    return (lineno, line) not in {
        (exempt_lineno, text_line)
        for exempt_path, exempt_lineno, text_line in BRAND_LINE_EXEMPTIONS
        if exempt_path == path
    }


def _brand_exemption_violation(rel: str, lines: list[str]) -> str | None:
    """精确行文本豁免必须仍然指向同一行；行号漂移或文本改写即 fail-closed。"""
    for path, lineno, text_line in BRAND_LINE_EXEMPTIONS:
        if path != rel:
            continue
        if lineno < 1 or lineno > len(lines) or lines[lineno - 1] != text_line:
            return f"brand-exemption-mismatch {lineno}"
        if not any(
            pattern.search(PATH_BRAND_TOKEN.sub("", lines[lineno - 1]))
            for pattern in BRAND_TOKENS
        ):
            return f"brand-exemption-dead {lineno}"
    return None


def _range_violation(
    ranges: list[tuple[str, int, int, str]], lines: list[str]
) -> str | None:
    """行级豁免自身的有效性也由扫描器判定，不能只靠 pytest 守卫。"""
    for _path, lo, hi, _reason in ranges:
        if not (1 <= lo <= hi):
            return f"invalid-range {lo}-{hi}"
        if hi - lo + 1 > MAX_RANGE_WIDTH:
            return f"range-too-wide {lo}-{hi}"
        if hi >= len(lines):
            return f"range-touches-eof {lo}-{hi}"
        if not any(
            pattern.search(lines[lineno - 1])
            for lineno in range(lo, hi + 1)
            for pattern in TOKENS
        ):
            return f"dead-range {lo}-{hi}"
    return None


def _managed_files(root: Path) -> list[str]:
    out = subprocess.run(
        ["git", "ls-files", "-z"], cwd=root, capture_output=True, check=True
    )
    return [p.decode("utf-8") for p in out.stdout.split(b"\0") if p]


def scan(root: Path) -> list[FileReport]:
    """逐文件审计。不允许用「整仓 grep 一次」代替：每个文件一条独立记录。"""
    root = root.resolve()
    reports: list[FileReport] = []

    paths = _managed_files(root) + [p for p in EXTRA_PATHS]
    for rel in paths:
        rep = FileReport(path=rel)
        abs_path = root / rel
        if not abs_path.is_file():
            if rel in EXTRA_PATHS:
                # 未入库的附加文件（CI checkout 里不存在）：没有文件就没有
                # 旧名可查，不是命名缺陷；报告仍保留该行以便对账。
                rep.reason = "skipped-missing"
                reports.append(rep)
                continue
            rep.status = "FAIL"
            rep.reason = "missing-file"
            rep.hits = ["<file-missing>"]
            reports.append(rep)
            continue
        if abs_path.suffix.lower() in BINARY_SUFFIXES:
            rep.reason = "skipped-binary"
            reports.append(rep)
            continue
        try:
            data = abs_path.read_bytes()
        except OSError as exc:
            rep.status = "FAIL"
            rep.reason = f"unreadable: {exc}"
            rep.hits = ["<unreadable>"]
            reports.append(rep)
            continue
        if len(data) > MAX_TEXT_BYTES:
            rep.reason = "skipped-binary"
            reports.append(rep)
            continue
        try:
            text = data.decode("utf-8")
        except UnicodeDecodeError:
            rep.status = "FAIL"
            rep.reason = "decode-error"
            rep.hits = ["<decode-error>"]
            reports.append(rep)
            continue

        lines = text.splitlines()
        ranges = [r for r in ALLOWED_TOKEN_RANGES if r[0] == rel]
        exemption_error = _brand_exemption_violation(rel, lines) or _range_violation(
            ranges, lines
        )
        if exemption_error:
            rep.status = "FAIL"
            rep.reason = "invalid-exemption"
            rep.hits.append(exemption_error)
        for lineno, line in enumerate(lines, start=1):
            if is_brand_hit(rel, lineno, line):
                rep.hits.append(f"brand line {lineno}")
                rep.status = "FAIL"
                rep.reason = "legacy-brand"
            if any(lo <= lineno <= hi for _, lo, hi, _ in ranges):
                continue
            for pattern in TOKENS:
                if pattern.search(line):
                    rep.hits.append(f"line {lineno}")
                    break
        if rep.hits and rep.status != "FAIL" and not rep.exempted:
            rep.status = "FAIL"
        elif rep.hits and rep.status != "FAIL":
            rep.reason = "allowlisted"
        reports.append(rep)

    return reports


def _write_json(reports: list[FileReport], path: str | None) -> None:
    payload = [
        {
            "path": r.path,
            "hits": r.hits,
            "status": r.status,
            "reason": r.reason,
        }
        for r in reports
    ]
    text = json.dumps(payload, ensure_ascii=False, indent=1)
    if path:
        Path(path).write_text(text + "\n", encoding="utf-8")
    else:
        sys.stdout.write(text + "\n")


def _git_provenance(root: Path) -> tuple[str, bool]:
    """返回 (短 commit, 工作区是否 dirty)。

    「生成时 commit」只有配合 dirty 标记才可复现：在脏树上生成的报告
    必须自报 dirty，否则那句 commit 是不可复现的断言（审计 P2-1）。
    """
    try:
        commit = subprocess.run(
            ["git", "rev-parse", "--short", "HEAD"],
            cwd=root, capture_output=True, text=True, check=True,
        ).stdout.strip()
        dirty = bool(subprocess.run(
            ["git", "status", "--porcelain"],
            cwd=root, capture_output=True, text=True, check=True,
        ).stdout.strip())
        return commit, dirty
    except (OSError, subprocess.CalledProcessError):
        return "unknown", True


def _write_markdown(
    reports: list[FileReport], path: str | None, root: Path
) -> None:
    fail = sum(1 for r in reports if r.status == "FAIL")
    commit, dirty = _git_provenance(root)
    lines = [
        "# SimMock 命名逐文件审计",
        "",
        f"- 生成命令：`python3 -I scripts/simmock-naming-audit.py --markdown <out>`",
        f"- 生成时 commit：{commit}　工作区：{'dirty（含未提交改动）' if dirty else 'clean'}"
        f"　退出码：{1 if fail else 0}",
        f"- 文件总数：{len(reports)}　PASS：{len(reports) - fail}　FAIL：{fail}",
        "",
        "| 文件 | 状态 | 命中 | 说明 |",
        "|---|---|---|---|",
    ]
    for r in reports:
        lines.append(
            f"| {r.path} | {r.status} | {len(r.hits)} | {r.reason} |"
        )
    text = "\n".join(lines) + "\n"
    if path:
        Path(path).write_text(text, encoding="utf-8")
    else:
        sys.stdout.write(text)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="SimMock 命名审计")
    parser.add_argument("--json", default=None, help="JSON 报告输出路径（缺省打到 stdout）")
    parser.add_argument("--markdown", default=None, help="markdown 报告输出路径")
    parser.add_argument(
        "--root", default=".", help="仓库根（默认当前目录）"
    )
    args = parser.parse_args(argv)

    root = Path(args.root).resolve()
    reports = scan(root)
    _write_json(reports, args.json)
    _write_markdown(reports, args.markdown, root)

    fail = sum(1 for r in reports if r.status == "FAIL")
    print(f"simmock-naming-audit: files={len(reports)} FAIL={fail}", file=sys.stderr)
    return 1 if fail else 0


if __name__ == "__main__":
    raise SystemExit(main())
