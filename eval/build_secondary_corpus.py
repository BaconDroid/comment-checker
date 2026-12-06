#!/usr/bin/env python3
"""Build and measure the secondary OSS corpus (D2).

`select` walks a pinned repository's history and records, per payload, the
commit and path it would read. That manifest is the only artifact committed:
payloads stay outside the checkout and are rebuilt on demand.

`measure` re-clones the pinned commit into a scratch directory outside the
checkout, rebuilds every payload from the manifest, and runs the current
binary over them.

Both subcommands refuse to write inside the checkout.

```bash
python3 eval/build_secondary_corpus.py select
python3 eval/build_secondary_corpus.py measure --binary target/release/comment-checker
```

Exit codes: `0` success, `2` usage or input failure (unusable repo, empty
corpus, a binary exit other than 0 or 2). Findings are never an error.
"""

from __future__ import annotations

import argparse
import collections
import json
import os
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from replay import (  # noqa: E402
    EXTENSIONS,
    MAX_PAYLOAD_BYTES,
    ReplayError,
    blob,
    encode,
    git,
    run,
)

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_MANIFEST = ROOT / "eval" / "secondary-manifest.json"
DEFAULT_SCRATCH = Path(os.environ.get("TMPDIR", "/tmp")) / "opencode" / "corpus-src"

MANIFEST_SCHEMA = 1
TARGET_PAYLOADS = 120
MAX_FILES_PER_COMMIT = 2


class CorpusError(Exception):
    pass


def refuse_inside_checkout(path: Path) -> str | None:
    resolved = path.expanduser().resolve()
    if resolved == ROOT or ROOT in resolved.parents:
        return (
            "build_secondary_corpus: refusing to write inside the checkout; "
            "pick a scratch path outside it"
        )
    return None


def clone(url: str, head: str, dest: Path) -> Path:
    """Clone `url` at `head` into `dest`, or reuse an existing matching checkout."""
    if (dest / ".git").is_dir():
        have = git(dest, "rev-parse", "HEAD").decode().strip()
        if have == head:
            return dest
        git(dest, "fetch", "--quiet", "origin")
        git(dest, "checkout", "--quiet", "--detach", head)
        return dest
    dest.parent.mkdir(parents=True, exist_ok=True)
    subprocess.run(
        ["git", "clone", "--quiet", url, str(dest)], capture_output=True, check=True
    )
    git(dest, "checkout", "--quiet", "--detach", head)
    return dest


def changed_paths(repo: Path, commit: str) -> list[str]:
    """Modified tracked paths at `commit` the binary can parse, newest stable order."""
    try:
        changed = git(
            repo, "diff-tree", "--no-commit-id", "--name-only", "-r", "-z",
            "--diff-filter=M", f"{commit}^", commit,
        )
    except ReplayError:
        return []  # root commit: no parent to diff against
    return sorted(
        path for path in changed.decode().split("\0")
        if path and Path(path).suffix.lower() in EXTENSIONS
    )


def select_records(repo: Path, target: int) -> tuple[list[dict], dict]:
    """Walk history newest-first and record one entry per payload."""
    records: list[dict] = []
    commits = git(repo, "log", "--no-merges", "--format=%H").decode().split()
    used_commits: list[str] = []
    files: collections.Counter[str] = collections.Counter()
    for commit in commits:
        if len(records) >= target:
            break
        paths = changed_paths(repo, commit)[:MAX_FILES_PER_COMMIT]
        if not paths:
            continue
        used_commits.append(commit)
        for path in paths:
            if len(records) >= target:
                break
            files[path] += 1
            for kind in ("write", "edit"):
                if len(records) >= target:
                    break
                records.append({"commit": commit, "kind": kind, "path": path})
    if not records:
        raise CorpusError("select: no payload could be built from this history")
    counts = {
        "commits": len(used_commits),
        "payloads": len(records),
        "write": sum(1 for r in records if r["kind"] == "write"),
        "edit": sum(1 for r in records if r["kind"] == "edit"),
        "files": dict(sorted(files.items())),
    }
    return records, counts


def run_select(args: argparse.Namespace) -> int:
    scratch = Path(args.scratch).expanduser()
    manifest_path = Path(args.manifest).expanduser()
    repo = clone(args.url, args.head, scratch / args.key)
    records, counts = select_records(repo, args.target)
    manifest = {
        "schema": MANIFEST_SCHEMA,
        "description": (
            "Secondary eval corpus of real file changes from an OSS repository. "
            "Payloads are not tracked; rebuild them with "
            "`python3 eval/build_secondary_corpus.py measure`."
        ),
        "generated_with": "eval/build_secondary_corpus.py select",
        "payload_shape": "Write: committed content; Edit: parent -> commit on the same file",
        "repos": [
            {
                "key": args.key,
                "name": args.name,
                "url": args.url,
                "license": args.license,
                "language": args.language,
                "head": git(repo, "rev-parse", "HEAD").decode().strip(),
                "clone_args": [],
                "selection": {
                    "target_payloads": args.target,
                    "pathspecs": sorted(EXTENSIONS),
                    "order": "newest-first, modified files only",
                    "max_files_per_commit": MAX_FILES_PER_COMMIT,
                    "non_merge": True,
                },
                "caveats": [
                    "Write/Edit pairs only; added or deleted files are skipped",
                    "payloads are metadata; rebuild them with `measure`",
                ],
                "counts": counts,
                "payloads": records,
            }
        ],
    }
    manifest_path.write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
    print(f"wrote {manifest_path} ({len(records)} payloads from {counts['commits']} commits)")
    return 0


def build_payloads(repo: Path, records: list[dict]) -> list[bytes]:
    payloads: list[bytes] = []
    skipped = 0
    for record in records:
        commit, kind, path = record["commit"], record["kind"], record["path"]
        if kind == "write":
            content = blob(repo, commit, path)
            tool_input = {"file_path": path, "content": content} if content is not None else None
        else:
            old = blob(repo, f"{commit}^", path)
            new = blob(repo, commit, path)
            tool_input = (
                {"file_path": path, "old_string": old, "new_string": new}
                if old is not None and new is not None
                else None
            )
        if tool_input is None:
            skipped += 1
            continue
        payload = encode("Write" if kind == "write" else "Edit", tool_input)
        if payload is None:
            skipped += 1
            continue
        payloads.append(payload)
    if not payloads:
        raise CorpusError("measure: every payload was missing or over the size cap")
    if skipped:
        print(f"note: {skipped} payload(s) skipped (missing blob or over cap)", file=sys.stderr)
    return payloads


def run_measure(args: argparse.Namespace) -> int:
    manifest_path = Path(args.manifest).expanduser()
    if not manifest_path.is_file():
        raise CorpusError(f"measure: no manifest at {manifest_path}")
    manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    if manifest.get("schema") != MANIFEST_SCHEMA:
        raise CorpusError(f"measure: unsupported manifest schema {manifest.get('schema')!r}")
    scratch = Path(args.scratch).expanduser()
    for record in manifest["repos"]:
        repo = clone(record["url"], record["head"], scratch / record["key"])
        payloads = build_payloads(repo, record["payloads"])
        result = run(args.binary, payloads)
        record["measured"] = result
        print(f"== {record['key']} ({record['name']}) ==")
        print(f"payloads: {result['payloads']}")
        print(f"flagged (exit 2): {result['exit2']}")
        print(f"findings: {result['findings']}")
        if not result["per_reason"]:
            print("(no findings)")
            continue
        print("| reason | hits | rate |")
        print("|:--|--:|--:|")
        for reason, count in sorted(result["per_reason"].items(), key=lambda kv: -kv[1]):
            print(f"| {reason} | {count} | {result['flag_rate'][reason]} |")
        print()
    if args.json:
        Path(args.json).write_text(
            json.dumps({"repos": manifest["repos"]}, indent=2) + "\n", encoding="utf-8"
        )
        print(f"wrote {args.json}")
    return 0


def guard_scratch(args: argparse.Namespace) -> None:
    for value in (args.scratch, getattr(args, "json", None)):
        if value and (problem := refuse_inside_checkout(Path(value))):
            raise CorpusError(problem)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)

    select = sub.add_parser("select", help="write the manifest from a repository history")
    select.add_argument("--manifest", default=str(DEFAULT_MANIFEST))
    select.add_argument("--scratch", default=str(DEFAULT_SCRATCH))
    select.add_argument("--key", default="flask")
    select.add_argument("--name", default="pallets/flask")
    select.add_argument("--url", default="https://github.com/pallets/flask")
    select.add_argument("--license", default="BSD-3-Clause")
    select.add_argument("--language", default="Python")
    select.add_argument("--head", required=True, help="commit to pin")
    select.add_argument("--target", type=int, default=TARGET_PAYLOADS)
    select.set_defaults(func=run_select)

    measure = sub.add_parser("measure", help="rebuild the payloads and run the binary")
    measure.add_argument("--binary", default=str(ROOT / "target" / "release" / "comment-checker"))
    measure.add_argument("--manifest", default=str(DEFAULT_MANIFEST))
    measure.add_argument("--scratch", default=str(DEFAULT_SCRATCH))
    measure.add_argument("--json", help="write the measured statistics outside the checkout")
    measure.set_defaults(func=run_measure)

    args = parser.parse_args()
    try:
        guard_scratch(args)
        return args.func(args)
    except (CorpusError, ReplayError, OSError, ValueError, KeyError) as error:
        print(f"{error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
