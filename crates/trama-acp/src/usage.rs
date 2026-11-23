//! O uso que o agente informa no turno (J25): os tokens por modelo em `_meta.quota.model_usage`
//! do `idle` que fecha o turno, como o app de referência lê (`docs/research/m5-reference.md`
//! §6.2), e o `usage` do fim do prompt, do `idle` no v2 e da resposta do `session/prompt` no v1.
//! O custo acumulado da sessão vem do último `usage_update` do turno com custo.

use agent_client_protocol::v1::schema as wire;
use agent_client_protocol::v2::schema;
use serde::Deserialize;
use serde_json::{Map, Value};
use trama_core::external::{ExternalEvent, Patch};
use trama_core::{AgentUsage, ModelTokenCount, TokenUsage};

/// O caminho, dentro do `_meta`, da lista `{ model, token_count }` dos tokens de cada modelo. A
/// forma fica fixada em `tests/integration/turn_usage.rs`, a partir do decompilado.
const TOKEN_USAGE_PATH: [&str; 2] = ["quota", "model_usage"];

/// Um item da lista do `_meta`.
#[derive(Deserialize)]
struct Item {
    model: String,
    token_count: TokenCount,
}

/// Os tokens de um item, cada coluna opcional, com 0 quando falta.
#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct TokenCount {
    input_tokens: u64,
    output_tokens: u64,
    cached_input_tokens: u64,
    cached_write_tokens: u64,
}

/// O uso que chega ao longo de um turno.
#[derive(Debug, Default)]
pub struct TurnUsage {
    usage: AgentUsage,
}

impl TurnUsage {
    /// Guarda o custo de um `usage_update` que trouxe um.
    pub fn observe(&mut self, event: &ExternalEvent) {
        if let ExternalEvent::Usage {
            cost: Patch::Set(cost),
            ..
        } = event
        {
            self.usage.cost = Some(cost.clone());
        }
    }

    /// Guarda os tokens do `idle` que fecha o turno no v2.
    pub fn idle(&mut self, idle: &schema::IdleStateUpdate) {
        self.end(
            idle.meta.as_ref(),
            idle.usage.as_deref().map(|usage| {
                tokens(
                    usage.input_tokens,
                    usage.output_tokens,
                    usage.thought_tokens,
                    usage.cached_read_tokens,
                    usage.cached_write_tokens,
                )
            }),
        );
    }

    /// Guarda os tokens da resposta do `session/prompt` do v1, que fecha o turno.
    pub fn v1_response(&mut self, response: &wire::PromptResponse) {
        self.end(
            response.meta.as_ref(),
            response.usage.as_ref().map(|usage| {
                tokens(
                    usage.input_tokens,
                    usage.output_tokens,
                    usage.thought_tokens,
                    usage.cached_read_tokens,
                    usage.cached_write_tokens,
                )
            }),
        );
    }

    fn end(&mut self, meta: Option<&Map<String, Value>>, turn: Option<TokenUsage>) {
        self.usage.models = meta.map(models).unwrap_or_default();
        self.usage.turn = turn;
    }

    /// O uso do turno, se o agente informou alguma coisa.
    pub fn take(self) -> Option<AgentUsage> {
        (!self.usage.is_empty()).then_some(self.usage)
    }
}

/// O `usage` do fim do prompt com as colunas do Trama: o raciocínio conta como saída, e a gravação
/// de cache vem sem o detalhe do TTL.
fn tokens(
    input: u64,
    output: u64,
    thought: Option<u64>,
    cache_read: Option<u64>,
    cache_write: Option<u64>,
) -> TokenUsage {
    TokenUsage {
        input,
        output: output.saturating_add(thought.unwrap_or(0)),
        cache_read: cache_read.unwrap_or(0),
        cache_write: cache_write.unwrap_or(0),
        cache_write_split: None,
    }
}

/// Os tokens por modelo da lista do `_meta`, com o modelo sem o sufixo `[...]` e somados por
/// modelo, na ordem em que cada um aparece. Como na referência, fica de fora o item sem modelo ou
/// com um caractere de controle no nome, e o que não se lê.
fn models(meta: &Map<String, Value>) -> Vec<ModelTokenCount> {
    let [quota, list] = TOKEN_USAGE_PATH;
    let Some(Value::Array(items)) = meta.get(quota).and_then(|quota| quota.get(list)) else {
        return Vec::new();
    };
    let mut models: Vec<ModelTokenCount> = Vec::new();
    for item in items {
        let Ok(item) = Item::deserialize(item) else {
            tracing::debug!(
                "skipped a token count the agent reported in a shape the Trama does not read"
            );
            continue;
        };
        let model = bare(&item.model);
        if model.is_empty() || model.chars().any(char::is_control) {
            continue;
        }
        let count = item.token_count;
        let tokens = TokenUsage {
            input: count.input_tokens,
            output: count.output_tokens,
            cache_read: count.cached_input_tokens,
            cache_write: count.cached_write_tokens,
            cache_write_split: None,
        };
        match models.iter_mut().find(|known| known.model == model) {
            Some(known) => known.tokens = known.tokens.plus(tokens),
            None => models.push(ModelTokenCount {
                model: model.to_owned(),
                tokens,
            }),
        }
    }
    models
}

/// O id do modelo sem o sufixo `[...]` final, como o `[1m]`: cortado no último `[`.
fn bare(model: &str) -> &str {
    match model.rfind('[') {
        Some(start) if model.ends_with(']') => &model[..start],
        _ => model,
    }
}
