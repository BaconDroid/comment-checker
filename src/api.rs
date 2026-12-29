use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::detector::{CommentDetector, DetectError};
use crate::engine::{self, null_default};
use crate::filters::{
    CONFIG_FILE_NAME, FilterMetrics, SuppressionConfig, analyze_suppression,
    apply_filters_with_markers, apply_min_confidence, is_config_path,
};
use crate::language::language_for_path;
use crate::models::StripPolicy;
use crate::models::{CommentInfo, Edit};
use crate::output::{format_config_edit_message, format_hook_message};

pub const EXIT_PASS: i32 = 0;
pub(crate) const EXIT_INTERNAL_FAILURE: i32 = 1;
pub const EXIT_BLOCK: i32 = 2;

/// Largest content payload the hook will inspect. A bigger write, edit, or multipart edit is
/// skipped visibly instead of spending the parse budget on a file the hook cannot finish.
pub(crate) const MAX_CONTENT_BYTES: usize = 2 * 1024 * 1024;

/// What the hook actually did. `Skipped` and `Failed` are distinct: a skip means nothing needed
/// checking, while a failure means nothing was checked at all.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum HookOutcome {
    /// Nothing to report.
    Clean,
    /// Problematic comments were found; the message is the existing block payload.
    Findings(String),
    /// The input never reached the detector, or the parser hit its budget.
    Skipped(String),
    /// An internal failure stopped the check from running.
    Failed(String),
}

impl HookOutcome {
    #[must_use]
    pub(crate) const fn exit_code(&self) -> i32 {
        match self {
            Self::Clean | Self::Skipped(_) => EXIT_PASS,
            Self::Findings(_) => EXIT_BLOCK,
            Self::Failed(_) => EXIT_INTERNAL_FAILURE,
        }
    }

    #[must_use]
    pub(crate) fn message(&self) -> String {
        match self {
            Self::Clean => {
                "[check-comments] Success: No problematic comments/docstrings found\n".to_owned()
            }
            Self::Findings(message) => message.clone(),
            Self::Skipped(reason) => format!("[check-comments] Skipping: {reason}\n"),
            Self::Failed(reason) => {
                format!("[check-comments] did not run — nothing checked this write.\n{reason}\n")
            }
        }
    }

    /// The wire result `src/cli.rs` reads. The shared CLI depends on `exit_code`/`message` only.
    #[must_use]
    pub(crate) fn into_result(self) -> HookCheckResult {
        HookCheckResult {
            exit_code: self.exit_code(),
            message: self.message(),
        }
    }
}

/// The hook tool that produced a change. Claude Code sends `Write`/`Edit`/`MultiEdit`; the
/// `OpenCode` plugin normalizes to the same names but also forwards `apply_patch`, so matching is
/// case-insensitive and `apply_patch` behaves like an edit.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ToolKind {
    Write,
    Edit,
    MultiEdit,
}

fn classify_tool(name: &str) -> Option<ToolKind> {
    if name.eq_ignore_ascii_case("write") {
        Some(ToolKind::Write)
    } else if name.eq_ignore_ascii_case("edit") || name.eq_ignore_ascii_case("apply_patch") {
        Some(ToolKind::Edit)
    } else if name.eq_ignore_ascii_case("multiedit") {
        Some(ToolKind::MultiEdit)
    } else {
        None
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HookCheckResult {
    pub exit_code: i32,
    pub message: String,
}

impl HookCheckResult {
    #[must_use]
    pub fn pass(message: impl Into<String>) -> Self {
        Self {
            exit_code: EXIT_PASS,
            message: message.into(),
        }
    }

    #[must_use]
    pub fn block(message: impl Into<String>) -> Self {
        Self {
            exit_code: EXIT_BLOCK,
            message: message.into(),
        }
    }
}

#[derive(Debug, Default, Deserialize)]
struct ToolInput {
    #[serde(default, alias = "filePath", deserialize_with = "null_default")]
    file_path: String,
    #[serde(default, deserialize_with = "null_default")]
    content: String,
    #[serde(default, alias = "newString", deserialize_with = "null_default")]
    new_string: String,
    #[serde(default, alias = "oldString", deserialize_with = "null_default")]
    old_string: String,
    #[serde(default, deserialize_with = "null_default")]
    edits: Vec<Edit>,
}

#[derive(Debug, Deserialize)]
struct HookInput {
    #[serde(default, alias = "toolName", deserialize_with = "null_default")]
    tool_name: String,
    #[serde(default, alias = "toolInput", deserialize_with = "null_default")]
    tool_input: ToolInput,
    #[serde(default, alias = "cwd", deserialize_with = "null_default")]
    cwd: String,
}

#[must_use]
pub fn check_hook_input(input: &str, custom_prompt: &str) -> HookCheckResult {
    check_hook_input_with_options(input, custom_prompt, true)
}

/// Same as [`check_hook_input`], with the `include_docstrings` toggle threaded through the hook
/// boundary so both states are testable.
#[must_use]
pub fn check_hook_input_with_options(
    input: &str,
    custom_prompt: &str,
    include_docstrings: bool,
) -> HookCheckResult {
    if input.is_empty() {
        return skip("No input provided");
    }

    serde_json::from_str::<HookInput>(input).map_or_else(
        |_| skip("Invalid input format"),
        |hook_input| evaluate(&hook_input, custom_prompt, include_docstrings, None).into_result(),
    )
}

#[must_use]
pub fn check_hook_input_from_reader<R: std::io::Read>(
    reader: R,
    options: &crate::engine::Options,
) -> HookCheckResult {
    serde_json::from_reader::<R, HookInput>(reader).map_or_else(
        |_| skip("Invalid input format"),
        |hook_input| {
            let env_min_confidence = std::env::var("COMMENT_CHECKER_MIN_CONFIDENCE")
                .ok()
                .filter(|value| !value.trim().is_empty());
            let min_confidence = options.min_confidence.clone().or(env_min_confidence);
            if options.strip {
                evaluate_strip(
                    &hook_input,
                    &options.prompt,
                    true,
                    min_confidence.as_deref(),
                    parse_strip_policy(options.strip_policy.as_deref()),
                    options.propose,
                )
            } else {
                evaluate(
                    &hook_input,
                    &options.prompt,
                    true,
                    min_confidence.as_deref(),
                )
                .into_result()
            }
        },
    )
}

fn check_target(hook_input: &HookInput) -> Result<(&str, ToolKind), HookOutcome> {
    let Some(tool) = classify_tool(&hook_input.tool_name) else {
        return Err(HookOutcome::Skipped("Unsupported tool".to_owned()));
    };
    let file_path = hook_input.tool_input.file_path.as_str();
    if file_path.is_empty() {
        return Err(HookOutcome::Skipped("No file path provided".to_owned()));
    }
    if is_config_path(file_path, Some(hook_input.cwd.as_str())) {
        return Err(HookOutcome::Findings(format_config_edit_message(file_path)));
    }
    if language_for_path(file_path).is_none() {
        return Err(HookOutcome::Skipped("Non-code file".to_owned()));
    }
    Ok((file_path, tool))
}

fn evaluate(
    hook_input: &HookInput,
    custom_prompt: &str,
    include_docstrings: bool,
    min_confidence: Option<&str>,
) -> HookOutcome {
    let (file_path, tool) = match check_target(hook_input) {
        Ok(target) => target,
        Err(outcome) => return outcome,
    };
    if exceeds_content_limit(tool, hook_input) {
        return HookOutcome::Skipped("File too large".to_owned());
    }

    let checked = match tool {
        ToolKind::Edit if hook_input.tool_input.edits.is_empty() => {
            if hook_input.tool_input.new_string.is_empty() {
                return HookOutcome::Skipped("No content to check".to_owned());
            }
            match check_edit_fragment(
                &hook_input.tool_input.old_string,
                &hook_input.tool_input.new_string,
                file_path,
                include_docstrings,
            ) {
                Ok(fragment) => fragment,
                Err(error) => return detect_failure(error),
            }
        }
        ToolKind::Edit | ToolKind::MultiEdit => {
            if hook_input.tool_input.edits.is_empty() {
                return HookOutcome::Skipped("No content to check".to_owned());
            }
            let mut merged = FragmentCheck::default();
            for edit in &hook_input.tool_input.edits {
                if edit.new_string.is_empty() {
                    continue;
                }
                match check_edit_fragment(
                    &edit.old_string,
                    &edit.new_string,
                    file_path,
                    include_docstrings,
                ) {
                    Ok(fragment) => merged.merge(fragment),
                    Err(error) => return detect_failure(error),
                }
            }
            merged
        }
        ToolKind::Write => {
            let content = get_content_to_check(hook_input);
            if content.is_empty() {
                return HookOutcome::Skipped("No content to check".to_owned());
            }
            let baseline = write_baseline(file_path, &hook_input.cwd);
            match check_write_fragment(content, file_path, include_docstrings, baseline.as_deref())
            {
                Ok(fragment) => fragment,
                Err(error) => return detect_failure(error),
            }
        }
    };

    if checked.suppressed {
        return HookOutcome::Skipped("Suppressed by comment-checker: allow".to_owned());
    }
    if checked.comments.is_empty() {
        return HookOutcome::Clean;
    }

    let config = SuppressionConfig::load(Some(hook_input.cwd.as_str()));
    let mut metrics = FilterMetrics::default();
    let pre_gate = apply_filters_with_markers(
        &checked.comments,
        &checked.marker_reasons,
        &config,
        &mut metrics,
    );
    let filtered = apply_min_confidence(pre_gate.clone(), min_confidence);
    let counts = metric_counts(&filtered, &pre_gate, min_confidence, &metrics);
    if filtered.is_empty() {
        report_metrics(&counts);
        return HookOutcome::Clean;
    }

    let message = format_hook_message(&filtered, custom_prompt);
    report_metrics(&counts);
    HookOutcome::Findings(message)
}

/// One analyzed fragment: the comments the hook reports, their marker reasons, and whether a
/// valid marker suppresses the fragment.
#[derive(Default)]
struct FragmentCheck {
    comments: Vec<CommentInfo>,
    marker_reasons: Vec<Option<&'static str>>,
    suppressed: bool,
}

impl FragmentCheck {
    fn merge(&mut self, other: Self) {
        self.comments.extend(other.comments);
        self.marker_reasons.extend(other.marker_reasons);
        self.suppressed |= other.suppressed;
    }
}

fn retain_introduced(
    mut checked: FragmentCheck,
    comments: Vec<CommentInfo>,
    marker_reasons: &[Option<&'static str>],
    introduced_lines: Option<&HashSet<usize>>,
) -> FragmentCheck {
    for (index, comment) in comments.into_iter().enumerate() {
        let introduced = introduced_lines.is_none_or(|lines| {
            let first = comment.line_number.saturating_sub(1);
            let last = comment.last_line_number().saturating_sub(1);
            (first..=last).any(|line| lines.contains(&line))
        });
        if introduced {
            checked.comments.push(comment);
            checked
                .marker_reasons
                .push(marker_reasons.get(index).copied().flatten());
        }
    }
    checked
}

fn check_write_fragment(
    content: &str,
    file_path: &str,
    include_docstrings: bool,
    baseline: Option<&str>,
) -> Result<FragmentCheck, DetectError> {
    let comments = CommentDetector::detect_checked(content, file_path, include_docstrings)?;
    let analysis = analyze_suppression(content, &comments, None);
    let base = baseline.map(|base| engine::added_lines(base, content));
    let checked = FragmentCheck {
        suppressed: analysis.suppressed,
        ..FragmentCheck::default()
    };
    Ok(retain_introduced(
        checked,
        comments,
        &analysis.marker_reasons,
        base.as_ref(),
    ))
}

fn check_edit_fragment(
    old_string: &str,
    new_string: &str,
    file_path: &str,
    include_docstrings: bool,
) -> Result<FragmentCheck, DetectError> {
    let comments = CommentDetector::detect_checked(new_string, file_path, include_docstrings)?;
    // An empty base text is a whole-file write, where no line counts as added.
    let added = (!old_string.is_empty()).then(|| engine::added_lines(old_string, new_string));
    let analysis = analyze_suppression(new_string, &comments, added.as_ref());
    let checked = FragmentCheck {
        suppressed: analysis.suppressed,
        ..FragmentCheck::default()
    };
    Ok(retain_introduced(
        checked,
        comments,
        &analysis.marker_reasons,
        added.as_ref(),
    ))
}

fn detect_failure(error: DetectError) -> HookOutcome {
    match error {
        DetectError::BudgetExceeded => HookOutcome::Skipped("Parse budget exceeded".to_owned()),
        DetectError::Internal(reason) => HookOutcome::Failed(reason),
    }
}

/// Run the removal pass over the target file.
///
/// When the file is on disk the run analyzes its full content, because the payload names the file
/// but a partial edit fragment is not something a removal pass can rewrite safely. A missing file
/// falls back to the payload analysis and is never created.
fn evaluate_strip(
    hook_input: &HookInput,
    custom_prompt: &str,
    include_docstrings: bool,
    min_confidence: Option<&str>,
    policy: StripPolicy,
    propose: bool,
) -> HookCheckResult {
    let (file_path, _) = match check_target(hook_input) {
        Ok(target) => target,
        Err(outcome) => return outcome.into_result(),
    };

    let target = resolve_target_path(file_path, &hook_input.cwd);
    let content = match std::fs::read_to_string(&target) {
        Ok(content) => content,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let outcome = evaluate(
                hook_input,
                custom_prompt,
                include_docstrings,
                min_confidence,
            );
            let summary = if payload_has_removal_blocking_marker(hook_input) {
                "skipped - bypass marker present".to_owned()
            } else {
                format!("not rewritten - {} is not on disk", target.display())
            };
            return strip_message(&outcome, &summary);
        }
        Err(error) => {
            return strip_message(
                &HookOutcome::Failed(format!("could not read {}: {error}", target.display())),
                "not rewritten - the target could not be read",
            );
        }
    };

    if content.len() > MAX_CONTENT_BYTES {
        return strip_message(
            &HookOutcome::Skipped("File too large".to_owned()),
            "not rewritten - the file is over the inspect limit",
        );
    }
    let comments = match CommentDetector::detect_checked(&content, file_path, include_docstrings) {
        Ok(comments) => comments,
        Err(DetectError::BudgetExceeded) => {
            return strip_message(
                &HookOutcome::Skipped("Parse budget exceeded".to_owned()),
                "not rewritten - parse budget exceeded",
            );
        }
        Err(DetectError::Internal(reason)) => {
            return strip_message(
                &HookOutcome::Failed(reason),
                "not rewritten - the check did not run",
            );
        }
    };
    let analysis = analyze_suppression(&content, &comments, None);
    if analysis.suppressed {
        return strip_message(
            &HookOutcome::Skipped("Suppressed by comment-checker: allow".to_owned()),
            &format!("{} left untouched - suppressed", target.display()),
        );
    }
    let blocking = engine::has_removal_blocking_marker(&content);

    let config = SuppressionConfig::load(Some(hook_input.cwd.as_str()));
    let filtered = apply_min_confidence(
        apply_filters_with_markers(
            &comments,
            &analysis.marker_reasons,
            &config,
            &mut FilterMetrics::default(),
        ),
        min_confidence,
    );

    if filtered.is_empty() {
        let summary = if blocking {
            "skipped - bypass marker present".to_owned()
        } else {
            format!("no flagged comments in {}", target.display())
        };
        return strip_message(&HookOutcome::Clean, &summary);
    }
    let report = format_hook_message(&filtered, custom_prompt);
    if blocking {
        return strip_message(
            &HookOutcome::Findings(report),
            "skipped - bypass marker present",
        );
    }
    rewrite_approved(
        &target,
        &content,
        &filtered,
        &config,
        report,
        &RemovalRequest { policy, propose },
    )
}

/// Remove the flagged comments the config approves and keep the rest, summarising both.
///
/// `report` lists every finding whether or not it is removed. `comment-volume` and
/// `near-duplicate-comment` describe the set rather than one comment, so they are never removal
/// targets. An exact `duplicate-comment` finding is removable only when its host byte span still
/// verifies; an unverifiable duplicate stays in `kept`.
struct RemovalRequest {
    policy: StripPolicy,
    propose: bool,
}

fn rewrite_approved(
    target: &Path,
    content: &str,
    filtered: &[CommentInfo],
    config: &SuppressionConfig,
    report: String,
    removal: &RemovalRequest,
) -> HookCheckResult {
    let RemovalRequest { policy, propose } = *removal;
    let starts = line_starts(content);
    let (approved, kept): (Vec<CommentInfo>, Vec<CommentInfo>) = filtered
        .iter()
        .filter(|comment| {
            !comment
                .metadata
                .get("reason")
                .map(String::as_str)
                .is_some_and(|reason| {
                    matches!(
                        reason,
                        crate::filters::COMMENT_VOLUME_REASON
                            | crate::filters::NEAR_DUPLICATE_COMMENT_REASON
                    )
                })
        })
        .cloned()
        .partition(|comment| {
            let reason = comment.metadata.get("reason").map_or("", String::as_str);
            let removable = config.approves_removal(comment.file_path.as_str(), reason)
                && comment
                    .metadata
                    .get("reason")
                    .map(String::as_str)
                    .and_then(crate::filters::severity_for_reason)
                    .is_some_and(|severity| policy.allows(severity));
            if !removable {
                return false;
            }
            if reason == crate::filters::DUPLICATE_COMMENT_REASON {
                return locate_comment(content, &starts, comment).is_ok();
            }
            true
        });
    let kept_note = format!(
        "kept {} flagged comment(s) awaiting approval in {CONFIG_FILE_NAME}",
        kept.len()
    );
    if propose {
        return strip_message(
            &HookOutcome::Findings(report),
            &format!(
                "would remove {} flagged comment(s) from {} under the {} policy; {kept_note}",
                approved.len(),
                target.display(),
                policy.as_str()
            ),
        );
    }
    if approved.is_empty() {
        return strip_message(
            &HookOutcome::Findings(report),
            &format!("{} left untouched - {kept_note}", target.display()),
        );
    }
    let kept_suffix = if kept.is_empty() {
        String::new()
    } else {
        format!("; {kept_note}")
    };

    match strip_content(content, &approved) {
        Ok(stripped) => match write_atomic(target, content, stripped.as_bytes()) {
            Ok(()) => strip_message(
                &HookOutcome::Findings(report),
                &format!(
                    "removed {} flagged comment(s) from {}{kept_suffix} ({} policy)",
                    approved.len(),
                    target.display(),
                    policy.as_str()
                ),
            ),
            Err(error) => strip_message(
                &HookOutcome::Findings(report),
                &format!(
                    "{} left untouched - write failed: {error}",
                    target.display()
                ),
            ),
        },
        Err(reason) => strip_message(
            &HookOutcome::Findings(report),
            &format!("{} left untouched - {reason}", target.display()),
        ),
    }
}

/// Append the strip summary to the report the flag's run would have produced anyway.
fn strip_message(outcome: &HookOutcome, summary: &str) -> HookCheckResult {
    let mut message = outcome.message();
    if !message.ends_with('\n') {
        message.push('\n');
    }
    message.push('[');
    message.push_str(env!("CARGO_PKG_NAME"));
    message.push_str("] strip: ");
    message.push_str(summary);
    message.push('\n');
    HookCheckResult {
        exit_code: outcome.exit_code(),
        message,
    }
}

fn resolve_target_path(file_path: &str, payload_cwd: &str) -> PathBuf {
    let path = Path::new(file_path);
    if path.is_absolute() {
        return path.to_path_buf();
    }
    let base = if payload_cwd.is_empty() {
        std::env::current_dir().unwrap_or_default()
    } else {
        PathBuf::from(payload_cwd)
    };
    base.join(path)
}

fn line_starts(content: &str) -> Vec<usize> {
    let mut starts = vec![0];
    for (index, byte) in content.bytes().enumerate() {
        if byte == b'\n' {
            starts.push(index + 1);
        }
    }
    starts
}

fn row_of(starts: &[usize], offset: usize) -> usize {
    starts
        .partition_point(|&start| start <= offset)
        .saturating_sub(1)
}

fn line_end(starts: &[usize], len: usize, row: usize) -> usize {
    starts.get(row + 1).map_or(len, |&next| next - 1)
}

const fn is_indentation(character: char) -> bool {
    matches!(character, ' ' | '\t' | '\r')
}

/// The byte range of one flagged comment in `content`, or why it cannot be found unambiguously.
fn locate_comment(
    content: &str,
    starts: &[usize],
    comment: &CommentInfo,
) -> Result<(usize, usize), String> {
    let row = comment.line_number.saturating_sub(1);
    let expected = comment
        .span_text
        .as_deref()
        .unwrap_or(comment.text.as_str());
    if let Some((start, end)) = comment.byte_span {
        if start <= end
            && end <= content.len()
            && content.get(start..end) == Some(expected)
            && row_of(starts, start) == row
        {
            return Ok((start, end));
        }
    }
    if comment.metadata.get("reason").map(String::as_str)
        == Some(crate::filters::DUPLICATE_COMMENT_REASON)
    {
        return Err(format!(
            "flagged duplicate comment at line {} has no verifiable host span",
            comment.line_number
        ));
    }

    let Some(&start_of_line) = starts.get(row) else {
        return Err(format!(
            "flagged comment at line {} is past the end of the file",
            comment.line_number
        ));
    };
    let end_of_line = line_end(starts, content.len(), row);
    let line = &content[start_of_line..end_of_line];
    let indent = line.len() - line.trim_start_matches([' ', '\t']).len();
    let candidate = start_of_line + indent;
    if content[candidate..].starts_with(expected) {
        return Ok((candidate, candidate + expected.len()));
    }

    let mut matches = line
        .match_indices(expected)
        .map(|(index, _)| start_of_line + index);
    let found = (matches.next(), matches.next());
    match found {
        (Some(start), None) if content[start..].starts_with(expected) => {
            Ok((start, start + expected.len()))
        }
        (Some(_), Some(_)) => Err(format!(
            "flagged comment at line {} matches more than once",
            comment.line_number
        )),
        _ => Err(format!(
            "flagged comment at line {} could not be located",
            comment.line_number
        )),
    }
}

/// The bytes one comment's removal deletes. A comment that occupies its own line takes the line
/// including its ending; a trailing comment keeps the code and the ending; anything else takes just
/// its span.
fn removal_range(
    content: &str,
    starts: &[usize],
    start: usize,
    end: usize,
) -> Result<(usize, usize), String> {
    if end <= start || end > content.len() {
        return Err("flagged comment has an empty span".to_owned());
    }
    let start_row = row_of(starts, start);
    let end_row = row_of(starts, end - 1);
    let line_start = starts[start_row];
    let before = &content[line_start..start];
    let after = &content[end..line_end(starts, content.len(), end_row)];
    let owns_line = before.chars().all(is_indentation) && after.chars().all(is_indentation);
    if owns_line {
        let line_end = starts.get(end_row + 1).copied().unwrap_or(content.len());
        return Ok((line_start, line_end));
    }
    if before
        .chars()
        .any(|character| !matches!(character, ' ' | '\t'))
    {
        let trimmed = before.trim_end_matches([' ', '\t']).len();
        return Ok((line_start + trimmed, end));
    }
    Ok((start, end))
}

fn strip_content(content: &str, comments: &[CommentInfo]) -> Result<String, String> {
    let starts = line_starts(content);
    let mut spans = Vec::with_capacity(comments.len());
    for comment in comments {
        spans.push(locate_comment(content, &starts, comment)?);
    }
    spans.sort_unstable();

    let mut located: Vec<(usize, usize)> = Vec::with_capacity(spans.len());
    for span in spans {
        if let Some(&last) = located.last() {
            if span == last {
                continue;
            }
            if span.0 < last.1 {
                return Err(format!(
                    "flagged comments overlap near line {}",
                    row_of(&starts, span.0) + 1
                ));
            }
        }
        located.push(span);
    }

    let mut edits = Vec::with_capacity(located.len());
    for (start, end) in located {
        edits.push(removal_range(content, &starts, start, end)?);
    }
    edits.sort_unstable();
    for pair in edits.windows(2) {
        if pair[0].1 > pair[1].0 {
            return Err("flagged removals overlap".to_owned());
        }
    }

    let mut output = String::with_capacity(content.len());
    let mut output_starts = vec![0];
    let mut output_origins = vec![0];
    let mut cursor = 0;
    for (start, end) in edits {
        if start < cursor {
            return Err("flagged removals overlap".to_owned());
        }
        append_segment(
            content,
            cursor,
            start,
            &mut output,
            &mut output_starts,
            &mut output_origins,
        );
        cursor = end;
    }
    append_segment(
        content,
        cursor,
        content.len(),
        &mut output,
        &mut output_starts,
        &mut output_origins,
    );
    drop_emptied_lines(
        content,
        &starts,
        &mut output,
        &output_starts,
        &output_origins,
    );
    Ok(output)
}

/// Copy `content[from..to]` and remember which original byte starts each new output line, so a line
/// emptied by a removal can be told apart from a blank line that was already there.
fn append_segment(
    content: &str,
    from: usize,
    to: usize,
    output: &mut String,
    starts: &mut Vec<usize>,
    origins: &mut Vec<usize>,
) {
    if from >= to {
        return;
    }
    if output.len() == *starts.last().unwrap_or(&0) {
        if let Some(origin) = origins.last_mut() {
            *origin = from;
        }
    }
    let base = output.len();
    for (offset, byte) in content[from..to].bytes().enumerate() {
        if byte == b'\n' {
            starts.push(base + offset + 1);
            origins.push(from + offset + 1);
        }
    }
    output.push_str(&content[from..to]);
}

fn is_blank(line: &str) -> bool {
    line.chars()
        .all(|character| matches!(character, ' ' | '\t' | '\r'))
}

/// Drop each output line that a removal left blank, keeping blank lines the file already had.
fn drop_emptied_lines(
    content: &str,
    original_starts: &[usize],
    output: &mut String,
    starts: &[usize],
    origins: &[usize],
) {
    let mut keep = vec![true; starts.len()];
    let mut changed = false;
    for (index, &start) in starts.iter().enumerate() {
        if start >= output.len() {
            continue;
        }
        let end = starts.get(index + 1).map_or(output.len(), |&next| next - 1);
        if !is_blank(&output[start..end]) {
            continue;
        }
        let origin = origins.get(index).copied().unwrap_or(0);
        if origin >= content.len() {
            continue;
        }
        let original_row = row_of(original_starts, origin);
        let original_start = original_starts[original_row];
        let original_end = line_end(original_starts, content.len(), original_row);
        if !is_blank(&content[original_start..original_end]) {
            keep[index] = false;
            changed = true;
        }
    }
    if !changed {
        return;
    }
    let mut rebuilt = String::with_capacity(output.len());
    for (index, &start) in starts.iter().enumerate() {
        if keep[index] {
            let end = starts.get(index + 1).copied().unwrap_or(output.len());
            rebuilt.push_str(&output[start..end]);
        }
    }
    *output = rebuilt;
}

/// Replace the target in one pass, keeping the old bytes intact until the new file is complete.
///
/// The new content is written to a sibling temporary first, so a failed write never truncates the
/// target. Some platforms cannot rename over an existing file, so that error retries the rename
/// after removing the target and restores `original` if the second rename fails.
fn write_atomic(path: &Path, original: &str, bytes: &[u8]) -> std::io::Result<()> {
    let permissions = std::fs::metadata(path)
        .ok()
        .map(|metadata| metadata.permissions());
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .map_or_else(|| Path::new("."), |parent| parent);
    let name = path
        .file_name()
        .ok_or_else(|| std::io::Error::other("target has no file name"))?;
    let temporary = parent.join(format!(
        ".{}.{}.strip.tmp",
        name.to_string_lossy(),
        std::process::id()
    ));
    if let Err(error) = std::fs::write(&temporary, bytes) {
        let _ = std::fs::remove_file(&temporary);
        return Err(error);
    }
    if let Some(permissions) = permissions {
        if let Err(error) = std::fs::set_permissions(&temporary, permissions) {
            let _ = std::fs::remove_file(&temporary);
            return Err(error);
        }
    }
    match std::fs::rename(&temporary, path) {
        Ok(()) => Ok(()),
        Err(first_error) => {
            if path.exists() && std::fs::remove_file(path).is_ok() {
                if let Err(second_error) = std::fs::rename(&temporary, path) {
                    let _ = std::fs::write(path, original);
                    let _ = std::fs::remove_file(&temporary);
                    return Err(second_error);
                }
                return Ok(());
            }
            let _ = std::fs::remove_file(&temporary);
            Err(first_error)
        }
    }
}

/// Whether any content this call would inspect is over [`MAX_CONTENT_BYTES`].
fn exceeds_content_limit(tool: ToolKind, hook_input: &HookInput) -> bool {
    match tool {
        ToolKind::Edit if hook_input.tool_input.edits.is_empty() => {
            hook_input.tool_input.new_string.len() > MAX_CONTENT_BYTES
        }
        ToolKind::Edit | ToolKind::MultiEdit => hook_input
            .tool_input
            .edits
            .iter()
            .any(|edit| edit.new_string.len() > MAX_CONTENT_BYTES),
        ToolKind::Write => get_content_to_check(hook_input).len() > MAX_CONTENT_BYTES,
    }
}

#[must_use]
pub fn check_hook_input_json(input: &str, custom_prompt: &str) -> String {
    engine::result_json(&check_hook_input(input, custom_prompt))
}

#[must_use]
pub fn detect_comments_json(content: &str, file_path: &str, include_docstrings: bool) -> String {
    match CommentDetector::detect_checked(content, file_path, include_docstrings) {
        Ok(comments) => serde_json::to_string(&comments)
            .unwrap_or_else(|error| engine::fallback_json(&error.to_string())),
        Err(error) => engine::result_json(&HookOutcome::Failed(error.to_string()).into_result()),
    }
}

const METRICS_ENV: &str = "COMMENT_CHECKER_METRICS";

/// The requested `--strip-policy`; absent or unknown values are `balanced`, the same default as
/// test-checker. A tree that wants every flagged reason removed passes `aggressive` explicitly.
fn parse_strip_policy(value: Option<&str>) -> StripPolicy {
    value
        .and_then(|value| StripPolicy::parse(value.trim()))
        .unwrap_or(StripPolicy::Balanced)
}

fn confidence_rank(level: Option<&str>) -> u8 {
    match level {
        Some("medium") => 1,
        Some("high") => 2,
        _ => 0,
    }
}

fn severity_rank(reason: &str) -> Option<u8> {
    crate::filters::severity_for_reason(reason).map(|severity| match severity {
        crate::models::Severity::High => 2,
        crate::models::Severity::Medium => 1,
        crate::models::Severity::Low => 0,
    })
}
fn metric_counts(
    reported: &[CommentInfo],
    unfiltered: &[CommentInfo],
    min_confidence: Option<&str>,
    metrics: &crate::filters::FilterMetrics,
) -> std::collections::BTreeMap<String, usize> {
    let mut counts = std::collections::BTreeMap::new();
    for comment in reported {
        if let Some(reason) = comment.metadata.get("reason") {
            *counts.entry(reason.clone()).or_default() += 1;
        }
    }
    for (reason, count) in &metrics.suppressed_reasons {
        *counts
            .entry(format!("withheld-config:{reason}"))
            .or_default() += *count;
    }
    let floor = confidence_rank(min_confidence);
    if floor > 0 {
        for comment in unfiltered {
            let reason = comment.metadata.get("reason").map_or("", String::as_str);
            if reported
                .iter()
                .any(|kept| kept.line_number == comment.line_number && kept.text == comment.text)
            {
                continue;
            }
            if severity_rank(reason).is_some_and(|rank| rank < floor) {
                *counts
                    .entry(format!("withheld-confidence:{reason}"))
                    .or_default() += 1;
            }
        }
    }
    counts
}

fn report_metrics(counts: &std::collections::BTreeMap<String, usize>) {
    if std::env::var(METRICS_ENV).ok().as_deref() != Some("1") {
        return;
    }
    for (reason, count) in counts {
        eprintln!("[check-comments] metrics: {reason} {count}");
    }
}

fn get_content_to_check(input: &HookInput) -> &str {
    if input.tool_input.content.is_empty() {
        input.tool_input.new_string.as_str()
    } else {
        input.tool_input.content.as_str()
    }
}

fn payload_has_removal_blocking_marker(hook_input: &HookInput) -> bool {
    match classify_tool(&hook_input.tool_name) {
        Some(ToolKind::Edit) if hook_input.tool_input.edits.is_empty() => {
            engine::has_removal_blocking_marker(&hook_input.tool_input.new_string)
        }
        Some(ToolKind::Edit | ToolKind::MultiEdit) => hook_input
            .tool_input
            .edits
            .iter()
            .any(|edit| engine::has_removal_blocking_marker(&edit.new_string)),
        Some(ToolKind::Write) => {
            engine::has_removal_blocking_marker(get_content_to_check(hook_input))
        }
        None => false,
    }
}

const WRITE_BASELINE_ENV: &str = "COMMENT_CHECKER_WRITE_BASELINE";

fn write_baseline(file_path: &str, cwd: &str) -> Option<String> {
    if std::env::var(WRITE_BASELINE_ENV).ok().as_deref() != Some("1") {
        return None;
    }
    let output = std::process::Command::new("git")
        .arg("show")
        .arg(format!("HEAD:{file_path}"))
        .current_dir(if cwd.is_empty() { "." } else { cwd })
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8(output.stdout).ok()
}

fn skip(reason: &str) -> HookCheckResult {
    HookOutcome::Skipped(reason.to_owned()).into_result()
}

#[cfg(test)]
mod tests {
    use super::check_hook_input;
    use crate::detector::{
        FORCED_INTERNAL_FAILURE_REASON, set_forced_budget_exceeded, set_forced_internal_failure,
    };

    /// Both seams are process-wide switches; serialize the tests that flip them so one test never
    /// observes the other's switch.
    static TEST_SEAM_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn lock_seams() -> std::sync::MutexGuard<'static, ()> {
        TEST_SEAM_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Clears the test-only switch even if an assertion unwinds.
    struct ForcedInternalFailure;

    impl ForcedInternalFailure {
        fn enable() -> Self {
            set_forced_internal_failure(true);
            Self
        }
    }

    impl Drop for ForcedInternalFailure {
        fn drop(&mut self) {
            set_forced_internal_failure(false);
        }
    }

    /// Clears the test-only budget switch even if an assertion unwinds.
    struct ForcedBudgetExceeded;

    impl ForcedBudgetExceeded {
        fn enable() -> Self {
            set_forced_budget_exceeded(true);
            Self
        }
    }

    impl Drop for ForcedBudgetExceeded {
        fn drop(&mut self) {
            set_forced_budget_exceeded(false);
        }
    }

    #[test]
    fn internal_failure_exits_one_and_reports_did_not_run() {
        let _seams = lock_seams();
        let _forced = ForcedInternalFailure::enable();
        let input = r##"{"tool_name":"Write","tool_input":{"file_path":"test.py","content":"# comment\nprint(1)"}}"##;

        let result = check_hook_input(input, "");

        assert_eq!(result.exit_code, 1);
        assert_eq!(
            result.message,
            format!(
                "[check-comments] did not run — nothing checked this write.\n{FORCED_INTERNAL_FAILURE_REASON}\n"
            )
        );
    }

    #[test]
    fn budget_exceeded_exits_zero_with_a_visible_skip_not_a_failure() {
        let _seams = lock_seams();
        let _forced = ForcedBudgetExceeded::enable();
        let input = r##"{"tool_name":"Write","tool_input":{"file_path":"test.py","content":"# comment\nprint(1)"}}"##;

        let result = check_hook_input(input, "");

        assert_eq!(result.exit_code, 0);
        assert_eq!(
            result.message,
            "[check-comments] Skipping: Parse budget exceeded\n"
        );
        assert!(
            !result.message.contains("did not run"),
            "message: {}",
            result.message
        );
    }
}
