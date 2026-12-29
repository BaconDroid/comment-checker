use std::collections::{HashMap, HashSet};

use serde::Deserialize;

use crate::engine;
use crate::models::{CommentInfo, CommentType, Severity};

const SUPPRESSION_MARKER: &str = "comment-checker: allow";

/// The committed directory-exemption config, read from the git root.
pub(crate) const CONFIG_FILE_NAME: &str = ".comment-checker.json";

/// Reasons reported for a suppression marker that does not supplant the change it rides in.
const ALLOW_ADDED_REASON: &str = "allow-added";
const ALLOW_INVALID_REASON: &str = "allow-invalid";

/// The spared classes a marker may name as its reason class, one id per spare rule.
const SPARED_CLASSES: &[&str] = &[
    "license-header",
    "generated-file",
    "public-api-doc",
    "attribution",
    "bdd",
    "directive",
    "shebang",
];

#[derive(Clone, Copy, Debug, Default)]
pub struct BddFilter;

impl BddFilter {
    #[must_use]
    pub fn should_skip(&self, comment: &CommentInfo) -> bool {
        let first_line = comment.text.lines().next().unwrap_or_default().trim();
        let normalized = engine::strip_one_prefix(first_line, &["#", "//", "--"]);
        engine::BDD_KEYWORDS
            .iter()
            .any(|keyword| normalized.eq_ignore_ascii_case(keyword))
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct DirectiveFilter;

impl DirectiveFilter {
    #[must_use]
    pub fn should_skip(&self, comment: &CommentInfo) -> bool {
        let stripped = engine::strip_one_prefix(comment.text.trim(), &["#", "//", "/*", "--"]);
        let unmarked = stripped.strip_prefix('@').map_or(stripped, str::trim_start);
        engine::DIRECTIVE_PREFIXES.iter().any(|directive| {
            matches_directive(stripped, directive) || matches_directive(unmarked, directive)
        })
    }
}

fn matches_directive(text: &str, directive: &str) -> bool {
    if !engine::starts_with_ignore_ascii_case(text, directive) {
        return false;
    }
    let next = text.as_bytes().get(directive.len()).copied();
    if next.is_some_and(|byte| byte.is_ascii_alphanumeric() || byte == b'_') {
        return false;
    }
    // Bare product names only read as directives with their separator (`sonar-disable`,
    // `codacy: ignore`), so prose that merely starts with them is not spared.
    if matches!(directive, "sonar" | "codacy") {
        return next.is_some_and(|byte| matches!(byte, b':' | b'-'));
    }
    true
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ShebangFilter;

impl ShebangFilter {
    #[must_use]
    pub fn should_skip(&self, comment: &CommentInfo) -> bool {
        comment.text.trim().starts_with("#!")
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct SuppressionFilter;

impl SuppressionFilter {
    #[must_use]
    pub fn should_skip(&self, comment: &CommentInfo) -> bool {
        is_line_suppressed(&comment.text)
    }

    #[must_use]
    pub fn is_file_suppressed(&self, content: &str) -> bool {
        content.lines().any(is_line_suppressed)
    }
}

/// Whether the text carries a syntactically valid suppression marker.
#[must_use]
pub fn is_line_suppressed(text: &str) -> bool {
    marker_offset(text).is_some_and(|offset| marker_validity(text, offset) == MarkerValidity::Valid)
}

/// Whether the marker tail names a spared class and a non-empty justification.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum MarkerValidity {
    Valid,
    Invalid,
}

fn marker_offset(text: &str) -> Option<usize> {
    text.to_ascii_lowercase().find(SUPPRESSION_MARKER)
}

/// Classify the marker whose start is `offset` in `text`.
///
/// `comment-checker: allow` is valid on its own; the long form is
/// `comment-checker: allow <reason-class> -- <justification>`, where the class is one of
/// [`SPARED_CLASSES`].
fn marker_validity(text: &str, offset: usize) -> MarkerValidity {
    // A marker's tail ends at its own line: a grouped block's following lines are not part of it.
    let rest = &text[offset + SUPPRESSION_MARKER.len()..];
    let line = rest.split(['\n', '\r']).next().unwrap_or(rest);
    let rest = trim_comment_terminator(line);
    if rest.is_empty() {
        return MarkerValidity::Valid;
    }
    let Some((class, justification)) = rest.split_once("--") else {
        return MarkerValidity::Invalid;
    };
    let class = class.trim();
    let justification = justification.trim();
    if !SPARED_CLASSES
        .iter()
        .any(|known| known.eq_ignore_ascii_case(class))
        || justification.is_empty()
    {
        return MarkerValidity::Invalid;
    }
    MarkerValidity::Valid
}

fn trim_comment_terminator(text: &str) -> &str {
    let text = text.trim();
    for suffix in ["*/", "-->", "*)", "\"\"\"", "'''"] {
        if let Some(head) = text.strip_suffix(suffix) {
            return head.trim();
        }
    }
    text
}

/// Whether the detected item is a comment node rather than a string-literal docstring.
///
/// Python docstrings are string literals, so marker text inside them is text, not a comment. The
/// JavaScript/Java docstrings come from the grammar's comment query and keep comment syntax.
fn is_comment_node(comment: &CommentInfo) -> bool {
    if comment.comment_type != CommentType::Docstring {
        return true;
    }
    let trimmed = comment.text.trim_start();
    trimmed.starts_with("//") || trimmed.starts_with("/*")
}

/// The marker-level outcome for one analyzed fragment.
#[derive(Debug, Default)]
pub(crate) struct SuppressionAnalysis {
    /// A valid marker outside an added line suppresses the whole fragment.
    pub(crate) suppressed: bool,
    /// The report reason for a marker comment, aligned with the analyzed comment slice.
    pub(crate) marker_reasons: Vec<Option<&'static str>>,
}

/// Analyze the markers carried by host comment nodes in `content`.
///
/// A marker only counts when it sits inside a comment node's byte span, so the same text inside a
/// string literal does nothing. `added` is the set of 0-based lines this change added; `None` means
/// no line counts as added (a whole-file write, or a fragment with no base text).
pub(crate) fn analyze_suppression(
    content: &str,
    comments: &[CommentInfo],
    added: Option<&HashSet<usize>>,
) -> SuppressionAnalysis {
    let mut analysis = SuppressionAnalysis {
        suppressed: false,
        marker_reasons: vec![None; comments.len()],
    };
    for (index, comment) in comments.iter().enumerate() {
        if !is_comment_node(comment) {
            continue;
        }
        let Some(offset) = marker_offset(&comment.text) else {
            continue;
        };
        match marker_validity(&comment.text, offset) {
            MarkerValidity::Invalid => analysis.marker_reasons[index] = Some(ALLOW_INVALID_REASON),
            MarkerValidity::Valid => {
                let row = marker_row(content, comment, offset);
                if added.is_some_and(|lines| lines.contains(&row)) {
                    analysis.marker_reasons[index] = Some(ALLOW_ADDED_REASON);
                } else {
                    analysis.suppressed = true;
                }
            }
        }
    }
    analysis
}

/// The 0-based host line carrying the marker `offset` bytes into `comment`.
///
/// A host capture's span gives the exact host byte. An injected capture indexes injected text, so
/// its start line plus the newlines inside the comment is the host line.
fn marker_row(content: &str, comment: &CommentInfo, offset: usize) -> usize {
    if let Some((start, end)) = comment.byte_span {
        if start <= end
            && end <= content.len()
            && content.get(start..end) == Some(comment.text.as_str())
        {
            return content[..start + offset].matches('\n').count();
        }
    }
    comment.line_number.saturating_sub(1) + comment.text[..offset].matches('\n').count()
}

// --- classifier predicates ----------------------------------------------------------------------
//
// The justification allow-list and the code-smell kind labels below reimplement the classifier of
// `systemfsoftware/comment-checker` (Apache-2.0) - see NOTICE. They are private: the shared parity
// API-shape contract only names `apply_filters`, so the predicates must not become `pub`.

const LICENSE_MARKERS: &[&str] = &[
    "spdx-license-identifier",
    "copyright",
    "licensed under",
    "permission is hereby granted",
    "all rights reserved",
    "redistribution and use",
    "gnu general public license",
    "apache license",
    "mit license",
    "bsd license",
    "mozilla public license",
    "@license",
    "@preserve",
];

const GENERATED_MARKERS: &[&str] = &[
    "do not edit",
    "auto-generated",
    "autogenerated",
    "code generated",
    "generated by",
    "@generated",
    "automatically generated",
];

const ATTRIBUTION_MARKERS: &[&str] = &[
    "@author",
    "@copyright",
    "adapted from",
    "based on",
    "ported from",
    "credit",
    "@see",
    "@link",
];

/// Attribution tags that only count at the start of the comment (after the marker), so prose that
/// merely mentions `ref:`/`source:` mid-sentence is not read as provenance.
const ATTRIBUTION_PREFIXES: &[&str] = &["ref:", "source:"];

const DOC_MARKUP: &[&str] = &[
    "@param",
    "@returns",
    "@return",
    "@throws",
    "@raises",
    "@exception",
    "@example",
    "@see",
    "@author",
    "@deprecated",
    "@since",
    "@type",
    "@typedef",
    "@property",
    "# examples",
    "# panics",
    "# errors",
    "# safety",
    ":param",
    ":return:",
    ":rtype:",
    ":raises:",
    ":type",
    "args:",
    "returns:",
    "raises:",
    "yields:",
    "attributes:",
    "@brief",
    "@details",
    "@note",
    "@warning",
];

const TODO_PREFIXES: &[&str] = &["todo", "fixme"];

const CODE_KEYWORDS: &[&str] = &[
    "if ", "else ", "for ", "while ", "return ", "var ", "let ", "const ", "func ", "fn ",
    "class ", "def ", "import ", "from ", "print", "fmt.", "console.", "package ", "use ", "pub ",
    "throw ", "raise ", "echo ", "require(", "select ", "insert ", "update ", "delete ", "typeof ",
    "async ", "await ", "std::", "self.", "this.",
];

/// Punctuation that, on its own, reads as code (arrows and compound operators). `;`, `--` and `==`
/// are deliberately absent: they are common in prose and in directive descriptions (`-- reason`,
/// `; note`), so they cannot prove a line is commented-out code.
const CODE_SHAPE_PUNCTUATION: &[&str] = &["=>", ":="];

const COMMENT_MARKERS: &[&str] = &["<!--", "--[[", "/*", "(*", "{-", "//", "#", "--", "*"];
const COMMENT_CLOSERS: &[&str] = &["-->", "]]", "*)", "-}", "*/"];

/// Strip one leading comment marker.
fn strip_comment_marker(text: &str) -> &str {
    COMMENT_MARKERS
        .iter()
        .find(|marker| text.starts_with(**marker))
        .map_or(text, |marker| &text[marker.len()..])
}

/// Strip one leading comment marker, its matching closing delimiter, and surrounding whitespace.
fn stripped_after_marker(text: &str) -> &str {
    let stripped = strip_comment_marker(text).trim();
    let stripped = COMMENT_CLOSERS
        .iter()
        .find_map(|closer| stripped.strip_suffix(closer))
        .map_or(stripped, str::trim_end);
    stripped.trim_start()
}

fn any_contains(text: &str, list: &[&str]) -> bool {
    list.iter().any(|marker| text.contains(marker))
}

fn any_starts(text: &str, list: &[&str]) -> bool {
    list.iter().any(|prefix| text.starts_with(prefix))
}

fn any_starts_after_strip(text: &str, list: &[&str]) -> bool {
    let stripped = stripped_after_marker(text);
    let stripped = stripped.strip_prefix('@').unwrap_or(stripped);
    any_starts(stripped, list)
}

/// True when the text is shaped like an assignment: a bare identifier path, then a single `=`
/// (spaced or compact), then a value. A comparison or compound operator (`==`, `!=`, `<=`, `+=`,
/// `:=`, …) is not an assignment, and prose is rejected by the path-shaped left side.
fn assignment_equal_index(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    (0..bytes.len()).find(|&index| {
        bytes[index] == b'='
            && bytes.get(index + 1).copied() != Some(b'=')
            && !matches!(
                (index > 0).then(|| bytes[index - 1]),
                Some(
                    b'=' | b'!'
                        | b'<'
                        | b'>'
                        | b'+'
                        | b'-'
                        | b'*'
                        | b'/'
                        | b'%'
                        | b'&'
                        | b'|'
                        | b'^'
                        | b':'
                )
            )
    })
}

fn is_identifier(text: &str) -> bool {
    text.chars()
        .next()
        .is_some_and(|c| c.is_alphabetic() || c == '_')
        && text.chars().all(|c| c.is_alphanumeric() || c == '_')
}

/// Whether an assignment right-hand side looks like a code value rather than a prose phrase.
///
/// A single token (``1``, ``x``, ``foo()``) or one carrying code punctuation is a value; a
/// whitespace-separated phrase made only of words (`sum of parts`) is prose.
fn rhs_looks_like_code_value(rhs: &str) -> bool {
    if !rhs.chars().any(char::is_whitespace) {
        return true;
    }
    rhs.chars().any(|character| {
        matches!(
            character,
            '(' | ')'
                | '['
                | ']'
                | '{'
                | '}'
                | ';'
                | ','
                | '"'
                | '\''
                | '.'
                | ':'
                | '+'
                | '-'
                | '*'
                | '/'
                | '%'
                | '<'
                | '>'
                | '='
                | '!'
                | '&'
                | '|'
                | '^'
        )
    })
}

fn looks_like_assignment(text: &str) -> bool {
    let Some(index) = assignment_equal_index(text) else {
        return false;
    };
    let lhs = text[..index].trim();
    let rhs = text[index + 1..].trim();
    if rhs.is_empty() || !rhs_looks_like_code_value(rhs) {
        return false;
    }
    let path_char = |c: char| c.is_alphanumeric() || matches!(c, '_' | '.' | '[' | ']' | '*' | '&');
    let starts_path = lhs
        .chars()
        .next()
        .is_some_and(|c| c.is_alphabetic() || matches!(c, '_' | '*' | '&'));
    !lhs.is_empty() && starts_path && lhs.chars().all(path_char)
}

fn looks_like_annotated_assignment(text: &str) -> bool {
    let Some(index) = assignment_equal_index(text) else {
        return false;
    };
    let lhs = text[..index].trim();
    let rhs = text[index + 1..].trim();
    if rhs.is_empty() {
        return false;
    }
    let Some((name, annotation)) = lhs.split_once(':') else {
        return false;
    };
    let name = name.trim();
    let annotation = annotation.trim();
    let annotation_shape = !annotation.is_empty()
        && annotation
            .chars()
            .next()
            .is_some_and(|c| c.is_alphabetic() || c == '_')
        && annotation
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | '[' | ']' | ','));
    is_identifier(name) && annotation_shape && rhs_looks_like_code_value(rhs)
}

fn looks_like_preprocessor(stripped: &str) -> bool {
    ["#include", "#define"].iter().any(|prefix| {
        stripped.strip_prefix(prefix).is_some_and(|rest| {
            rest.chars()
                .next()
                .is_some_and(|c| c.is_whitespace() || c == '<' || c == '"')
        })
    })
}

const SQL_KEYWORD_PAIRS: &[(&str, &str)] = &[
    ("insert", "into"),
    ("update", "set"),
    ("delete", "from"),
    ("create", "table"),
    ("alter", "table"),
    ("drop", "table"),
];

fn contains_keyword(text: &str, keyword: &str) -> bool {
    text.match_indices(keyword).any(|(index, _)| {
        let before = index == 0 || !text.as_bytes()[index - 1].is_ascii_alphanumeric();
        let after = index + keyword.len();
        let after_ok = after == text.len() || !text.as_bytes()[after].is_ascii_alphanumeric();
        before && after_ok
    })
}

fn looks_like_sql(stripped: &str) -> bool {
    let mut words = stripped.split_whitespace();
    let Some(first) = words.next() else {
        return false;
    };
    if first == "select" {
        let Some(rest) = stripped.strip_prefix("select") else {
            return false;
        };
        let Some((columns, tail)) = rest.trim_start().split_once(" from ") else {
            return false;
        };
        let table = tail.split_whitespace().next().unwrap_or_default();
        return !table.is_empty()
            && columns.split(',').all(|column| {
                let column = column.trim();
                !column.is_empty() && !column.contains(char::is_whitespace)
            });
    }
    SQL_KEYWORD_PAIRS.iter().any(|(keyword, paired)| {
        first == *keyword
            && stripped
                .strip_prefix(keyword)
                .is_some_and(|rest| contains_keyword(rest, paired))
    })
}

const SHELL_COMMANDS: &[&str] = &[
    "echo", "printf", "cat", "grep", "sed", "awk", "curl", "wget", "rm", "cp", "mv", "mkdir",
    "chmod", "touch", "git", "npm", "cargo",
];

fn looks_like_shell_command(stripped: &str) -> bool {
    let Some(command) = stripped.split_whitespace().next() else {
        return false;
    };
    if !SHELL_COMMANDS.contains(&command) {
        return false;
    }
    let rest = stripped.strip_prefix(command).unwrap_or_default();
    // A quote must open an argument token: apostrophes inside prose (`isn't`, `cargo's`) are not
    // shell quoting.
    rest.split_whitespace()
        .any(|argument| argument.starts_with('"') || argument.starts_with('\''))
}

fn has_increment_punctuation(text: &str) -> bool {
    text.match_indices("++").any(|(index, _)| {
        let token_start = text[..index]
            .rfind(char::is_whitespace)
            .map_or(0, |position| position + 1);
        let before = &text[token_start..index];
        let next = text[index + 2..].chars().next();
        let boundary = next.is_none_or(|c| !c.is_alphanumeric() && c != '_');
        // `C++` names the language; other increments remain code-shaped.
        boundary && !before.eq_ignore_ascii_case("c")
    })
}

fn has_code_braces(text: &str) -> bool {
    (text.contains('{') || text.contains('}'))
        && (any_starts(text, CODE_KEYWORDS) || any_contains(text, &[";", "(", ")", "=", ":"]))
}

fn has_code_shape_punctuation(text: &str) -> bool {
    any_contains(text, CODE_SHAPE_PUNCTUATION)
        || has_increment_punctuation(text)
        || has_code_braces(text)
}

fn is_license(comment: &CommentInfo) -> bool {
    any_contains(&comment.normalized_text(), LICENSE_MARKERS)
}

fn is_generated_file(comment: &CommentInfo) -> bool {
    any_contains(&comment.normalized_text(), GENERATED_MARKERS)
}

fn is_attribution(comment: &CommentInfo) -> bool {
    let text = comment.normalized_text();
    any_contains(&text, ATTRIBUTION_MARKERS) || any_starts_after_strip(&text, ATTRIBUTION_PREFIXES)
}

fn is_public_api_doc(comment: &CommentInfo) -> bool {
    comment.is_public_api_doc
        || (comment.comment_type == CommentType::Docstring
            && any_contains(&comment.normalized_text(), DOC_MARKUP))
}

/// A line that reads as commented-out code: an assignment, an arrow/brace construct, or a statement
/// keyword paired with code punctuation. A keyword or bare punctuation alone is not enough, so a
/// directive description (`-- reason`, `; note`) or prose (`if you need…`) is not mistaken for code.
fn is_code_shaped(stripped: &str) -> bool {
    looks_like_assignment(stripped)
        || looks_like_annotated_assignment(stripped)
        || looks_like_preprocessor(stripped)
        || looks_like_sql(stripped)
        || looks_like_shell_command(stripped)
        || has_code_shape_punctuation(stripped)
        || (any_starts(stripped, CODE_KEYWORDS)
            && any_contains(stripped, &[";", "(", ")", "=", ":"]))
}

fn is_commented_out_code(comment: &CommentInfo) -> bool {
    let text = comment.normalized_text();
    is_code_shaped(stripped_after_marker(&text))
}

fn is_vacuous_todo(comment: &CommentInfo) -> bool {
    let text = comment.normalized_text();
    any_starts(stripped_after_marker(&text), TODO_PREFIXES)
}

/// Justifications the comment's own structure proves: a license, a generated notice, public-API
/// markup, or provenance. They stay unconditional because no keyword or smell can make them false.
fn is_structurally_justified(comment: &CommentInfo) -> bool {
    is_license(comment)
        || is_generated_file(comment)
        || is_public_api_doc(comment)
        || is_attribution(comment)
}

/// A text-level smell proven by the comment's own body; a marker must not acquit it (D13).
fn is_proven_smell(comment: &CommentInfo) -> bool {
    is_commented_out_code(comment) || is_vacuous_todo(comment)
}

fn reason_for(comment: &CommentInfo) -> &'static str {
    if is_commented_out_code(comment) {
        "commented-out-code"
    } else if is_vacuous_todo(comment) {
        "vacuous-todo"
    } else {
        "unnecessary-comment"
    }
}

/// The severity a reported reason carries.
///
/// Proven content smells read high and the residual prose reason and synthetic summary reasons
/// read low. Marker bookkeeping (`allow-added`, `allow-invalid`) and future unclassified reasons
/// carry no tier.
#[must_use]
pub fn severity_for_reason(reason: &str) -> Option<Severity> {
    match reason {
        "commented-out-code" | "vacuous-todo" => Some(Severity::High),
        "unnecessary-comment"
        | COMMENT_VOLUME_REASON
        | DUPLICATE_COMMENT_REASON
        | NEAR_DUPLICATE_COMMENT_REASON => Some(Severity::Low),
        _ => None,
    }
}

/// The severity floor a `--min-confidence` level sets on a report.
///
/// `low` and unknown values keep the report unchanged, `medium` drops the low tier, and `high`
/// keeps only the proven-smell tier so a legacy tree can ratchet down to the strongest evidence.
/// A comment without a tier (marker bookkeeping such as `allow-added`) always passes: it is a
/// violation of the change, not prose, and hiding it would be a silent loss.
#[must_use]
pub fn apply_min_confidence(comments: Vec<CommentInfo>, level: Option<&str>) -> Vec<CommentInfo> {
    let floor = match level {
        Some("medium") => 1,
        Some("high") => 2,
        _ => return comments,
    };
    comments
        .into_iter()
        .filter(|comment| {
            comment
                .metadata
                .get("reason")
                .map(String::as_str)
                .and_then(severity_for_reason)
                .is_none_or(|severity| {
                    (match severity {
                        Severity::High => 2,
                        Severity::Medium => 1,
                        Severity::Low => 0,
                    }) >= floor
                })
        })
        .collect()
}

fn is_spared(comment: &CommentInfo) -> bool {
    if is_structurally_justified(comment)
        || BddFilter.should_skip(comment)
        || ShebangFilter.should_skip(comment)
    {
        return true;
    }
    // D13: a directive or the opt-out marker must not acquit a proven text smell.
    if is_proven_smell(comment) {
        return false;
    }
    DirectiveFilter.should_skip(comment) || SuppressionFilter.should_skip(comment)
}

/// A validated `.comment-checker.json` rule: the paths it covers and the reason classes it names.
#[derive(Debug)]
struct ConfigRule {
    glob: String,
    reasons: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
struct ConfigFile {
    #[serde(default)]
    allow: Vec<ConfigEntry>,
    #[serde(default)]
    remove: Option<Vec<ConfigEntry>>,
}

#[derive(Debug, Default, Deserialize)]
struct ConfigEntry {
    #[serde(default)]
    glob: String,
    /// Canonical name, shared with test-checker; `rules` is the pre-unification alias.
    #[serde(default, alias = "rules")]
    reasons: Vec<String>,
    #[serde(default)]
    reason: String,
}

impl ConfigRule {
    fn matches(&self, relative: &str, reason: &str) -> bool {
        glob_matches(&self.glob, relative) && self.reasons.iter().any(|listed| listed == reason)
    }
}

/// The valid rules among `entries`: a blank glob, no reasons, or a blank reason drops the entry.
fn valid_rules(entries: &[ConfigEntry]) -> Vec<ConfigRule> {
    entries
        .iter()
        .filter_map(|entry| {
            let glob = entry.glob.trim().to_owned();
            let reasons = entry
                .reasons
                .iter()
                .map(|reason| reason.trim().to_owned())
                .filter(|reason| !reason.is_empty())
                .collect::<Vec<_>>();
            if glob.is_empty() || reasons.is_empty() || entry.reason.trim().is_empty() {
                return None;
            }
            Some(ConfigRule { glob, reasons })
        })
        .collect()
}

/// The committed `allow` exemptions and `remove` approvals from `<git root>/.comment-checker.json`.
#[derive(Debug, Default)]
pub(crate) struct SuppressionConfig {
    entries: Vec<ConfigRule>,
    removals: Vec<ConfigRule>,
    root: Option<String>,
}

impl SuppressionConfig {
    /// Read the config from the git root that contains the payload `cwd`.
    ///
    /// The walk stops at the first ancestor holding `.git`; a config in any other directory is
    /// ignored. A missing, unreadable, or malformed file yields no exemptions and no removals, and
    /// an entry with a blank glob, no reasons, or a blank reason is dropped.
    ///
    /// Removal always requires a valid matching `remove` entry: a missing file, a file without a
    /// `remove` key, an empty or unparseable file, and a `remove` array with no valid entry all
    /// approve nothing.
    pub(crate) fn load(cwd: Option<&str>) -> Self {
        let Some((root, _)) = payload_git_root(cwd) else {
            return Self::default();
        };
        let root_text = root.to_string_lossy().into_owned();
        let path = root.join(CONFIG_FILE_NAME);
        let mut config = Self {
            entries: Vec::new(),
            removals: Vec::new(),
            root: Some(root_text),
        };
        if !path.is_file() {
            return config;
        }
        let parsed = std::fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str::<ConfigFile>(&raw).ok());
        let Some(file) = parsed else {
            return config;
        };
        config.entries = valid_rules(&file.allow);
        if let Some(remove) = &file.remove {
            config.removals = valid_rules(remove);
        }
        config
    }

    /// Whether an `allow` entry exempts `reason` for `file_path`.
    fn exempts(&self, file_path: &str, reason: &str) -> bool {
        if self.entries.is_empty() {
            return false;
        }
        let relative = relative_to_cwd(file_path, self.root.as_deref());
        self.entries
            .iter()
            .any(|entry| entry.matches(&relative, reason))
    }

    /// Whether `--strip` may remove a flagged comment with `reason` in `file_path`.
    ///
    /// Only a matching `remove` entry approves; with no entry nothing is removable, and an `allow`
    /// entry never approves a removal.
    pub(crate) fn approves_removal(&self, file_path: &str, reason: &str) -> bool {
        if self.removals.is_empty() {
            return false;
        }
        let relative = relative_to_cwd(file_path, self.root.as_deref());
        self.removals
            .iter()
            .any(|rule| rule.matches(&relative, reason))
    }
}

/// The git root that contains the payload `cwd` (or the process directory when `cwd` is blank),
/// with the directory the walk started from.
fn payload_git_root(cwd: Option<&str>) -> Option<(std::path::PathBuf, std::path::PathBuf)> {
    let base = cwd
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::current_dir().ok())?;
    let root = git_root(&base)?;
    Some((root, base))
}

/// Whether `file_path` is the committed config at the git root containing `cwd`.
///
/// Only `<git root>/.comment-checker.json` qualifies: a same-named file in another directory is
/// not read by [`SuppressionConfig::load`], so editing it changes nothing the hook trusts. A
/// relative path resolves against `cwd`, `.`/`..` segments are folded away, and symlinked
/// parent directories are resolved when they exist. The config's own content is never consulted,
/// so no `allow` entry can exempt an edit to the file that grants it.
pub(crate) fn is_config_path(file_path: &str, cwd: Option<&str>) -> bool {
    let Some((root, base)) = payload_git_root(cwd) else {
        return false;
    };
    let file = std::path::PathBuf::from(file_path.replace('\\', "/"));
    let target = if file.is_absolute() {
        file
    } else {
        base.join(file)
    };
    let config = root.join(CONFIG_FILE_NAME);
    let target = fold_dots(&target);
    let config = fold_dots(&config);
    target == config || resolve_parent(&target) == resolve_parent(&config)
}

/// `path` without `.` segments and with each `..` removing the segment before it.
fn fold_dots(path: &std::path::Path) -> std::path::PathBuf {
    use std::path::Component;
    let mut folded = std::path::PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                folded.pop();
            }
            other => folded.push(other.as_os_str()),
        }
    }
    folded
}

/// `path` with its parent directory canonicalised, so a symlinked directory cannot hide the
/// config's identity. A parent that does not exist leaves the path as given.
fn resolve_parent(path: &std::path::Path) -> std::path::PathBuf {
    match (path.parent().map(std::fs::canonicalize), path.file_name()) {
        (Some(Ok(parent)), Some(name)) => parent.join(name),
        _ => path.to_path_buf(),
    }
}

/// The first ancestor of `start` (inclusive) that contains a `.git` entry.
fn git_root(start: &std::path::Path) -> Option<std::path::PathBuf> {
    let mut dir = start;
    loop {
        if dir.join(".git").exists() {
            return Some(dir.to_path_buf());
        }
        dir = dir.parent()?;
    }
}

/// `file_path` with separators normalised and `cwd` stripped when it prefixes the path.
fn relative_to_cwd(file_path: &str, cwd: Option<&str>) -> String {
    let file = normalize_path(file_path);
    let Some(base) = cwd.map(normalize_path) else {
        return file;
    };
    let base = base.trim_end_matches('/');
    if file == base {
        return String::new();
    }
    file.strip_prefix(base)
        .and_then(|rest| rest.strip_prefix('/'))
        .map_or_else(|| file.clone(), ToOwned::to_owned)
}

fn normalize_path(path: &str) -> String {
    let path = path.replace('\\', "/");
    path.strip_prefix("./")
        .map_or_else(|| path.clone(), ToOwned::to_owned)
}

/// Match a `/`-separated path glob. `**` matches zero or more path segments; `*` and `?` match
/// within one segment.
fn glob_matches(pattern: &str, path: &str) -> bool {
    let pattern = normalize_path(pattern);
    let pattern: Vec<&str> = pattern
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect();
    let path: Vec<&str> = path
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect();
    match_segments(&pattern, &path)
}

fn match_segments(pattern: &[&str], path: &[&str]) -> bool {
    match pattern.split_first() {
        None => path.is_empty(),
        Some((&"**", rest)) => (0..=path.len()).any(|index| match_segments(rest, &path[index..])),
        Some((segment, rest)) => path.split_first().is_some_and(|(path_segment, path_rest)| {
            segment_matches(segment, path_segment) && match_segments(rest, path_rest)
        }),
    }
}

fn segment_matches(pattern: &str, text: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let text: Vec<char> = text.chars().collect();
    let mut matched = vec![vec![false; text.len() + 1]; pattern.len() + 1];
    matched[0][0] = true;
    for row in 0..pattern.len() {
        if pattern[row] == '*' {
            matched[row + 1][0] = matched[row][0];
        }
        for column in 0..text.len() {
            matched[row + 1][column + 1] = match pattern[row] {
                '*' => matched[row][column + 1] || matched[row + 1][column],
                '?' => matched[row][column],
                character => matched[row][column] && character == text[column],
            };
        }
    }
    matched[pattern.len()][text.len()]
}

#[must_use]
pub fn apply_filters(comments: &[CommentInfo]) -> Vec<CommentInfo> {
    flag_comments(
        comments,
        &[],
        &SuppressionConfig::default(),
        &mut FilterMetrics::default(),
    )
}

/// Reason of the one finding that reports a change adding more than [`MAX_FLAGGED_COMMENTS`].
pub(crate) const COMMENT_VOLUME_REASON: &str = "comment-volume";

pub(crate) const DUPLICATE_COMMENT_REASON: &str = "duplicate-comment";

pub(crate) const NEAR_DUPLICATE_COMMENT_REASON: &str = "near-duplicate-comment";

#[derive(Debug, Default)]
pub(crate) struct FilterMetrics {
    pub(crate) suppressed_reasons: std::collections::BTreeMap<String, usize>,
}

pub(crate) fn is_synthetic_reason(reason: &str) -> bool {
    matches!(
        reason,
        COMMENT_VOLUME_REASON | DUPLICATE_COMMENT_REASON | NEAR_DUPLICATE_COMMENT_REASON
    )
}

const NEAR_DUPLICATE_TOKEN_FLOOR: usize = 6;

const NEAR_DUPLICATE_OVERLAP_TENTHS: usize = 8;

/// The most flagged comments one change may add before the change itself is reported.
///
/// A change that explains its non-obvious spots needs a handful of comments; past twenty flagged
/// ones the volume is a smell on its own, whatever each comment says. The limit is deliberately
/// high so it only fires on a bulk dump, and the finding is low severity.
const MAX_FLAGGED_COMMENTS: usize = 20;

/// Like [`apply_filters`], with the marker reasons from [`analyze_suppression`] aligned by index
/// and the directory exemptions from the config.
///
/// A marker comment is reported with its `allow-added`/`allow-invalid` reason instead of being
/// spared; every other comment goes through the normal spare/flag rules, and a comment whose
/// reason an `allow` entry names for its path is spared.
///
/// When more than [`MAX_FLAGGED_COMMENTS`] comments survive those rules, one extra
/// [`COMMENT_VOLUME_REASON`] finding follows the first of them. Spared, config-exempt, and marker
/// comments do not count, and an `allow` entry for the volume reason drops the finding.
#[must_use]
pub(crate) fn apply_filters_with_markers(
    comments: &[CommentInfo],
    marker_reasons: &[Option<&'static str>],
    config: &SuppressionConfig,
    metrics: &mut FilterMetrics,
) -> Vec<CommentInfo> {
    let mut findings = flag_comments(comments, marker_reasons, config, metrics);
    // Marker bookkeeping carries no severity tier, so a tier marks a flagged comment.
    let is_flagged = |comment: &CommentInfo| comment.metadata.contains_key("severity");
    let flagged = findings
        .iter()
        .filter(|comment| is_flagged(comment))
        .count();
    if flagged > MAX_FLAGGED_COMMENTS {
        if let Some(first) = findings.iter().position(is_flagged) {
            let anchor = &findings[first];
            if !config.exempts(anchor.file_path.as_str(), COMMENT_VOLUME_REASON) {
                let volume = CommentInfo {
                    text: format!(
                        "{flagged} flagged comments added in one change (more than \
                         {MAX_FLAGGED_COMMENTS}); keep only the comments that explain why"
                    ),
                    line_number: anchor.line_number,
                    file_path: anchor.file_path.clone(),
                    comment_type: anchor.comment_type,
                    is_docstring: false,
                    metadata: std::collections::BTreeMap::from([
                        ("reason".to_owned(), COMMENT_VOLUME_REASON.to_owned()),
                        ("severity".to_owned(), Severity::Low.as_str().to_owned()),
                    ]),
                    byte_span: None,
                    span_text: None,
                    is_public_api_doc: false,
                };
                findings.insert(first + 1, volume);
            }
        }
    }
    append_duplicate_findings(&mut findings, &is_flagged, config);
    findings
}

fn duplicate_text(comment: &CommentInfo) -> String {
    comment
        .text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn duplicate_tokens(text: &str) -> Vec<String> {
    text.split(|character: char| !character.is_alphanumeric())
        .filter(|token| !token.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

fn near_duplicate(left: &[String], right: &[String]) -> bool {
    if left.len() < NEAR_DUPLICATE_TOKEN_FLOOR || right.len() < NEAR_DUPLICATE_TOKEN_FLOOR {
        return false;
    }
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for token in right {
        *counts.entry(token.as_str()).or_default() += 1;
    }
    let mut shared = 0;
    for token in left {
        if let Some(count) = counts.get_mut(token.as_str()) {
            if *count > 0 {
                *count -= 1;
                shared += 1;
            }
        }
    }
    let union = left.len() + right.len() - shared;
    union > 0 && shared * 10 >= union * NEAR_DUPLICATE_OVERLAP_TENTHS
}

struct DuplicateSource {
    text: String,
    raw_text: String,
    tokens: Vec<String>,
    line: usize,
    file_path: String,
    comment_type: CommentType,
    is_docstring: bool,
    byte_span: Option<(usize, usize)>,
}

fn append_duplicate_findings(
    findings: &mut Vec<CommentInfo>,
    is_flagged: &dyn Fn(&CommentInfo) -> bool,
    config: &SuppressionConfig,
) {
    let source_positions: Vec<usize> = findings
        .iter()
        .enumerate()
        .filter(|(_, comment)| {
            is_flagged(comment)
                && !comment
                    .metadata
                    .get("reason")
                    .map(String::as_str)
                    .is_some_and(is_synthetic_reason)
        })
        .map(|(position, _)| position)
        .collect();
    let sources: Vec<DuplicateSource> = source_positions
        .iter()
        .map(|&position| {
            let comment = &findings[position];
            let text = duplicate_text(comment);
            let tokens = duplicate_tokens(&text);
            DuplicateSource {
                text,
                raw_text: comment.text.clone(),
                tokens,
                line: comment.line_number,
                file_path: comment.file_path.clone(),
                comment_type: comment.comment_type,
                is_docstring: comment.is_docstring,
                byte_span: comment.byte_span,
            }
        })
        .collect();
    let mut extra = Vec::new();
    for (index, source) in sources.iter().enumerate() {
        let earlier = sources[..index].iter().find_map(|other| {
            if other.text == source.text {
                Some((other.line, true))
            } else if near_duplicate(&other.tokens, &source.tokens) {
                Some((other.line, false))
            } else {
                None
            }
        });
        let Some((earlier_line, exact)) = earlier else {
            continue;
        };
        let reason = if exact {
            DUPLICATE_COMMENT_REASON
        } else {
            NEAR_DUPLICATE_COMMENT_REASON
        };
        if config.exempts(source.file_path.as_str(), reason) {
            continue;
        }
        // Identical text is provable, so consolidation is safe advice. A near-duplicate can
        // differ in the word carrying the meaning ("beginning"/"end"), so it only reports.
        let text = if exact {
            format!(
                "This comment repeats the flagged comment at line {earlier_line}; keep one copy."
            )
        } else {
            format!("This comment nearly duplicates the flagged comment at line {earlier_line}.")
        };
        extra.push((
            source_positions[index],
            CommentInfo {
                text,
                line_number: source.line,
                file_path: source.file_path.clone(),
                comment_type: source.comment_type,
                is_docstring: source.is_docstring,
                metadata: std::collections::BTreeMap::from([
                    ("reason".to_owned(), reason.to_owned()),
                    ("severity".to_owned(), Severity::Low.as_str().to_owned()),
                ]),
                byte_span: source.byte_span,
                span_text: Some(source.raw_text.clone()),
                is_public_api_doc: false,
            },
        ));
    }
    for (position, finding) in extra.into_iter().rev() {
        findings.insert(position + 1, finding);
    }
}

fn flag_comments(
    comments: &[CommentInfo],
    marker_reasons: &[Option<&'static str>],
    config: &SuppressionConfig,
    metrics: &mut FilterMetrics,
) -> Vec<CommentInfo> {
    comments
        .iter()
        .enumerate()
        .filter_map(|(index, comment)| {
            if let Some(reason) = marker_reasons.get(index).copied().flatten() {
                let mut kept = comment.clone();
                kept.metadata.insert("reason".to_owned(), reason.to_owned());
                return Some(kept);
            }
            if is_spared(comment) {
                return None;
            }
            let mut kept = comment.clone();
            let reason = reason_for(comment).to_owned();
            if config.exempts(kept.file_path.as_str(), &reason) {
                *metrics.suppressed_reasons.entry(reason).or_default() += 1;
                return None;
            }
            kept.metadata.insert("reason".to_owned(), reason);
            Some(kept)
        })
        .collect::<Vec<_>>()
        .into_iter()
        .map(|mut comment| {
            let severity = comment
                .metadata
                .get("reason")
                .map(String::as_str)
                .and_then(severity_for_reason);
            if let Some(severity) = severity {
                comment
                    .metadata
                    .insert("severity".to_owned(), severity.as_str().to_owned());
            }
            comment
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{CONFIG_FILE_NAME, SuppressionConfig};

    fn temp_git_root(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cc-b1-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        dir
    }

    #[test]
    fn suppression_config_exempts_the_matching_reason_for_the_matching_glob() {
        // given: a git root whose config exempts unnecessary-comment under tests/**
        let root = temp_git_root("match");
        std::fs::write(
            root.join(CONFIG_FILE_NAME),
            r#"{"allow":[{"glob":"tests/**","reasons":["unnecessary-comment"],"reason":"legacy suite notes"}]}"#,
        )
        .unwrap();

        // when
        let config = SuppressionConfig::load(Some(root.to_string_lossy().as_ref()));

        // then: the covered path and reason are exempt; neighbouring paths and reasons are not
        assert!(config.exempts("tests/api.rs", "unnecessary-comment"));
        assert!(config.exempts("tests/nested/api.rs", "unnecessary-comment"));
        assert!(!config.exempts("src/api.rs", "unnecessary-comment"));
        assert!(!config.exempts("tests/api.rs", "vacuous-todo"));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn suppression_config_drops_malformed_entries() {
        // given: three malformed entries and one valid one
        let root = temp_git_root("malformed");
        std::fs::write(
            root.join(CONFIG_FILE_NAME),
            r#"{"allow":[
                {"glob":"","reasons":["unnecessary-comment"],"reason":"valid reason"},
                {"glob":"tests/**","reasons":["unnecessary-comment"],"reason":"   "},
                {"glob":"tests/**","reasons":[],"reason":"valid reason"},
                {"glob":"tests/**","reasons":["unnecessary-comment"],"reason":"valid reason"}
            ]}"#,
        )
        .unwrap();

        // when
        let config = SuppressionConfig::load(Some(root.to_string_lossy().as_ref()));

        // then: only the fully valid entry survives (blank glob and blank reason dropped)
        assert_eq!(config.entries.len(), 1);
        assert!(config.exempts("tests/a.py", "unnecessary-comment"));
        assert!(!config.exempts("tests/a.py", "vacuous-todo"));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn suppression_config_without_git_root_or_valid_file_yields_nothing() {
        // given: a directory with no .git ancestor we control, and a malformed file at a root
        let bare = std::env::temp_dir().join(format!("cc-b1-bare-{}", std::process::id()));
        std::fs::create_dir_all(&bare).unwrap();
        let malformed = temp_git_root("malformed-json");
        std::fs::write(malformed.join(CONFIG_FILE_NAME), "{not json").unwrap();

        // when
        let missing = SuppressionConfig::load(Some(bare.to_string_lossy().as_ref()));
        let broken = SuppressionConfig::load(Some(malformed.to_string_lossy().as_ref()));

        // then
        assert!(missing.entries.is_empty());
        assert!(broken.entries.is_empty());
        std::fs::remove_dir_all(&bare).unwrap();
        std::fs::remove_dir_all(&malformed).unwrap();
    }

    #[test]
    fn glob_segments_match_within_one_segment_and_double_star_covers_depth() {
        // then: `*` never crosses a separator, `**` does
        assert!(super::glob_matches("tests/**", "tests/a/b.py"));
        assert!(super::glob_matches("*.py", "a.py"));
        assert!(!super::glob_matches("*.py", "tests/a.py"));
        assert!(super::glob_matches("**/*.py", "tests/a.py"));
    }
}
