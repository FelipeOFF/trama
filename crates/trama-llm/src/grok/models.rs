//! O catálogo de modelos do Grok, pela listagem do proxy, como na referência: só os modelos que
//! o Trama sabe usar, com a janela de contexto e os níveis de esforço que a listagem informa.

use serde::Deserialize;
use serde_json::Value;

use crate::{Effort, Model, ThinkingMode};

/// Os modelos que a referência aceita da listagem; os outros ficam de fora.
pub const KNOWN: [&str; 3] = ["grok-4.7", "grok-4.6", "grok-4.5"];

/// Os níveis de um modelo cuja listagem não traz nenhum válido.
const EFFORTS: [Effort; 4] = [Effort::Low, Effort::Medium, Effort::High, Effort::XHigh];

/// O esforço de um modelo cuja listagem não diz o padrão.
const DEFAULT_EFFORT: Effort = Effort::High;

/// A listagem do proxy: cada modelo como JSON solto, porque os campos mudam de nome.
#[derive(Debug, Deserialize)]
pub(super) struct Listing {
    data: Vec<Value>,
}

impl Listing {
    /// Os modelos que o Trama usa, na ordem da listagem.
    pub(super) fn models(&self) -> Vec<Model> {
        self.data.iter().filter_map(model).collect()
    }
}

/// O modelo de um item da listagem, ou `None` quando ele fica de fora: fora da lista que a
/// referência aceita, fora da Responses, escondido ou sem janela de contexto.
fn model(item: &Value) -> Option<Model> {
    let id = text(item, &["model", "modelId", "id"])?;
    let backend = text(item, &["apiBackend", "api_backend"]);
    let hidden = item.get("hidden").and_then(Value::as_bool) == Some(true);
    if !KNOWN.contains(&id) || backend != Some("responses") || hidden {
        return None;
    }
    let context = context_window(item)?;
    let listed: Option<Vec<Effort>> = field(item, &["reasoningEfforts", "reasoning_efforts"])
        .and_then(Value::as_array)
        .map(|levels| {
            levels
                .iter()
                .filter_map(Value::as_str)
                .filter_map(effort)
                .collect()
        });
    let mut efforts = listed
        .filter(|levels| !levels.is_empty())
        .unwrap_or_else(|| EFFORTS.to_vec());
    let default = match text(item, &["reasoningEffort", "reasoning_effort"]) {
        // Um padrão que não é nível vira o primeiro nível da listagem.
        Some(level) => effort(level).or_else(|| efforts.first().copied()),
        None => None,
    };
    efforts.sort_unstable();
    efforts.dedup();
    let mut model = Model::new(id);
    if let Some(name) = text(item, &["name"]) {
        name.clone_into(&mut model.display_name);
    }
    model.context_window = Some(context);
    model.thinking = ThinkingMode::Adaptive;
    model.efforts = efforts;
    model.default_effort = Some(default.unwrap_or(DEFAULT_EFFORT));
    Some(model)
}

/// A maior janela de contexto positiva que o item informa, nos campos simples e nas listas.
fn context_window(item: &Value) -> Option<u64> {
    let single = field(item, &["contextWindow", "context_window"])
        .or_else(|| item.get("_meta")?.get("totalContextTokens"))
        .and_then(Value::as_u64);
    let several = field(item, &["contextWindows", "context_windows"])
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_u64);
    single
        .into_iter()
        .chain(several)
        .filter(|&tokens| tokens > 0)
        .max()
}

/// Um nível de esforço como a listagem escreve, sem diferenciar maiúsculas.
fn effort(level: &str) -> Option<Effort> {
    match level.to_ascii_lowercase().as_str() {
        "low" => Some(Effort::Low),
        "medium" => Some(Effort::Medium),
        "high" => Some(Effort::High),
        "xhigh" | "x-high" | "extra_high" => Some(Effort::XHigh),
        _ => None,
    }
}

/// O primeiro dos campos que o item tem, procurado também em `_meta`.
fn field<'a>(item: &'a Value, names: &[&str]) -> Option<&'a Value> {
    let meta = item.get("_meta");
    names
        .iter()
        .find_map(|name| item.get(*name).or_else(|| meta?.get(*name)))
        .filter(|value| !value.is_null())
}

/// O primeiro dos campos de texto que o item tem.
fn text<'a>(item: &'a Value, names: &[&str]) -> Option<&'a str> {
    field(item, names).and_then(Value::as_str)
}
