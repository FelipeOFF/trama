//! Os padrões de token da redação (J16 b): os embutidos e os que a pessoa acrescenta em
//! `redaction.patterns`, e as regras que dizem quais valem (`redaction.allow`,
//! `redaction.sources.patterns`).

use std::collections::BTreeSet;
use std::fmt;
use std::str::FromStr;
use std::sync::{Arc, LazyLock};

use regex::Regex;

use super::Source;

/// Um padrão de token: o tipo, que vira o `<tipo>` de `[redacted:<tipo>]`, e a regex. Cada trecho
/// que a regex casa é redigido inteiro.
#[derive(Clone)]
pub struct Pattern {
    kind: Arc<str>,
    regex: Regex,
}

impl fmt::Debug for Pattern {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Pattern").field(&self.kind).finish()
    }
}

/// Por que um padrão não vale.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PatternError {
    /// O tipo não tem a forma dos embutidos.
    #[error(
        "o tipo `{kind}` precisa ter letras minúsculas, dígitos e hífens entre eles, como `aws-key`"
    )]
    Type { kind: String },
    /// A regex não compila.
    #[error("a regex não compila: {message}")]
    Regex { message: String },
}

impl Pattern {
    /// O padrão do tipo, com a regex na sintaxe do crate `regex` do Rust.
    pub fn new(kind: &str, regex: &str) -> Result<Self, PatternError> {
        if !Self::is_type(kind) {
            return Err(PatternError::Type {
                kind: kind.to_owned(),
            });
        }
        Ok(Self {
            kind: Arc::from(kind),
            regex: compile(regex)?,
        })
    }

    /// O tipo do padrão.
    pub fn kind(&self) -> &str {
        &self.kind
    }

    /// Se o texto tem a forma de um tipo: letras minúsculas e dígitos, com hífens entre eles.
    pub fn is_type(kind: &str) -> bool {
        !kind.is_empty()
            && kind.split('-').all(|part| {
                !part.is_empty()
                    && part
                        .bytes()
                        .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
            })
    }

    /// Se a regex compila, como a de um padrão.
    pub fn check_regex(regex: &str) -> Result<(), PatternError> {
        compile(regex).map(drop)
    }

    /// Os trechos que o padrão casa, cada um com o começo e o fim. Um trecho vazio não conta.
    pub(super) fn find<'t>(&'t self, text: &'t str) -> impl Iterator<Item = (usize, usize)> + 't {
        self.regex
            .find_iter(text)
            .filter(|found| !found.is_empty())
            .map(|found| (found.start(), found.end()))
    }
}

fn compile(regex: &str) -> Result<Regex, PatternError> {
    Regex::new(regex).map_err(|error| PatternError::Regex {
        // A mensagem do crate aponta o erro em várias linhas; a de uma setting cabe numa.
        message: error
            .to_string()
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .collect::<Vec<_>>()
            .join(" "),
    })
}

/// Os tipos embutidos, na ordem de conferência: num empate, vale o que vem antes, e por isso o
/// `sk-ant-` vem antes do `sk-`. O corpo mínimo do `anthropic-key` é o do `openai-key` menos o
/// `ant-`, para todo `sk-ant-…` que o `openai-key` casa ser também um `anthropic-key` do mesmo
/// tamanho.
const BUILTIN: [(&str, &str); 8] = [
    ("aws-key", r"\bAKIA[0-9A-Z]{16}\b"),
    (
        "github-token",
        r"\bghp_[A-Za-z0-9]{30,}|\bgithub_pat_[A-Za-z0-9_]{30,}",
    ),
    ("anthropic-key", r"\bsk-ant-[A-Za-z0-9_-]{16,}"),
    ("openai-key", r"\bsk-[A-Za-z0-9_-]{20,}"),
    ("slack-token", r"\bxox[a-z]-[A-Za-z0-9-]{10,}"),
    ("google-api-key", r"\bAIza[0-9A-Za-z_-]{35}"),
    ("stripe-key", r"\bsk_live_[0-9A-Za-z]{16,}"),
    (
        "private-key",
        r"(?s)-----BEGIN (?:[A-Z0-9]+ )*PRIVATE KEY-----.*?-----END (?:[A-Z0-9]+ )*PRIVATE KEY-----",
    ),
];

static BUILTIN_PATTERNS: LazyLock<Vec<Pattern>> = LazyLock::new(|| {
    BUILTIN
        .iter()
        .filter_map(|(kind, regex)| Pattern::new(kind, regex).ok())
        .collect()
});

/// Os tipos embutidos, na ordem de conferência.
pub fn builtin_types() -> impl Iterator<Item = &'static str> {
    BUILTIN.iter().map(|(kind, _)| *kind)
}

/// Um nome ou um tipo que deixa de ser redigido (`redaction.allow`, J18).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Allowed {
    /// `env:NOME`: o valor com nome das fontes fora do cofre. O cofre continua com o
    /// `secrets.<NOME>.redact`.
    Name(String),
    /// `pattern:<tipo>`: os trechos do tipo, embutido ou da pessoa.
    Type(String),
}

/// Uma entrada de `redaction.allow` sem `env:NOME` nem `pattern:<tipo>`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("`{entry}` precisa ser `env:NOME` ou `pattern:<tipo>`")]
pub struct InvalidAllowed {
    pub entry: String,
}

impl FromStr for Allowed {
    type Err = InvalidAllowed;

    fn from_str(entry: &str) -> Result<Self, Self::Err> {
        let invalid = || InvalidAllowed {
            entry: entry.to_owned(),
        };
        if let Some(name) = entry.strip_prefix("env:") {
            return (!name.is_empty())
                .then(|| Self::Name(name.to_owned()))
                .ok_or_else(invalid);
        }
        match entry.strip_prefix("pattern:") {
            Some(kind) if Pattern::is_type(kind) => Ok(Self::Type(kind.to_owned())),
            _ => Err(invalid()),
        }
    }
}

/// O que a redação faz além dos valores com nome: se os padrões embutidos valem, os padrões da
/// pessoa e o que deixa de ser redigido. O padrão liga os embutidos, sem padrões da pessoa e sem
/// nada liberado.
#[derive(Debug, Clone)]
pub struct Rules {
    builtin: bool,
    patterns: Vec<Pattern>,
    allowed: BTreeSet<Allowed>,
    /// As fontes de valores com nome desligadas (`redaction.sources.*`).
    off: BTreeSet<Source>,
}

impl Default for Rules {
    fn default() -> Self {
        Self {
            builtin: true,
            patterns: Vec::new(),
            allowed: BTreeSet::new(),
            off: BTreeSet::new(),
        }
    }
}

impl Rules {
    /// As regras padrão: os embutidos ligados.
    pub fn new() -> Self {
        Self::default()
    }

    /// As regras com os padrões embutidos ligados ou desligados (`redaction.sources.patterns`).
    #[must_use]
    pub const fn with_builtin(mut self, builtin: bool) -> Self {
        self.builtin = builtin;
        self
    }

    /// As regras com estes padrões da pessoa depois dos que já têm.
    #[must_use]
    pub fn with_patterns(mut self, patterns: impl IntoIterator<Item = Pattern>) -> Self {
        self.patterns.extend(patterns);
        self
    }

    /// As regras com estes nomes e tipos liberados, além dos que já têm.
    #[must_use]
    pub fn allowing(mut self, allowed: impl IntoIterator<Item = Allowed>) -> Self {
        self.allowed.extend(allowed);
        self
    }

    /// As regras com os valores destas fontes fora da redação, além das que já estão
    /// (`redaction.sources.*`).
    #[must_use]
    pub fn without_sources(mut self, sources: impl IntoIterator<Item = Source>) -> Self {
        self.off.extend(sources);
        self
    }

    /// Se os valores da fonte são redigidos.
    pub fn covers(&self, source: Source) -> bool {
        !self.off.contains(&source)
    }

    /// Se o valor com nome da fonte deixa de ser redigido: a fonte desligada ou, fora do cofre,
    /// o nome liberado.
    pub(super) fn frees(&self, source: Source, name: &str) -> bool {
        !self.covers(source)
            || (source != Source::Vault && self.allowed.contains(&Allowed::Name(name.to_owned())))
    }

    /// Os padrões que valem, na ordem de conferência: os embutidos e depois os da pessoa, sem os
    /// tipos liberados.
    pub(super) fn active(&self) -> impl Iterator<Item = &Pattern> {
        let builtin: &[Pattern] = if self.builtin { &BUILTIN_PATTERNS } else { &[] };
        builtin.iter().chain(&self.patterns).filter(|pattern| {
            !self
                .allowed
                .contains(&Allowed::Type(pattern.kind().to_owned()))
        })
    }

    /// Se as regras não redigem nada.
    pub(super) fn is_empty(&self) -> bool {
        self.active().next().is_none()
    }
}
