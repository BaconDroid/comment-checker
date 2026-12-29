use comment_checker::filters::{
    BddFilter, DirectiveFilter, ShebangFilter, SuppressionFilter, apply_filters,
    apply_min_confidence, is_line_suppressed, severity_for_reason,
};
use comment_checker::models::{CommentInfo, CommentType, Severity};

fn line(text: &str) -> CommentInfo {
    CommentInfo::new(text, 1, "test.py", CommentType::Line, false)
}

#[test]
fn suppression_filter_given_marker_returns_true() {
    // given
    let filter = SuppressionFilter;

    // when / then
    assert!(filter.should_skip(&line("# comment-checker: allow")));
    assert!(filter.is_file_suppressed("x = 1  # comment-checker: allow"));
    assert!(is_line_suppressed("# comment-checker: allow"));
    assert!(!filter.is_file_suppressed("x = 1"));
}

#[test]
fn is_line_suppressed_given_a_spared_class_and_justification_returns_true() {
    // given
    let texts = [
        "# comment-checker: allow license-header -- vendored notice kept verbatim",
        "// comment-checker: allow generated-file -- produced by protoc",
        "/* comment-checker: allow bdd -- waits for the fixture */",
    ];

    // when / then
    for text in texts {
        assert!(is_line_suppressed(text), "text: {text}");
    }
}

#[test]
fn is_line_suppressed_given_an_unknown_class_or_empty_justification_returns_false() {
    // given
    let texts = [
        "# comment-checker: allow not-a-class -- because",
        "# comment-checker: allow bdd --",
        "# comment-checker: allow bdd because",
    ];

    // when / then
    for text in texts {
        assert!(!is_line_suppressed(text), "text: {text}");
    }
}

#[test]
fn bdd_filter_matches_keywords_and_skips_regular_comments() {
    // given
    let filter = BddFilter;
    let cases = [
        (line("# given"), true),
        (line("// when & then"), true),
        (
            CommentInfo::new("-- arrange", 1, "test.sql", CommentType::Line, false),
            true,
        ),
        (line("// when&then"), true),
        (line("# regular comment"), false),
    ];

    // when / then
    for (comment, expected) in cases {
        assert_eq!(
            filter.should_skip(&comment),
            expected,
            "text: {}",
            comment.text
        );
    }
}

#[test]
fn directive_filter_matches_directives_and_skips_regular_comments() {
    // given
    let filter = DirectiveFilter;
    let cases = [
        (line("# noqa: F401"), true),
        (line("// @ts-ignore"), true),
        (line("// @ts-nocheck"), true),
        (line("// golangci-lint: errcheck"), true),
        (line("# nolint:errcheck"), true),
        (line("// fmt: off"), true),
        (line("# shellcheck disable=SC2086"), true),
        (line("/* istanbul ignore next */"), true),
        (line("// gosec G101"), true),
        (line("// staticcheck disable"), true),
        (line("// tslint:disable-next-line"), true),
        (line("/* stylelint-disable */"), true),
        (line("// noinspection unchecked"), true),
        (line("# pragma: no cover"), true),
        (line("# yaml-language-server: $schema=x.json"), true),
        (line("// biome-ignore lint: reason"), true),
        (line("// sonar-disable"), true),
        (line("// codacy:disable"), true),
        (line("# pyright: ignore"), true),
        (line("// eslint-disable-next-line"), true),
        (line("# type: ignore"), true),
        (line("# regular comment"), false),
        (line("# ordinary prose mentions nolint mid-sentence"), false),
        (line("// docs describe @ts-nocheck"), false),
        // directive prefixes stop at a token boundary: longer words are prose
        (line("# biometric login uses passkeys"), false),
        (line("// warning: keep the retry bounded"), false),
        (line("# allowed values are enumerated"), false),
        (line("# forbidden paths are rejected"), false),
        (line("// sonarqube reports this"), false),
        (line("// codacyci reports this"), false),
        (line("# sonar is a static analyzer"), false),
        (line("# codacy checks the pull request"), false),
    ];

    // when / then
    for (comment, expected) in cases {
        assert_eq!(
            filter.should_skip(&comment),
            expected,
            "text: {}",
            comment.text
        );
    }
}

#[test]
fn shebang_filter_matches_shebangs_and_skips_regular_comments() {
    // given
    let filter = ShebangFilter;
    let cases = [
        (line("#!/usr/bin/env python"), true),
        (line("#! /usr/bin/env python"), true),
        (line("#!/bin/bash"), true),
        (line("# regular comment"), false),
    ];

    // when / then
    for (comment, expected) in cases {
        assert_eq!(
            filter.should_skip(&comment),
            expected,
            "text: {}",
            comment.text
        );
    }
}

#[test]
fn apply_filters_given_allowed_comments_returns_empty() {
    // given
    let comments = vec![line("# given"), line("// @ts-ignore"), line("#!/bin/bash")];

    // when
    let result = apply_filters(&comments);

    // then
    assert_eq!(result.len(), 0);
}

#[test]
#[allow(clippy::too_many_lines)] // one table per spare/flag contract is the readable owner
fn apply_filters_spares_justifications_and_flags_proven_smells() {
    // given: `None` = the comment is spared; `Some(reason)` = it is flagged with that reason
    let cases: &[(&str, CommentType, Option<&str>)] = &[
        ("# SPDX-License-Identifier: MIT", CommentType::Line, None),
        (
            "// Code generated by sqlc. DO NOT EDIT.",
            CommentType::Line,
            None,
        ),
        ("// @license MIT", CommentType::Line, None),
        ("// @preserve original notice", CommentType::Line, None),
        ("// @generated by tool", CommentType::Line, None),
        (
            "// automatically generated by tool",
            CommentType::Line,
            None,
        ),
        (
            "// do not modify this function",
            CommentType::Line,
            Some("unnecessary-comment"),
        ),
        (
            "/** @note flush before reuse */",
            CommentType::Docstring,
            None,
        ),
        (
            "/** @warning reentrant callers */",
            CommentType::Docstring,
            None,
        ),
        ("/** @param x the value */", CommentType::Docstring, None),
        (
            "// @param x mid-sentence prose",
            CommentType::Line,
            Some("unnecessary-comment"),
        ),
        (
            "# why: the retry must not spin forever",
            CommentType::Line,
            Some("unnecessary-comment"),
        ),
        // a proven smell keeps its own reason next to prose wording
        (
            "# x = 1; # why",
            CommentType::Line,
            Some("commented-out-code"),
        ),
        (
            "# TODO: fix because it broke",
            CommentType::Line,
            Some("vacuous-todo"),
        ),
        (
            "# Changed from a to b because callers need it",
            CommentType::Line,
            Some("unnecessary-comment"),
        ),
        (
            "// Copyright 2024 Acme because the notice is required",
            CommentType::Line,
            None,
        ),
        (
            "// Code generated by protoc because the schema changed",
            CommentType::Line,
            None,
        ),
        (
            "// adapted from upstream because the API matches",
            CommentType::Line,
            None,
        ),
        ("// ref: https://example.com/spec", CommentType::Line, None),
        (
            "# because the counter increments on retry",
            CommentType::Line,
            Some("unnecessary-comment"),
        ),
        // history-narration wording is residual prose, not a separate reason
        (
            "// Preserve the existing behavior because callers depend on it",
            CommentType::Line,
            Some("unnecessary-comment"),
        ),
        (
            "// unchanged from the previous release",
            CommentType::Line,
            Some("unnecessary-comment"),
        ),
        (
            "// same as before",
            CommentType::Line,
            Some("unnecessary-comment"),
        ),
        (
            "// this used to be two functions",
            CommentType::Line,
            Some("unnecessary-comment"),
        ),
        (
            "// the parser previously called read",
            CommentType::Line,
            Some("unnecessary-comment"),
        ),
        (
            "// copied from the old module",
            CommentType::Line,
            Some("unnecessary-comment"),
        ),
        (
            "// kept as is",
            CommentType::Line,
            Some("unnecessary-comment"),
        ),
        // negative controls: a live compatibility constraint states current behavior, not history
        (
            "// Kept for backward compatibility: v1 clients parse this exact byte layout",
            CommentType::Line,
            Some("unnecessary-comment"),
        ),
        (
            "// Preserves the byte layout v1 clients parse",
            CommentType::Line,
            Some("unnecessary-comment"),
        ),
        (
            "// Security: constant-time compare",
            CommentType::Line,
            Some("unnecessary-comment"),
        ),
        (
            "# regular comment",
            CommentType::Line,
            Some("unnecessary-comment"),
        ),
        (
            "// Changed from old to new",
            CommentType::Line,
            Some("unnecessary-comment"),
        ),
        (
            "# Note: this is important",
            CommentType::Line,
            Some("unnecessary-comment"),
        ),
        // a suppression marker acquits residual prose, but not a proven smell
        (
            "# Changed from a to b  # comment-checker: allow",
            CommentType::Line,
            None,
        ),
        (
            "# x = 1;  # comment-checker: allow",
            CommentType::Line,
            Some("commented-out-code"),
        ),
        ("# x = 1;", CommentType::Line, Some("commented-out-code")),
        // regression: a compact assignment (no spaces) is still commented-out code
        ("# x=1", CommentType::Line, Some("commented-out-code")),
        // non-C delimiters strip both sides so TODO/code classification works
        (
            "<!-- TODO: fix layout -->",
            CommentType::Block,
            Some("vacuous-todo"),
        ),
        (
            "<!-- x = 1 -->",
            CommentType::Block,
            Some("commented-out-code"),
        ),
        (
            "(* TODO: remove hack *)",
            CommentType::Block,
            Some("vacuous-todo"),
        ),
        (
            "(* x = 1 *)",
            CommentType::Block,
            Some("commented-out-code"),
        ),
        (
            "{- TODO: clean up -}",
            CommentType::Block,
            Some("vacuous-todo"),
        ),
        (
            "{- x = 1 -}",
            CommentType::Block,
            Some("commented-out-code"),
        ),
        (
            "--[[ TODO: rewrite ]]",
            CommentType::Block,
            Some("vacuous-todo"),
        ),
        (
            "--[[ x = 1 ]]",
            CommentType::Block,
            Some("commented-out-code"),
        ),
        // narrow commented-out-code forms
        (
            "// #include <stdio.h>",
            CommentType::Line,
            Some("commented-out-code"),
        ),
        (
            "// #define MAX 10",
            CommentType::Line,
            Some("commented-out-code"),
        ),
        (
            "# x: int = 1",
            CommentType::Line,
            Some("commented-out-code"),
        ),
        (
            "# note: value = 1 is prose",
            CommentType::Line,
            Some("unnecessary-comment"),
        ),
        (
            "-- select id from users",
            CommentType::Line,
            Some("commented-out-code"),
        ),
        (
            "-- insert into users",
            CommentType::Line,
            Some("commented-out-code"),
        ),
        (
            "-- update users set active",
            CommentType::Line,
            Some("commented-out-code"),
        ),
        (
            "-- create table users",
            CommentType::Line,
            Some("commented-out-code"),
        ),
        (
            "# echo \"hello world\"",
            CommentType::Line,
            Some("commented-out-code"),
        ),
        (
            "# echo chamber is not a command",
            CommentType::Line,
            Some("unnecessary-comment"),
        ),
        (
            "# TODO: refactor later",
            CommentType::Line,
            Some("vacuous-todo"),
        ),
        ("# noqa: E501", CommentType::Line, None),
        // D13: a directive does not acquit a proven text smell (here `allow = 1` is both a
        // directive prefix and a code-shaped assignment)
        ("# allow = 1", CommentType::Line, Some("commented-out-code")),
        // regression: directive descriptions with prose punctuation are spared, not read as code
        (
            "// eslint-disable-next-line no-unused-vars -- legacy",
            CommentType::Line,
            None,
        ),
        ("# noqa: E501; note kept", CommentType::Line, None),
        // regression: prose that merely starts with a code keyword is not commented-out code
        (
            "# if you need to skip this",
            CommentType::Line,
            Some("unnecessary-comment"),
        ),
        // prose punctuation, placeholders, and prose assignment values are not commented-out code
        (
            "# C++ bindings",
            CommentType::Line,
            Some("unnecessary-comment"),
        ),
        (
            "# response is {json}",
            CommentType::Line,
            Some("unnecessary-comment"),
        ),
        (
            "# total = sum of parts",
            CommentType::Line,
            Some("unnecessary-comment"),
        ),
        // real code shapes stay high-severity commented-out code
        (
            "# result = compute(a, b);",
            CommentType::Line,
            Some("commented-out-code"),
        ),
        ("# count++;", CommentType::Line, Some("commented-out-code")),
        ("# count++", CommentType::Line, Some("commented-out-code")),
        ("# if x {", CommentType::Line, Some("commented-out-code")),
        // apostrophes in prose are not shell quoting; a quoted argument token still is
        (
            "# git history isn't linear",
            CommentType::Line,
            Some("unnecessary-comment"),
        ),
        (
            "# cargo's cache is shared",
            CommentType::Line,
            Some("unnecessary-comment"),
        ),
        (
            "# git commit -m \"msg\"",
            CommentType::Line,
            Some("commented-out-code"),
        ),
    ];

    // when / then
    for (text, comment_type, expected) in cases {
        let comment = CommentInfo::new(
            *text,
            1,
            "a.py",
            *comment_type,
            *comment_type == CommentType::Docstring,
        );
        let result = apply_filters(&[comment]);
        match expected {
            None => assert!(result.is_empty(), "expected spared: {text}"),
            Some(reason) => {
                assert_eq!(result.len(), 1, "expected flagged: {text}");
                assert_eq!(
                    result[0].metadata.get("reason").map(String::as_str),
                    Some(*reason),
                    "reason for: {text}",
                );
            }
        }
    }
}

#[derive(serde::Deserialize)]
struct Case {
    text: String,
    comment_type: String,
    expected: String,
}

fn corpus() -> Result<Vec<Case>, Box<dyn std::error::Error>> {
    let raw = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/eval/corpus.json"))?;
    Ok(serde_json::from_str(&raw)?)
}

fn predict(case: &Case) -> String {
    let comment_type = match case.comment_type.as_str() {
        "docstring" => CommentType::Docstring,
        "block" => CommentType::Block,
        _ => CommentType::Line,
    };
    let comment = CommentInfo::new(
        case.text.clone(),
        1,
        "a.py",
        comment_type,
        comment_type == CommentType::Docstring,
    );
    match apply_filters(&[comment]).into_iter().next() {
        None => "spared".to_owned(),
        Some(kept) => kept
            .metadata
            .get("reason")
            .cloned()
            .unwrap_or_else(|| "unnecessary-comment".to_owned()),
    }
}

/// The per-kind floor test in `CONCEPTS.md`: a kind with enough ground-truth cases must clear it.
/// A kind that never fires scores zero, not a vacuous perfect.
#[allow(clippy::cast_precision_loss)]
fn floor_violations(cases: &[Case]) -> Vec<String> {
    const MIN_BUCKET: usize = 2;
    const FLOOR: f64 = 0.5;

    let mut predicted: std::collections::BTreeMap<String, usize> =
        std::collections::BTreeMap::new();
    let mut actual: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    let mut correct: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    for case in cases {
        let got = predict(case);
        *predicted.entry(got.clone()).or_default() += 1;
        *actual.entry(case.expected.clone()).or_default() += 1;
        if got == case.expected {
            *correct.entry(case.expected.clone()).or_default() += 1;
        }
    }

    let mut violations = Vec::new();
    for (kind, truth) in &actual {
        if *truth < MIN_BUCKET {
            continue;
        }
        let assigned = predicted.get(kind).copied().unwrap_or(0);
        let hit = correct.get(kind).copied().unwrap_or(0);
        let precision = if assigned == 0 {
            0.0
        } else {
            hit as f64 / assigned as f64
        };
        let recall = hit as f64 / *truth as f64;
        if precision < FLOOR || recall < FLOOR {
            violations.push(format!(
                "{kind}: precision {precision:.2}, recall {recall:.2}"
            ));
        }
    }
    violations
}

#[test]
fn corpus_clears_the_per_kind_floor() -> Result<(), Box<dyn std::error::Error>> {
    // given
    let cases = corpus()?;

    // when
    let violations = floor_violations(&cases);

    // then
    assert!(
        violations.is_empty(),
        "per-kind floor violated: {violations:?}"
    );
    Ok(())
}

#[test]
fn per_kind_floor_trips_on_a_kind_level_regression() {
    // given: a kind whose predictions all disagree with its ground truth
    let cases = vec![
        Case {
            text: "# x = 1;".to_owned(),
            comment_type: "line".to_owned(),
            expected: "vacuous-todo".to_owned(),
        },
        Case {
            text: "# x = 2;".to_owned(),
            comment_type: "line".to_owned(),
            expected: "vacuous-todo".to_owned(),
        },
    ];

    // when
    let violations = floor_violations(&cases);

    // then
    assert!(
        !violations.is_empty(),
        "the floor must catch a kind-level regression"
    );
}

#[test]
fn severity_for_reason_maps_each_reason_class_to_its_tier() {
    // The tier table is the roadmap contract (Block A): asserted literal, not derived from the
    // implementation, so a mapping change fails here.
    let cases = [
        ("commented-out-code", "high"),
        ("vacuous-todo", "high"),
        ("unnecessary-comment", "low"),
        ("comment-volume", "low"),
        ("duplicate-comment", "low"),
        ("near-duplicate-comment", "low"),
    ];
    for (reason, tier) in cases {
        assert_eq!(
            severity_for_reason(reason).map(Severity::as_str),
            Some(tier),
            "tier for {reason}",
        );
    }
    // Marker bookkeeping and future reasons carry no tier.
    assert_eq!(severity_for_reason("allow-added"), None);
    assert_eq!(severity_for_reason("allow-invalid"), None);
    assert_eq!(severity_for_reason("some-future-reason"), None);
}

#[test]
fn apply_filters_carries_the_severity_tier_in_metadata() {
    // given: a flagged comment whose reason class is low (a prose comment next to no evidence)
    let comment = line("# if you need to skip this");

    // when
    let result = apply_filters(&[comment]);

    // then
    assert_eq!(result.len(), 1);
    assert_eq!(
        result[0].metadata.get("reason").map(String::as_str),
        Some("unnecessary-comment"),
    );
    assert_eq!(
        result[0].metadata.get("severity").map(String::as_str),
        Some("low"),
    );
}

#[test]
fn apply_min_confidence_floors_the_report_by_tier() {
    // given: one proven smell (high) and one prose comment (low), both carrying their tier
    let flagged = apply_filters(&[line("# x = 1;"), line("# if you need to skip this")]);
    assert_eq!(flagged.len(), 2);

    // when/then: absent, low and unknown levels keep the report; medium drops low; high keeps high
    assert_eq!(apply_min_confidence(flagged.clone(), None).len(), 2);
    assert_eq!(apply_min_confidence(flagged.clone(), Some("low")).len(), 2);
    assert_eq!(
        apply_min_confidence(flagged.clone(), Some("medium")).len(),
        1
    );
    let high_only = apply_min_confidence(flagged.clone(), Some("high"));
    assert_eq!(high_only.len(), 1);
    assert_eq!(
        high_only[0].metadata.get("reason").map(String::as_str),
        Some("commented-out-code"),
    );
    assert_eq!(apply_min_confidence(flagged, Some("nonsense")).len(), 2);
}

#[test]
fn apply_min_confidence_keeps_untiered_comments() {
    // given: a comment that never went through the tiering pass (marker bookkeeping shape)
    let raw = line("# arbitrary");

    // when
    let kept = apply_min_confidence(vec![raw], Some("high"));

    // then
    assert_eq!(kept.len(), 1);
}
