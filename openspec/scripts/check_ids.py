#!/usr/bin/env python3
"""Enforce the requirement id rules across openspec/specs/*/spec.md.

Only requirement headings carry an id. Scenarios carry none.

Model: STABLE APPEND. Each requirement heading carries a globally unique id
`NYM-REQ-NNNNN`. Ids are assigned once from a
monotonic high-water mark (openspec/ids.lock.json) and never renumbered or
reused. Gaps are allowed (a deleted item's number is retired, not recycled).
Document-order contiguity is NOT required.

Usage:
  check_ids.py check     # validate; exit 0 clean, exit 2 on violation (hook)
  check_ids.py assign    # give un-numbered headings the next id, bump the lock
  check_ids.py report    # print current counts and high-water marks

CI (ci-codex-snippets) calls `check`.
"""
from __future__ import annotations

import contextlib
import json
import re
import sys
from pathlib import Path

try:
    import fcntl  # POSIX only; dev machines and CI are macOS/Linux
except ImportError:  # pragma: no cover - Windows fallback
    fcntl = None

# Resolve repo-relative paths from this file's location, so the script works
# regardless of the caller's cwd.
HERE = Path(__file__).resolve()
OPENSPEC = HERE.parent.parent            # openspec/
SPECS = OPENSPEC / "specs"
LOCK = OPENSPEC / "ids.lock.json"

# prefix -> (heading marker, human label)
PREFIX = "NYM"
KINDS = {
    "REQ": ("### Requirement: ", "requirement"),
}
# A heading that already carries a well-formed id: "<marker>NYM-<P>-NNNNN — "
ID_RE = {
    p: re.compile(rf"^{re.escape(m)}{PREFIX}-{p}-(\d{{5}}) — \S")
    for p, (m, _) in KINDS.items()
}
# Any token, to catch malformed ids ("00001" not 5 digits, bad separator, ...).
TOKEN_RE = re.compile(rf"\b{PREFIX}-REQ-\d+")


def spec_files() -> list[Path]:
    return sorted(SPECS.glob("*/spec.md"), key=lambda p: p.parent.name)


def load_lock() -> dict[str, int]:
    data = json.loads(LOCK.read_text(encoding="utf-8"))
    return {p: int(data.get(p, 0)) for p in KINDS}


def save_lock(counters: dict[str, int]) -> None:
    existing = json.loads(LOCK.read_text(encoding="utf-8"))
    for p in KINDS:
        # Never move a high-water mark downward. A retired number is never
        # reused, so the mark is monotonic; clamping with max() means a stale
        # read from a concurrent writer can only lose its own increment, never
        # rewind the lock below ids already committed into spec files.
        existing[p] = max(int(existing.get(p, 0)), counters[p])
    LOCK.write_text(json.dumps(existing, indent=2) + "\n", encoding="utf-8")


@contextlib.contextmanager
def assign_lock():
    """Serialize `assign` runs. The read-scan-write in cmd_assign is not atomic;
    two concurrent assigns (two agents, or a human running one mid-loop) can
    otherwise stamp the same id onto different headings. An advisory lock on a
    sentinel next to ids.lock.json makes them queue. Best-effort: on a platform
    without fcntl the body still runs (single-writer assumption, as before)."""
    if fcntl is None:
        yield
        return
    sentinel = OPENSPEC / "ids.lock.json.lock"
    with open(sentinel, "w", encoding="utf-8") as handle:
        fcntl.flock(handle, fcntl.LOCK_EX)
        try:
            yield
        finally:
            fcntl.flock(handle, fcntl.LOCK_UN)


def scan() -> tuple[dict[str, list[tuple[int, Path, int]]], list[str]]:
    """Return {prefix: [(num, file, lineno)]} and a list of structural problems
    (un-numbered or malformed headings)."""
    found: dict[str, list[tuple[int, Path, int]]] = {p: [] for p in KINDS}
    problems: list[str] = []

    for f in spec_files():
        rel = f.relative_to(OPENSPEC.parent)
        for i, line in enumerate(f.read_text(encoding="utf-8").splitlines(), 1):
            for p, (marker, label) in KINDS.items():
                if line.startswith(marker):
                    m = ID_RE[p].match(line)
                    if m:
                        found[p].append((int(m.group(1)), f, i))
                    else:
                        problems.append(
                            f"{rel}:{i}: {label} heading is missing a valid "
                            f"id (want `{marker}{PREFIX}-{p}-NNNNN — <title>`)"
                        )
                    break
    return found, problems


def cmd_check() -> int:
    counters = load_lock()
    found, problems = scan()
    errors = list(problems)

    for p in KINDS:
        nums = [n for n, _, _ in found[p]]
        # duplicates
        seen: dict[int, tuple[Path, int]] = {}
        for n, f, ln in found[p]:
            rel = f.relative_to(OPENSPEC.parent)
            if n in seen:
                pf, pl = seen[n]
                errors.append(
                    f"duplicate {PREFIX}-{p}-{n:05d}: "
                    f"{pf.relative_to(OPENSPEC.parent)}:{pl} and {rel}:{ln}"
                )
            else:
                seen[n] = (f, ln)
        # high-water-mark ceiling (no hand-invented ids above the lock)
        hi = counters[p]
        for n, f, ln in found[p]:
            if n > hi:
                errors.append(
                    f"{f.relative_to(OPENSPEC.parent)}:{ln}: {PREFIX}-{p}-{n:05d} "
                    f"exceeds the lock high-water mark ({p}={hi}); allocate ids "
                    f"with `check_ids.py assign`, do not hand-pick numbers"
                )
        # malformed tokens anywhere (e.g. wrong digit count)
        # (well-formed ones are matched above; this catches the rest)

    # malformed-token sweep across all lines
    for f in spec_files():
        rel = f.relative_to(OPENSPEC.parent)
        for i, line in enumerate(f.read_text(encoding="utf-8").splitlines(), 1):
            for m in TOKEN_RE.finditer(line):
                if len(m.group(0).rsplit("-", 1)[1]) != 5:
                    errors.append(
                        f"{rel}:{i}: malformed id `{m.group(0)}` "
                        f"(ids are zero-padded to 5 digits)"
                    )

    if errors:
        print("requirement id check: FAIL", file=sys.stderr)
        for e in errors:
            print(f"  - {e}", file=sys.stderr)
        print(
            "\nFix: run `python3 openspec/scripts/check_ids.py assign` to number "
            "new headings, and never edit or reuse an existing id.",
            file=sys.stderr,
        )
        return 2

    total = sum(len(found[p]) for p in KINDS)
    print(
        f"requirement id check: PASS ({total} ids, all unique)"
    )
    return 0


def cmd_assign() -> int:
    with assign_lock():
        # Re-read the lock inside the critical section: a writer we queued
        # behind may have bumped it, and we must allocate above their marks.
        counters = load_lock()
        assigned = {p: 0 for p in KINDS}

        # A heading that holds a malformed id is not unnumbered: refuse to
        # stamp a second id on it.
        malformed = []
        for f in spec_files():
            rel = f.relative_to(OPENSPEC.parent)
            for i, line in enumerate(f.read_text(encoding="utf-8").splitlines(), 1):
                for p, (marker, _) in KINDS.items():
                    if line.startswith(marker) and not ID_RE[p].match(line) and TOKEN_RE.match(line[len(marker):].lstrip()):
                        malformed.append(f"{rel}:{i}: malformed id in heading; fix it by hand")
        if malformed:
            for e in malformed:
                print(f"  - {e}", file=sys.stderr)
            return 2

        writes = []
        for f in spec_files():
            lines = f.read_text(encoding="utf-8").splitlines(keepends=True)
            out = []
            changed = False
            for line in lines:
                nl = "\n" if line.endswith("\n") else ""
                body = line[:-1] if nl else line
                handled = False
                for p, (marker, _) in KINDS.items():
                    if body.startswith(marker):
                        if ID_RE[p].match(body):
                            out.append(line)  # already numbered, leave it
                        else:
                            counters[p] += 1
                            assigned[p] += 1
                            title = body[len(marker):]
                            out.append(f"{marker}{PREFIX}-{p}-{counters[p]:05d} — {title}{nl}")
                            changed = True
                        handled = True
                        break
                if not handled:
                    out.append(line)
            if changed:
                writes.append((f, "".join(out)))

        # Reserve the numbers before any spec file changes, so a failed write
        # leaves a gap and never a number that can be given again.
        save_lock(counters)
        for f, text in writes:
            f.write_text(text, encoding="utf-8")
    print(f"assigned: REQ+{assigned['REQ']}  ->  lock now REQ={counters['REQ']}")
    return 0


def cmd_report() -> int:
    counters = load_lock()
    found, problems = scan()
    for p in KINDS:
        print(f"{p}: {len(found[p]):>5} ids present, high-water mark {counters[p]}")
    if problems:
        print(f"{len(problems)} heading(s) without a valid id")
    return 0


def main() -> int:
    cmd = sys.argv[1] if len(sys.argv) > 1 else "check"
    if cmd == "check":
        return cmd_check()
    if cmd == "assign":
        return cmd_assign()
    if cmd == "report":
        return cmd_report()
    print(f"unknown command: {cmd} (use check | assign | report)", file=sys.stderr)
    return 64


if __name__ == "__main__":
    raise SystemExit(main())
