# comment-checker

A PostToolUse hook for Claude Code / OpenCode that reports comments and docstrings an AI agent
should not have left behind.

## Why this exists

AI coding agents write code that another AI can read, run and debug. They still leave
narration behind: comments that restate the next line, trace their own work
("added X", "fix for Y"), comment out dead code, or park a vacuous TODO. That noise costs
tokens every time the file is read, drifts away from the code, and teaches the next agent
to imitate it.

comment-checker reports those comments and hands the agent a reason to fix each one. It is the
building block for a plugin that keeps AI-written code lean.

## What it does (and does not do)

`PostToolUse` runs **after** the tool has written the file. On a finding the binary exits `2` and
writes its message to stderr; Claude Code feeds that message back to the agent, which is expected
to revise the file. Without `--strip` the hook cannot prevent or undo the write, and it never edits
the file itself.

| | Status |
|---|---|
| Detect and report unnecessary comments | works (PostToolUse, exit `2`) |
| Prevent or undo the write | not possible from `PostToolUse`; exit `2` is feedback after the write |
| Remove: strip flagged comments from a file | works (`--strip`) |
| Plug in: one plugin combining this and test-checker | works (`BaconDroid/opencode-guard-plugin` ships both engines) |

## Philosophy: narration vs intent

- **Flagged**: comments that restate or narrate the code, commented-out code, vacuous TODOs,
  and residual prose.
- **Spared**: license headers, generated-file markers, public API docs on exported
  declarations or with contract markup, attribution, linter directives, BDD markers,
  shebangs. Prose wording such as "why" or "because" does not acquit a comment: only
  structure does.
- **Lean, not zero**: an AI can infer *what* code does, not *why* it is that way. A comment
  stays only for a *why* that still applies - a live constraint, a workaround with its
  trigger condition, an issue link that still binds the code - in one line. How the code got
  here belongs in the commit message; a behavior belongs in a test named after the bug; what
  the code already shows belongs in no comment at all. And if a comment is even slightly
  stale, it goes: a wrong comment costs more than none.

## install

GitHub Releases carry prebuilt binaries for the five platforms; they can lag the source tree, so build from source when you want the latest behavior. This fork publishes no npm package or Homebrew formula. Build it from source:

```bash
git clone https://github.com/BaconDroid/comment-checker
cd comment-checker
cargo install --path . --locked
```

Rust 1.85+ and a C compiler are required (the tree-sitter grammars are C).

The upstream project publishes `@code-yeongyu/comment-checker`, a `code-yeongyu/tap` formula, and
binaries under `code-yeongyu/go-claude-code-comment-checker` releases. Those install upstream's
implementation, not this fork. The npm manifests under `npm/` carry upstream's scope and
repository URL; they are unreleased packaging sources, not artifacts of this fork.

## setup

add to `~/.claude/settings.json` (or `.claude/settings.json` in your project):

```json
{
  "hooks": {
    "PostToolUse": [
      {
        "matcher": "Write|Edit|MultiEdit",
        "hooks": [
          {
            "type": "command",
            "command": "if command -v comment-checker >/dev/null 2>&1; then exec comment-checker; fi; cat >/dev/null; echo '[check-comments] did not run - nothing checked this write.' >&2; exit 1"
          }
        ]
      }
    ]
  }
}
```

use the wrapper above, **not** a bare `comment-checker`. A bare command exits `127` without reading
stdin when the binary is not on `PATH`, so the edit goes unchecked and you are never told — a silent
pass. The wrapper resolves the binary, passes its exit code through, and only when the binary is
missing drains stdin (so a large payload never raises SIGPIPE) and exits `1` with `did not run`.
`tests/readme_hook.rs` runs this exact command text, so weakening it (a bare command,
`|| exit 0`, …) fails the build.

the wrapper assumes a POSIX shell: `command -v`, `cat`, and `>&2` must exist. On Windows without one,
wire the binary directly (`comment-checker.exe`) or run it through a shell that provides them; this
command text does not claim native Windows support.

done. claude thinks twice before leaving `// TODO: fix later` in your code.

## what it catches

```go
// bad: unnecessary comment
x := 1 + 1  // adds one to one

// bad: todo that will never be done
// TODO: refactor this later

// bad: commented out code
// fmt.Println("debug")
```

## what it allows

```python
# given
def test_something():
    # when
    result = do_thing()
    # then
    assert result == expected
```

BDD sparing is exact-keyword-only: after stripping one comment marker the text must equal one of
`given`, `when`, `then`, `arrange`, `act`, `assert`, `when & then`, `when&then` (ignoring case).
An annotation such as `# given - BDD comments are fine` would be flagged.

```python
# noqa: E501 - linter directives are fine
```

```python
#!/usr/bin/env python - shebangs are fine
```

it also classifies: these structural classes are spared -

- a **license header** (`SPDX-License-Identifier`, `Copyright`, `Licensed under`, "permission is
  hereby granted", "all rights reserved", "redistribution and use", `GNU General Public License`,
  `Apache License`, `MIT License`, `BSD License`, `Mozilla Public License`, `@license`,
  `@preserve`)
- a **generated-file notice** (`Code generated by ...`, `DO NOT EDIT`, `auto-generated`,
  `autogenerated`, `generated by`, `@generated`, "automatically generated")
- a **public-API docstring**: a doc comment attached to a public/exported declaration, or any
  docstring containing contract markup: `@param`, `@returns`, `@return`, `@throws`,
  `@raises`, `@exception`, `@example`, `@see`, `@author`, `@deprecated`, `@since`, `@type`,
  `@typedef`, `@property`, `@brief`, `@details`, `@note`, `@warning`, `Args:`, `Returns:`, `Raises:`,
  `Yields:`, `Attributes:`, `:param`, `:return:`, `:rtype:`, `:raises:`, `:type`, `# examples`,
  `# panics`, `# errors`, `# safety` - markup counts only inside a docstring; a line comment
  leading with `@param` is still flagged. Exported-doc detection covers Rust `///`, `//!`, `/*!`,
  and `/** */` before a `pub` item (`pub(crate)` and `pub(super)` do not count) or a
  `#[macro_export] macro_rules!` definition, JS/TS/TSX `/** */` before an `export` statement,
  Java `/** */` before a `public` declaration or an implicitly public interface method, and
  Python module or public top-level `def`/`class` docstrings
- an **attribution** (`@author`, `@copyright`, "adapted from", "based on", "ported from", "credit",
  `@see`, `@link`); `ref:`/`source:` count only when they start the comment, so prose that mentions
  them mid-sentence is not read as provenance
There is no prose-keyword allow-list: wording such as `why`, `because`, a URL or `security`
does not spare a comment. Only the structural classes above do, so a rationale comment is reported
on the same `unnecessary-comment` reason as any other prose.

a directive is not an acquittal: a `# noqa`-style directive does not excuse a comment whose body is
commented-out code or a vacuous `TODO` - a proven smell outranks a directive.

`comment-checker: allow` is the exception: a valid marker suppresses all findings for the analyzed
content - the whole `Write` content, or the edited fragment for `Edit`/`MultiEdit` - including
comments that would otherwise be proven violations. It is an escape hatch for the analyzed content,
not a per-line one, and it is not read from the rest of the file on an edit.

A marker counts only when it is a comment the detector reports (including comment-syntax
docstrings such as Rust `///`, `//!`, and `/*!`); the marker text inside a string-literal docstring
such as Python's triple quotes suppresses nothing and is not reported as a marker. Two forms are
valid:

- `comment-checker: allow` - suppresses the whole analyzed fragment.
- `comment-checker: allow <reason-class> -- <justification>` - suppresses the whole analyzed
  fragment and names which spare rule it substitutes for. `<reason-class>` is one of
  `license-header`, `generated-file`, `public-api-doc`, `attribution`, `bdd`, `directive`,
  `shebang`, and the justification must not be empty.

A marker on a line this change added is inert and reported as `allow-added`: the same edit cannot
silence the comment it just introduced. A payload with no base text (`Write`, or an `Edit` with an
empty `old_string`) has no added-line set, so its marker suppresses as before. A marker with an
unknown reason class, no `--`, or an empty justification is reported as `allow-invalid` and
suppresses nothing.

## reasons

every reported comment is a `<comment>` element with a `reason` attribute:

| reason | meaning |
|---|---|
| `commented-out-code` | the body reads as commented-out code |
| `vacuous-todo` | a comment starting with `TODO`/`FIXME`; the rule does not judge whether the task is actionable |
| `unnecessary-comment` | the default: no spare rule matched |
| `comment-volume` | more than 20 flagged comments in one change, reported once (low severity) at the first of them, in addition to their own findings; spared, config-exempt, and marker comments do not count, and `--strip` never treats it as a removal target |
| `duplicate-comment` | a later comment repeats an earlier flagged comment after case and whitespace normalization; cites the earlier line, low severity; `--strip` removes it only at `aggressive` policy with an approved `remove` entry and a verified host span, otherwise it is kept |
| `near-duplicate-comment` | a later comment repeats at least 80% of the tokens (symmetric multiset intersection) of an earlier flagged one (shared token floor of 6); cites the earlier line, low severity, never a `--strip` target |
| `allow-added` | the comment is a suppression marker on a line this change added, so it suppresses nothing |
| `allow-invalid` | the comment is a malformed suppression marker: unknown reason class, no `--`, or an empty justification |
| `config-edited` | the change writes `<git root>/.comment-checker.json`; reported for every `Write`/`Edit`/`MultiEdit` of that file, whatever it contains, and never exempted by it |

Detection is deny-by-default: a comment is reported unless a spare rule matches. A structural
justification, a directive, or the opt-out marker spares it unless the comment itself is a proven
smell (commented-out code or a vacuous `TODO`).

see [`CONCEPTS.md`](CONCEPTS.md) for the shared vocabulary (verdict, reason, tier, floor, and the
difference between fail-open and a silent pass), and [`NOTICE`](NOTICE) for upstream attribution.

## word and marker lists

The fixed lists are in source, not an external vocabulary file:

- Detection (`src/filters.rs`): `TODO_PREFIXES` is `todo`, `fixme`. `CODE_KEYWORDS` pairs a code keyword (`if `, `else `, `for `, `while `, `return `, `var `, `let `, `const `, `func `, `fn `, `class `, `def `, `import `, `from `, `print`, `fmt.`, `console.`, `package `, `use `, `pub `, `throw `, `raise `, `echo `, `require(`, `select `, `insert `, `update `, `delete `, `typeof `, `async `, `await `, `std::`, `self.`, `this.`) with code punctuation or an assignment shape (a whitespace-separated prose value such as `sum of parts` is not an assignment); `CODE_SHAPE_PUNCTUATION` is `=>` and `:=`, while `++` counts as an increment (not the `C++` language name) and braces count only alongside code keywords or `; ( ) = :`. `SQL_KEYWORD_PAIRS` is `insert`/`into`, `update`/`set`, `delete`/`from`, `create`/`table`, `alter`/`table`, `drop`/`table` (plus a narrow `select ... from` shape); `SHELL_COMMANDS` followed by an argument token that opens with a quote covers `echo`, `printf`, `cat`, `grep`, `sed`, `awk`, `curl`, `wget`, `rm`, `cp`, `mv`, `mkdir`, `chmod`, `touch`, `git`, `npm`, `cargo`. Comment markers strip one leading `<!--`, `--[[`, `/*`, `(*`, `{-`, `//`, `#`, `--`, or `*`, and matching trailing `-->`, `]]`, `*)`, `-}`, or `*/`. A comment body is also read as code when it starts with `#include`/`#define` or is a simple annotated assignment such as `x: int = 1`.
- Spared as BDD (`src/engine.rs`): `given`, `when`, `then`, `arrange`, `act`, `assert`, `when & then`, `when&then`.
- Spared as directives (`src/engine.rs`): `type:`, `noqa`, `pyright:`, `ruff:`, `mypy:`, `pylint:`, `flake8:`, `pyre:`, `pytype:`, `eslint-disable`, `eslint-ignore`, `prettier-ignore`, `ts-ignore`, `ts-expect-error`, `clippy:`, `allow`, `deny`, `warn`, `forbid`, `@ts-nocheck`, `golangci-lint:`, `nolint`, `fmt:`, `shellcheck`, `istanbul`, `gosec`, `staticcheck`, `tslint`, `stylelint`, `noinspection`, `pragma:`, `yaml-language-server`, `biome`, `sonar`, `codacy`.
- Structurally spared (`src/filters.rs`): license markers (`spdx-license-identifier`, `copyright`, `licensed under`, `permission is hereby granted`, `all rights reserved`, `redistribution and use`, `gnu general public license`, `apache license`, `mit license`, `bsd license`, `mozilla public license`, `@license`, `@preserve`); generated markers (`do not edit`, `auto-generated`, `autogenerated`, `code generated`, `generated by`, `@generated`, `automatically generated`); attribution markers (`@author`, `@copyright`, `adapted from`, `based on`, `ported from`, `credit`, `@see`, `@link`) and leading prefixes (`ref:`, `source:`); doc markup (`@param`, `@returns`, `@return`, `@throws`, `@raises`, `@exception`, `@example`, `@see`, `@author`, `@deprecated`, `@since`, `@type`, `@typedef`, `@property`, `# examples`, `# panics`, `# errors`, `# safety`, `:param`, `:return:`, `:rtype:`, `:raises:`, `:type`, `args:`, `returns:`, `raises:`, `yields:`, `attributes:`, `@brief`, `@details`, `@note`, `@warning`).
- A suppression marker is `comment-checker: allow`; its optional classes are `license-header`, `generated-file`, `public-api-doc`, `attribution`, `bdd`, `directive`, `shebang`.

A directive prefix must end at a token boundary (end of text or a byte that is not ASCII alphanumeric or `_`), bare `sonar`/`codacy` also need their `:`/`-` separator, and attribution phrases require their `:`/`@`/phrase boundary, so longer words and bare product-name prose such as `biometric`, `warning:`, `allowed`, `forbidden`, `sonar prose`, `codacy prose`, `sonarqube`, and `codacyci` are not spared. The prose/intent labels (`AgentMemo`, `RestatesCode`, `NarratesControlFlow`, `NonObviousIntent`) from related tools are intentionally not separate reasons here; unmatched prose is `unnecessary-comment`.

### Opt-in HEAD baseline

`COMMENT_CHECKER_WRITE_BASELINE=1` makes a whole-file `Write` report only comments on lines that differ from the file at `HEAD`. It needs the payload `cwd` to resolve `HEAD:<path>` through git; anything that fails (no flag value of exactly `1`, no repository, no blob) falls back to the current whole-file report, so the pass is never silent. `Edit`/`MultiEdit` and `--strip` are unaffected. `COMMENT_CHECKER_METRICS=1` prints per-reason filter counters to stderr alongside the hook message.

## languages

the binary compiles 36 grammars (`.cargo/config.toml`, `TSLP_LANGUAGES`): bash, c, cpp, csharp, css,
cue, dart, dockerfile, elixir, elm, go, groovy, haskell, hcl, html, java, javascript, kotlin, lua,
nix, ocaml, php, proto, python, r, ruby, rust, scala, sql, svelte, swift, toml, tsx, typescript, yaml,
zig.

an unknown extension is skipped with `Skipping: Non-code file` and exits `0`. The same skip applies
when the pack maps an extension to a language outside the 36 above - for example `.md`, `.json`,
`.ini`, or `Makefile` - because this binary has no grammar to parse it. A shipped code language
whose grammar fails to load (a corrupt install) still reports `did not run` and exits `1`.

docstrings are detected for Python (`"""`/`'''` at line start), Rust `///`, `//!`, `/** ... */`,
and `/*! ... */` rustdoc, and `/** ... */` blocks in JavaScript, TypeScript, TSX, and Java. Other
languages, including Go and Nix, report their comments only; doc-comment conventions such as
C/C++, C#, Kotlin, PHP, Swift, and Dart Javadoc-style comments remain comments unless covered by
another spare rule. A Python docstring spans through its closing delimiter, so later
`Args:`/`@param` markup is seen.

The comment-smell classifier strips one leading `<!--`, `--[[`, `/*`, `(*`, `{-`, `//`, `#`, `--`,
or `*` marker and its matching trailing `-->`, `]]`, `*)`, `-}`, or `*/` delimiter, so HTML,
OCaml, Haskell, and Lua comments classify `TODO` and commented-out code without their delimiters
becoming code.

consecutive line comments with the same marker (`//`, `#`, `--`, `///`, or `//!`) on adjacent lines
are one comment block: one `<comment>` at the first line, counted once for `comment-volume` and the
summary. Block comments (`/* ... */`, `{- -}`) are already one node.

## how it works

1. hook receives JSON from Claude Code (the OpenCode plugin sends the same shape, plus `apply_patch`)
2. extracts content from `Write`/`Edit`/`MultiEdit` tool input
3. detects language from file extension
4. parses AST with tree-sitter under a deterministic parse-operation budget
5. finds comment nodes, plus comments inside injected regions such as `<script>`
6. classifies: spares BDD, directives, shebangs, and structurally justified comments (license,
   generated, public-API doc attachment or markup, attribution)
7. if anything remains → exit `2` with a warning message, each comment tagged with a `reason`

## CLI

| option | behavior |
|---|---|
| `--prompt <text>` | replace the default message. `{{comments}}` is replaced by the XML; without it the custom text is the whole message |
| `--strip` | after reporting, remove the flagged comments an approval covers and the policy allows; all-or-nothing (see [strip](#strip)) |
| `--strip-policy <level>` | `conservative` (high severity only), `balanced` (default: high and medium), or `aggressive` (every tier) |
| `--propose` | report what `--strip` would remove and write nothing |
| `--version` | print `comment-checker <version>` to stdout and exit `0` |
| `--min-confidence <level>` | `low` (default) keeps every tier, `medium` drops the low tier, `high` keeps only the proven smells; unknown values keep everything. `COMMENT_CHECKER_MIN_CONFIDENCE` supplies the level when the flag is absent; the flag wins |

unknown arguments are ignored. On a hook run the message goes to stderr and stdout stays empty;
`--version` is the exception.

## exit codes

| code | meaning |
|------|---------|
| 0 | pass, or a deliberate skip (a skip prints `[check-comments] Skipping: <reason>`) |
| 2 | at least one finding remains |
| 1 | did not run - an internal failure, or the wrapper could not run the binary; nothing was checked |

malformed, empty, unknown-tool, missing-path, unknown-extension, and oversize payloads exit `0`
with a visible `Skipping:` line, so a payload the hook cannot read is not a silent pass. A panic is
not caught: release builds use `panic = "abort"`, so a crash aborts with a non-zero status.

## custom prompt

you can replace the default warning message with your own using `--prompt`:

```bash
comment-checker --prompt "Custom warning! {{comments}}"
```

use `{{comments}}` placeholder to insert the detected comments XML. if omitted, only your custom message is shown.

## strip

`--strip` runs a removal pass in the same invocation as the report. Findings are reported exactly as
without the flag and the exit code is unchanged (`0` clean, `2` findings, `1` did not run); the
message gains a trailing `[comment-checker] strip: ...` summary.

- **Whole-file mode.** The payload names the target file (`tool_input.file_path`/`filePath`, resolved
  against the payload `cwd`, falling back to the process cwd). When that file is on disk the run
  analyzes its full content, so the report is the one a whole-file `Write` would produce - a partial
  `Edit`/`MultiEdit` fragment is not enough to decide what to rewrite. When the file is missing the
  run falls back to the payload content and reports it without rewriting anything.
- **Removable set.** Every flagged comment is a removal candidate, but only comments matching an
  approved `remove` entry (below) and allowed by the [strip policy](#strip-policy) are removed.
  Structural justifications (license, generated, public-API/attribution), BDD markers and shebangs
  are never flagged, so they are never removed; directives and the opt-out marker spare a comment
  unless the comment is a proven smell. A `comment-checker: allow` marker suppresses the run and
  leaves the file untouched. Flagged docstrings are removable too. `comment-volume` and
  `near-duplicate-comment` findings are never removal targets; an exact `duplicate-comment` is a
  candidate only with a verified host byte span, and an unverifiable duplicate stays kept.
- **Bypass markers.** A removal pass never edits a file that carries any guard/checker bypass
  marker (`comment-guard`, `comment-checker`, `test-guard`, or `test-checker`, in `-disable-file`
  or `: allow` form). The report runs as usual, the file is left unchanged, and the summary says
  `skipped - bypass marker present`.
- **Approved removals.** Removal always requires a matching entry in
  `<git root>/.comment-checker.json`: `"remove": [{"glob", "reasons", "reason"}]`. `--strip` removes a
  flagged comment only if its path matches a `glob` and its reason is in that entry's `reasons`.
  Every other flagged comment is kept, still listed in the report, and counted in the summary as
  `kept N flagged comment(s) awaiting approval`. An entry with a blank `glob`, no `reasons`, or a
  blank `reason` is dropped, so `"remove": []` approves nothing. A missing config, a config without
  a `remove` key, an empty or unparseable config, and a config with no valid `remove` entry all
  approve nothing. Only `--strip` reads `remove`; it never exempts a finding, and an `allow` entry
  never approves a removal.
- **Rewrite rules.** A comment that owns its line removes the whole line including its ending. A
  trailing comment removes the comment and the whitespace before it, keeping the code and the line
  ending. A block comment or docstring removes its span; a line left empty by that removal is
  dropped. Everything else stays byte-identical.
- **All-or-nothing.** The stripped content is built in memory and written once. An unverifiable
  duplicate is kept rather than aborting the pass; if any other flagged comment cannot be located
  unambiguously in the on-disk content, or the write fails, the file is left untouched and the
  summary says why.

```bash
comment-checker --strip < hook.json
```

A plugin can call the binary this way after a write; `BaconDroid/opencode-guard-plugin` combines
this removal pass with `test-checker`.

## strip policy

`--strip-policy` decides which severity tiers the cleanup pass may remove on its own, identically
in `comment-checker` and `test-checker`:

| Level | Removes | Use |
|:--|:--|:--|
| `conservative` | `commented-out-code`, `vacuous-todo` | the proven smells |
| `balanced` (default) | adds medium-severity reasons | no current comment reason is medium, so this equals conservative |
| `aggressive` | adds `unnecessary-comment` and exact `duplicate-comment` | residual prose and an approved duplicate with a verified host span (unverifiable duplicates stay kept); `comment-volume` and `near-duplicate-comment` are never removal targets |

The ladder and the default are the same in both binaries. Because `unnecessary-comment` - the
residual prose this hook normally targets - is a low-tier reason, `--strip` at the default
`balanced` keeps it awaiting a matching `remove` entry and an explicit `aggressive`. A tree that
approves removing low-tier prose states `--strip-policy aggressive` (or sets it in the tuple
options) alongside the `remove` entry.

Removal always requires a matching `remove` entry: the policy only narrows what an approved entry
may remove, it never replaces the entry. Without a matching `remove` entry the policy alone removes
nothing.

`--propose` prints the count and the policy that would apply without writing, so the review happens
before the run.

## limits

- only structure acquits: a rationale comment phrased without license, generated, public-API
  doc attachment or markup, or attribution is reported as `unnecessary-comment`, however useful
  the prose. The structural justifications, directives, BDD markers, shebangs, and the opt-out
  marker are the whole spare set. A comment starting with a directive prefix at a token boundary
  (such as `allow` or `noqa:`, not `allowed`) passes the directive filter unless it is a proven
  smell.
- detection is per comment node, with a consecutive same-marker line-comment block folded into
  one comment. A comment that only makes sense next to code the hook never sees still lands in the
  default `unnecessary-comment` bucket.
- a parse that exceeds the deterministic parse-operation budget skips with `Skipping: Parse
  budget exceeded` and exits `0`. The budget counts parser progress callbacks rather than wall
  clock, so identical bytes always reach the same verdict regardless of machine load; an
  above-budget file is never partially analyzed. That is fail-open, not a proof that the file is
  clean. A mapped grammar the binary does not ship is a non-code skip (exit `0`); a grammar-load or
  parser-configuration failure for a shipped code language is not fail-open: it exits `1` with
  `did not run`, because nothing was checked.
- in Rust, JavaScript, TypeScript, TSX, and Java, docstrings are only inspected when the file
  parses cleanly; any parse error in the tree skips them silently. Python docstrings are line-based
  and unaffected.
- without `--strip` this is a detector: it does not rewrite, delete, or format comments. With
  `--strip` it removes only the comments it flags, following the rules above.

## philosophy

> "Code is like humor. When you have to explain it, it's bad." - Cory House

write self-documenting code. use meaningful names. extract functions. stop explaining what the code does and make the code explain itself.

## license

MIT. do whatever.
