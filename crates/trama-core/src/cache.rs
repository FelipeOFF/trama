//! A detecção de quebra do cache do prompt (J15, J36 e J42 do grill do M5).
//!
//! Cada request de conversa deixa uma impressão sem conteúdo: o hash e a ordem das tools, o hash
//! de cada seção do system prompt pelo nome, os parâmetros e o hash de cada mensagem. Um request
//! que pediu cache e não leu nada é comparado com o anterior do mesmo modelo, como a
//! `compare_with_predecessor` da referência, e vira um evento no transcript com o motivo. A troca
//! de modelo e a compactação da thread são faltas esperadas.

use serde::{Deserialize, Serialize};

use crate::{CacheTtl, Timestamp, TokenUsage};

/// O hash de uma parte do request com o nome dela, como uma tool ou uma seção do system prompt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NamedHash {
    pub name: String,
    pub hash: String,
}

/// A impressão de um request de conversa: só nomes e hashes, sem nenhum texto do request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CachePrint {
    /// As tools, na ordem em que o request as manda.
    pub tools: Vec<NamedHash>,
    /// As seções do system prompt, na ordem, pelo título.
    pub system: Vec<NamedHash>,
    pub parameters: CacheParameters,
    /// O hash de cada mensagem que o provider lê, na ordem.
    pub messages: Vec<String>,
    /// Quantos marcadores de compactação a thread tinha quando o request saiu.
    #[serde(default)]
    pub compactions: u32,
}

/// Os parâmetros do request que mudam o prefixo do cache.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CacheParameters {
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// O raciocínio pedido, como o request o descreve.
    pub thinking: String,
    /// O TTL pedido; `None` sem cache.
    #[serde(
        default,
        with = "optional_ttl",
        skip_serializing_if = "Option::is_none"
    )]
    pub ttl: Option<CacheTtl>,
}

/// Um request de conversa medido, como a detecção o compara.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheRequest {
    pub print: CachePrint,
    /// Se o request levava um marcador explícito de cache: a família Messages e o `OpenRouter`.
    /// A `prompt_cache_key` da Responses não é marcador.
    pub explicit_marker: bool,
    /// O TTL pedido.
    pub ttl: Option<CacheTtl>,
    /// Quando o request começou.
    pub started_at: Timestamp,
    /// O uso da tentativa que valeu.
    pub usage: TokenUsage,
}

/// De onde vem o request anterior.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CacheRelationship {
    SameThread,
    /// A thread mãe, na primeira rodada de uma thread filha.
    ParentThread,
}

/// O request anterior do mesmo modelo, com o modelo do último request de qualquer modelo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheHistory {
    pub relationship: CacheRelationship,
    /// O modelo do último request de conversa de outro modelo, como `provider/modelo`, quando o
    /// último request não é do mesmo modelo; `None` sem nenhum.
    pub latest_model: Option<String>,
    /// O último request do mesmo modelo.
    pub same_model: Option<CacheRequest>,
}

/// O que um evento de cache diz.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CacheEventKind {
    /// O request devia ler o cache e não leu.
    Break,
    /// O request não tinha cache para ler: a troca de modelo ou a compactação da thread.
    ExpectedMiss,
}

/// Como o tamanho esperado do cache foi obtido do request anterior.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CacheBaselineKind {
    /// O anterior leu ou gravou cache.
    ObservedCacheActivity,
    /// O anterior só informou a entrada.
    InferredFromPromptTokens,
}

/// A linha de base do request anterior: o cache que ele leu ou gravou, ou a entrada dele.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CacheBaseline {
    pub kind: CacheBaselineKind,
    pub input_tokens: u64,
}

/// Um parâmetro do request que mudou.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CacheParameter {
    Effort,
    Thinking,
    Ttl,
}

/// Como as mensagens mudaram, pelo prefixo comum de hashes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageChange {
    /// Mensagens novas depois de todas as anteriores.
    Appended,
    /// O mesmo número de mensagens, com alguma diferente.
    Edited,
    /// As anteriores sem as do fim.
    Truncated,
    /// Mensagens novas entre as anteriores.
    Inserted,
    /// O resto, a partir da primeira diferente.
    Replaced,
}

/// Um motivo do evento.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum CacheReason {
    /// O modelo mudou, e o novo não tem request anterior: falta esperada.
    ModelSwitch {
        from: String,
    },
    /// A thread foi compactada depois do anterior: falta esperada.
    Compaction,
    ToolAdded {
        name: String,
    },
    ToolRemoved {
        name: String,
    },
    ToolChanged {
        name: String,
    },
    /// As tools que ficaram mudaram de ordem.
    ToolsReordered,
    SystemSectionAdded {
        name: String,
    },
    SystemSectionRemoved {
        name: String,
    },
    SystemSectionChanged {
        name: String,
    },
    /// O anterior começou há mais que o TTL.
    TtlExpired {
        #[serde(with = "ttl")]
        ttl: CacheTtl,
        elapsed_ms: u64,
    },
    ParameterChanged {
        parameter: CacheParameter,
    },
    /// As mensagens mudaram a partir da posição `start`.
    Messages {
        change: MessageChange,
        start: usize,
    },
}

/// Um evento de cache no transcript. Só para a pessoa: o modelo não o lê.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CacheEvent {
    pub kind: CacheEventKind,
    pub reasons: Vec<CacheReason>,
    /// De onde veio o anterior; `None` quando não há anterior do mesmo modelo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub predecessor: Option<CacheRelationship>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline: Option<CacheBaseline>,
    /// Os tokens que o request leu do cache.
    pub cache_read: u64,
    /// Os tokens que o request gravou no cache.
    pub cache_write: u64,
}

/// O evento que a detecção achou e se ele vira aviso no stderr do `trama run`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Detected {
    pub event: CacheEvent,
    /// Se a quebra é certa (J36): marcador explícito, linha de base observada e o anterior dentro
    /// do TTL.
    pub warn: bool,
}

/// O evento do request `current`, comparado com o histórico.
///
/// Sem evento quando o request leu o cache, quando não pediu cache ou quando não há anterior; sem
/// anterior do mesmo modelo, depois de outro modelo, é a falta esperada da troca de modelo. Com o
/// marcador explícito, o provider informa a gravação: um request que não leu nem gravou nada não
/// tinha começo que coubesse no cache, e um anterior assim não deixou cache para ler.
pub fn detect(current: &CacheRequest, history: &CacheHistory) -> Option<Detected> {
    if current.usage.cache_read > 0 || uncached(current) {
        return None;
    }
    let requested = current.ttl?;
    let event = |kind, reasons, baseline: Option<CacheBaseline>| CacheEvent {
        kind,
        reasons,
        predecessor: baseline.map(|_| history.relationship),
        baseline,
        cache_read: current.usage.cache_read,
        cache_write: current.usage.cache_write,
    };
    let Some(previous) = &history.same_model else {
        let from = history.latest_model.as_ref()?;
        return Some(Detected {
            event: event(
                CacheEventKind::ExpectedMiss,
                vec![CacheReason::ModelSwitch { from: from.clone() }],
                None,
            ),
            warn: false,
        });
    };
    if uncached(previous) {
        return None;
    }
    let baseline = Some(baseline(&previous.usage));
    if history.relationship == CacheRelationship::SameThread
        && current.print.compactions > previous.print.compactions
    {
        return Some(Detected {
            event: event(
                CacheEventKind::ExpectedMiss,
                vec![CacheReason::Compaction],
                baseline,
            ),
            warn: false,
        });
    }
    let mut reasons = Vec::new();
    tools(&previous.print.tools, &current.print.tools, &mut reasons);
    sections(&previous.print.system, &current.print.system, &mut reasons);
    let ttl = previous.ttl.unwrap_or(requested);
    let elapsed = u64::try_from(
        current
            .started_at
            .as_millis()
            .saturating_sub(previous.started_at.as_millis()),
    )
    .unwrap_or(0);
    let expired = elapsed > ttl_millis(ttl);
    if expired {
        reasons.push(CacheReason::TtlExpired {
            ttl,
            elapsed_ms: elapsed,
        });
    }
    parameters(
        &previous.print.parameters,
        &current.print.parameters,
        &mut reasons,
    );
    if let Some((change, start)) = message_change(&previous.print.messages, &current.print.messages)
    {
        reasons.push(CacheReason::Messages { change, start });
    }
    let observed =
        baseline.is_some_and(|baseline| baseline.kind == CacheBaselineKind::ObservedCacheActivity);
    Some(Detected {
        event: event(CacheEventKind::Break, reasons, baseline),
        warn: current.explicit_marker && observed && !expired,
    })
}

/// Se o request levava o marcador explícito e o provider não informou leitura nem gravação.
const fn uncached(request: &CacheRequest) -> bool {
    request.explicit_marker && request.usage.cache_read == 0 && request.usage.cache_write == 0
}

const fn ttl_millis(ttl: CacheTtl) -> u64 {
    match ttl {
        CacheTtl::FiveMinutes => 5 * 60 * 1_000,
        CacheTtl::OneHour => 60 * 60 * 1_000,
    }
}

/// A linha de base do anterior: o que ele leu e gravou, ou a entrada inteira dele.
const fn baseline(usage: &TokenUsage) -> CacheBaseline {
    let cached = usage.cache_read.saturating_add(usage.cache_write);
    if cached > 0 {
        CacheBaseline {
            kind: CacheBaselineKind::ObservedCacheActivity,
            input_tokens: cached,
        }
    } else {
        CacheBaseline {
            kind: CacheBaselineKind::InferredFromPromptTokens,
            input_tokens: usage.input,
        }
    }
}

fn tools(before: &[NamedHash], after: &[NamedHash], reasons: &mut Vec<CacheReason>) {
    let find = |list: &[NamedHash], name: &str| {
        list.iter()
            .find(|tool| tool.name == name)
            .map(|tool| tool.hash.clone())
    };
    for tool in after {
        match find(before, &tool.name) {
            None => reasons.push(CacheReason::ToolAdded {
                name: tool.name.clone(),
            }),
            Some(hash) if hash != tool.hash => reasons.push(CacheReason::ToolChanged {
                name: tool.name.clone(),
            }),
            Some(_) => {}
        }
    }
    for tool in before {
        if find(after, &tool.name).is_none() {
            reasons.push(CacheReason::ToolRemoved {
                name: tool.name.clone(),
            });
        }
    }
    let kept = |list: &[NamedHash], other: &[NamedHash]| -> Vec<String> {
        list.iter()
            .filter(|tool| other.iter().any(|kept| kept.name == tool.name))
            .map(|tool| tool.name.clone())
            .collect()
    };
    if kept(before, after) != kept(after, before) {
        reasons.push(CacheReason::ToolsReordered);
    }
}

fn sections(before: &[NamedHash], after: &[NamedHash], reasons: &mut Vec<CacheReason>) {
    for section in after {
        match before.iter().find(|old| old.name == section.name) {
            None => reasons.push(CacheReason::SystemSectionAdded {
                name: section.name.clone(),
            }),
            Some(old) if old.hash != section.hash => {
                reasons.push(CacheReason::SystemSectionChanged {
                    name: section.name.clone(),
                });
            }
            Some(_) => {}
        }
    }
    for section in before {
        if !after.iter().any(|new| new.name == section.name) {
            reasons.push(CacheReason::SystemSectionRemoved {
                name: section.name.clone(),
            });
        }
    }
}

fn parameters(before: &CacheParameters, after: &CacheParameters, reasons: &mut Vec<CacheReason>) {
    let changed = [
        (before.effort != after.effort, CacheParameter::Effort),
        (before.thinking != after.thinking, CacheParameter::Thinking),
        (before.ttl != after.ttl, CacheParameter::Ttl),
    ];
    reasons.extend(
        changed
            .into_iter()
            .filter(|(changed, _)| *changed)
            .map(|(_, parameter)| CacheReason::ParameterChanged { parameter }),
    );
}

/// Como as mensagens mudaram de `before` para `after` e a posição da primeira diferente, pelo
/// prefixo comum de hashes; `None` quando são as mesmas.
pub fn message_change(before: &[String], after: &[String]) -> Option<(MessageChange, usize)> {
    let prefix = before
        .iter()
        .zip(after)
        .take_while(|(old, new)| old == new)
        .count();
    let (old, new) = (before.len(), after.len());
    if prefix == old && prefix == new {
        return None;
    }
    let change = if prefix == old {
        MessageChange::Appended
    } else if prefix == new {
        MessageChange::Truncated
    } else if old == new {
        MessageChange::Edited
    } else {
        let suffix = before[prefix..]
            .iter()
            .rev()
            .zip(after[prefix..].iter().rev())
            .take_while(|(old, new)| old == new)
            .count();
        if new > old && prefix + suffix == old {
            MessageChange::Inserted
        } else {
            MessageChange::Replaced
        }
    };
    Some((change, prefix))
}

/// O TTL pelo nome, como nas settings.
mod ttl {
    use serde::{Deserialize, Deserializer, Serializer};

    use crate::CacheTtl;

    #[allow(
        clippy::trivially_copy_pass_by_ref,
        reason = "O `serialize_with` do serde recebe o campo por referência."
    )]
    pub fn serialize<S: Serializer>(ttl: &CacheTtl, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(ttl.as_str())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<CacheTtl, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

/// O TTL opcional pelo nome.
mod optional_ttl {
    use serde::{Deserialize, Deserializer, Serializer};

    use crate::CacheTtl;

    #[allow(
        clippy::ref_option,
        clippy::trivially_copy_pass_by_ref,
        reason = "O `serialize_with` do serde recebe o campo por referência."
    )]
    pub fn serialize<S: Serializer>(
        ttl: &Option<CacheTtl>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match ttl {
            Some(ttl) => serializer.serialize_str(ttl.as_str()),
            None => serializer.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<CacheTtl>, D::Error> {
        Option::<String>::deserialize(deserializer)?
            .map(|name| name.parse().map_err(serde::de::Error::custom))
            .transpose()
    }
}

#[cfg(test)]
#[path = "cache_tests.rs"]
mod tests;
