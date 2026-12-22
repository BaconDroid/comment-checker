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
    let code = "\"\"\"This is a docstring\"\"\"\ndef hello():\n    pass";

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

use comment_checker::api::check_hook_input;

#[test]
fn write_comment_next_to_matching_code_reports_unnecessary_comment() {
    // given: a comment beside code it repeats, in a whole-file Write
    let input = r#"{"tool_name":"Write","tool_input":{"file_path":"a.py","content":"counter += 1\n# increment the counter\n"}}"#;

    // when
    let result = check_hook_input(input, "");

    // then
    assert_eq!(result.exit_code, 2);
    assert!(
        result.message.contains("reason=\"unnecessary-comment\""),
        "message: {}",
        result.message
    );
}

#[test]
fn write_plain_comment_keeps_the_generic_reason() {
    // given: a comment with nothing in common with the code beside it
    let input = r#"{"tool_name":"Write","tool_input":{"file_path":"a.py","content":"print(1)\n# fetch the user record\n"}}"#;

    // when
    let result = check_hook_input(input, "");

    // then
    assert_eq!(result.exit_code, 2);
    assert!(
        result.message.contains("reason=\"unnecessary-comment\""),
        "message: {}",
        result.message
    );
}

#[test]
fn write_rationale_prose_is_reported_not_acquitted_by_wording() {
    // given: rationale wording that no structural class covers
    let input = r##"{"tool_name":"Write","tool_input":{"file_path":"a.py","content":"# Security: constant-time compare to avoid timing side channel\nconstant_time_eq(a, b)\n"}}"##;

    // when
    let result = check_hook_input(input, "");

    // then: the residual prose reason is reported
    assert_eq!(result.exit_code, 2, "message: {}", result.message);
    assert!(
        result.message.contains("reason=\"unnecessary-comment\""),
        "message: {}",
        result.message
    );
}

#[test]
fn edit_fragment_rationale_prose_is_reported() {
    // given: an Edit whose added prose carries rationale wording
    let input = r##"{"tool_name":"Edit","tool_input":{"file_path":"a.py","old_string":"x = 1\n","new_string":"# loop over the items because we need a sum\nfor item in items:\n    pass\n"}}"##;

    // when
    let result = check_hook_input(input, "");

    // then
    assert_eq!(result.exit_code, 2, "message: {}", result.message);
    assert!(
        result.message.contains("reason=\"unnecessary-comment\""),
        "message: {}",
        result.message
    );
}

#[test]
fn write_history_narration_wording_is_unnecessary_comment() {
    // given: history narration instead of the current behavior and its rationale
    let input = r##"{"tool_name":"Write","tool_input":{"file_path":"a.py","content":"# preserve the existing behavior\nprint(1)\n"}}"##;

    // when
    let result = check_hook_input(input, "");

    // then
    assert_eq!(result.exit_code, 2);
    assert!(
        result.message.contains("reason=\"unnecessary-comment\""),
        "message: {}",
        result.message
    );
}

#[test]
fn write_prose_comment_with_suppression_marker_is_suppressed() {
    // given: the file-level escape hatch must still acquit everything in the analyzed content
    let input = r##"{"tool_name":"Write","tool_input":{"file_path":"a.py","content":"# preserve the existing behavior # comment-checker: allow\nprint(1)\n"}}"##;

    // when
    let result = check_hook_input(input, "");

    // then
    assert_eq!(result.exit_code, 0);
    assert!(
        result
            .message
            .contains("Suppressed by comment-checker: allow"),
        "message: {}",
        result.message
    );
}
