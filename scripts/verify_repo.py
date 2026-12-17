#!/usr/bin/env python3
"""Repository integrity, documentation guardrail, and secret-hygiene verifier for Taut."""

from __future__ import annotations

import pathlib
import re
import sys
from typing import Iterable

REQUIRED_FILES = (
    "README.md",
    "SPEC.md",
    "CONTRIBUTING.md",
    "ROADMAP.md",
    ".gitignore",
    ".github/workflows/ci.yml",
)

REQUIRED_SPEC_SECTIONS = (
    "Zero Idle Context Overhead",
    "Zero-Token Local Routing",
    "Just-In-Time Micro-Prompt Shards",
    "Immediate Dynamic Pruning",
    "Deterministic Control Flow",
    "Compile-Time Graph & Vector Merging",
)

SECRET_PATTERNS = (
    re.compile(r"ghp_[A-Za-z0-9]{20,}"),
    re.compile(r"github_pat_[A-Za-z0-9_]{20,}"),
    re.compile(r"gho_[A-Za-z0-9]{20,}"),
    re.compile(r"AKIA[0-9A-Z]{16}"),
)

MILESTONE_RE = re.compile(r"^- \[[ x]\] \*\*M\d+\.\d+\b", re.MULTILINE)

IGNORED_DIRS = {".git", "target", "__pycache__", ".pytest_cache"}


def iter_tracked_files(root: pathlib.Path) -> Iterable[pathlib.Path]:
    for path in sorted(root.rglob("*")):
        if not path.is_file():
            continue
        if any(part in IGNORED_DIRS for part in path.relative_to(root).parts):
            continue
        yield path


def verify_repo(root: pathlib.Path) -> list[str]:
    errors: list[str] = []

    for rel in REQUIRED_FILES:
        target = root / rel
        if not target.is_file():
            errors.append(f"Missing required foundation file: {rel}")

    spec_path = root / "SPEC.md"
    if spec_path.is_file():
        spec_text = spec_path.read_text(encoding="utf-8")
        for marker in REQUIRED_SPEC_SECTIONS:
            if marker not in spec_text:
                errors.append(f"SPEC.md missing required invariant/section: {marker}")

    contributing_path = root / "CONTRIBUTING.md"
    if contributing_path.is_file():
        contrib_text = contributing_path.read_text(encoding="utf-8")
        for guard in ("-D warnings", "ROADMAP.md", "verify_repo.py"):
            if guard not in contrib_text:
                errors.append(f"CONTRIBUTING.md missing guardrail reference: {guard}")

    roadmap_path = root / "ROADMAP.md"
    if roadmap_path.is_file():
        roadmap_text = roadmap_path.read_text(encoding="utf-8")
        milestones = MILESTONE_RE.findall(roadmap_text)
        if len(milestones) < 5:
            errors.append(
                f"ROADMAP.md must define at least 5 atomic milestones (found {len(milestones)})"
            )

    ci_path = root / ".github/workflows/ci.yml"
    if ci_path.is_file():
        ci_text = ci_path.read_text(encoding="utf-8")
        for required_step in ("verify_repo.py", "cargo clippy", "-D warnings", "cargo test"):
            if required_step not in ci_text:
                errors.append(f".github/workflows/ci.yml missing required check: {required_step}")

    for path in iter_tracked_files(root):
        try:
            raw = path.read_bytes()
        except OSError as exc:
            errors.append(f"Failed to read {path.relative_to(root)}: {exc}")
            continue
        # Skip binary files during UTF-8 text checks
        if b"\x00" in raw:
            continue
        try:
            text = raw.decode("utf-8")
        except UnicodeDecodeError:
            errors.append(f"Non-UTF-8 text file detected: {path.relative_to(root)}")
            continue
        rel = path.relative_to(root).as_posix()
        for pattern in SECRET_PATTERNS:
            if pattern.search(text):
                errors.append(f"Potential secret token detected in {rel}")

    return errors


def main(argv: list[str]) -> int:
    root = pathlib.Path(argv[1]).resolve() if len(argv) > 1 else pathlib.Path(__file__).resolve().parent.parent
    errors = verify_repo(root)
    if errors:
        for err in errors:
            print(f"ERROR: {err}", file=sys.stderr)
        return 1
    print(f"OK: repository integrity verified ({root.name})")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
