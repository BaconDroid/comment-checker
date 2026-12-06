#!/usr/bin/env python3
"""Self-check for the secondary-corpus builder: the checkout guard.

`select` and `measure` must refuse any scratch path that resolves inside this
repository, so a payload dump can never land in the tree. The mirror case is
checked too, so the guard does not simply refuse everything.
"""

from __future__ import annotations

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

import build_secondary_corpus as b  # noqa: E402

CHECKOUT = b.ROOT
OUTSIDE = Path("/tmp")


def main() -> int:
    refused = b.refuse_inside_checkout(CHECKOUT)
    if refused is None:
        print(f"fail: {CHECKOUT} is inside the checkout but was allowed", file=sys.stderr)
        return 1

    refused_child = b.refuse_inside_checkout(CHECKOUT / "eval" / "scratch")
    if refused_child is None:
        print(f"fail: {CHECKOUT / 'eval' / 'scratch'} is inside the checkout but was allowed",
              file=sys.stderr)
        return 1

    allowed = b.refuse_inside_checkout(OUTSIDE)
    if allowed is not None:
        print(f"fail: {OUTSIDE} is outside the checkout but was refused: {allowed}",
              file=sys.stderr)
        return 1

    print("ok: scratch guard refuses the checkout and its children, allows /tmp")
    return 0


if __name__ == "__main__":
    sys.exit(main())
