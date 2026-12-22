use comment_checker::api::check_hook_input;
use comment_checker::detector::CommentDetector;
use comment_checker::filters::apply_filters;
use comment_checker::output::format_hook_message;

#[test]
fn full_pipeline_given_no_comments_returns_empty() {
    // given
    let detector = CommentDetector::new();
    let code = "package main\n\nfunc main() {\n\tprintln(\"hello\")\n}";

    // when
    let comments = detector.detect(code, "main.go", false);

    // then
    assert_eq!(comments.len(), 0);
}

#[test]
fn full_pipeline_given_bdd_comment_filters_out() {
    // given
    let detector = CommentDetector::new();
    let code = "# given\ndef test_something():\n    pass";

    // when
    let comments = detector.detect(code, "test.py", false);
    let filtered = apply_filters(&comments);

    // then
    assert_eq!(comments.len(), 1);
    assert_eq!(filtered.len(), 0);
}

#[test]
fn full_pipeline_given_regular_comment_returns_formatted_message() {
    // given
    let detector = CommentDetector::new();
    let code = "# This is a regular comment\nprint(\"hello\")";

    // when
    let comments = detector.detect(code, "test.py", false);
    let filtered = apply_filters(&comments);
    let message = format_hook_message(&filtered, "");

    // then
    assert_eq!(filtered.len(), 1);
    assert!(message.contains("COMMENT/DOCSTRING DETECTED"));
    assert!(message.contains("test.py"));
    assert!(message.contains("This is a regular comment"));
}

#[test]
fn full_pipeline_given_docstring_keeps_as_code_smell() {
    // given
    let detector = CommentDetector::new();
    let code = "def _private():\n    \"\"\"This is a docstring\"\"\"\n    pass";

    // when
    let comments = detector.detect(code, "test.py", true);
    let filtered = apply_filters(&comments);

    // then
    assert_eq!(comments.len(), 1);
    assert_eq!(filtered.len(), 1);
}

#[test]
fn full_pipeline_given_directive_filters_out() {
    // given
    let detector = CommentDetector::new();
    let code = "# noqa: E501\nprint(\"very long line\")";

    // when
    let comments = detector.detect(code, "test.py", false);
    let filtered = apply_filters(&comments);

    // then
    assert_eq!(comments.len(), 1);
    assert_eq!(filtered.len(), 0);
}

#[test]
fn full_pipeline_given_shebang_filters_out() {
    // given
    let detector = CommentDetector::new();
    let code = "#!/usr/bin/env python\nprint(\"hello\")";

    // when
    let comments = detector.detect(code, "test.py", false);
    let filtered = apply_filters(&comments);

    // then
    assert_eq!(comments.len(), 1);
    assert_eq!(filtered.len(), 0);
}

#[test]
fn full_pipeline_given_memo_wording_reports_generic_prose() {
    // given
    let detector = CommentDetector::new();
    let code = "# Changed from old_value to new_value\nprint(\"hello\")";

    // when
    let comments = detector.detect(code, "test.py", false);
    let filtered = apply_filters(&comments);

    // then
    assert_eq!(filtered.len(), 1);
    assert_eq!(
        filtered[0].metadata.get("reason").map(String::as_str),
        Some("unnecessary-comment")
    );
}

#[test]
fn full_pipeline_given_memo_wording_formatter_uses_generic_warning() {
    // given
    let detector = CommentDetector::new();
    let code = "# Modified to use new implementation\nprint(\"hello\")";

    // when
    let comments = detector.detect(code, "test.py", false);
    let filtered = apply_filters(&comments);
    let message = format_hook_message(&filtered, "");

    // then
    assert!(message.contains("COMMENT/DOCSTRING DETECTED - IMMEDIATE ACTION REQUIRED"));
    assert!(!message.contains("AGENT MEMO"));
    assert!(!message.contains("CODE SMELL"));
}

#[test]
fn hook_prose_and_marker_cases_report_expected_verdicts() {
    for (payload, expected_exit, needle) in [
        (
            r#"{"tool_name":"Write","tool_input":{"file_path":"a.py","content":"counter += 1\n# increment the counter\n"}}"#,
            2,
            "reason=\"unnecessary-comment\"",
        ),
        (
            r#"{"tool_name":"Write","tool_input":{"file_path":"a.py","content":"print(1)\n# fetch the user record\n"}}"#,
            2,
            "reason=\"unnecessary-comment\"",
        ),
        (
            r##"{"tool_name":"Write","tool_input":{"file_path":"a.py","content":"# Security: constant-time compare to avoid timing side channel\nconstant_time_eq(a, b)\n"}}"##,
            2,
            "reason=\"unnecessary-comment\"",
        ),
        (
            r##"{"tool_name":"Edit","tool_input":{"file_path":"a.py","old_string":"x = 1\n","new_string":"# loop over the items because we need a sum\nfor item in items:\n    pass\n"}}"##,
            2,
            "reason=\"unnecessary-comment\"",
        ),
        (
            r##"{"tool_name":"Write","tool_input":{"file_path":"a.py","content":"# preserve the existing behavior\nprint(1)\n"}}"##,
            2,
            "reason=\"unnecessary-comment\"",
        ),
        (
            r##"{"tool_name":"Write","tool_input":{"file_path":"a.py","content":"# preserve the existing behavior # comment-checker: allow\nprint(1)\n"}}"##,
            0,
            "Suppressed by comment-checker: allow",
        ),
    ] {
        // when
        let result = check_hook_input(payload, "");

        // then
        assert_eq!(
            result.exit_code, expected_exit,
            "message: {}",
            result.message
        );
        assert!(
            result.message.contains(needle),
            "message: {}",
            result.message
        );
    }
}
