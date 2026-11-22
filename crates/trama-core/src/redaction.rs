//! A redação dos segredos (I51, J16 a J18).
//!
//! Cada valor com nome que pede redação vira `[redacted:NOME]` e cada trecho que um padrão de
//! token casa vira `[redacted:<tipo>]`, num passo só, no conteúdo da thread, que fica gravado e que
//! o modelo lê, no texto dos avisos de hook e nos avisos de mudança nas settings. Onde dois trechos
//! se sobrepõem, vale o que começa antes e, entre os que começam juntos, o mais longo; num empate,
//! o valor com nome vence o padrão, e o marcador diz o nome.
//!
//! Um valor com nome com menos de [`MIN_LENGTH`] caracteres não é redigido: trocá-lo apagaria da
//! thread palavras e números comuns, como `true` ou `3000`, que um `.env` importado traz. Os
//! padrões não dependem desse mínimo.

mod patterns;

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;
use std::ops::Range;
use std::sync::{Arc, PoisonError, RwLock};

use serde_json::Value;

pub use patterns::{Allowed, InvalidAllowed, Pattern, PatternError, Rules, builtin_types};

use crate::{ChangedSetting, ContentBlock, HookNotice, Reasoning, SettingsChange};

/// O menor valor com nome, em caracteres, que a redação troca.
pub const MIN_LENGTH: usize = 8;

/// O que substitui um valor sem nome.
pub const REDACTED: &str = "[redacted]";

/// De onde vem um valor com nome. O `env:NOME` de `redaction.allow` libera os valores de todas as
/// fontes menos o cofre, que continua com o `secrets.<NOME>.redact`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Source {
    /// O cofre, com os valores que o 1Password e o ambiente deram aos segredos dele.
    Vault,
    /// Os `.env*` e o `mise.toml` do checkout.
    Checkout,
    /// As variáveis de ambiente do processo.
    Process,
    /// Os arquivos de credencial globais, como o `~/.aws/credentials`.
    CredentialFiles,
}

/// Os valores e as regras que a redação aplica, divididos entre os clones: quem grava a thread lê
/// o conjunto que o runtime mantém atualizado.
#[derive(Clone, Default)]
pub struct Redactions {
    state: Arc<RwLock<State>>,
}

#[derive(Default)]
struct State {
    /// O nome de cada valor, pelo valor, de cada fonte.
    sources: BTreeMap<Source, BTreeMap<String, String>>,
    rules: Arc<Rules>,
}

impl fmt::Debug for Redactions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Os valores são os segredos: só a quantidade aparece.
        f.debug_struct("Redactions")
            .field("values", &self.len())
            .finish_non_exhaustive()
    }
}

/// O texto redigido e o mapa de posições de cada trecho trocado, na ordem do texto. O mapa fica só
/// na memória e não carrega o valor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Redacted {
    pub text: String,
    pub spans: Vec<Span>,
}

/// Um trecho redigido: o rótulo do marcador, o trecho no texto original e o do marcador no texto
/// redigido, em bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub label: Label,
    pub original: Range<usize>,
    pub redacted: Range<usize>,
}

/// O que o marcador diz.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Label {
    /// O nome do valor: `[redacted:NOME]`.
    Name(String),
    /// O tipo do padrão: `[redacted:<tipo>]`.
    Type(String),
}

impl Redactions {
    /// Um conjunto sem valores, com as regras padrão: os padrões embutidos redigem.
    pub fn new() -> Self {
        Self::default()
    }

    /// Troca os valores do cofre pelos segredos dados, cada um como `(nome, valor)`.
    pub fn replace(&self, secrets: impl IntoIterator<Item = (String, String)>) {
        self.replace_source(Source::Vault, secrets);
    }

    /// Troca os valores da fonte pelos dados, cada um como `(nome, valor)`, e deixa os das outras.
    pub fn replace_source(
        &self,
        source: Source,
        values: impl IntoIterator<Item = (String, String)>,
    ) {
        let values = values
            .into_iter()
            .filter(|(_, value)| long_enough(value))
            .map(|(name, value)| (value, name))
            .collect();
        self.write().sources.insert(source, values);
    }

    /// Acrescenta um segredo do cofre, como o valor que o 1Password resolveu na hora do uso.
    pub fn add(&self, name: &str, value: &str) {
        if long_enough(value) {
            self.write()
                .sources
                .entry(Source::Vault)
                .or_default()
                .insert(value.to_owned(), name.to_owned());
        }
    }

    /// Troca as regras: os padrões e o que deixa de ser redigido.
    pub fn set_rules(&self, rules: Rules) {
        self.write().rules = Arc::new(rules);
    }

    /// Quantos valores com nome o conjunto tem, somadas as fontes.
    pub fn len(&self) -> usize {
        self.read().sources.values().map(BTreeMap::len).sum()
    }

    /// Se o conjunto não tem valor com nome.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// O texto com cada valor trocado por `[redacted:NOME]` e cada trecho de padrão por
    /// `[redacted:<tipo>]`.
    pub fn text<'a>(&self, text: &'a str) -> Cow<'a, str> {
        self.snapshot().text(text)
    }

    /// O texto redigido como em [`Redactions::text`], com o mapa de posições de cada trecho.
    pub fn redact(&self, text: &str) -> Redacted {
        let snapshot = self.snapshot();
        let (redacted, spans) = written(text, &snapshot.found(text));
        Redacted {
            text: redacted.into_owned(),
            spans,
        }
    }

    /// O aviso de hook com os valores trocados no hook, no que o matcher viu e no texto.
    pub fn hook_notice(&self, notice: HookNotice) -> HookNotice {
        self.snapshot().hook_notice(notice)
    }

    /// O aviso de mudança nas settings com os valores trocados nos valores novos.
    pub fn settings_change(&self, change: SettingsChange) -> SettingsChange {
        self.snapshot().settings_change(change)
    }

    /// Os blocos com os valores trocados no texto, no raciocínio sem assinatura, no input das
    /// tool calls, nos resultados, no conteúdo externo e nos avisos. O raciocínio assinado
    /// ou cifrado fica como veio: o provider recusa um raciocínio mudado.
    pub fn blocks(&self, blocks: Vec<ContentBlock>) -> Vec<ContentBlock> {
        let snapshot = self.snapshot();
        if snapshot.is_empty() {
            return blocks;
        }
        blocks
            .into_iter()
            .map(|block| snapshot.block(block))
            .collect()
    }

    fn read(&self) -> std::sync::RwLockReadGuard<'_, State> {
        self.state.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn write(&self) -> std::sync::RwLockWriteGuard<'_, State> {
        self.state.write().unwrap_or_else(PoisonError::into_inner)
    }

    /// Uma cópia dos valores que redigem e das regras, para a troca não segurar o conjunto
    /// enquanto anda pelo texto. Um valor de uma fonte desligada, ou fora do cofre com o nome
    /// liberado, fica de fora.
    fn snapshot(&self) -> Snapshot {
        let state = self.read();
        let rules = Arc::clone(&state.rules);
        let values: Vec<(String, String)> = state
            .sources
            .iter()
            .flat_map(|(source, values)| values.iter().map(move |entry| (*source, entry)))
            .filter(|(source, (_, name))| !rules.frees(*source, name))
            .map(|(_, (value, name))| (value.clone(), name.clone()))
            .collect();
        drop(state);
        Snapshot { values, rules }
    }
}

fn long_enough(value: &str) -> bool {
    value.chars().count() >= MIN_LENGTH
}

/// Os valores sem nome que a redação troca por [`REDACTED`], como as credenciais dos providers.
///
/// Só os valores literais de pelo menos [`MIN_LENGTH`] caracteres entram, sem os padrões. Ao
/// contrário de [`Redactions`], cada cópia guarda os próprios valores.
#[derive(Clone, Default)]
pub struct Unnamed {
    values: Vec<String>,
}

impl fmt::Debug for Unnamed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Os valores são os segredos: só a quantidade aparece.
        f.debug_struct("Unnamed")
            .field("values", &self.values.len())
            .finish()
    }
}

impl Extend<String> for Unnamed {
    fn extend<I: IntoIterator<Item = String>>(&mut self, values: I) {
        self.values
            .extend(values.into_iter().filter(|value| long_enough(value)));
    }
}

impl Unnamed {
    /// Quantos valores o conjunto troca.
    pub const fn len(&self) -> usize {
        self.values.len()
    }

    /// Se o conjunto não troca nada.
    pub const fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// O texto com cada valor do conjunto trocado por [`REDACTED`].
    pub fn text<'a>(&self, text: &'a str) -> Cow<'a, str> {
        let found = literals(
            text,
            self.values
                .iter()
                .map(|value| (value.as_str(), Marker::Unnamed)),
        );
        written(text, &ordered(found)).0
    }
}

/// O que um trecho achado vira.
#[derive(Clone, Copy)]
enum Marker<'a> {
    Name(&'a str),
    Type(&'a str),
    Unnamed,
}

/// Um trecho achado: o começo, o fim e o marcador.
type Found<'a> = (usize, usize, Marker<'a>);

/// Cada ocorrência de cada valor literal no texto.
fn literals<'v>(text: &str, values: impl Iterator<Item = (&'v str, Marker<'v>)>) -> Vec<Found<'v>> {
    values
        .flat_map(|(value, marker)| {
            text.match_indices(value)
                .map(move |(start, _)| (start, start + value.len(), marker))
        })
        .collect()
}

/// Os trechos na ordem em que a troca os considera: pelo começo e, entre os que começam juntos,
/// do mais longo para o mais curto. A ordenação é estável, então num empate vale o que veio
/// antes: os valores com nome antes dos padrões, e os padrões na ordem de conferência.
fn ordered(mut found: Vec<Found<'_>>) -> Vec<Found<'_>> {
    found.sort_by_key(|&(start, end, _)| (start, std::cmp::Reverse(end)));
    found
}

/// O texto com os trechos trocados pelos marcadores, pulando os que começam dentro de um trecho já
/// trocado, e o mapa de posições dos trechos com rótulo.
fn written<'t>(text: &'t str, found: &[Found<'_>]) -> (Cow<'t, str>, Vec<Span>) {
    if found.is_empty() {
        return (Cow::Borrowed(text), Vec::new());
    }
    let mut redacted = String::with_capacity(text.len());
    let mut spans = Vec::new();
    let mut cursor = 0;
    for &(start, end, marker) in found {
        if start < cursor {
            continue;
        }
        redacted.push_str(&text[cursor..start]);
        let at = redacted.len();
        let label = match marker {
            Marker::Name(name) => Some(Label::Name(name.to_owned())),
            Marker::Type(kind) => Some(Label::Type(kind.to_owned())),
            Marker::Unnamed => None,
        };
        match marker {
            Marker::Name(label) | Marker::Type(label) => {
                redacted.push_str("[redacted:");
                redacted.push_str(label);
                redacted.push(']');
            }
            Marker::Unnamed => redacted.push_str(REDACTED),
        }
        if let Some(label) = label {
            spans.push(Span {
                label,
                original: start..end,
                redacted: at..redacted.len(),
            });
        }
        cursor = end;
    }
    redacted.push_str(&text[cursor..]);
    (Cow::Owned(redacted), spans)
}

/// Os valores do conjunto num instante, cada um com o nome do segredo, e as regras.
struct Snapshot {
    values: Vec<(String, String)>,
    rules: Arc<Rules>,
}

impl Snapshot {
    fn is_empty(&self) -> bool {
        self.values.is_empty() && self.rules.is_empty()
    }

    /// Os trechos do texto que a troca considera, na ordem dela.
    fn found<'s>(&'s self, text: &str) -> Vec<Found<'s>> {
        let values = self
            .values
            .iter()
            .map(|(value, name)| (value.as_str(), Marker::Name(name.as_str())));
        let mut found = literals(text, values);
        for pattern in self.rules.active() {
            let marker = Marker::Type(pattern.kind());
            found.extend(pattern.find(text).map(|(start, end)| (start, end, marker)));
        }
        ordered(found)
    }

    fn text<'t>(&self, text: &'t str) -> Cow<'t, str> {
        written(text, &self.found(text)).0
    }

    fn owned(&self, text: String) -> String {
        match self.text(&text) {
            Cow::Owned(redacted) => redacted,
            Cow::Borrowed(_) => text,
        }
    }

    fn block(&self, block: ContentBlock) -> ContentBlock {
        match block {
            ContentBlock::Text { text } => ContentBlock::Text {
                text: self.owned(text),
            },
            ContentBlock::Thinking(Reasoning::Plain { thinking }) => {
                ContentBlock::Thinking(Reasoning::Plain {
                    thinking: self.owned(thinking),
                })
            }
            ContentBlock::ToolUse { id, name, input } => ContentBlock::ToolUse {
                id,
                name,
                input: self.value(input).0,
            },
            ContentBlock::ToolResult {
                tool_use_id,
                content,
                is_error,
            } => ContentBlock::ToolResult {
                tool_use_id,
                content: self.owned(content),
                is_error,
            },
            ContentBlock::External(external) => {
                let redacted = serde_json::to_value(&external)
                    .ok()
                    .map(|value| self.value(value))
                    .filter(|(_, changed)| *changed)
                    .and_then(|(value, _)| serde_json::from_value(value).ok());
                ContentBlock::External(redacted.unwrap_or(external))
            }
            ContentBlock::Hook(notice) => ContentBlock::Hook(self.hook_notice(notice)),
            ContentBlock::Settings(change) => ContentBlock::Settings(self.settings_change(change)),
            signed @ ContentBlock::Thinking(_) => signed,
        }
    }

    fn hook_notice(&self, notice: HookNotice) -> HookNotice {
        HookNotice {
            subject: notice.subject.map(|subject| self.owned(subject)),
            hook: self.owned(notice.hook),
            text: self.owned(notice.text),
            ..notice
        }
    }

    fn settings_change(&self, change: SettingsChange) -> SettingsChange {
        let keys = change
            .keys
            .into_iter()
            .map(|changed| ChangedSetting {
                value: changed.value.map(|value| self.value(value).0),
                ..changed
            })
            .collect();
        SettingsChange { keys, ..change }
    }

    /// O JSON com os valores trocados em cada texto, e se algum mudou. Os nomes dos campos ficam.
    fn value(&self, value: Value) -> (Value, bool) {
        match value {
            Value::String(text) => match self.text(&text) {
                Cow::Owned(redacted) => (Value::String(redacted), true),
                Cow::Borrowed(_) => (Value::String(text), false),
            },
            Value::Array(items) => {
                let mut changed = false;
                let items = items
                    .into_iter()
                    .map(|item| {
                        let (item, item_changed) = self.value(item);
                        changed |= item_changed;
                        item
                    })
                    .collect();
                (Value::Array(items), changed)
            }
            Value::Object(members) => {
                let mut changed = false;
                let members = members
                    .into_iter()
                    .map(|(name, member)| {
                        let (member, member_changed) = self.value(member);
                        changed |= member_changed;
                        (name, member)
                    })
                    .collect();
                (Value::Object(members), changed)
            }
            other => (other, false),
        }
    }
}

#[cfg(test)]
#[path = "redaction_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "redaction_pattern_tests.rs"]
mod pattern_tests;
