use std::path::Path;
use std::sync::OnceLock;

use tree_sitter_highlight::HighlightConfiguration;

use super::project_tool;

/// The capture names the theme has a color for. A grammar's more specific names fall back to the longest of these they start with.
pub const STYLES: [&str; 22] = [
    "attribute",
    "comment",
    "constant",
    "constructor",
    "embedded",
    "escape",
    "function",
    "keyword",
    "label",
    "markup.heading",
    "markup.link",
    "markup.raw",
    "module",
    "number",
    "operator",
    "property",
    "punctuation",
    "string",
    "tag",
    "type",
    "variable.builtin",
    "variable.parameter",
];

/// Everything outside `<?php ... ?>` is HTML. The grammar's own injections leave that out.
const PHP_TEXT_INJECTION: &str = r#"
((text) @injection.content
 (#set! injection.language "html")
 (#set! injection.combined))
"#;

/// The Vue grammar ships without queries. A block's language comes from its `lang` attribute, and is JavaScript or CSS when it has none.
const VUE_HIGHLIGHTS: &str = r#"
(tag_name) @tag
(attribute_name) @attribute
(attribute_value) @string
(comment) @comment
(directive_name) @keyword
(directive_value) @property
(directive_modifier) @property
["<" ">" "</" "/>" "{{" "}}"] @punctuation.bracket
"#;
const VUE_INJECTIONS: &str = r#"
([(script_element (start_tag (attribute (attribute_name) @_name (quoted_attribute_value (attribute_value) @injection.language))) (raw_text) @injection.content)
  (style_element (start_tag (attribute (attribute_name) @_name (quoted_attribute_value (attribute_value) @injection.language))) (raw_text) @injection.content)]
 (#eq? @_name "lang"))
((script_element (start_tag . (tag_name) .) (raw_text) @injection.content)
 (#set! injection.language "javascript"))
((script_element (start_tag . (tag_name) . (attribute (attribute_name) @_name) .) (raw_text) @injection.content)
 (#not-eq? @_name "lang")
 (#set! injection.language "javascript"))
((style_element (start_tag . (tag_name) .) (raw_text) @injection.content)
 (#set! injection.language "css"))
((style_element (start_tag . (tag_name) . (attribute (attribute_name) @_name) .) (raw_text) @injection.content)
 (#not-eq? @_name "lang")
 (#set! injection.language "css"))
((interpolation (raw_text) @injection.content)
 (#set! injection.language "javascript"))
((directive_attribute (quoted_attribute_value (attribute_value) @injection.content))
 (#set! injection.language "javascript"))
"#;

pub struct Grammar {
    names: &'static [&'static str],
    extensions: &'static [&'static str],
    build: fn() -> Option<HighlightConfiguration>,
    config: OnceLock<Option<HighlightConfiguration>>,
}

impl Grammar {
    const fn new(
        names: &'static [&'static str],
        extensions: &'static [&'static str],
        build: fn() -> Option<HighlightConfiguration>,
    ) -> Grammar {
        Grammar {
            names,
            extensions,
            build,
            config: OnceLock::new(),
        }
    }

    /// Compiling a grammar's queries takes long enough to notice, so it happens once, on first use, on the thread that asks.
    pub fn config(&self) -> Option<&HighlightConfiguration> {
        self.config.get_or_init(self.build).as_ref()
    }

    pub fn for_file(file: &Path) -> Option<&'static Grammar> {
        let extension = project_tool::extension(file)?;
        GRAMMARS
            .iter()
            .find(|grammar| grammar.extensions.contains(&extension.as_str()))
    }

    /// Finds the grammar an embedded block names, such as `js` in a Markdown fence or `scss` on a Vue style tag.
    pub fn named(name: &str) -> Option<&'static Grammar> {
        let name = name.to_ascii_lowercase();
        GRAMMARS
            .iter()
            .find(|grammar| grammar.names.contains(&name.as_str()))
    }
}

static GRAMMARS: [Grammar; 15] = [
    Grammar::new(&["php"], &["php"], || {
        configure(
            tree_sitter_php::LANGUAGE_PHP.into(),
            "php",
            tree_sitter_php::HIGHLIGHTS_QUERY,
            &[tree_sitter_php::INJECTIONS_QUERY, PHP_TEXT_INJECTION].concat(),
        )
    }),
    Grammar::new(
        &["javascript", "js", "jsx"],
        &["js", "jsx", "mjs", "cjs"],
        || {
            let highlights = [
                tree_sitter_javascript::HIGHLIGHT_QUERY,
                tree_sitter_javascript::JSX_HIGHLIGHT_QUERY,
            ]
            .concat();
            configure(
                tree_sitter_javascript::LANGUAGE.into(),
                "javascript",
                &highlights,
                tree_sitter_javascript::INJECTIONS_QUERY,
            )
        },
    ),
    Grammar::new(&["typescript", "ts"], &["ts", "mts", "cts"], || {
        let highlights = [
            tree_sitter_javascript::HIGHLIGHT_QUERY,
            tree_sitter_typescript::HIGHLIGHTS_QUERY,
        ]
        .concat();
        configure(
            tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            "typescript",
            &highlights,
            tree_sitter_javascript::INJECTIONS_QUERY,
        )
    }),
    Grammar::new(&["tsx"], &["tsx"], || {
        let highlights = [
            tree_sitter_javascript::HIGHLIGHT_QUERY,
            tree_sitter_javascript::JSX_HIGHLIGHT_QUERY,
            tree_sitter_typescript::HIGHLIGHTS_QUERY,
        ]
        .concat();
        configure(
            tree_sitter_typescript::LANGUAGE_TSX.into(),
            "tsx",
            &highlights,
            tree_sitter_javascript::INJECTIONS_QUERY,
        )
    }),
    Grammar::new(&["css"], &["css"], || {
        configure(
            tree_sitter_css::LANGUAGE.into(),
            "css",
            tree_sitter_css::HIGHLIGHTS_QUERY,
            "",
        )
    }),
    Grammar::new(&["scss", "less", "sass", "postcss"], &["scss"], || {
        configure(
            tree_sitter_scss::language(),
            "scss",
            tree_sitter_scss::HIGHLIGHTS_QUERY,
            "",
        )
    }),
    Grammar::new(&["html"], &["html", "htm"], || {
        configure(
            tree_sitter_html::LANGUAGE.into(),
            "html",
            tree_sitter_html::HIGHLIGHTS_QUERY,
            tree_sitter_html::INJECTIONS_QUERY,
        )
    }),
    Grammar::new(&["vue"], &["vue"], || {
        configure(
            tree_sitter_vue_next::LANGUAGE.into(),
            "vue",
            VUE_HIGHLIGHTS,
            VUE_INJECTIONS,
        )
    }),
    Grammar::new(&["json"], &["json"], || {
        configure(
            tree_sitter_json::LANGUAGE.into(),
            "json",
            tree_sitter_json::HIGHLIGHTS_QUERY,
            "",
        )
    }),
    Grammar::new(&["yaml", "yml"], &["yaml", "yml"], || {
        configure(
            tree_sitter_yaml::LANGUAGE.into(),
            "yaml",
            tree_sitter_yaml::HIGHLIGHTS_QUERY,
            "",
        )
    }),
    Grammar::new(&["markdown", "md"], &["md", "markdown"], || {
        configure(
            tree_sitter_md::LANGUAGE.into(),
            "markdown",
            tree_sitter_md::HIGHLIGHT_QUERY_BLOCK,
            tree_sitter_md::INJECTION_QUERY_BLOCK,
        )
    }),
    Grammar::new(&["markdown_inline"], &[], || {
        configure(
            tree_sitter_md::INLINE_LANGUAGE.into(),
            "markdown_inline",
            tree_sitter_md::HIGHLIGHT_QUERY_INLINE,
            tree_sitter_md::INJECTION_QUERY_INLINE,
        )
    }),
    Grammar::new(
        &["bash", "sh", "shell", "zsh"],
        &["sh", "bash", "zsh"],
        || {
            configure(
                tree_sitter_bash::LANGUAGE.into(),
                "bash",
                tree_sitter_bash::HIGHLIGHT_QUERY,
                "",
            )
        },
    ),
    Grammar::new(&["rust", "rs"], &["rs"], || {
        configure(
            tree_sitter_rust::LANGUAGE.into(),
            "rust",
            tree_sitter_rust::HIGHLIGHTS_QUERY,
            tree_sitter_rust::INJECTIONS_QUERY,
        )
    }),
    Grammar::new(&["toml"], &[], || None),
];

fn configure(
    language: tree_sitter::Language,
    name: &str,
    highlights: &str,
    injections: &str,
) -> Option<HighlightConfiguration> {
    let mut config =
        HighlightConfiguration::new(language, name, highlights, injections, "").ok()?;
    config.configure(&STYLES);
    Some(config)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_grammar_with_a_file_type_compiles() {
        for grammar in &GRAMMARS {
            let expected = !grammar.extensions.is_empty() || grammar.names == ["markdown_inline"];
            assert_eq!(grammar.config().is_some(), expected, "{:?}", grammar.names);
        }
    }

    #[test]
    fn grammars_are_found_by_file_type_and_by_embedded_name() {
        let name = |grammar: Option<&'static Grammar>| grammar.map(|grammar| grammar.names[0]);
        assert_eq!(name(Grammar::for_file(Path::new("a/b.TSX"))), Some("tsx"));
        assert_eq!(name(Grammar::for_file(Path::new("x.vue"))), Some("vue"));
        assert_eq!(name(Grammar::for_file(Path::new("notes.txt"))), None);
        assert_eq!(name(Grammar::for_file(Path::new("Makefile"))), None);
        assert_eq!(name(Grammar::named("JS")), Some("javascript"));
        assert_eq!(name(Grammar::named("less")), Some("scss"));
        assert_eq!(name(Grammar::named("cobol")), None);
    }
}
