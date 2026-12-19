#!/usr/bin/env python3
"""Extract release notes for a specific version from CHANGELOG.md.

Falls back to summarizing commits since the previous git tag if the version
section is not yet present in CHANGELOG.md so CI never publishes empty notes.

Usage:
    python3 scripts/extract-release-notes.py \
        --version v1.3.3 \
        --repo minhkhang1008/zalux-mod \
        --changelog CHANGELOG.md \
        --out release-notes.md
"""

from __future__ import annotations

import argparse
import re
import subprocess
import sys
from pathlib import Path
from typing import Optional


def normalize_tag(raw: str) -> tuple[str, str]:
    ver = raw.strip().lstrip("vV")
    if not ver:
        raise SystemExit("Version argument cannot be empty")
    return ver, f"v{ver}"


def extract_from_changelog(changelog_text: str, version: str) -> Optional[str]:
    escaped = re.escape(version)
    heading_re = re.compile(
        rf"^##\s+\[?v?{escaped}\]?(?:\s|$)",
        re.IGNORECASE,
    )
    next_heading_re = re.compile(r"^##\s+")

    lines = changelog_text.splitlines()
    start_idx: Optional[int] = None
    for idx, line in enumerate(lines):
        if heading_re.match(line.strip()):
            start_idx = idx + 1
            break

    if start_idx is None:
        return None

    collected: list[str] = []
    for line in lines[start_idx:]:
        if next_heading_re.match(line.strip()):
            break
        collected.append(line)

    # Trim leading/trailing blank lines and standalone horizontal rules (`---`)
    while collected and (not collected[0].strip() or collected[0].strip() == "---"):
        collected.pop(0)
    while collected and (not collected[-1].strip() or collected[-1].strip() == "---"):
        collected.pop()

    body = "\n".join(collected).strip()
    return body if body else None


def find_previous_tag(current_tag: str) -> Optional[str]:
    try:
        out = subprocess.check_output(
            ["git", "tag", "--sort=-version:refname"],
            text=True,
            stderr=subprocess.DEVNULL,
        )
    except (OSError, subprocess.CalledProcessError):
        return None

    tags = [t.strip() for t in out.splitlines() if t.strip().startswith("v")]
    for t in tags:
        if t != current_tag:
            return t
    return None


def fallback_from_git_log(tag: str, repo: str) -> str:
    prev_tag = find_previous_tag(tag)
    rev_range = f"{prev_tag}..HEAD" if prev_tag else "HEAD"
    try:
        raw_log = subprocess.check_output(
            ["git", "log", rev_range, "--no-merges", "--pretty=format:%s"],
            text=True,
            stderr=subprocess.DEVNULL,
        )
    except (OSError, subprocess.CalledProcessError):
        raw_log = ""

    features: list[str] = []
    fixes: list[str] = []
    for subject in [s.strip() for s in raw_log.splitlines() if s.strip()]:
        low = subject.lower()
        if low.startswith("chore(release):") or low.startswith("bump version"):
            continue
        if low.startswith(("feat", "perf", "refactor")):
            features.append(subject)
        else:
            fixes.append(subject)

    parts = [
        f"Bản phát hành Zalux Mod {tag} (xây dựng trên nền Zalux — todo-laterx/zalux-r).",
    ]
    if features:
        parts.append("\n### Tính năng mới & Cải tiến\n")
        parts.extend(f"- {item}" for item in features)
    if fixes:
        parts.append("\n### Sửa lỗi & Cập nhật\n")
        parts.extend(f"- {item}" for item in fixes)
    if not features and not fixes:
        parts.append("\n### Cập nhật\n")
        parts.append(f"- Bản dựng phát hành {tag} với các tinh chỉnh và đồng bộ tài nguyên mới nhất.")

    if prev_tag:
        parts.append(f"\n**Full Changelog**: https://github.com/{repo}/compare/{prev_tag}...{tag}")
    else:
        parts.append(f"\n**Full Changelog**: https://github.com/{repo}/commits/{tag}")

    return "\n".join(parts).strip()


def main() -> None:
    parser = argparse.ArgumentParser(description="Extract release notes for a version")
    parser.add_argument("--version", required=True, help="Tag or semver (e.g. v1.3.3 or 1.3.3)")
    parser.add_argument("--changelog", default="CHANGELOG.md", help="Path to CHANGELOG.md")
    parser.add_argument("--repo", default="minhkhang1008/zalux-mod", help="GitHub owner/repo")
    parser.add_argument("--out", default="-", help="Output path ('-' for stdout)")
    args = parser.parse_args()

    version, tag = normalize_tag(args.version)
    changelog_path = Path(args.changelog)

    body: Optional[str] = None
    if changelog_path.is_file():
        body = extract_from_changelog(changelog_path.read_text(encoding="utf-8"), version)

    if not body:
        body = fallback_from_git_log(tag, args.repo)

    output = body.rstrip() + "\n"
    if args.out == "-":
        sys.stdout.write(output)
    else:
        out_path = Path(args.out)
        out_path.parent.mkdir(parents=True, exist_ok=True)
        out_path.write_text(output, encoding="utf-8")


if __name__ == "__main__":
    main()
