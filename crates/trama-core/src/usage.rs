//! O uso de tokens e o que o registro de uso guarda de cada request: as parcelas da gravação de
//! cache por TTL (J41), o propósito do request (J19, J24) e a faixa de preço (J42).

use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::external::Cost;
use crate::names::{self, UnknownName};

/// O uso de tokens de um request ou de um turno.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct TokenUsage {
    /// Tokens de entrada.
    pub input: u64,
    /// Tokens de saída.
    pub output: u64,
    /// Tokens lidos do prompt cache.
    pub cache_read: u64,
    /// Tokens gravados no prompt cache, no total: a soma das parcelas quando elas vêm.
    pub cache_write: u64,
    /// A gravação dividida por TTL, quando a fonte informou ou o Trama já atribuiu (J41). Um turno
    /// gravado antes do registro de uso não tem as parcelas.
    pub cache_write_split: Option<CacheWriteSplit>,
}

/// A gravação de cache dividida pelo TTL de cada parcela (J41).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CacheWriteSplit {
    /// Tokens gravados com o TTL de 5 minutos.
    pub five_minutes: u64,
    /// Tokens gravados com o TTL de 1 hora.
    pub one_hour: u64,
}

impl CacheWriteSplit {
    const fn total(self) -> u64 {
        self.five_minutes.saturating_add(self.one_hour)
    }

    const fn plus(self, other: Self) -> Self {
        Self {
            five_minutes: self.five_minutes.saturating_add(other.five_minutes),
            one_hour: self.one_hour.saturating_add(other.one_hour),
        }
    }

    /// Com `tokens` a mais na parcela de `ttl`.
    const fn adding(self, ttl: CacheTtl, tokens: u64) -> Self {
        match ttl {
            CacheTtl::FiveMinutes => Self {
                five_minutes: self.five_minutes.saturating_add(tokens),
                ..self
            },
            CacheTtl::OneHour => Self {
                one_hour: self.one_hour.saturating_add(tokens),
                ..self
            },
        }
    }
}

impl TokenUsage {
    /// A soma de dois usos, campo a campo, saturada. As parcelas só ficam quando os dois lados as
    /// têm: sem elas de um lado, não há como dividir o total.
    #[must_use]
    pub const fn plus(self, other: Self) -> Self {
        Self {
            input: self.input.saturating_add(other.input),
            output: self.output.saturating_add(other.output),
            cache_read: self.cache_read.saturating_add(other.cache_read),
            cache_write: self.cache_write.saturating_add(other.cache_write),
            cache_write_split: match (self.cache_write_split, other.cache_write_split) {
                (Some(a), Some(b)) => Some(a.plus(b)),
                _ => None,
            },
        }
    }

    /// O uso com a gravação dividida por TTL (J41): o que o detalhe do provider não cobre conta
    /// no TTL pedido no request, e sem TTL pedido conta como 5 minutos. O total passa a ser a
    /// soma das parcelas.
    #[must_use]
    pub const fn resolved(self, requested: Option<CacheTtl>) -> Self {
        let ttl = match requested {
            Some(ttl) => ttl,
            None => CacheTtl::FiveMinutes,
        };
        let split = match self.cache_write_split {
            Some(split) => split,
            None => CacheWriteSplit {
                five_minutes: 0,
                one_hour: 0,
            },
        };
        let split = split.adding(ttl, self.cache_write.saturating_sub(split.total()));
        Self {
            cache_write: split.total(),
            cache_write_split: Some(split),
            ..self
        }
    }
}

/// O id do modelo sem o sufixo `[...]`, como o `[effort=high]` do Trama ou o `[1m]` de um agente
/// ACP: cortado no primeiro `[`, que não pode abrir o id.
pub fn bare_model(id: &str) -> &str {
    match id.find('[') {
        Some(start) if id.ends_with(']') && start > 0 => &id[..start],
        _ => id,
    }
}

/// O TTL de cache que o Trama pede num request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CacheTtl {
    FiveMinutes,
    OneHour,
}

impl CacheTtl {
    pub const ALL: [Self; 2] = [Self::FiveMinutes, Self::OneHour];

    /// O nome do TTL, nas settings e no banco.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::FiveMinutes => "5m",
            Self::OneHour => "1h",
        }
    }

    /// Quanto o cache gravado com o TTL dura, em milissegundos.
    pub const fn as_millis(self) -> i64 {
        match self {
            Self::FiveMinutes => 5 * 60 * 1_000,
            Self::OneHour => 60 * 60 * 1_000,
        }
    }
}

impl FromStr for CacheTtl {
    type Err = UnknownName;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        names::parse(&Self::ALL, Self::as_str, "CacheTtl", text)
    }
}

/// O TTL pelo nome, como nas settings e no banco.
impl Serialize for CacheTtl {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for CacheTtl {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

/// Para que serve um request ao modelo, no registro de uso (J19, J24). Distinto do `Intent` do
/// `trama-llm`, que diz como o provider trata o request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Purpose {
    /// Uma rodada da conversa de um turno.
    #[default]
    Conversation,
    /// O título da thread.
    Title,
    /// O modelo de um hook `prompt`.
    HookPrompt,
    /// O resumo da compactação da thread.
    CompactionSummary,
    /// A mensagem de commit.
    CommitMessage,
    /// A compactação pelo Jev.
    Jev,
    /// The tag that "Auto-tag Thread" asks the auxiliary model to choose (#145, L57).
    AutoTag,
    /// The summary of a finished turn, for the card of the rail of messages (#171).
    TurnSummary,
    /// A question asked in the Ask mode of the command palette (#178).
    PaletteAsk,
}

impl Purpose {
    pub const ALL: [Self; 9] = [
        Self::Conversation,
        Self::Title,
        Self::HookPrompt,
        Self::CompactionSummary,
        Self::CommitMessage,
        Self::Jev,
        Self::AutoTag,
        Self::TurnSummary,
        Self::PaletteAsk,
    ];

    /// O nome do propósito, no banco e no `--json`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Conversation => "conversation",
            Self::Title => "title",
            Self::HookPrompt => "hook_prompt",
            Self::CompactionSummary => "compaction_summary",
            Self::CommitMessage => "commit_message",
            Self::Jev => "jev",
            Self::AutoTag => "auto_tag",
            Self::TurnSummary => "turn_summary",
            Self::PaletteAsk => "palette_ask",
        }
    }
}

impl FromStr for Purpose {
    type Err = UnknownName;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        names::parse(&Self::ALL, Self::as_str, "Purpose", text)
    }
}

/// A faixa de preço de um request, decidida na gravação (J42).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum PricingTier {
    #[default]
    Standard,
    /// A entrada total passou do limiar de contexto longo do preço do modelo.
    LongContext,
    /// O fast mode. Reservada: o Trama ainda não pede o fast mode, e nenhum request é gravado
    /// nela.
    Fast,
}

impl PricingTier {
    pub const ALL: [Self; 3] = [Self::Standard, Self::LongContext, Self::Fast];

    /// O nome da faixa, no banco e no `--json`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::LongContext => "long_context",
            Self::Fast => "fast",
        }
    }
}

impl FromStr for PricingTier {
    type Err = UnknownName;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        names::parse(&Self::ALL, Self::as_str, "PricingTier", text)
    }
}

/// O uso que um agente ACP informou num turno (J25): os tokens por modelo do `_meta` da
/// atualização de estado, o `usage` do fim do prompt e o custo acumulado da sessão.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AgentUsage {
    /// Os tokens de cada modelo que o agente usou, pelo `_meta`, com o modelo sem o sufixo
    /// `[...]`.
    pub models: Vec<ModelTokenCount>,
    /// O `usage` do fim do prompt, com as colunas que o agente separa e sem o detalhe do TTL da
    /// gravação de cache.
    pub turn: Option<TokenUsage>,
    /// O custo acumulado da sessão no último `usage_update` do turno que trouxe um.
    pub cost: Option<Cost>,
}

impl AgentUsage {
    /// Se o agente não informou nada no turno.
    pub const fn is_empty(&self) -> bool {
        self.models.is_empty() && self.turn.is_none() && self.cost.is_none()
    }
}

/// Os tokens de um modelo num turno de agente ACP, como o `_meta` os informa: a entrada, a
/// saída, a leitura e a gravação de cache, sem o detalhe do TTL da gravação.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelTokenCount {
    /// O id do modelo, sem o sufixo `[...]`.
    pub model: String,
    pub tokens: TokenUsage,
}

#[cfg(test)]
#[path = "usage_tests.rs"]
mod tests;
