#[must_use]
pub fn language_for_path(file_path: &str) -> Option<&'static str> {
    let name = tree_sitter_language_pack::detect_language(file_path)?;
    // The pack maps far more extensions than this binary compiles. A mapped grammar that is not
    // shipped is a non-code file for the hook: a doc or config edit must not look like an internal
    // failure, while a shipped code language that fails to load still surfaces as one.
    tree_sitter_language_pack::has_language(name).then_some(name)
}

pub(crate) fn docstring_prefixes(name: &str) -> Option<&'static [&'static str]> {
    match name {
        // Rust's `///`, `//!`, `/**`, and `/*!` are rustdoc markup: the contract sections
        // (`# Panics`, `# Safety`) listed in DOC_MARKUP only mean anything in a docstring.
        "rust" => Some(&["///", "//!", "/**", "/*!"]),
        "javascript" | "typescript" | "tsx" | "java" => Some(&["/**"]),
        _ => None,
    }
}

pub(crate) fn docstring_query(name: &str) -> Option<&'static str> {
    match name {
        "javascript" | "typescript" | "tsx" => Some(
            r"
		(comment) @jsdoc
	",
        ),
        "java" => Some(
            r"
		(block_comment) @javadoc
	",
        ),
        "rust" => Some(
            r"
		(line_comment) @rustdoc
		(block_comment) @rustdoc
	",
        ),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::language_for_path;

    #[test]
    fn language_for_path_given_known_extension_returns_name() {
        // then
        assert_eq!(language_for_path("main.py"), Some("python"));
    }

    #[test]
    fn language_for_path_given_unknown_extension_returns_none() {
        // then
        assert_eq!(language_for_path("main.xyz"), None);
    }

    #[test]
    fn language_for_path_given_mapped_but_unshipped_grammar_returns_none() {
        // given: the pack maps these paths, but this binary does not compile their grammars
        let paths = ["README.md", "config.json", "Makefile", "setup.ini"];

        // when / then
        for path in paths {
            assert!(
                tree_sitter_language_pack::detect_language(path).is_some(),
                "the pack must map {path} for this case to exercise the unshipped-grammar path"
            );
            assert_eq!(language_for_path(path), None, "path: {path}");
        }
    }

    #[test]
    fn language_for_path_given_known_extensionless_path_still_resolves() {
        // then
        assert_eq!(language_for_path("Dockerfile"), Some("dockerfile"));
    }

    #[test]
    #[cfg_attr(
        miri,
        ignore = "tree-sitter language pack calls generated C parser FFI"
    )]
    fn language_for_path_given_supported_paths_loads_tree_sitter_languages() {
        // given
        let paths = [
            "main.py",
            "main.go",
            "main.ts",
            "main.tsx",
            "main.js",
            "Main.java",
            "main.c",
            "main.cpp",
            "main.rs",
            "main.rb",
            "script.sh",
            "Main.kt",
            "main.swift",
            "main.cs",
            "main.php",
            "main.lua",
            "default.nix",
            "main.sql",
            "index.html",
            "style.css",
            "config.yaml",
            "Cargo.toml",
            "Main.scala",
            "main.ex",
            "Main.elm",
            "build.groovy",
            "config.hcl",
            "main.ml",
            "main.proto",
            "App.svelte",
            "config.cue",
            "Dockerfile",
        ];

        // when
        let unloaded: Vec<&str> = paths
            .iter()
            .copied()
            .filter(|path| {
                language_for_path(path).is_none_or(|name| {
                    !tree_sitter_language_pack::has_language(name)
                        || tree_sitter_language_pack::get_language(name).is_err()
                })
            })
            .collect();

        // then
        assert!(tree_sitter_language_pack::language_count() > 0);
        assert!(unloaded.is_empty(), "unloaded paths: {unloaded:?}");
    }
}
