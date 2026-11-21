//! A redação dos segredos do cofre (I51).
//!
//! Cada valor que pede redação vira `[redacted:NOME]` no conteúdo da thread, que fica gravado e
//! que o modelo lê, e no texto dos avisos de hook. A redação ampla do transcript, com os padrões
//! de token conhecidos, fica para o M5.
//!
//! Um valor com menos de [`MIN_LENGTH`] caracteres não é redigido: trocá-lo apagaria da thread
//! palavras e números comuns, como `true` ou `3000`, que um `.env` importado traz.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Arc, PoisonError, RwLock};

use serde_json::Value;

use crate::{ChangedSetting, ContentBlock, HookNotice, Reasoning, SettingsChange};

/// O menor valor, em caracteres, que a redação troca.
pub const MIN_LENGTH: usize = 8;

/// O que substitui um valor sem nome.
pub const REDACTED: &str = "[redacted]";

/// Os valores que a redação troca, divididos entre os clones: quem grava a thread lê o conjunto
/// que o runtime mantém atualizado.
#[derive(Clone, Default)]
pub struct Redactions {
    /// O nome de cada valor, pelo valor.
    values: Arc<RwLock<BTreeMap<String, String>>>,
}

impl fmt::Debug for Redactions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Os valores são os segredos: só a quantidade aparece.
        f.debug_struct("Redactions")
            .field("values", &self.read().len())
            .finish()
    }
}

impl Redactions {
    /// Um conjunto vazio, que não troca nada.
    pub fn new() -> Self {
        Self::default()
    }

    /// Troca o conjunto inteiro pelos segredos dados, cada um como `(nome, valor)`.
    pub fn replace(&self, secrets: impl IntoIterator<Item = (String, String)>) {
        let values = secrets
            .into_iter()
            .filter(|(_, value)| long_enough(value))
            .map(|(name, value)| (value, name))
            .collect();
        *self.values.write().unwrap_or_else(PoisonError::into_inner) = values;
    }

    /// Acrescenta um segredo ao conjunto, como o valor que o 1Password resolveu na hora do uso.
    pub fn add(&self, name: &str, value: &str) {
        if long_enough(value) {
            self.values
                .write()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(value.to_owned(), name.to_owned());
        }
    }

    /// Quantos valores o conjunto troca.
    pub fn len(&self) -> usize {
        self.read().len()
    }

    /// Se o conjunto não troca nada.
    pub fn is_empty(&self) -> bool {
        self.read().is_empty()
    }

    /// O texto com cada valor do conjunto trocado por `[redacted:NOME]`. Onde dois valores se
    /// sobrepõem, vale o que começa antes e, entre os que começam juntos, o mais longo.
    pub fn text<'a>(&self, text: &'a str) -> Cow<'a, str> {
        self.snapshot().text(text)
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
        if snapshot.values.is_empty() {
            return blocks;
        }
        blocks
            .into_iter()
            .map(|block| snapshot.block(block))
            .collect()
    }

    fn read(&self) -> std::sync::RwLockReadGuard<'_, BTreeMap<String, String>> {
        self.values.read().unwrap_or_else(PoisonError::into_inner)
    }

    /// Uma cópia dos valores, para a troca não segurar o conjunto enquanto anda pelo texto.
    fn snapshot(&self) -> Snapshot {
        let values = self
            .read()
            .iter()
            .map(|(value, name)| (value.clone(), name.clone()))
            .collect();
        Snapshot { values }
    }
}

fn long_enough(value: &str) -> bool {
    value.chars().count() >= MIN_LENGTH
}

/// Os valores sem nome que a redação troca por [`REDACTED`], como as credenciais dos providers.
///
/// A regra é a de [`Redactions::text`], e só os valores de pelo menos [`MIN_LENGTH`] caracteres
/// entram. Ao contrário de [`Redactions`], cada cópia guarda os próprios valores.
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
        replaced(text, self.values.iter().map(|value| (value.as_str(), None)))
    }
}

/// O texto com cada valor trocado por `[redacted:NOME]`, com o nome dele, ou por [`REDACTED`],
/// quando ele não tem nome. Onde dois valores se sobrepõem, vale o que começa antes e, entre os
/// que começam juntos, o mais longo.
fn replaced<'t, 'v>(
    text: &'t str,
    values: impl Iterator<Item = (&'v str, Option<&'v str>)>,
) -> Cow<'t, str> {
    let mut found: Vec<(usize, usize, Option<&str>)> = values
        .flat_map(|(value, name)| {
            text.match_indices(value)
                .map(move |(start, _)| (start, start + value.len(), name))
        })
        .collect();
    if found.is_empty() {
        return Cow::Borrowed(text);
    }
    found.sort_by_key(|&(start, end, _)| (start, std::cmp::Reverse(end)));
    let mut redacted = String::with_capacity(text.len());
    let mut cursor = 0;
    for (start, end, name) in found {
        if start < cursor {
            continue;
        }
        redacted.push_str(&text[cursor..start]);
        match name {
            Some(name) => {
                redacted.push_str("[redacted:");
                redacted.push_str(name);
                redacted.push(']');
            }
            None => redacted.push_str(REDACTED),
        }
        cursor = end;
    }
    redacted.push_str(&text[cursor..]);
    Cow::Owned(redacted)
}

/// Os valores do conjunto num instante, cada um com o nome do segredo.
struct Snapshot {
    values: Vec<(String, String)>,
}

impl Snapshot {
    fn text<'t>(&self, text: &'t str) -> Cow<'t, str> {
        let values = self
            .values
            .iter()
            .map(|(value, name)| (value.as_str(), Some(name.as_str())));
        replaced(text, values)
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
