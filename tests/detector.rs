use comment_checker::detector::CommentDetector;
use comment_checker::filters::apply_filters;
use comment_checker::language::language_for_path;
use comment_checker::models::CommentType;

const SMOKE_CASES: [(&str, &str, &str, CommentType); 38] = [
    (
        "main.py",
        "# Python comment\nx = 1",
        "Python comment",
        CommentType::Line,
    ),
    (
        "main.dart",
        "// Dart comment\nvoid main() {}",
        "Dart comment",
        CommentType::Line,
    ),
    (
        "Main.hs",
        "-- Haskell comment\nmain = pure ()",
        "Haskell comment",
        CommentType::Line,
    ),
    (
        "main.r",
        "# R comment\nx <- 1",
        "R comment",
        CommentType::Line,
    ),
    (
        "main.zig",
        "// Zig comment\npub fn main() void {}",
        "Zig comment",
        CommentType::Line,
    ),
    (
        "main.go",
        "// Go comment\npackage main",
        "Go comment",
        CommentType::Line,
    ),
    (
        "test.ts",
        "// TypeScript comment\nconst x: number = 1;",
        "TypeScript comment",
        CommentType::Line,
    ),
    (
        "test.tsx",
        "// TSX comment\nconst x = <div/>;",
        "TSX comment",
        CommentType::Line,
    ),
    (
        "test.js",
        "// JavaScript comment\nconst x = 1;",
        "JavaScript comment",
        CommentType::Line,
    ),
    (
        "Test.java",
        "// Java comment\npublic class Test {}",
        "Java comment",
        CommentType::Line,
    ),
    (
        "main.c",
        "// C comment\nint main() { return 0; }",
        "C comment",
        CommentType::Line,
    ),
    (
        "main.cpp",
        "// C++ comment\nint main() { return 0; }",
        "C++ comment",
        CommentType::Line,
    ),
    (
        "main.rs",
        "// Rust comment\nfn main() {}",
        "Rust comment",
        CommentType::Line,
    ),
    (
        "test.rb",
        "# Ruby comment\nputs \"hello\"",
        "Ruby comment",
        CommentType::Line,
    ),
    (
        "script.sh",
        "# Bash comment\necho \"hello\"",
        "Bash comment",
        CommentType::Line,
    ),
    (
        "Main.kt",
        "// Kotlin comment\nfun main() {}",
        "Kotlin comment",
        CommentType::Line,
    ),
    (
        "main.swift",
        "// Swift comment\nprint(\"hello\")",
        "Swift comment",
        CommentType::Line,
    ),
    (
        "main.cs",
        "// C# comment\nclass X {}",
        "C# comment",
        CommentType::Line,
    ),
    (
        "main.lua",
        "-- Lua comment\nlocal x = 1",
        "Lua comment",
        CommentType::Line,
    ),
    (
        "default.nix",
        "# Nix comment\n{ lib }: lib.mkIf true { }\n",
        "Nix comment",
        CommentType::Line,
    ),
    (
        "main.php",
        "<?php\n// PHP comment\n$x = 1;",
        "PHP comment",
        CommentType::Line,
    ),
    (
        "main.ex",
        "# Elixir comment\ndefmodule X do\nend",
        "Elixir comment",
        CommentType::Line,
    ),
    (
        "main.ml",
        "(* OCaml comment *)\nlet x = 1",
        "OCaml comment",
        CommentType::Block,
    ),
    (
        "Main.scala",
        "// Scala comment\nobject X {}",
        "Scala comment",
        CommentType::Line,
    ),
    (
        "build.groovy",
        "// Groovy comment\ndef x = 1",
        "Groovy comment",
        CommentType::Line,
    ),
    (
        "main.proto",
        "// Proto comment\nmessage X {}",
        "Proto comment",
        CommentType::Line,
    ),
    (
        "config.hcl",
        "# HCL comment\nresource \"x\" \"y\" {}",
        "HCL comment",
        CommentType::Line,
    ),
    (
        "main.sql",
        "-- SQL comment\nSELECT 1;",
        "SQL comment",
        CommentType::Line,
    ),
    (
        "config.toml",
        "# TOML comment\nx = 1",
        "TOML comment",
        CommentType::Line,
    ),
    (
        "config.yaml",
        "# YAML comment\nx: 1",
        "YAML comment",
        CommentType::Line,
    ),
    (
        "Main.elm",
        "-- Elm comment\nmodule Main exposing (..)",
        "Elm comment",
        CommentType::Line,
    ),
    (
        "config.cue",
        "// CUE comment\npackage x",
        "CUE comment",
        CommentType::Line,
    ),
    (
        "Dockerfile",
        "# Dockerfile comment\nFROM debian",
        "Dockerfile comment",
        CommentType::Line,
    ),
    (
        "index.html",
        "<!-- HTML comment -->\n<html></html>",
        "HTML comment",
        CommentType::Block,
    ),
    (
        "style.css",
        "/* CSS comment */\nbody { color: red; }",
        "CSS comment",
        CommentType::Block,
    ),
    (
        "App.svelte",
        "<!-- Svelte comment -->\n<div></div>",
        "Svelte comment",
        CommentType::Block,
    ),
    (
        "Main.hs",
        "{- Haskell block comment -}\nmain = pure ()",
        "Haskell block comment",
        CommentType::Block,
    ),
    (
        "main.lua",
        "--[[ Lua block comment ]]\nlocal x = 1",
        "Lua block comment",
        CommentType::Block,
    ),
];

#[test]
fn detect_given_python_line_comment_returns_comment_info() {
    // given
    let detector = CommentDetector::new();
    let code = "# This is a comment\nprint('hello')";

    // when
    let comments = detector.detect(code, "test.py", false);

    // then
    assert_eq!(comments.len(), 1);
    assert_eq!(comments[0].text, "# This is a comment");
    assert_eq!(comments[0].line_number, 1);
    assert_eq!(comments[0].file_path, "test.py");
    assert_eq!(comments[0].comment_type, CommentType::Line);
    assert!(!comments[0].is_docstring);
}

#[test]
fn detect_given_typescript_block_comment_returns_block_comment() {
    // given
    let detector = CommentDetector::new();
    let code = "/* This is a block comment */\nconst x = 1;";

    // when
    let comments = detector.detect(code, "test.ts", false);

    // then
    assert_eq!(comments.len(), 1);
    assert_eq!(comments[0].text, "/* This is a block comment */");
    assert_eq!(comments[0].comment_type, CommentType::Block);
}

#[test]
fn detect_given_python_docstring_with_docstrings_returns_docstring() {
    // given
    let detector = CommentDetector::new();
    let code = "\"\"\"This is a module docstring.\"\"\"\ndef hello():\n    pass";

    // when
    let comments = detector.detect(code, "module.py", true);

    // then
    assert!(comments.iter().any(|comment| {
        comment.is_docstring
            && comment.comment_type == CommentType::Docstring
            && comment.text.contains("module docstring")
    }));
}

#[test]
fn detect_given_multi_line_python_docstring_is_one_comment_carrying_its_body() {
    // given: contract markup below the opening line, which is where it is normally written
    let detector = CommentDetector::new();
    let code = "def add(a, b):\n    \"\"\"Add two numbers.\n\n    Args:\n        a: first\n    \"\"\"\n    return a + b";

    // when
    let comments = detector.detect(code, "calc.py", true);

    // then: one comment spans the whole docstring, so the markup is inside its text
    let docstrings: Vec<_> = comments
        .iter()
        .filter(|comment| comment.comment_type == CommentType::Docstring)
        .collect();
    assert_eq!(docstrings.len(), 1, "{comments:?}");
    assert!(docstrings[0].text.contains("Args:"), "{comments:?}");
}

#[test]
fn detect_given_rust_doc_comment_is_a_docstring() {
    // given: rustdoc sections are contract markup, which only a docstring can carry
    let detector = CommentDetector::new();
    let code = "/// # Panics\n/// Panics on bad UTF-8.\npub fn f() {}";

    // when
    let comments = detector.detect(code, "lib.rs", true);

    // then: the block folds into one docstring, sections included
    let docstrings: Vec<_> = comments
        .iter()
        .filter(|comment| comment.comment_type == CommentType::Docstring)
        .collect();
    assert_eq!(docstrings.len(), 1, "{comments:?}");
    assert!(docstrings[0].is_docstring, "{comments:?}");
    assert!(docstrings[0].text.contains("# Panics"), "{comments:?}");
    assert!(
        docstrings[0].text.contains("Panics on bad UTF-8"),
        "{comments:?}"
    );
}

#[test]
fn detect_given_rust_inner_and_block_doc_comments_are_docstrings() {
    // given
    let detector = CommentDetector::new();
    let cases = [
        (
            "lib.rs",
            "//! Crate docs.\n//! # Panics\n//! Panics on misuse.\nfn f() {}",
            "//!",
        ),
        ("lib.rs", "/*! Crate block docs. */\nfn f() {}", "/*!"),
        ("lib.rs", "/** Block docs. */\npub fn f() {}", "/**"),
    ];
    // when / then
    for (path, source, prefix) in cases {
        let comments = detector.detect(source, path, true);
        let docstrings: Vec<_> = comments
            .iter()
            .filter(|comment| comment.comment_type == CommentType::Docstring)
            .collect();
        assert_eq!(docstrings.len(), 1, "{path}: {comments:?}");
        assert!(docstrings[0].is_docstring, "{path}: {comments:?}");
        assert!(
            docstrings[0].text.trim_start().starts_with(prefix),
            "{path}: {comments:?}"
        );
    }
}

#[test]
fn detect_given_consecutive_line_comments_folds_them_into_one_block() {
    // given: consecutive same-marker line comments in three marker styles
    let detector = CommentDetector::new();
    let cases = [
        (
            "app.js",
            "// first line\n// second line\nconst x = 1;",
            "// first line\n// second line",
        ),
        (
            "app.py",
            "# first line\n# second line\nx = 1",
            "# first line\n# second line",
        ),
        (
            "app.lua",
            "-- first line\n-- second line\nlocal x = 1",
            "-- first line\n-- second line",
        ),
    ];

    // when / then: each block is one comment on its first line with the full block text
    for (path, source, expected_text) in cases {
        let comments = detector.detect(source, path, false);
        assert_eq!(comments.len(), 1, "{path}: {comments:?}");
        assert_eq!(comments[0].line_number, 1, "{path}");
        assert_eq!(comments[0].text, expected_text, "{path}");
    }
}

#[test]
fn detect_given_line_comments_separated_by_a_blank_line_keeps_two() {
    // given: a blank line breaks the contiguous block
    let detector = CommentDetector::new();
    let code = "# first line\n\n# second line\nx = 1";

    // when
    let comments = detector.detect(code, "app.py", false);

    // then
    assert_eq!(comments.len(), 2, "{comments:?}");
    assert_eq!(comments[0].line_number, 1);
    assert_eq!(comments[1].line_number, 3);
}

#[test]
fn detect_given_mixed_line_and_block_comments_keeps_them_separate() {
    // given: block comments are already one node and must not fold into a line-comment block
    let detector = CommentDetector::new();
    let code = "// first\n/* block */\n// last\nconst x = 1;";

    // when
    let comments = detector.detect(code, "app.js", false);

    // then
    assert_eq!(comments.len(), 3, "{comments:?}");
    assert_eq!(comments[0].comment_type, CommentType::Line);
    assert_eq!(comments[1].comment_type, CommentType::Block);
    assert_eq!(comments[2].comment_type, CommentType::Line);
}

#[test]
fn detect_given_rust_plain_comment_is_not_a_docstring() {
    // given
    let detector = CommentDetector::new();
    let code = "// a plain line comment\npub const C: usize = 1;";

    // when
    let comments = detector.detect(code, "lib.rs", true);

    // then
    assert_eq!(comments.len(), 1, "{comments:?}");
    assert!(!comments[0].is_docstring, "{comments:?}");
    assert_ne!(comments[0].comment_type, CommentType::Docstring);
}

#[test]
fn detect_given_unsupported_extension_returns_empty_list() {
    // given
    let detector = CommentDetector::new();
    let code = "# This is a comment\n// and another\nprint('hello')";

    // when
    let supported = detector.detect(code, "test.py", false);
    let comments = detector.detect(code, "test.xyz", false);

    // then: the same comment-bearing bytes yield comments for a supported extension, none for an unsupported one
    assert_eq!(supported.len(), 1);
    assert_eq!(comments.len(), 0);
}

#[test]
fn detect_given_go_comment_returns_comment_info() {
    // given
    let detector = CommentDetector::new();
    let code = "// This is a Go comment\npackage main\n\nfunc main() {}";

    // when
    let comments = detector.detect(code, "main.go", false);

    // then
    assert_eq!(comments.len(), 1);
    assert_eq!(comments[0].text, "// This is a Go comment");
    assert_eq!(comments[0].line_number, 1);
    assert_eq!(comments[0].file_path, "main.go");
    assert_eq!(comments[0].comment_type, CommentType::Line);
    assert!(!comments[0].is_docstring);
}

#[test]
fn detect_given_multilanguage_smoke_cases_returns_comment() {
    // given
    let detector = CommentDetector::new();

    // when
    let failures: Vec<String> = SMOKE_CASES
        .iter()
        .filter_map(|&(path, source, expected, expected_type)| {
            let comments = detector.detect(source, path, false);
            let matched = comments.len() == 1
                && comments[0].text.contains(expected)
                && comments[0].comment_type == expected_type;
            (!matched).then(|| {
                format!(
                    "{expected}: {found:?}",
                    found = comments
                        .iter()
                        .map(|comment| (comment.text.as_str(), comment.comment_type))
                        .collect::<Vec<_>>()
                )
            })
        })
        .collect();

    // then
    assert_eq!(failures.len(), 0, "smoke failures: {failures:#?}");
}

#[test]
fn detect_given_javascript_block_comment_returns_block_comment() {
    // given
    let detector = CommentDetector::new();
    let code = "/* block comment */\nconst x = 1;";

    // when
    let comments = detector.detect(code, "test.js", false);

    // then
    assert_eq!(comments.len(), 1);
    assert!(comments[0].text.contains("block comment"));
    assert_eq!(comments[0].comment_type, CommentType::Block);
}

#[test]
fn detect_given_c_block_comment_returns_block_comment() {
    // given
    let detector = CommentDetector::new();
    let code = "/* C block comment */\nint main() { return 0; }";

    // when
    let comments = detector.detect(code, "main.c", false);

    // then
    assert_eq!(comments.len(), 1);
    assert!(comments[0].text.contains("C block comment"));
    assert_eq!(comments[0].comment_type, CommentType::Block);
}

#[test]
fn detect_given_javascript_line_comment_with_docstrings_is_not_a_docstring() {
    // given
    let detector = CommentDetector::new();
    let code = "// regular comment\nconst x = 1;";

    // when
    let comments = detector.detect(code, "test.js", true);

    // then
    assert_eq!(comments.len(), 1);
    assert!(!comments[0].is_docstring);
}

#[test]
fn detect_given_comment_inside_html_script_element_is_detected() {
    // given
    let detector = CommentDetector::new();
    let code =
        "<html><body>\n<script>\n// injected comment\nconst x = 1;\n</script>\n</body></html>";

    // when
    let comments = detector.detect(code, "page.html", true);

    // then
    assert!(
        comments
            .iter()
            .any(|comment| comment.text.contains("injected comment"))
    );
    assert_eq!(
        comments
            .iter()
            .filter(|comment| comment.text.contains("injected comment"))
            .count(),
        1,
        "an injected comment must be captured exactly once"
    );
}

const CLEAN_CASES: [(&str, &str); 36] = [
    ("main.py", "x = 1\n"),
    ("main.go", "package main\n"),
    ("main.ts", "const x: number = 1;\n"),
    ("main.tsx", "const x = 1;\n"),
    ("main.js", "const x = 1;\n"),
    ("Main.java", "class Main {}\n"),
    ("main.c", "int main(void) { return 0; }\n"),
    ("main.cpp", "int main() { return 0; }\n"),
    ("main.rs", "fn main() {}\n"),
    ("main.rb", "x = 1\n"),
    ("script.sh", "echo hi\n"),
    ("Main.kt", "fun main() {}\n"),
    ("main.swift", "let x = 1\n"),
    ("main.cs", "class X {}\n"),
    ("main.lua", "local x = 1\n"),
    ("default.nix", "{ lib }: lib.id 1\n"),
    ("main.php", "<?php\n$x = 1;\n"),
    ("main.ex", "defmodule X do\nend\n"),
    ("main.ml", "let x = 1\n"),
    ("Main.scala", "object X {}\n"),
    ("main.groovy", "def x = 1\n"),
    ("main.proto", "message X {}\n"),
    ("config.hcl", "resource \"x\" \"y\" {}\n"),
    ("main.sql", "SELECT 1;\n"),
    ("config.toml", "x = 1\n"),
    ("config.yaml", "x: 1\n"),
    ("Main.elm", "module Main exposing (..)\n"),
    ("config.cue", "package x\n"),
    ("Dockerfile", "FROM debian\n"),
    ("index.html", "<html></html>\n"),
    ("style.css", "body { color: red; }\n"),
    ("App.svelte", "<div></div>\n"),
    ("main.dart", "void main() {}\n"),
    ("Main.hs", "main = pure ()\n"),
    ("main.r", "x <- 1\n"),
    ("main.zig", "pub fn main() void {}\n"),
];

#[test]
fn detect_given_exported_doc_comment_spares_only_public_declarations() {
    // given
    let detector = CommentDetector::new();
    let cases = [
        ("lib.rs", "/// Plain doc.\npub fn f() {}", 0),
        ("lib.rs", "/** Block doc. */\npub struct S;", 0),
        (
            "lib.rs",
            "//! # Panics\n//! Panics on misuse.\nfn f() {}",
            0,
        ),
        ("lib.rs", "/*! # Panics\nPanics on misuse. */\nfn f() {}", 0),
        (
            "lib.rs",
            "/// Exported macro.\n#[macro_export]\nmacro_rules! m { () => {} }",
            0,
        ),
        ("lib.rs", "/// Local macro.\nmacro_rules! m { () => {} }", 1),
        ("lib.rs", "/// Private doc.\nfn f() {}", 1),
        ("lib.rs", "/// Crate doc.\npub(crate) fn f() {}", 1),
        ("lib.rs", "/// Private markup.\n/// # Panics\nfn f() {}", 0),
        ("app.ts", "/** Exported doc. */\nexport function f() {}", 0),
        ("app.ts", "/** Local doc. */\nfunction f() {}", 1),
        ("App.java", "/** Public doc. */\npublic class A {}", 0),
        (
            "App.java",
            "interface I {\n/** Interface method doc. */\nvoid f();\n}",
            0,
        ),
        (
            "App.java",
            "interface I {\n/** Private interface method doc. */\nprivate void f() {}\n}",
            1,
        ),
        (
            "App.java",
            "class A {\n/** Package method doc. */\nvoid f() {}\n}",
            1,
        ),
        ("App.java", "/** Package doc. */\nclass A {}", 1),
        ("App.java", "/** Protected doc. */\nprotected class A {}", 1),
        ("app.py", "\"\"\"Module doc.\"\"\"\nimport os", 0),
        (
            "app.py",
            "def foo():\n    \"\"\"Public doc.\"\"\"\n    pass",
            0,
        ),
        (
            "app.py",
            "@decorator\ndef foo():\n    \"\"\"Decorated doc.\"\"\"\n    pass",
            0,
        ),
        (
            "app.py",
            "def _foo():\n    \"\"\"Private doc.\"\"\"\n    pass",
            1,
        ),
    ];

    // when
    for (path, source, expected_flag) in cases {
        let comments = detector.detect(source, path, true);
        assert_eq!(comments.len(), 1, "{path}: {comments:?}");
        let filtered = apply_filters(&comments);
        assert_eq!(
            filtered.len(),
            expected_flag,
            "{path}: {source:?} -> {comments:?}"
        );
    }
}

#[test]
fn pipeline_coverage_given_every_language_clean_fixtures_report_no_comments() {
    // given
    let detector = CommentDetector::new();
    let mut failures = Vec::new();

    // when
    for (path, source) in CLEAN_CASES {
        if language_for_path(path).is_none() {
            failures.push(format!("{path}: grammar did not resolve"));
            continue;
        }
        let comments = detector.detect(source, path, true);
        if !comments.is_empty() {
            failures.push(format!("{path}: clean fixture produced {comments:?}"));
        }
    }

    // then
    assert!(failures.is_empty(), "coverage failures: {failures:#?}");
}
