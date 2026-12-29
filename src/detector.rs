use std::cell::Cell;
use std::collections::HashMap;
use std::fmt;
use std::ops::ControlFlow;
use std::sync::{Arc, LazyLock, Mutex};

use tree_sitter::{ParseOptions, ParseState, Parser, Query, QueryCursor, StreamingIterator};

use crate::engine;
use crate::language::{docstring_prefixes, language_for_path};
use crate::models::{CommentInfo, CommentType};

/// Why detection produced no comments. The hook maps these to visible outcomes instead of
/// reporting a pass. Crate-private: the public API keeps its historical `Vec` shape, and the
/// fail-open path is [`CommentDetector::detect_checked`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum DetectError {
    /// The parse reached [`PARSE_OPERATION_BUDGET`] without producing a tree.
    BudgetExceeded,
    /// A runtime, query, or parser failed in a way the hook cannot recover from.
    Internal(String),
}

/// The detector's findings, or the reason it could not produce them.
pub(crate) type DetectResult = Result<Vec<CommentInfo>, DetectError>;

impl fmt::Display for DetectError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BudgetExceeded => formatter.write_str("parse budget exceeded"),
            Self::Internal(reason) => formatter.write_str(reason),
        }
    }
}

/// Test-only switch proving the internal-failure path end to end. Production builds have no way to
/// set it: there is no environment variable or flag.
#[cfg(test)]
static FORCE_INTERNAL_FAILURE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// The reason reported while [`FORCE_INTERNAL_FAILURE`] is on.
#[cfg(test)]
pub(crate) const FORCED_INTERNAL_FAILURE_REASON: &str = "forced internal failure";

/// Turn the test-only internal-failure switch on or off.
#[cfg(test)]
pub(crate) fn set_forced_internal_failure(enabled: bool) {
    FORCE_INTERNAL_FAILURE.store(enabled, std::sync::atomic::Ordering::SeqCst);
}

/// Test-only switch proving the budget path end to end. Production builds have no way to set it:
/// there is no environment variable or flag.
#[cfg(test)]
static FORCE_BUDGET_EXCEEDED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Turn the test-only budget switch on or off.
#[cfg(test)]
pub(crate) fn set_forced_budget_exceeded(enabled: bool) {
    FORCE_BUDGET_EXCEEDED.store(enabled, std::sync::atomic::Ordering::SeqCst);
}

struct Runtime {
    name: String,
    language: tree_sitter::Language,
    comment_query: Query,
    docstring_query: Option<Query>,
    injection_query: Option<Query>,
}

static RUNTIMES: LazyLock<Mutex<HashMap<String, Arc<Runtime>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

#[derive(Debug, Default)]
pub struct CommentDetector;

impl CommentDetector {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }

    /// Detect comments, keeping the historical `Vec` return for test and bench callers.
    ///
    /// An internal failure yields an empty list here, so this is **not** safe for the hook: the
    /// hook path uses [`Self::detect_checked`] to turn a failure into a visible `did not run`.
    #[must_use]
    pub fn detect(
        &self,
        content: &str,
        file_path: &str,
        include_docstrings: bool,
    ) -> Vec<CommentInfo> {
        Self::detect_checked(content, file_path, include_docstrings).unwrap_or_default()
    }

    /// Detect comments, reporting why detection could not run.
    pub(crate) fn detect_checked(
        content: &str,
        file_path: &str,
        include_docstrings: bool,
    ) -> DetectResult {
        reset_parse_budget();
        let Some(name) = language_for_path(file_path) else {
            return Ok(Vec::new());
        };
        let runtime = runtime_by_name(name)?;
        let source = content.as_bytes();
        let tree = parse_with_runtime(&runtime, source, file_path)?;

        let mut comments = extract(
            &runtime,
            &tree,
            content,
            file_path,
            CaptureScope::HOST,
            include_docstrings,
        );
        collect_injected_comments(
            &runtime,
            &tree,
            source,
            file_path,
            include_docstrings,
            &mut comments,
        )?;
        // An injected region can overlap what the host comment query already matched.
        Ok(engine::dedupe_by(comments, |comment| {
            (comment.line_number, comment.normalized_text())
        }))
    }

    /// Analyze an edit, keeping the historical `Vec` return for test and bench callers.
    ///
    /// As with [`Self::detect`], an internal failure yields an empty list.
    #[must_use]
    pub fn detect_edit(
        &self,
        old_string: &str,
        new_string: &str,
        file_path: &str,
        include_docstrings: bool,
    ) -> Vec<CommentInfo> {
        let Ok(comments) = Self::detect_checked(new_string, file_path, include_docstrings) else {
            return Vec::new();
        };
        if old_string.is_empty() {
            return comments;
        }
        // Keep only comments that sit on a line the edit actually added, using an LCS over the old
        // and new lines. This is accurate for repeated/moved text, where a plain set-membership
        // check would drop a genuinely new comment whose text already appeared elsewhere.
        let added = engine::added_lines(old_string, new_string);
        comments
            .into_iter()
            .filter(|comment| {
                let first = comment.line_number.saturating_sub(1);
                let last = comment.last_line_number().saturating_sub(1);
                (first..=last).any(|line| added.contains(&line))
            })
            .collect()
    }
}

fn runtime_by_name(name: &str) -> Result<Arc<Runtime>, DetectError> {
    #[cfg(test)]
    if FORCE_INTERNAL_FAILURE.load(std::sync::atomic::Ordering::SeqCst) {
        return Err(DetectError::Internal(
            FORCED_INTERNAL_FAILURE_REASON.to_owned(),
        ));
    }

    let Ok(mut runtimes) = RUNTIMES.lock() else {
        return Err(DetectError::Internal(
            "language runtime unavailable: runtime cache poisoned".to_owned(),
        ));
    };
    if let Some(runtime) = runtimes.get(name) {
        return Ok(Arc::clone(runtime));
    }

    let language = tree_sitter_language_pack::get_language(name)
        .map_err(|_| DetectError::Internal(format!("language runtime unavailable: {name}")))?;
    let comment_query = Query::new(&language, engine::comment_query(name))
        .map_err(|_| DetectError::Internal(format!("query compilation failed: {name}")))?;
    // Optional queries stay best-effort: a language without docstrings or injections parses fine
    // without them.
    let docstring_query = crate::language::docstring_query(name)
        .and_then(|source| Query::new(&language, source).ok());
    let injection_query = tree_sitter_language_pack::get_injections_query(name)
        .and_then(|source| Query::new(&language, source).ok());
    let runtime = Arc::new(Runtime {
        name: name.to_owned(),
        language,
        comment_query,
        docstring_query,
        injection_query,
    });
    runtimes.insert(name.to_owned(), Arc::clone(&runtime));
    Ok(runtime)
}

/// Progress callbacks (each covering a fixed 100 parser operations) allowed per top-level
/// detection call.
///
/// The shared engine aborts on a 50 ms wall clock, so identical bytes near that boundary are
/// sometimes analyzed and sometimes skipped depending on machine load. A budget of parser
/// operations is a deterministic function of the input: the same bytes always consume the same
/// number of operations and therefore always reach the same decision. Measured on this binary,
/// 5,000 callbacks completes the largest real source payload in the corpus (a 484 KB Python file at
/// 3,909) while staying below a 407 KB minified JavaScript bundle (6,500) and a 1,067 KB one
/// (18,577), which are stable skips.
const PARSE_OPERATION_BUDGET: u64 = 5_000;

thread_local! {
    static PARSE_OPERATIONS_USED: Cell<u64> = const { Cell::new(0) };
}

/// Start a new budget window. Every detection call begins one, so the parses of one call share the
/// budget while a later call starts fresh.
fn reset_parse_budget() {
    PARSE_OPERATIONS_USED.with(|used| used.set(0));
}

/// Parse `source` against a deterministic operation budget.
///
/// The engine's wall-clock abort is deliberately not used here: its outcome depends on host load,
/// so the same bytes could analyze on one run and skip on the next. `engine.rs` is byte-identical
/// with the sibling hook and cannot grow the abort flag this needs, so the parse is performed here
/// with the same `tree_sitter` API and a fresh parser. A fresh parser also avoids the engine cache's
/// resume-after-abort state, where a cancelled parse leaves the cached parser mid-document.
///
/// `None` with the abort flag set is a deterministic [`DetectError::BudgetExceeded`]; any other
/// `None` is a genuine parse failure.
fn parse_with_runtime(
    runtime: &Runtime,
    source: &[u8],
    file_path: &str,
) -> Result<tree_sitter::Tree, DetectError> {
    #[cfg(test)]
    if FORCE_BUDGET_EXCEEDED.load(std::sync::atomic::Ordering::SeqCst) {
        return Err(DetectError::BudgetExceeded);
    }

    let used = PARSE_OPERATIONS_USED.with(Cell::get);
    if used >= PARSE_OPERATION_BUDGET {
        return Err(DetectError::BudgetExceeded);
    }
    let mut parser = Parser::new();
    parser
        .set_language(&runtime.language)
        .map_err(|_| DetectError::Internal(format!("parse failed: {file_path}")))?;
    let ticks = Cell::new(0_u64);
    let aborted = Cell::new(false);
    let len = source.len();
    let tree = {
        let mut progress = |_state: &ParseState| {
            ticks.set(ticks.get() + 1);
            if used + ticks.get() >= PARSE_OPERATION_BUDGET {
                aborted.set(true);
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        };
        let options = ParseOptions::new().progress_callback(&mut progress);
        let mut read = |offset: usize, _: tree_sitter::Point| {
            if offset < len {
                &source[offset..]
            } else {
                Default::default()
            }
        };
        parser.parse_with_options(&mut read, None, Some(options))
    };
    PARSE_OPERATIONS_USED.with(|used_cell| used_cell.set(used + ticks.get()));
    match tree {
        Some(tree) => Ok(tree),
        None if aborted.get() => Err(DetectError::BudgetExceeded),
        None => Err(DetectError::Internal(format!("parse failed: {file_path}"))),
    }
}

fn extract(
    runtime: &Runtime,
    tree: &tree_sitter::Tree,
    content: &str,
    file_path: &str,
    scope: CaptureScope,
    include_docstrings: bool,
) -> Vec<CommentInfo> {
    let input = CaptureInput {
        tree,
        source: content.as_bytes(),
        file_path,
        language_name: &runtime.name,
        scope,
    };
    let mut comments = captures_to_comments(&runtime.comment_query, &input, false);
    if include_docstrings {
        let docstrings = runtime.docstring_query.as_ref().map_or_else(
            || {
                if runtime.name == "python" {
                    python_docstrings(content, tree, file_path, scope)
                } else {
                    Vec::new()
                }
            },
            |docstring_query| {
                if tree.root_node().has_error() {
                    Vec::new()
                } else {
                    docstrings_from_query(docstring_query, &input)
                }
            },
        );
        merge_docstrings(&mut comments, docstrings);
    }
    group_line_comment_blocks(&mut comments, content);
    comments
}

/// Whether a capture indexes the host file or injected text embedded in it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CaptureOrigin {
    Host,
    Injected,
}

impl CaptureOrigin {
    const fn is_host(self) -> bool {
        matches!(self, Self::Host)
    }
}

/// Where a capture lives: host row offset and whether its bytes index host or injected text.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct CaptureScope {
    row_offset: usize,
    origin: CaptureOrigin,
}

impl CaptureScope {
    const HOST: Self = Self {
        row_offset: 0,
        origin: CaptureOrigin::Host,
    };

    const fn injected(row_offset: usize) -> Self {
        Self {
            row_offset,
            origin: CaptureOrigin::Injected,
        }
    }
}

struct CaptureInput<'a> {
    tree: &'a tree_sitter::Tree,
    source: &'a [u8],
    file_path: &'a str,
    language_name: &'a str,
    scope: CaptureScope,
}

/// Land a docstring capture on the range the comment query already found.
///
/// Both queries match `/** ... */`, and `dedupe_by` keeps the first entry, so appending the
/// docstring would lose to the plain capture. A plain capture is typed `Block`, and only a
/// `Docstring` earns the contract-markup promotion, so losing here silences `@param` entirely.
fn merge_docstrings(comments: &mut Vec<CommentInfo>, docstrings: Vec<CommentInfo>) {
    for docstring in docstrings {
        let key = (docstring.line_number, docstring.normalized_text());
        let existing = comments
            .iter_mut()
            .find(|comment| (comment.line_number, comment.normalized_text()) == key);
        match existing {
            Some(slot) => *slot = docstring,
            None => comments.push(docstring),
        }
    }
}

/// Fold consecutive same-marker line comments into the one block they read as.
///
/// A multi-line `//`, `#`, `--`, or `///` block is one comment for filtering, severity, volume,
/// and XML reporting. Block comments are already one node and stay separate. Only contiguous
/// byte ranges on consecutive lines fold, and the merged span covers the whole block, so
/// `content[start..end] == text` stays exact for `locate_comment` and `--strip`.
fn group_line_comment_blocks(comments: &mut Vec<CommentInfo>, content: &str) {
    let mut index = 0;
    while index < comments.len() {
        let start = index;
        while index + 1 < comments.len() {
            if !same_line_comment_block(&comments[index], &comments[index + 1], content) {
                break;
            }
            index += 1;
        }
        if index > start {
            let first = &comments[start];
            let last = &comments[index];
            let (Some((first_start, _)), Some((_, last_end))) = (first.byte_span, last.byte_span)
            else {
                break;
            };
            let line_number = first.line_number;
            let file_path = first.file_path.clone();
            let comment_type = first.comment_type;
            let is_docstring = first.is_docstring;
            comments[start] = CommentInfo {
                text: content[first_start..last_end].to_owned(),
                line_number,
                file_path,
                comment_type,
                is_docstring,
                byte_span: Some((first_start, last_end)),
                ..comments[start].clone()
            };
            comments.drain(start + 1..=index);
            index = start;
        }
        index += 1;
    }
}

fn same_line_comment_block(current: &CommentInfo, next: &CommentInfo, content: &str) -> bool {
    let Some(marker) = line_comment_marker(current) else {
        return false;
    };
    if line_comment_marker(next) != Some(marker) || next.line_number != current.line_number + 1 {
        return false;
    }
    match (current.byte_span, next.byte_span) {
        (Some((_, current_end)), Some((next_start, _))) => {
            current_end <= next_start
                && content
                    .get(current_end..next_start)
                    .is_some_and(|gap| gap.chars().all(|c| matches!(c, ' ' | '\t' | '\r' | '\n')))
        }
        _ => false,
    }
}

/// The leading marker of a line comment, or `None` for a block comment or a line without one.
///
/// Rustdoc `///`/`//!` get their own markers so a doc block does not merge into a plain `//` block;
/// other docstrings are block comments or string literals and never fold here.
fn line_comment_marker(comment: &CommentInfo) -> Option<&'static str> {
    if comment.comment_type == CommentType::Block {
        return None;
    }
    let trimmed = comment.text.trim_start();
    let marker = if trimmed.starts_with("///") {
        "///"
    } else if trimmed.starts_with("//!") {
        "//!"
    } else if trimmed.starts_with("//") {
        "//"
    } else if trimmed.starts_with('#') {
        "#"
    } else if trimmed.starts_with("--") {
        "--"
    } else {
        return None;
    };
    if comment.comment_type == CommentType::Docstring && !matches!(marker, "///" | "//!") {
        return None;
    }
    Some(marker)
}

fn detects_injected(
    runtime: &Runtime,
    content: &str,
    file_path: &str,
    row_offset: usize,
    include_docstrings: bool,
) -> DetectResult {
    let source = content.as_bytes();
    let tree = parse_with_runtime(runtime, source, file_path)?;
    Ok(extract(
        runtime,
        &tree,
        content,
        file_path,
        CaptureScope::injected(row_offset),
        include_docstrings,
    ))
}

/// Query captures as `(row, node kind, text, start byte, end byte, public doc)`.
///
/// The range is kept here because the removal pass edits the exact node while `engine::capture_texts`
/// only feeds reporting.
fn capture_ranges(
    query: &Query,
    input: &CaptureInput<'_>,
) -> Vec<(usize, &'static str, String, usize, usize, bool)> {
    let mut cursor = QueryCursor::new();
    cursor.set_byte_range(0..input.source.len());
    let mut captures = cursor.captures(query, input.tree.root_node(), input.source);
    let mut out = Vec::new();
    captures.advance();
    while let Some((query_match, capture_index)) = captures.get() {
        if let Some(capture) = query_match.captures.get(*capture_index) {
            if let Ok(text) = capture.node.utf8_text(input.source) {
                out.push((
                    capture.node.start_position().row,
                    capture.node.kind(),
                    text.to_owned(),
                    capture.node.start_byte(),
                    capture.node.end_byte(),
                    is_public_doc_attachment(input.language_name, text, capture.node, input.source),
                ));
            }
        }
        captures.advance();
    }
    out
}

fn captures_to_comments(
    query: &Query,
    input: &CaptureInput<'_>,
    force_docstring: bool,
) -> Vec<CommentInfo> {
    capture_ranges(query, input)
        .into_iter()
        .map(|(row, node_kind, text, start, end, is_public_api_doc)| {
            let comment_type = if force_docstring {
                CommentType::Docstring
            } else {
                determine_comment_type(&text, node_kind)
            };
            let mut comment = CommentInfo::new(
                text,
                row + 1 + input.scope.row_offset,
                input.file_path,
                comment_type,
                force_docstring,
            );
            // An injected range indexes the injected text, not the host file the removal pass
            // edits, so only a host capture carries a usable span.
            comment.byte_span = input.scope.origin.is_host().then_some((start, end));
            comment.is_public_api_doc = is_public_api_doc;
            comment
        })
        .collect()
}

fn docstrings_from_query(query: &Query, input: &CaptureInput<'_>) -> Vec<CommentInfo> {
    let mut docstrings = captures_to_comments(query, input, true);
    if let Some(prefixes) = docstring_prefixes(input.language_name) {
        docstrings.retain(|comment| {
            let trimmed = comment.text.trim_start();
            prefixes.iter().any(|prefix| trimmed.starts_with(prefix))
        });
    }
    docstrings
}

fn is_doc_comment(language_name: &str, text: &str) -> bool {
    let trimmed = text.trim_start();
    match language_name {
        "rust" => {
            trimmed.starts_with("///")
                || trimmed.starts_with("//!")
                || trimmed.starts_with("/**")
                || trimmed.starts_with("/*!")
        }
        "javascript" | "typescript" | "tsx" | "java" => trimmed.starts_with("/**"),
        _ => false,
    }
}

fn is_public_doc_attachment(
    language_name: &str,
    text: &str,
    node: tree_sitter::Node<'_>,
    source: &[u8],
) -> bool {
    if !is_doc_comment(language_name, text) {
        return false;
    }
    match language_name {
        "rust" => rust_doc_targets_public_item(node, source),
        "javascript" | "typescript" | "tsx" => jsdoc_targets_export(node),
        "java" => javadoc_targets_public_declaration(node),
        _ => false,
    }
}

fn rust_doc_targets_public_item(node: tree_sitter::Node<'_>, source: &[u8]) -> bool {
    let mut macro_export = false;
    let mut sibling = node.next_named_sibling();
    while let Some(next) = sibling {
        match next.kind() {
            "attribute_item" => {
                if next
                    .utf8_text(source)
                    .is_ok_and(|text| text.trim() == "#[macro_export]")
                {
                    macro_export = true;
                }
                sibling = next.next_named_sibling();
            }
            "line_comment" | "block_comment" => {
                sibling = next.next_named_sibling();
            }
            "macro_definition" if macro_export => return true,
            kind => return rust_is_public_item(next, kind),
        }
    }
    false
}

fn rust_is_public_item(node: tree_sitter::Node<'_>, kind: &str) -> bool {
    if !matches!(
        kind,
        "function_item"
            | "struct_item"
            | "enum_item"
            | "trait_item"
            | "type_item"
            | "const_item"
            | "static_item"
            | "mod_item"
            | "use_declaration"
    ) {
        return false;
    }
    let mut index = 0;
    while let Some(child) = node.child(index) {
        if child.kind() == "visibility_modifier" {
            return child.named_child_count() == 0;
        }
        index += 1;
    }
    false
}

fn jsdoc_targets_export(node: tree_sitter::Node<'_>) -> bool {
    let mut sibling = node.next_named_sibling();
    while let Some(next) = sibling {
        match next.kind() {
            "decorator" => sibling = next.next_named_sibling(),
            "export_statement" => return true,
            _ => return false,
        }
    }
    false
}

fn javadoc_targets_public_declaration(node: tree_sitter::Node<'_>) -> bool {
    let Some(next) = node.next_named_sibling() else {
        return false;
    };
    if !matches!(
        next.kind(),
        "class_declaration"
            | "interface_declaration"
            | "enum_declaration"
            | "record_declaration"
            | "annotation_type_declaration"
            | "method_declaration"
            | "constructor_declaration"
            | "compact_constructor_declaration"
            | "field_declaration"
            | "constant_declaration"
    ) {
        return false;
    }
    let mut has_public = false;
    let mut has_private = false;
    let mut index = 0;
    while let Some(child) = next.child(index) {
        if child.kind() == "modifiers" {
            let mut modifier_index = 0;
            while let Some(modifier) = child.child(modifier_index) {
                match modifier.kind() {
                    "public" => has_public = true,
                    "private" => has_private = true,
                    _ => {}
                }
                modifier_index += 1;
            }
            break;
        }
        index += 1;
    }
    has_public
        || (next.kind() == "method_declaration"
            && !has_private
            && next
                .parent()
                .is_some_and(|parent| parent.kind() == "interface_body"))
}

/// Every Python triple-quoted docstring, as one comment spanning its delimiters.
///
/// Contract markup further down (`Args:`, `Returns:`) is then part of the text the sparing rule
/// reads, and the closing delimiter is not a comment of its own.
fn python_docstrings(
    content: &str,
    tree: &tree_sitter::Tree,
    file_path: &str,
    scope: CaptureScope,
) -> Vec<CommentInfo> {
    let public_spans = python_public_docstring_spans(tree, content.as_bytes());
    let mut comments = Vec::new();
    let mut pos = 0;
    while pos < content.len() {
        let line_end = content[pos..]
            .find('\n')
            .map_or(content.len(), |index| pos + index + 1);
        let line = &content[pos..line_end];
        let indent = line.len() - line.trim_start().len();
        let trimmed = &line[indent..];
        let delimiter = if trimmed.starts_with("\"\"\"") {
            Some("\"\"\"")
        } else if trimmed.starts_with("'''") {
            Some("'''")
        } else {
            None
        };
        let Some(delimiter) = delimiter else {
            pos = line_end;
            continue;
        };
        let start = pos + indent;
        let after_open = start + delimiter.len();
        let end = content[after_open..]
            .find(delimiter)
            .map_or(content.len(), |index| after_open + index + delimiter.len());
        // `locate_comment` rejects a comment whose bytes do not match its text exactly.
        let mut comment = CommentInfo::new(
            &content[start..end],
            content[..start].matches('\n').count() + 1 + scope.row_offset,
            file_path,
            CommentType::Docstring,
            true,
        );
        if scope.origin.is_host() {
            comment.byte_span = Some((start, end));
        }
        comment.is_public_api_doc = public_spans.contains(&(start, end));
        comments.push(comment);
        pos = end;
    }
    comments
}

fn python_public_docstring_spans(tree: &tree_sitter::Tree, source: &[u8]) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let root = tree.root_node();
    let mut first_statement = true;
    let mut index = 0;
    while let Some(child) = root.named_child(index) {
        if child.kind() == "comment" {
            index += 1;
            continue;
        }
        if first_statement {
            first_statement = false;
            if let Some(string) = python_string_node(child) {
                spans.push((string.start_byte(), string.end_byte()));
            }
        }
        if let Some(definition) = python_definition_node(child) {
            if let Some(name) = definition
                .child_by_field_name("name")
                .and_then(|name| name.utf8_text(source).ok())
            {
                if !name.starts_with('_') {
                    if let Some(body) = definition.child_by_field_name("body") {
                        if let Some(statement) = python_first_statement(body) {
                            if let Some(string) = python_string_node(statement) {
                                spans.push((string.start_byte(), string.end_byte()));
                            }
                        }
                    }
                }
            }
        }
        index += 1;
    }
    spans
}

fn python_definition_node(node: tree_sitter::Node<'_>) -> Option<tree_sitter::Node<'_>> {
    if matches!(node.kind(), "function_definition" | "class_definition") {
        return Some(node);
    }
    if node.kind() != "decorated_definition" {
        return None;
    }
    let mut index = 0;
    while let Some(child) = node.named_child(index) {
        if matches!(child.kind(), "function_definition" | "class_definition") {
            return Some(child);
        }
        index += 1;
    }
    None
}

fn python_string_node(node: tree_sitter::Node<'_>) -> Option<tree_sitter::Node<'_>> {
    if node.kind() == "string" {
        return Some(node);
    }
    if node.kind() == "expression_statement"
        && node.named_child_count() == 1
        && node
            .named_child(0)
            .is_some_and(|child| child.kind() == "string")
    {
        return node.named_child(0);
    }
    None
}

fn python_first_statement(node: tree_sitter::Node<'_>) -> Option<tree_sitter::Node<'_>> {
    let mut index = 0;
    while let Some(child) = node.named_child(index) {
        if child.kind() != "comment" {
            return Some(child);
        }
        index += 1;
    }
    None
}

fn collect_injected_comments(
    runtime: &Runtime,
    tree: &tree_sitter::Tree,
    source: &[u8],
    file_path: &str,
    include_docstrings: bool,
    comments: &mut Vec<CommentInfo>,
) -> Result<(), DetectError> {
    let Some(query) = &runtime.injection_query else {
        return Ok(());
    };
    for injection in engine::injection_regions(query, tree, source) {
        let Some(inner) = injected_runtime(&injection.language)? else {
            continue;
        };
        comments.extend(detects_injected(
            &inner,
            &injection.content,
            file_path,
            injection.row,
            include_docstrings,
        )?);
    }
    Ok(())
}

/// The runtime for a language an injection query names, or `None` when the pack has no grammar for
/// it. Host grammars inject comment bodies as `comment`/`jsdoc`, which the path resolver never
/// selects; skipping those regions is not a failure, while a supported grammar's runtime or parse
/// failure is.
fn injected_runtime(name: &str) -> Result<Option<Arc<Runtime>>, DetectError> {
    if tree_sitter_language_pack::get_language(name).is_err() {
        return Ok(None);
    }
    runtime_by_name(name).map(Some)
}

fn determine_comment_type(text: &str, node_kind: &str) -> CommentType {
    let stripped = text.trim();
    if node_kind == "line_comment" {
        return CommentType::Line;
    }
    if node_kind == "block_comment" || node_kind == "multiline_comment" {
        return CommentType::Block;
    }
    if stripped.starts_with("/*")
        || stripped.starts_with("(*")
        || stripped.starts_with("<!--")
        || stripped.starts_with("{-")
        || stripped.starts_with("--[[")
    {
        return CommentType::Block;
    }
    if stripped.starts_with("//") || stripped.starts_with('#') || stripped.starts_with("--") {
        return CommentType::Line;
    }
    CommentType::Line
}
