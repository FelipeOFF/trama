//! O matcher de um grupo de hooks, com as regras do Claude Code.
//!
//! `*` ou vazio casam tudo. Um texto só com letras, dígitos e alguns separadores é um nome exato ou
//! uma lista de nomes, e qualquer outro texto é uma regex sem âncora.

use std::fmt;

use regex::Regex;

/// Que caracteres deixam o matcher ser uma lista de nomes exatos.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Syntax {
    /// Letras, dígitos, `_`, `-`, espaço, `,` e `|`: a regra da maioria dos eventos.
    Standard,
    /// Só letras, dígitos, `_` e `|`: a regra do `FileChanged` e do `StopFailure`, em que hífen,
    /// espaço e vírgula já levam para regex.
    Narrow,
}

/// O que um matcher aceita.
#[derive(Debug, Clone)]
pub enum Matcher {
    /// Casa qualquer valor.
    All,
    /// Casa um dos nomes, com maiúsculas e minúsculas como estão.
    Names(Vec<String>),
    /// Casa quando a regex acha um trecho do valor.
    Pattern(Regex),
}

/// Um matcher com uma regex que não compila.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("o matcher {pattern:?} não é uma regex válida: {reason}")]
pub struct InvalidMatcher {
    /// O texto do matcher.
    pub pattern: String,
    /// O erro da regex.
    pub reason: String,
}

impl Matcher {
    /// O matcher do texto `pattern`, ou de nenhum texto.
    pub fn parse(pattern: Option<&str>, syntax: Syntax) -> Result<Self, InvalidMatcher> {
        let Some(pattern) = pattern
            .map(str::trim)
            .filter(|text| !text.is_empty() && *text != "*")
        else {
            return Ok(Self::All);
        };
        if pattern
            .chars()
            .all(|character| is_name_character(character, syntax))
        {
            return Ok(Self::Names(names(pattern)));
        }
        Regex::new(pattern)
            .map(Self::Pattern)
            .map_err(|error| InvalidMatcher {
                pattern: pattern.to_owned(),
                reason: error.to_string(),
            })
    }

    /// Se o matcher aceita `value`.
    pub fn matches(&self, value: &str) -> bool {
        match self {
            Self::All => true,
            Self::Names(names) => names.iter().any(|name| name == value),
            Self::Pattern(regex) => regex.is_match(value),
        }
    }
}

/// O matcher como a pessoa o lê: `*` para tudo, os nomes separados por `|` ou a regex.
impl fmt::Display for Matcher {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::All => formatter.write_str("*"),
            Self::Names(names) => formatter.write_str(&names.join("|")),
            Self::Pattern(regex) => formatter.write_str(regex.as_str()),
        }
    }
}

const fn is_name_character(character: char, syntax: Syntax) -> bool {
    if character.is_ascii_alphanumeric() || matches!(character, '_' | '|') {
        return true;
    }
    matches!(syntax, Syntax::Standard) && matches!(character, '-' | ' ' | ',')
}

fn names(pattern: &str) -> Vec<String> {
    pattern
        .split(['|', ','])
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
#[path = "matcher_tests.rs"]
mod tests;
