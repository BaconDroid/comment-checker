use std::collections::BTreeMap;

use crate::engine;
use crate::models::{CommentInfo, CommentType};

#[must_use]
pub fn build_comments_xml(comments: &[CommentInfo], file_path: &str) -> String {
    if comments.is_empty() {
        return String::new();
    }

    let mut output = String::with_capacity(24 + file_path.len() + comments.len() * 48);
    push_comments_xml_header(&mut output, file_path);
    for comment in comments {
        push_comment_xml(&mut output, comment);
    }
    output.push_str("</comments>");
    output
}

fn push_comments_xml_header(output: &mut String, file_path: &str) {
    output.push_str("<comments file=\"");
    engine::push_escaped_attribute(output, file_path);
    output.push_str("\">\n");
}

fn push_comment_xml(output: &mut String, comment: &CommentInfo) {
    output.push_str("\t<comment line-number=\"");
    output.push_str(&comment.line_number.to_string());
    output.push('"');
    if let Some(reason) = comment.metadata.get("reason") {
        output.push_str(" reason=\"");
        engine::push_escaped_attribute(output, reason);
        output.push('"');
    }
    if let Some(severity) = comment.metadata.get("severity") {
        output.push_str(" severity=\"");
        engine::push_escaped_attribute(output, severity);
        output.push('"');
    }
    output.push('>');
    engine::push_escaped_text(output, &comment.text);
    output.push_str("</comment>\n");
}

/// The block payload for a change to the checker configuration at the git root.
///
/// The file grants exemptions, so an edit to it is reported on its own, with the same
/// `<comments>` element and `reason` attribute the comment findings use.
#[must_use]
pub(crate) fn format_config_edit_message(file_path: &str) -> String {
    let finding = CommentInfo {
        text: "edit to the checker configuration".to_owned(),
        line_number: 1,
        file_path: file_path.to_owned(),
        comment_type: CommentType::Line,
        is_docstring: false,
        metadata: BTreeMap::from([("reason".to_owned(), "config-edited".to_owned())]),
        byte_span: None,
        span_text: None,
        is_public_api_doc: false,
    };
    let mut output =
        String::from("CHECKER CONFIGURATION EDIT DETECTED - IMMEDIATE ACTION REQUIRED\n\n");
    output.push_str(
        "This change writes the comment-checker configuration, whose `allow` entries exempt \
         comment reasons from this hook.\n",
    );
    output.push_str(
        "Tell the user what the edit changes and why, and proceed only with their approval.\n\n",
    );
    output.push_str("Detected configuration edit:\n");
    output.push_str(&build_comments_xml(&[finding], file_path));
    output.push('\n');
    output
}

#[must_use]
pub fn format_hook_message(comments: &[CommentInfo], custom_prompt: &str) -> String {
    if comments.is_empty() {
        return String::new();
    }

    let file_path = comments
        .first()
        .map_or("", |comment| comment.file_path.as_str());
    let mut comments_xml = build_comments_xml(comments, file_path);
    comments_xml.push('\n');

    if !custom_prompt.is_empty() {
        return custom_prompt.replace("{{comments}}", &comments_xml);
    }

    let mut output = String::new();
    output.push_str("COMMENT/DOCSTRING DETECTED - IMMEDIATE ACTION REQUIRED\n\n");

    output.push_str(
        "Your recent changes contain comments or docstrings, which triggered this hook.\n",
    );
    output.push_str("You need to take immediate action. You must follow the conditions below.\n");
    output.push_str(
        "(Listed in priority order - you must always act according to this priority order)\n\n",
    );
    output.push_str("CRITICAL WARNING: This hook message MUST NEVER be ignored, even if you receive it multiple times.\n");
    output.push_str("You MUST provide corresponding explanation or action for EACH occurrence of this message.\n");
    output.push_str(
        "Ignoring this message or failing to respond appropriately is strictly prohibited.\n\n",
    );
    output.push_str("PRIORITY-BASED ACTION GUIDELINES:\n\n");
    output.push_str("1. This is a comment/docstring that already existed before\n");
    output.push_str("\t-> Explain to the user that this is an existing comment/docstring and proceed (justify it)\n\n");
    output.push_str("2. This is a newly written comment: but it's in given, when, then format\n");
    output.push_str("\t-> Tell the user it's a BDD comment and proceed (justify it)\n");
    output.push_str("\t-> Note: This applies to comments only, not docstrings\n\n");
    output.push_str(
        "3. This is a newly written comment/docstring: but it's a necessary comment/docstring\n",
    );
    output.push_str("\t-> Tell the user why this comment/docstring is absolutely necessary and proceed (justify it)\n");
    output.push_str("\t-> Examples of necessary comments: complex algorithms, security-related, performance optimization, regex, mathematical formulas\n");
    output.push_str("\t-> Examples of necessary docstrings: public API documentation, complex module/class interfaces\n");
    output.push_str("\t-> IMPORTANT: Most docstrings are unnecessary if the code is self-explanatory. Only keep truly essential ones.\n\n");
    output.push_str(
        "4. This is a newly written comment/docstring: but it's an unnecessary comment/docstring\n",
    );
    output.push_str("\t-> Apologize to the user and remove the comment/docstring.\n");
    output.push_str(
        "\t-> Make the code itself clearer so it can be understood without comments/docstrings.\n",
    );
    output.push_str("\t-> For verbose docstrings: refactor code to be self-documenting instead of adding lengthy explanations.\n\n");
    output.push_str("MANDATORY REQUIREMENT: You must acknowledge this hook message and take one of the above actions.\n");
    output.push_str("Review in the above priority order and take the corresponding action EVERY TIME this appears.\n\n");
    output.push_str("REMINDER: These rules apply to ALL your future code, not just this specific edit. Always be deliberate and cautious when writing comments - only add them when absolutely necessary.\n\n");
    output.push_str("Detected comments/docstrings:\n");
    output.push_str(&comments_xml);
    output
}
