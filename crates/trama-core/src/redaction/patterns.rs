//! Os padrões de token da redação (J16 b): os embutidos e os que a pessoa acrescenta em
//! `redaction.patterns`, e as regras que dizem quais valem (`redaction.allow`,
//! `redaction.sources.patterns`).

use std::collections::BTreeSet;
use std::fmt;
use std::str::FromStr;
use std::sync::{Arc, LazyLock, OnceLock};

use regex::Regex;
use regex_automata::hybrid::dfa::{Cache, DFA};
use regex_automata::nfa::thompson;
use regex_automata::util::start;
use regex_automata::{Anchored, MatchKind};
use regex_syntax::hir::{Hir, HirKind, Look, Repetition};

use super::{PEM_HOLD, Source, TOKEN_HOLD};

/// Um padrão de token: o tipo, que vira o `<tipo>` de `[redacted:<tipo>]`, e a regex. Cada trecho
/// que a regex casa é redigido inteiro.
#[derive(Clone)]
pub struct Pattern {
    kind: Arc<str>,
    regex: Regex,
    /// Quanto o redator incremental segura, no máximo, de um trecho que pode virar um do padrão.
    hold: usize,
    /// As linhas que abrem e fecham um trecho do padrão, num padrão de bloco como o da chave
    /// privada: passado o teto, ou no fim do stream, o redator incremental troca o bloco aberto pelo
    /// marcador, e passado o teto descarta o texto até a linha que fecha.
    block: Option<Block>,
    /// O que diz se um texto pode ser o começo de um trecho do padrão, montado no primeiro uso.
    starts: Arc<OnceLock<Option<Starts>>>,
}

/// A DFA da regex sem as asserções, ancorada no começo, e se todo trecho do padrão começa num
/// `\b`, que a DFA não confere.
struct Starts {
    dfa: DFA,
    word_start: bool,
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
            hold: TOKEN_HOLD,
            block: None,
            starts: Arc::new(OnceLock::new()),
        })
    }

    /// O padrão com outro limite do redator incremental.
    #[must_use]
    const fn holding(mut self, hold: usize) -> Self {
        self.hold = hold;
        self
    }

    /// Quanto o redator incremental segura, no máximo, de um trecho que pode virar um do padrão.
    pub(super) const fn hold(&self) -> usize {
        self.hold
    }

    /// O padrão de bloco, aberto pela linha que casa `opening` e fechado pela que casa `closing`.
    fn block(mut self, opening: &str, closing: &str) -> Self {
        self.block = Regex::new(opening)
            .ok()
            .zip(Regex::new(closing).ok())
            .map(|(opening, closing)| Block { opening, closing });
        self
    }

    /// A linha que abre um trecho do padrão, num padrão de bloco.
    pub(super) fn opening(&self) -> Option<&Regex> {
        self.block.as_ref().map(|block| &block.opening)
    }

    /// A linha que fecha um trecho do padrão, num padrão de bloco.
    pub(super) fn closing(&self) -> Option<&Regex> {
        self.block.as_ref().map(|block| &block.closing)
    }

    /// Se `text`, depois de `before`, pode ser o começo de um trecho do padrão, com o texto que
    /// ainda vai chegar. Das asserções, a conferência só olha o `\b` do começo, e por isso erra só
    /// para o lado de segurar: um texto que ela recusa nunca começa um trecho.
    pub(super) fn may_start(
        &self,
        text: &str,
        before: Option<char>,
        cache: &mut Option<Cache>,
    ) -> bool {
        let Some(Starts { dfa, word_start }) =
            self.starts.get_or_init(|| starts(self.regex.as_str()))
        else {
            return true;
        };
        if *word_start {
            // O `\b` do começo vale onde um lado é de palavra e o outro não.
            let boundary = before.is_some_and(is_word) != text.chars().next().is_some_and(is_word);
            if !boundary {
                return false;
            }
        }
        let cache = cache.get_or_insert_with(|| dfa.create_cache());
        let config = start::Config::new().anchored(Anchored::Yes);
        let Ok(mut state) = dfa.start_state(cache, &config) else {
            return true;
        };
        for &byte in text.as_bytes() {
            match dfa.next_state(cache, state, byte) {
                Ok(next) if next.is_dead() => return false,
                Ok(next) if next.is_quit() => return true,
                Ok(next) => state = next,
                Err(_) => return true,
            }
        }
        !state.is_dead()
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

/// As linhas que abrem e fecham um trecho de um padrão de bloco.
#[derive(Clone)]
struct Block {
    opening: Regex,
    closing: Regex,
}

/// A DFA preguiçosa da regex sem as asserções, ancorada no começo. `None` quando ela não monta, e o
/// redator incremental trata todo texto como um começo possível.
fn starts(regex: &str) -> Option<Starts> {
    let hir = regex_syntax::Parser::new().parse(regex).ok()?;
    let nfa = thompson::Compiler::new()
        .build_from_hir(&without_looks(&hir))
        .ok()?;
    let dfa = DFA::builder()
        .configure(DFA::config().match_kind(MatchKind::LeftmostFirst))
        .build_from_nfa(nfa)
        .ok()?;
    Some(Starts {
        dfa,
        word_start: word_start(&hir),
    })
}

/// Se todo trecho que a expressão casa começa num `\b`.
fn word_start(hir: &Hir) -> bool {
    match hir.kind() {
        HirKind::Look(look) => matches!(look, Look::WordUnicode | Look::WordAscii),
        HirKind::Capture(capture) => word_start(&capture.sub),
        HirKind::Concat(parts) => parts.first().is_some_and(word_start),
        HirKind::Alternation(parts) => parts.iter().all(word_start),
        _ => false,
    }
}

/// Se o caractere é de palavra para o `\b` do crate `regex`.
fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// A expressão com cada asserção (`\b`, `^`, `$`) trocada pelo vazio, que casa tudo o que a
/// original casa e mais.
fn without_looks(hir: &Hir) -> Hir {
    match hir.kind() {
        HirKind::Look(_) => Hir::empty(),
        HirKind::Repetition(repetition) => Hir::repetition(Repetition {
            sub: Box::new(without_looks(&repetition.sub)),
            ..repetition.clone()
        }),
        HirKind::Capture(capture) => without_looks(&capture.sub),
        HirKind::Concat(parts) => Hir::concat(parts.iter().map(without_looks).collect()),
        HirKind::Alternation(parts) => Hir::alternation(parts.iter().map(without_looks).collect()),
        HirKind::Empty | HirKind::Literal(_) | HirKind::Class(_) => hir.clone(),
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
const BUILTIN: [(&str, &str, usize); 8] = [
    ("aws-key", r"\bAKIA[0-9A-Z]{16}\b", TOKEN_HOLD),
    (
        "github-token",
        r"\bghp_[A-Za-z0-9]{30,}|\bgithub_pat_[A-Za-z0-9_]{30,}",
        TOKEN_HOLD,
    ),
    ("anthropic-key", r"\bsk-ant-[A-Za-z0-9_-]{16,}", TOKEN_HOLD),
    ("openai-key", r"\bsk-[A-Za-z0-9_-]{20,}", TOKEN_HOLD),
    ("slack-token", r"\bxox[a-z]-[A-Za-z0-9-]{10,}", TOKEN_HOLD),
    ("google-api-key", r"\bAIza[0-9A-Za-z_-]{35}", TOKEN_HOLD),
    ("stripe-key", r"\bsk_live_[0-9A-Za-z]{16,}", TOKEN_HOLD),
    // O bloco PEM e o bloco PGP armado (J53), cada um até o `END` da própria forma, presos no
    // redator incremental até a linha `END`.
    (
        "private-key",
        concat!(
            r"(?s)-----BEGIN (?:[A-Z0-9]+ )*PRIVATE KEY-----.*?-----END (?:[A-Z0-9]+ )*PRIVATE KEY-----",
            r"|-----BEGIN PGP PRIVATE KEY BLOCK-----.*?-----END PGP PRIVATE KEY BLOCK-----",
        ),
        PEM_HOLD,
    ),
];

/// A linha `BEGIN` do bloco PEM e a do bloco PGP armado de uma chave privada.
const PRIVATE_KEY_BEGIN: &str =
    r"-----BEGIN (?:[A-Z0-9]+ )*PRIVATE KEY-----|-----BEGIN PGP PRIVATE KEY BLOCK-----";

/// A linha `END` do bloco PEM e a do bloco PGP armado de uma chave privada.
const PRIVATE_KEY_END: &str =
    r"-----END (?:[A-Z0-9]+ )*PRIVATE KEY-----|-----END PGP PRIVATE KEY BLOCK-----";

/// Os embutidos compilados. São constantes: um que não compila é um defeito, que o teste da tabela
/// pega, e não some em silêncio.
static BUILTIN_PATTERNS: LazyLock<Vec<Pattern>> = LazyLock::new(|| {
    BUILTIN
        .iter()
        .filter_map(|(kind, regex, hold)| {
            let pattern = Pattern::new(kind, regex);
            debug_assert!(
                pattern.is_ok(),
                "the builtin pattern `{kind}` does not compile"
            );
            let pattern = pattern.ok()?.holding(*hold);
            Some(if *kind == "private-key" {
                pattern.block(PRIVATE_KEY_BEGIN, PRIVATE_KEY_END)
            } else {
                pattern
            })
        })
        .collect()
});

/// Os tipos embutidos, na ordem de conferência.
pub fn builtin_types() -> impl Iterator<Item = &'static str> {
    BUILTIN_PATTERNS.iter().map(Pattern::kind)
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
    /// o nome liberado. Uma credencial de provider nunca deixa.
    pub(super) fn frees(&self, source: Source, name: &str) -> bool {
        source != Source::Provider
            && (!self.covers(source)
                || (source != Source::Vault
                    && self.allowed.contains(&Allowed::Name(name.to_owned()))))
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

#[cfg(test)]
mod tests {
    use super::{BUILTIN, BUILTIN_PATTERNS, PEM_HOLD, builtin_types};

    #[test]
    fn every_builtin_pattern_compiles_and_keeps_its_hold() {
        assert_eq!(BUILTIN_PATTERNS.len(), BUILTIN.len());
        assert!(builtin_types().eq(BUILTIN.iter().map(|(kind, ..)| *kind)));
        let private = BUILTIN_PATTERNS
            .iter()
            .find(|pattern| pattern.kind() == "private-key")
            .map(super::Pattern::hold);
        assert_eq!(private, Some(PEM_HOLD));
    }
}
