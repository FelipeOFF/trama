//! The colors of the code blocks of the transcript: the tree-sitter grammars of a few languages,
//! with the highlight queries they ship, painted with the theme's `syntax_theme`.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::{Arc, OnceLock};

use gpui::HighlightStyle;
use language::{Language, LanguageConfig};
use syntax_theme::SyntaxTheme;

/// The languages the transcript colors, by every name a code fence gives them.
fn languages() -> &'static HashMap<&'static str, Arc<Language>> {
    static LANGUAGES: OnceLock<HashMap<&'static str, Arc<Language>>> = OnceLock::new();
    LANGUAGES.get_or_init(|| {
        let mut languages = HashMap::new();
        let loaded = [
            (
                &["rust", "rs"][..],
                Language::new(config("Rust"), Some(tree_sitter_rust::LANGUAGE.into()))
                    .with_highlights_query(tree_sitter_rust::HIGHLIGHTS_QUERY),
            ),
            (
                &["bash", "sh", "shell", "zsh", "console"][..],
                Language::new(
                    config("Shell Script"),
                    Some(tree_sitter_bash::LANGUAGE.into()),
                )
                .with_highlights_query(tree_sitter_bash::HIGHLIGHT_QUERY),
            ),
            (
                &["python", "py"][..],
                Language::new(config("Python"), Some(tree_sitter_python::LANGUAGE.into()))
                    .with_highlights_query(tree_sitter_python::HIGHLIGHTS_QUERY),
            ),
            (
                &["json", "jsonc"][..],
                Language::new(config("JSON"), Some(tree_sitter_json::LANGUAGE.into()))
                    .with_highlights_query(tree_sitter_json::HIGHLIGHTS_QUERY),
            ),
        ];
        for (aliases, language) in loaded {
            match language {
                Ok(language) => {
                    let language = Arc::new(language);
                    for alias in aliases {
                        languages.insert(*alias, Arc::clone(&language));
                    }
                }
                Err(error) => tracing::warn!(%error, "a grammar's highlight query does not load"),
            }
        }
        languages
    })
}

fn config(name: &'static str) -> LanguageConfig {
    LanguageConfig {
        name: name.into(),
        ..LanguageConfig::default()
    }
}

/// Whether the transcript colors code in the language a fence names.
pub fn knows(language: &str) -> bool {
    languages().contains_key(language.to_ascii_lowercase().as_str())
}

/// The colored spans of `code` in the language, as the theme paints them; none for a language the
/// transcript does not know.
pub fn highlights(
    code: &str,
    language: &str,
    theme: &SyntaxTheme,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let Some(language) = languages().get(language.to_ascii_lowercase().as_str()) else {
        return Vec::new();
    };
    language.set_theme(theme);
    language
        .highlight_text(code, 0..code.len())
        .filter_map(|(range, id)| theme.get(id).map(|style| (range, *style)))
        .collect()
}
