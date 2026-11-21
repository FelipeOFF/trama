//! O `${NOME}` nos textos de uma declaração, como no `.mcp.json` do Claude Code.
//!
//! O `${NOME}` vira o valor, e o `${NOME:-padrão}` vira o padrão quando o nome não tem valor. Um
//! nome sem valor e sem padrão fica como está, e um segredo que a fonte não pode ler (I55) vira
//! vazio, mesmo com padrão. O `$NOME` sem chaves não é trocado.

use std::sync::LazyLock;

use regex::{Captures, Regex};

/// Um `${NOME}` ou um `${NOME:-padrão}`.
static REFERENCE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"\$\{([A-Za-z_][A-Za-z0-9_]*)(?::-([^}]*))?\}").ok());

/// O que um `${NOME}` vale.
#[derive(Clone, PartialEq, Eq)]
pub enum Expanded {
    /// O valor, do ambiente ou do cofre.
    Value(String),
    /// Um segredo do cofre que a fonte não pode ler: vira vazio.
    Withheld,
    /// O nome não tem valor: vale o padrão, ou o texto fica como está.
    Absent,
}

impl std::fmt::Debug for Expanded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Value(_) => f.write_str("Value(..)"),
            Self::Withheld => f.write_str("Withheld"),
            Self::Absent => f.write_str("Absent"),
        }
    }
}

/// Os nomes citados no texto, na ordem, cada um quantas vezes aparece, e se a citação tem um
/// padrão.
pub fn names(text: &str) -> Vec<(&str, bool)> {
    REFERENCE.as_ref().map_or_else(Vec::new, |reference| {
        reference
            .captures_iter(text)
            .filter_map(|captures| Some((captures.get(1)?.as_str(), captures.get(2).is_some())))
            .collect()
    })
}

/// O texto com cada `${NOME}` trocado pelo que `value` diz dele.
pub fn substitute(text: &str, value: impl Fn(&str) -> Expanded) -> String {
    let Some(reference) = REFERENCE.as_ref() else {
        return text.to_owned();
    };
    reference
        .replace_all(text, |captures: &Captures<'_>| {
            let name = captures.get(1).map_or("", |name| name.as_str());
            match value(name) {
                Expanded::Value(value) => value,
                Expanded::Withheld => String::new(),
                Expanded::Absent => captures.get(2).map_or_else(
                    || {
                        captures
                            .get(0)
                            .map_or("", |whole| whole.as_str())
                            .to_owned()
                    },
                    |default| default.as_str().to_owned(),
                ),
            }
        })
        .into_owned()
}
