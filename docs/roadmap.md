# Roadmap

Planned work, in blocks. Each block is independently shippable; entries inside a
block are ordered. Status is `now`, `next` or `later`. Finished work leaves this
file.

Cross-repo items are marked **[cc+tc]**: they change `src/engine.rs`,
`src/cli.rs`, `src/main.rs`, `parity/**` or `parity/vectors.json`, which are
byte-identical across both repos (`parity/check.py`), so they ship as one wave on
the same branch name in both repositories.

## Block A - Severity and gating

| # | Item | Status |
|:-:|:-----|:------|


## Block B - Repo-level configuration

| # | Item | Status |
|:-:|:-----|:------|


## Block C - Verdict quality

| # | Item | Status |
|:-:|:-----|:------|
| C1 | `near-duplicate-comment` advises `keep one copy` on boilerplate pairs whose one differing word inverts the meaning. Measured on the secondary corpus: flask `sansio/scaffold.py` flags `at the beginning of each request` against `at the end of each request` (ratio 0.900), and `ctx.py` flags `The request object` against `The session object` (0.800). The 0.800 token threshold cannot see semantic inversion, so the advice would delete the distinction. Either raise the threshold or stop recommending deletion on this reason. | next |

## Block D - Evaluation

| # | Item | Status |
|:-:|:-----|:------|


## Not adopted

| Idea | Why |
|:-----|:----|
| Test-file admission semantics from the sibling | Comment analysis covers every code file; there is no analogue for harness routing or gate rules. |
| Line-scoped suppression markers | Would change the documented whole-fragment escape hatch beyond the intended `allow-added` change. |
| `path-predicates.json` contract | Exists to keep a duplicated path table in sync; this repo has a single extension lookup and no path table to publish. |
