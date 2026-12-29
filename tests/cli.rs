use std::fmt::Write as _;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

fn run_checker_with_env(
    input: &str,
    args: &[&str],
    configure: impl FnOnce(&mut Command),
) -> std::io::Result<std::process::Output> {
    let mut command = Command::new(env!("CARGO_BIN_EXE_comment-checker"));
    command
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    configure(&mut command);
    let mut child = command.spawn()?;
    let Some(stdin) = child.stdin.as_mut() else {
        return Err(std::io::Error::other("checker stdin unavailable"));
    };
    stdin.write_all(input.as_bytes())?;
    child.wait_with_output()
}

fn run_checker(input: &str, args: &[&str]) -> std::io::Result<std::process::Output> {
    run_checker_with_env(input, args, |_| {})
}

/// A per-test scratch directory, removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> std::io::Result<Self> {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let unique = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "comment-checker-strip-{}-{label}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path)?;
        Ok(Self(path))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn strip_payload(file_path: &str, cwd: &Path) -> String {
    serde_json::json!({
        "tool_name": "Write",
        "tool_input": { "file_path": file_path },
        "cwd": cwd,
    })
    .to_string()
}

fn run_aggressive_strip(file_path: &str, cwd: &Path) -> std::io::Result<std::process::Output> {
    run_checker(
        &strip_payload(file_path, cwd),
        &["--strip", "--strip-policy", "aggressive"],
    )
}

fn approve_removals(dir: &Path, glob: &str, reasons: &[&str]) -> std::io::Result<()> {
    std::fs::create_dir_all(dir.join(".git"))?;
    std::fs::write(
        dir.join(".comment-checker.json"),
        serde_json::json!({
            "remove": [{ "glob": glob, "reasons": reasons, "reason": "test approval" }]
        })
        .to_string(),
    )
}

#[test]
fn cli_given_no_comment_exits_zero() -> std::io::Result<()> {
    // given
    let input =
        r#"{"tool_name":"Write","tool_input":{"file_path":"test.py","content":"print(1)"}}"#;

    // when
    let output = run_checker(input, &[])?;

    // then
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("Success"));
    Ok(())
}

#[test]
fn cli_given_comment_exits_two() -> std::io::Result<()> {
    // given
    let input = r##"{"tool_name":"Write","tool_input":{"file_path":"test.py","content":"# comment\nprint(1)"}}"##;

    // when
    let output = run_checker(input, &[])?;

    // then
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("COMMENT/DOCSTRING DETECTED"));
    Ok(())
}

#[test]
fn cli_given_min_confidence_high_filters_prose_and_exits_zero() -> std::io::Result<()> {
    // given: only a low-tier prose comment, which the floor must drop
    let input = r##"{"tool_name":"Write","tool_input":{"file_path":"test.py","content":"# comment\nprint(1)"}}"##;

    // when
    let output = run_checker(input, &["--min-confidence", "high"])?;

    // then: the report is clean and the prose reason never reaches stderr
    assert!(output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("Success"), "stderr: {stderr}");
    assert!(!stderr.contains("unnecessary-comment"), "stderr: {stderr}");
    Ok(())
}

#[test]
fn cli_given_min_confidence_env_filters_only_when_the_flag_is_absent() -> std::io::Result<()> {
    let input = r##"{"tool_name":"Write","tool_input":{"file_path":"test.py","content":"# comment\nprint(1)"}}"##;
    let run = |args: &[&str]| -> std::io::Result<std::process::Output> {
        run_checker_with_env(input, args, |command| {
            command.env("COMMENT_CHECKER_MIN_CONFIDENCE", "high");
        })
    };

    assert!(run(&[])?.status.success());
    assert_eq!(run(&["--min-confidence", "low"])?.status.code(), Some(2));
    Ok(())
}

#[test]
fn cli_given_rationale_prose_reports_unnecessary_comment() -> std::io::Result<()> {
    // given: rationale wording that no structural class covers
    let input = r##"{"tool_name":"Write","tool_input":{"file_path":"test.py","content":"# because the retry budget is finite\nx = 1\n"}}"##;

    // when
    let output = run_checker(input, &[])?;

    // then
    assert_eq!(output.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("reason=\"unnecessary-comment\""),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

#[test]
fn cli_given_structural_justifications_exits_zero() -> std::io::Result<()> {
    // given: one comment per structural justification
    let cases = [
        "# SPDX-License-Identifier: MIT\nx = 1\n",
        "# Code generated by protoc. DO NOT EDIT.\nx = 1\n",
        "# adapted from upstream\nx = 1\n",
        "\"\"\"@param x the value\"\"\"\nx = 1\n",
    ];

    // when / then
    for content in cases {
        let input = serde_json::json!({
            "tool_name": "Write",
            "tool_input": {"file_path": "test.py", "content": content},
        })
        .to_string();
        let output = run_checker(&input, &[])?;
        assert!(output.status.success(), "content: {content}");
    }
    Ok(())
}

#[test]
fn cli_given_ignored_positional_and_bdd_comment_exits_zero() -> std::io::Result<()> {
    // given
    let input = r##"{"tool_name":"Write","tool_input":{"file_path":"test.py","content":"# given\nprint(1)"}}"##;

    // when
    let output = run_checker(input, &["check"])?;

    // then
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("Success"));
    Ok(())
}

#[test]
fn cli_given_invalid_json_exits_zero_with_skip() -> std::io::Result<()> {
    // given
    let input = "invalid json";

    // when
    let output = run_checker(input, &[])?;

    // then
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("Skipping: Invalid input format"));
    Ok(())
}

#[test]
fn cli_given_edit_existing_comment_only_exits_zero() -> std::io::Result<()> {
    // given
    let input = r##"{"tool_name":"Edit","tool_input":{"file_path":"test.py","old_string":"# comment\nx = 1","new_string":"# comment\nx = 2"}}"##;

    // when
    let output = run_checker(input, &[])?;

    // then
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("Success"));
    Ok(())
}

#[test]
fn cli_given_multiedit_new_comment_exits_two() -> std::io::Result<()> {
    // given
    let input = r##"{"tool_name":"MultiEdit","tool_input":{"file_path":"test.py","edits":[{"old_string":"x","new_string":"# comment\ny"}]}}"##;

    // when
    let output = run_checker(input, &[])?;

    // then
    assert_eq!(output.status.code(), Some(2));
    Ok(())
}

#[test]
fn cli_given_version_prints_name_and_version() -> std::io::Result<()> {
    // given / when
    let output = run_checker("", &["--version"])?;

    // then
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains(env!("CARGO_PKG_NAME")), "stdout: {stdout}");
    assert!(
        stdout.contains(env!("CARGO_PKG_VERSION")),
        "stdout: {stdout}"
    );
    Ok(())
}

#[test]
fn cli_given_prompt_version_treats_it_as_a_prompt_value() -> std::io::Result<()> {
    // given: `--version` is the value consumed by `--prompt`, not a standalone flag
    let input = r##"{"tool_name":"Write","tool_input":{"file_path":"test.py","content":"# comment\nprint(1)"}}"##;

    // when
    let output = run_checker(input, &["--prompt", "--version"])?;

    // then
    assert!(output.stdout.is_empty(), "the version must not be printed");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "--version");
    assert_eq!(output.status.code(), Some(2));
    Ok(())
}

#[test]
fn cli_given_strip_removes_a_whole_file_comment() -> std::io::Result<()> {
    // given: a relative path resolved against the payload cwd
    let dir = TempDir::new("whole-line")?;
    let file = dir.path().join("a.py");
    std::fs::write(&file, "# narration\nprint(1)\n")?;
    approve_removals(dir.path(), "a.py", &["unnecessary-comment"])?;

    // when
    let output = run_aggressive_strip("a.py", dir.path())?;

    // then
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty(), "stdout: {:?}", output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("strip: removed 1 flagged comment(s)"),
        "stderr: {stderr}"
    );
    assert_eq!(std::fs::read_to_string(&file)?, "print(1)\n");
    Ok(())
}

#[test]
fn cli_given_strip_removes_a_consecutive_line_comment_block() -> std::io::Result<()> {
    // given: two consecutive comment lines reported as one block
    let dir = TempDir::new("line-block")?;
    let file = dir.path().join("a.py");
    std::fs::write(&file, "# first line\n# second line\nprint(1)\n")?;
    approve_removals(dir.path(), "a.py", &["unnecessary-comment"])?;

    // when
    let output = run_aggressive_strip("a.py", dir.path())?;

    // then: the whole block is removed
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("strip: removed 1 flagged comment(s)"),
        "stderr: {stderr}"
    );
    assert_eq!(std::fs::read_to_string(&file)?, "print(1)\n");
    Ok(())
}

#[test]
fn cli_given_strip_keeps_trailing_code_and_line_ending() -> std::io::Result<()> {
    // given
    let dir = TempDir::new("trailing")?;
    let file = dir.path().join("b.py");
    std::fs::write(&file, "x = 1  # explain x\ny = 2\n")?;
    approve_removals(dir.path(), "b.py", &["unnecessary-comment"])?;

    // when
    let output = run_aggressive_strip("b.py", dir.path())?;

    // then
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(std::fs::read_to_string(&file)?, "x = 1\ny = 2\n");
    Ok(())
}

#[test]
fn cli_given_strip_removes_a_block_comment_and_its_empty_line() -> std::io::Result<()> {
    // given
    let dir = TempDir::new("block")?;
    let file = dir.path().join("c.c");
    std::fs::write(&file, "/*\n * narration\n */\nint x = 1;\n")?;
    approve_removals(dir.path(), "c.c", &["unnecessary-comment"])?;

    // when
    let output = run_aggressive_strip("c.c", dir.path())?;

    // then
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(std::fs::read_to_string(&file)?, "int x = 1;\n");
    Ok(())
}

#[test]
fn cli_given_strip_drops_an_emptied_line_but_keeps_a_blank_one() -> std::io::Result<()> {
    // given: two comments empty one line, while the next line was already blank
    let dir = TempDir::new("emptied")?;
    let file = dir.path().join("mixed.c");
    std::fs::write(&file, "// c\n/* a */ // b\n\ncode = 1;\n")?;
    approve_removals(dir.path(), "mixed.c", &["unnecessary-comment"])?;

    // when
    let output = run_aggressive_strip("mixed.c", dir.path())?;

    // then
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(std::fs::read_to_string(&file)?, "\ncode = 1;\n");
    Ok(())
}

#[test]
fn cli_given_strip_removes_a_flagged_docstring() -> std::io::Result<()> {
    // given
    let dir = TempDir::new("docstring")?;
    let file = dir.path().join("d.py");
    std::fs::write(&file, "def _f():\n    \"\"\"docstring\"\"\"\n    pass\n")?;
    approve_removals(dir.path(), "d.py", &["unnecessary-comment"])?;

    // when
    let output = run_aggressive_strip("d.py", dir.path())?;

    // then
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(std::fs::read_to_string(&file)?, "def _f():\n    pass\n");
    Ok(())
}

#[test]
fn cli_given_strip_removes_exact_duplicate_comment_only_when_aggressive() -> std::io::Result<()> {
    // given: an exact duplicate comment approved for removal on its own
    let dir = TempDir::new("duplicate-comment")?;
    let file = dir.path().join("dup.py");
    let original = "# same\nprint(1)\n# same\nprint(2)\n";
    std::fs::write(&file, original)?;
    approve_removals(dir.path(), "dup.py", &["duplicate-comment"])?;

    // when / then: balanced keeps the low-tier duplicate finding and removes nothing
    let balanced = run_checker(&strip_payload("dup.py", dir.path()), &["--strip"])?;
    assert_eq!(balanced.status.code(), Some(2));
    let balanced_stderr = String::from_utf8_lossy(&balanced.stderr);
    assert!(
        balanced_stderr.contains("reason=\"duplicate-comment\""),
        "stderr: {balanced_stderr}"
    );
    assert!(
        balanced_stderr.contains("left untouched - kept 3 flagged comment(s) awaiting approval"),
        "stderr: {balanced_stderr}"
    );
    assert_eq!(std::fs::read_to_string(&file)?, original);

    // when: aggressive removes only the later duplicate comment, keeping the two prose findings
    let aggressive = run_aggressive_strip("dup.py", dir.path())?;
    assert_eq!(aggressive.status.code(), Some(2));
    let aggressive_stderr = String::from_utf8_lossy(&aggressive.stderr);
    assert!(
        aggressive_stderr.contains("removed 1 flagged comment(s)"),
        "stderr: {aggressive_stderr}"
    );
    assert!(
        aggressive_stderr.contains("kept 2 flagged comment(s) awaiting approval"),
        "stderr: {aggressive_stderr}"
    );
    assert_eq!(
        std::fs::read_to_string(&file)?,
        "# same\nprint(1)\nprint(2)\n"
    );
    Ok(())
}

#[test]
fn cli_given_strip_spares_a_bdd_comment_and_exits_zero() -> std::io::Result<()> {
    // given: a spared class must never enter the removal set
    let dir = TempDir::new("spared")?;
    let file = dir.path().join("e.py");
    std::fs::write(&file, "# given\nprint(1)\n")?;

    // when
    let output = run_aggressive_strip("e.py", dir.path())?;

    // then
    assert!(output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("strip: no flagged comments in"),
        "stderr: {stderr}"
    );
    assert_eq!(std::fs::read_to_string(&file)?, "# given\nprint(1)\n");
    Ok(())
}

#[test]
fn cli_given_strip_respects_the_suppression_marker() -> std::io::Result<()> {
    // given
    let dir = TempDir::new("suppressed")?;
    let file = dir.path().join("f.py");
    let original = "# comment-checker: allow\n# narration\nprint(1)\n";
    std::fs::write(&file, original)?;

    // when
    let output = run_aggressive_strip("f.py", dir.path())?;

    // then
    assert!(output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("left untouched - suppressed"),
        "stderr: {stderr}"
    );
    assert_eq!(std::fs::read_to_string(&file)?, original);
    Ok(())
}

#[test]
fn cli_given_strip_blocks_on_marker_text_inside_a_string_literal() -> std::io::Result<()> {
    // given: the marker text is a string literal, so it suppresses nothing, but the raw marker
    // still blocks a removal pass
    let dir = TempDir::new("literal-marker")?;
    let file = dir.path().join("j.py");
    let original = "x = \"comment-checker: allow\"\n# narration here\nprint(1)\n";
    std::fs::write(&file, original)?;
    approve_removals(dir.path(), "j.py", &["unnecessary-comment"])?;

    // when
    let output = run_aggressive_strip("j.py", dir.path())?;

    // then
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("strip: skipped - bypass marker present"),
        "stderr: {stderr}"
    );
    assert_eq!(std::fs::read_to_string(&file)?, original);
    Ok(())
}

#[test]
fn cli_given_strip_blocks_on_any_guard_or_checker_bypass_marker() -> std::io::Result<()> {
    let dir = TempDir::new("bypass-markers")?;
    std::fs::create_dir_all(dir.path().join("src"))?;
    approve_removals(dir.path(), "src/**", &["unnecessary-comment"])?;
    for (label, marker) in [
        ("comment-guard-allow", "# comment-guard: allow x"),
        (
            "comment-checker-allow",
            "# comment-checker: allow style -- justification",
        ),
        ("test-guard-allow", "# test-guard: allow x"),
        (
            "test-checker-allow",
            "# test-checker: allow rule -- justification",
        ),
        ("comment-guard-disable", "# comment-guard-disable-file"),
        ("comment-checker-disable", "# comment-checker-disable-file"),
        ("test-guard-disable", "# test-guard-disable-file"),
        ("test-checker-disable", "# test-checker-disable-file"),
    ] {
        // given: the remove entry approves the narration if the bypass marker were absent
        let rel = format!("src/{label}.py");
        let file = dir.path().join(&rel);
        let original = format!("{marker}\n# narration here\nvalue = 1\n");
        std::fs::write(&file, &original)?;

        // when
        let output = run_aggressive_strip(&rel, dir.path())?;

        // then: the report still blocks, but the file is unchanged and the summary says why
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(2), "{label}: {stderr}");
        assert!(
            stderr.contains("strip: skipped - bypass marker present"),
            "{label} stderr: {stderr}"
        );
        assert_eq!(std::fs::read_to_string(&file)?, original, "{label}");
    }
    Ok(())
}

#[test]
fn cli_given_strip_analyzes_the_file_not_the_payload_content() -> std::io::Result<()> {
    // given: the on-disk file is clean, while the payload carries a comment
    let dir = TempDir::new("whole-file")?;
    let file = dir.path().join("g.py");
    std::fs::write(&file, "print(1)\n")?;
    let input = serde_json::json!({
        "tool_name": "Write",
        "tool_input": { "file_path": "g.py", "content": "# narration\nprint(2)" },
        "cwd": dir.path(),
    })
    .to_string();

    // when
    let output = run_checker(&input, &["--strip", "--strip-policy", "aggressive"])?;

    // then
    assert!(output.status.success());
    assert_eq!(std::fs::read_to_string(&file)?, "print(1)\n");
    Ok(())
}

#[test]
fn cli_given_strip_missing_file_reports_payload_without_creating_it() -> std::io::Result<()> {
    // given
    let dir = TempDir::new("missing")?;
    let input = serde_json::json!({
        "tool_name": "Write",
        "tool_input": { "file_path": "missing.py", "content": "# narration\nprint(1)" },
        "cwd": dir.path(),
    })
    .to_string();

    // when
    let output = run_checker(&input, &["--strip", "--strip-policy", "aggressive"])?;

    // then
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("is not on disk"), "stderr: {stderr}");
    assert!(!dir.path().join("missing.py").exists());
    Ok(())
}

#[test]
fn cli_given_strip_leaves_the_file_untouched_when_a_comment_is_ambiguous() -> std::io::Result<()> {
    // given: two injected comments share one host line, so the removal span is ambiguous
    let dir = TempDir::new("ambiguous")?;
    let file = dir.path().join("h.html");
    let original = "<script>let a=1;// x</script><script>let b=2;// x</script>\n";
    std::fs::write(&file, original)?;
    approve_removals(
        dir.path(),
        "h.html",
        &["unnecessary-comment", "commented-out-code"],
    )?;

    // when
    let output = run_aggressive_strip("h.html", dir.path())?;

    // then
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("left untouched - flagged comment at line 1 matches more than once"),
        "stderr: {stderr}"
    );
    assert_eq!(std::fs::read_to_string(&file)?, original);
    Ok(())
}

#[test]
fn cli_given_injected_duplicate_comment_is_kept_instead_of_aborting_strip() -> std::io::Result<()> {
    // given: an HTML `<script>` starting on row 0 carries an exact duplicate injected comment
    let dir = TempDir::new("injected-duplicate")?;
    let file = dir.path().join("page.html");
    let original = "<script>\n// retry budget is finite\nconst a = 1;\n// retry budget is finite\nconst b = 2;\n</script>\n";
    std::fs::write(&file, original)?;
    approve_removals(dir.path(), "page.html", &["duplicate-comment"])?;

    // when
    let output = run_aggressive_strip("page.html", dir.path())?;

    // then: the injected duplicate has no host byte span, so it stays kept and nothing is rewritten
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("reason=\"duplicate-comment\""),
        "stderr: {stderr}"
    );
    assert!(
        stderr.contains("left untouched - kept 3 flagged comment(s) awaiting approval"),
        "stderr: {stderr}"
    );
    assert_eq!(std::fs::read_to_string(&file)?, original);
    Ok(())
}

/// A scratch git root holding `.comment-checker.json` and a `src/app.py` that carries two
/// `unnecessary-comment` comments and one `vacuous-todo`.
fn approval_fixture(label: &str, config: &str) -> std::io::Result<(TempDir, PathBuf)> {
    let dir = TempDir::new(label)?;
    std::fs::create_dir_all(dir.path().join(".git"))?;
    std::fs::create_dir_all(dir.path().join("src"))?;
    std::fs::write(dir.path().join(".comment-checker.json"), config)?;
    let file = dir.path().join("src/app.py");
    std::fs::write(
        &file,
        "# narration\ncounter = 0\n# increment counter\ncounter += 1\n# TODO: fix\nx = 1\n",
    )?;
    Ok((dir, file))
}

const APPROVAL_ORIGINAL: &str =
    "# narration\ncounter = 0\n# increment counter\ncounter += 1\n# TODO: fix\nx = 1\n";

#[test]
fn cli_strip_removes_only_the_comments_a_remove_entry_approves() -> std::io::Result<()> {
    // given: the config contract approves `unnecessary-comment` for `src/**`, and nothing for
    // the TODO
    let (dir, file) = approval_fixture(
        "remove-approved",
        r#"{"remove":[{"glob":"src/**","reasons":["unnecessary-comment"],"reason":"cleanup"}]}"#,
    )?;

    // when
    let output = run_aggressive_strip("src/app.py", dir.path())?;

    // then: the approved classes go, the TODO stays and is reported as kept
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("strip: removed 2 flagged comment(s)"),
        "stderr: {stderr}"
    );
    assert!(
        stderr.contains("kept 1 flagged comment(s) awaiting approval in .comment-checker.json"),
        "stderr: {stderr}"
    );
    assert!(
        stderr.contains("reason=\"vacuous-todo\""),
        "stderr: {stderr}"
    );
    assert_eq!(
        std::fs::read_to_string(&file)?,
        "counter = 0\ncounter += 1\n# TODO: fix\nx = 1\n"
    );
    Ok(())
}

#[test]
fn cli_strip_keeps_a_comment_when_no_remove_entry_matches_its_path_or_reason() -> std::io::Result<()>
{
    for (label, config) in [
        (
            "remove-other-glob",
            r#"{"remove":[{"glob":"tests/**","reasons":["unnecessary-comment","vacuous-todo"],"reason":"cleanup"}]}"#,
        ),
        (
            "remove-other-reason",
            r#"{"remove":[{"glob":"src/**","reasons":["commented-out-code"],"reason":"cleanup"}]}"#,
        ),
    ] {
        // given
        let (dir, file) = approval_fixture(label, config)?;

        // when
        let output = run_aggressive_strip("src/app.py", dir.path())?;

        // then: nothing is approved, so the file is untouched and every finding is kept
        assert_eq!(output.status.code(), Some(2), "{label}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("left untouched - kept 3 flagged comment(s) awaiting approval"),
            "{label} stderr: {stderr}"
        );
        assert_eq!(
            std::fs::read_to_string(&file)?,
            APPROVAL_ORIGINAL,
            "{label}"
        );
    }
    Ok(())
}

#[test]
fn cli_strip_ignores_malformed_blank_and_unreadable_remove_config() -> std::io::Result<()> {
    for (label, config) in [
        (
            "remove-blank-glob",
            r#"{"remove":[{"glob":"  ","reasons":["unnecessary-comment"],"reason":"cleanup"}]}"#,
        ),
        (
            "remove-no-reasons",
            r#"{"remove":[{"glob":"src/**","reasons":[" "],"reason":"cleanup"}]}"#,
        ),
        (
            "remove-blank-reason",
            r#"{"remove":[{"glob":"src/**","reasons":["unnecessary-comment"],"reason":" "}]}"#,
        ),
        ("remove-not-a-list", r#"{"remove":"src/**"}"#),
        ("remove-empty-list", r#"{"remove":[]}"#),
        ("config-not-json", r#"{"remove":[{"glob":"src/**""#),
        ("config-empty", ""),
    ] {
        // given
        let (dir, file) = approval_fixture(label, config)?;

        // when
        let output = run_aggressive_strip("src/app.py", dir.path())?;

        // then: an entry that fails validation approves nothing, and a broken file fails closed
        assert_eq!(output.status.code(), Some(2), "{label}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("left untouched - kept 3 flagged comment(s) awaiting approval"),
            "{label} stderr: {stderr}"
        );
        assert_eq!(
            std::fs::read_to_string(&file)?,
            APPROVAL_ORIGINAL,
            "{label}"
        );
    }
    Ok(())
}

#[test]
fn cli_strip_without_any_config_removes_nothing() -> std::io::Result<()> {
    // given: a git root with no .comment-checker.json
    let dir = TempDir::new("no-config")?;
    std::fs::create_dir_all(dir.path().join(".git"))?;
    std::fs::create_dir_all(dir.path().join("src"))?;
    let file = dir.path().join("src/app.py");
    std::fs::write(&file, APPROVAL_ORIGINAL)?;

    // when
    let output = run_aggressive_strip("src/app.py", dir.path())?;

    // then: no approval exists, so every finding is kept and the file is untouched
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("left untouched - kept 3 flagged comment(s) awaiting approval"),
        "stderr: {stderr}"
    );
    assert_eq!(std::fs::read_to_string(&file)?, APPROVAL_ORIGINAL);
    Ok(())
}

#[test]
fn cli_strip_allow_entries_never_approve_removal_and_a_config_without_remove_removes_nothing()
-> std::io::Result<()> {
    // given: a path-matching `allow` entry and no `remove` key
    let (dir, file) = approval_fixture(
        "allow-only",
        r#"{"allow":[{"glob":"src/**","reasons":["commented-out-code"],"reason":"docs"}]}"#,
    )?;

    // when
    let output = run_aggressive_strip("src/app.py", dir.path())?;

    // then: without a remove entry nothing is approved as removable
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("left untouched - kept 3 flagged comment(s) awaiting approval"),
        "stderr: {stderr}"
    );
    assert_eq!(std::fs::read_to_string(&file)?, APPROVAL_ORIGINAL);
    Ok(())
}

#[test]
fn cli_report_without_strip_ignores_remove_entries() -> std::io::Result<()> {
    // given: an approval that covers every flagged comment
    let (dir, file) = approval_fixture(
        "remove-report",
        r#"{"remove":[{"glob":"**","reasons":["unnecessary-comment","vacuous-todo"],"reason":"cleanup"}]}"#,
    )?;

    // when
    let input = serde_json::json!({
        "tool_name": "Write",
        "tool_input": { "file_path": "src/app.py", "content": APPROVAL_ORIGINAL },
        "cwd": dir.path(),
    })
    .to_string();
    let output = run_checker(&input, &[])?;

    // then: the entry is neither an exemption nor a removal outside `--strip`
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    for reason in ["unnecessary-comment", "vacuous-todo"] {
        assert!(stderr.contains(reason), "{reason} missing: {stderr}");
    }
    assert!(!stderr.contains("strip:"), "stderr: {stderr}");
    assert_eq!(std::fs::read_to_string(&file)?, APPROVAL_ORIGINAL);
    Ok(())
}

#[test]
fn cli_given_strip_never_removes_for_the_volume_finding() -> std::io::Result<()> {
    // given: 21 flagged comments, so the report carries a volume finding as a 22nd entry
    let dir = TempDir::new("volume")?;
    let file = dir.path().join("a.py");
    let mut content = String::new();
    let mut expected = String::new();
    for i in 0..21 {
        write!(content, "# narration {i}\nv{i} = {i}\n").unwrap();
        writeln!(expected, "v{i} = {i}").unwrap();
    }
    std::fs::write(&file, content)?;
    approve_removals(dir.path(), "a.py", &["unnecessary-comment"])?;

    // when
    let output = run_aggressive_strip("a.py", dir.path())?;

    // then: only the 21 comments are removed; the volume finding is not a removal target
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("reason=\"comment-volume\""),
        "stderr: {stderr}"
    );
    assert!(
        stderr.contains("strip: removed 21 flagged comment(s)"),
        "stderr: {stderr}"
    );
    assert_eq!(std::fs::read_to_string(&file)?, expected);
    Ok(())
}

fn run_checker_with_metrics(
    input: &str,
    args: &[&str],
    metrics: Option<&str>,
) -> std::io::Result<std::process::Output> {
    run_checker_with_env(input, args, |command| {
        command.env_remove("COMMENT_CHECKER_METRICS");
        if let Some(value) = metrics {
            command.env("COMMENT_CHECKER_METRICS", value);
        }
    })
}

#[test]
fn cli_metrics_flag_off_matches_the_flag_on_message_byte_for_byte() -> std::io::Result<()> {
    // given: a payload that reports one residual prose comment
    let input = r##"{"tool_name":"Write","tool_input":{"file_path":"a.py","content":"# Changed from old to new\nx = 1\n"}}"##;

    // when
    let off = run_checker_with_metrics(input, &[], None)?;
    let on = run_checker_with_metrics(input, &[], Some("1"))?;

    // then: the finding output is identical and only metrics lines differ
    let off_stderr = String::from_utf8_lossy(&off.stderr).into_owned();
    let on_stderr = String::from_utf8_lossy(&on.stderr).into_owned();
    assert_eq!(off.status.code(), on.status.code());
    let finding = |text: &str| {
        text.lines()
            .filter(|line| !line.starts_with("[check-comments] metrics:"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(finding(&off_stderr), finding(&on_stderr));
    assert!(!off_stderr.contains("metrics:"), "{off_stderr}");
    assert_eq!(
        on_stderr
            .lines()
            .filter(|line| line.starts_with("[check-comments] metrics:"))
            .count(),
        1,
        "{on_stderr}"
    );
    assert!(
        on_stderr.contains("[check-comments] metrics: unnecessary-comment 1"),
        "{on_stderr}"
    );
    Ok(())
}

#[test]
fn cli_metrics_flag_other_values_emit_nothing() -> std::io::Result<()> {
    // given
    let input = r##"{"tool_name":"Write","tool_input":{"file_path":"a.py","content":"# Changed from old to new\nx = 1\n"}}"##;

    // when
    let output = run_checker_with_metrics(input, &[], Some("yes"))?;

    // then
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!stderr.contains("metrics:"), "{stderr}");
    Ok(())
}

#[test]
fn cli_metrics_report_withheld_reasons_with_distinct_keys() -> std::io::Result<()> {
    // given: one prose comment the high floor drops, in a root whose config exempts a
    // commented-out-code comment
    let dir = TempDir::new("metrics-withheld")?;
    std::fs::create_dir_all(dir.path().join(".git"))?;
    std::fs::write(
        dir.path().join(".comment-checker.json"),
        r#"{"allow":[{"glob":"code.py","reasons":["commented-out-code"],"reason":"legacy notes approved"}]}"#,
    )?;
    let code_input = format!(
        r##"{{"tool_name":"Write","tool_input":{{"file_path":"code.py","content":"# x = 1;\nx = 1\n"}},"cwd":"{}"}}"##,
        dir.path().display()
    );
    let prose_input = r##"{"tool_name":"Write","tool_input":{"file_path":"a.py","content":"# plain prose\nx = 1\n"}}"##;

    // when
    let code = run_checker_with_metrics(&code_input, &[], Some("1"))?;
    let prose = run_checker_with_metrics(prose_input, &["--min-confidence", "high"], Some("1"))?;

    // then: withheld findings carry their own key and the exit codes stay clean
    assert_eq!(code.status.code(), Some(0));
    assert_eq!(prose.status.code(), Some(0));
    let code_stderr = String::from_utf8_lossy(&code.stderr);
    let prose_stderr = String::from_utf8_lossy(&prose.stderr);
    assert!(
        code_stderr.contains("[check-comments] metrics: withheld-config:commented-out-code 1"),
        "{code_stderr}"
    );
    assert!(
        prose_stderr
            .contains("[check-comments] metrics: withheld-confidence:unnecessary-comment 1"),
        "{prose_stderr}"
    );
    Ok(())
}

#[test]
fn cli_strip_policy_conservative_keeps_low_reasons() -> std::io::Result<()> {
    // given: a prose comment whose reason is low severity, approved for removal
    let dir = TempDir::new("policy-conservative")?;
    let file = dir.path().join("c.py");
    std::fs::write(&file, "# legacy prose\nx = 1\n")?;
    approve_removals(dir.path(), "c.py", &["unnecessary-comment"])?;
    let input = strip_payload("c.py", dir.path());

    // when: conservative keeps only the proven tier
    let output = run_checker(&input, &["--strip", "--strip-policy", "conservative"])?;

    // then
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("left untouched - kept 1 flagged comment(s) awaiting approval"),
        "stderr: {stderr}"
    );
    assert_eq!(std::fs::read_to_string(&file)?, "# legacy prose\nx = 1\n");
    Ok(())
}

#[test]
fn cli_strip_propose_lists_the_removal_without_writing() -> std::io::Result<()> {
    // given: an approved prose comment
    let dir = TempDir::new("policy-propose")?;
    let file = dir.path().join("p.py");
    std::fs::write(&file, "# legacy prose\nx = 1\n")?;
    approve_removals(dir.path(), "p.py", &["unnecessary-comment"])?;
    let input = strip_payload("p.py", dir.path());

    // when: aggressive is the level that covers a low reason
    let output = run_checker(
        &input,
        &["--strip", "--strip-policy", "aggressive", "--propose"],
    )?;

    // then: the proposal names the count and policy, and the file is untouched
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("would remove 1 flagged comment(s)"),
        "stderr: {stderr}"
    );
    assert!(stderr.contains("aggressive policy"), "stderr: {stderr}");
    assert_eq!(std::fs::read_to_string(&file)?, "# legacy prose\nx = 1\n");
    Ok(())
}

#[test]
fn cli_strip_policy_ladder_matches_the_shared_tiers() -> std::io::Result<()> {
    // given: a low reason (unnecessary-comment) and a high reason (commented-out-code), each
    // approved
    let dir = TempDir::new("policy-ladder")?;
    approve_removals(
        dir.path(),
        "l.py",
        &["unnecessary-comment", "commented-out-code"],
    )?;
    let file = dir.path().join("l.py");
    let input = strip_payload("l.py", dir.path());
    let cases = [
        ("# legacy prose\nx = 1\n", "conservative", "left untouched"),
        ("# legacy prose\nx = 1\n", "balanced", "left untouched"),
        (
            "# legacy prose\nx = 1\n",
            "aggressive",
            "removed 1 flagged comment(s)",
        ),
        (
            "# x = 1;\nx = 2\n",
            "conservative",
            "removed 1 flagged comment(s)",
        ),
        (
            "# x = 1;\nx = 2\n",
            "balanced",
            "removed 1 flagged comment(s)",
        ),
        (
            "# x = 1;\nx = 2\n",
            "aggressive",
            "removed 1 flagged comment(s)",
        ),
    ];

    // when/then: conservative takes high only, balanced takes high and medium, aggressive all
    for (content, policy, expected) in cases {
        std::fs::write(&file, content)?;
        let output = run_checker(&input, &["--strip", "--strip-policy", policy])?;
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains(expected),
            "{policy} on {content:?}: {stderr}"
        );
        if expected.starts_with("removed") {
            assert!(
                stderr.contains(&format!("{policy} policy")),
                "{policy}: {stderr}"
            );
        }
    }
    Ok(())
}

#[test]
fn cli_strip_without_a_policy_defaults_to_balanced() -> std::io::Result<()> {
    // given: a prose-only comment, approved for removal
    let dir = TempDir::new("default-balanced")?;
    let file = dir.path().join("d.py");
    std::fs::write(&file, "# legacy prose\nx = 1\n")?;
    approve_removals(dir.path(), "d.py", &["unnecessary-comment"])?;
    let input = strip_payload("d.py", dir.path());

    // when: no policy flag at all
    let output = run_checker(&input, &["--strip"])?;

    // then: the balanced default keeps the low reason awaiting approval
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("left untouched - kept 1 flagged comment(s) awaiting approval"),
        "stderr: {stderr}"
    );
    assert_eq!(std::fs::read_to_string(&file)?, "# legacy prose\nx = 1\n");
    Ok(())
}
