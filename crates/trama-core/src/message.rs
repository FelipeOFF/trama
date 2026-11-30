//! Mensagens do transcript, com conteúdo em blocos tipados.

use std::str::FromStr;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::evolution::{Evolving, Step};
use crate::external::ExternalBlock;
use crate::names::{self, UnknownName};
use crate::{CacheEvent, HookNotice, MachineLoad, SettingsChange};
use crate::{MessageId, ThreadId, Timestamp, TurnId};

/// Quem fala numa mensagem.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// Instrução de sistema.
    System,
    /// A pessoa.
    User,
    /// O modelo.
    Assistant,
}

impl Role {
    /// Todos os papéis.
    pub const ALL: [Self; 3] = [Self::System, Self::User, Self::Assistant];

    /// O nome do papel, como ele fica gravado.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::User => "user",
            Self::Assistant => "assistant",
        }
    }
}

impl FromStr for Role {
    type Err = UnknownName;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        names::parse(&Self::ALL, Self::as_str, "Role", text)
    }
}

/// Um bloco de conteúdo de uma mensagem.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentBlock {
    /// Texto.
    Text { text: String },
    /// Raciocínio do modelo.
    Thinking(Reasoning),
    /// Uma chamada de tool feita pelo modelo.
    ToolUse {
        /// Id da chamada.
        id: String,
        /// Nome da tool.
        name: String,
        /// Argumentos da chamada.
        input: serde_json::Value,
    },
    /// O resultado de uma chamada de tool.
    ToolResult {
        /// Id da chamada respondida.
        tool_use_id: String,
        content: String,
        /// Se a tool terminou com erro.
        #[serde(default)]
        is_error: bool,
    },
    /// Conteúdo de um agente externo, no formato do agente.
    External(ExternalBlock),
    /// O aviso de um hook que mudou o turno (I19 do grill do M4b). É só para a pessoa: o modelo não
    /// o lê, porque o que o hook mudou para ele já está no resultado da tool.
    Hook(HookNotice),
    /// O aviso de uma mudança nos hooks ou nos servidores MCP de um arquivo de settings (I46 do
    /// grill do M4b). Também é só para a pessoa.
    Settings(SettingsChange),
    /// Um evento do cache do prompt: uma quebra ou uma falta esperada (J15, J36, J42 do grill do
    /// M5). Também é só para a pessoa.
    Cache(CacheEvent),
    /// Uma mudança no nível de uso da máquina (K28 do grill do M5b): os recursos fora do `ok`,
    /// ou a volta ao normal. Também é só para a pessoa: o agente recebe a linha `<machine-load>`
    /// à parte.
    Machine(MachineLoad),
    /// An image the person sent, kept as an asset of the thread (L40).
    Image(ImageBlock),
    /// A text the person attached, such as a large paste (L40). The model gets its
    /// `attachment://` URI and reads it on demand with `read_file` (L46).
    Attachment(Attachment),
    /// The comments the person wrote on excerpts of the transcript (#177), delivered with the
    /// message. The model reads them as `<comments>` groups.
    Comments(crate::comment::Comments),
}

/// An image of a message: the thread's asset that holds it and its media type.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageBlock {
    /// The asset's name among the thread's assets, such as `3f2a….png`.
    pub asset: String,
    /// The media type, such as `image/png`.
    pub media_type: String,
    /// The image's bytes in base64, read from the asset only for the request to the model. It
    /// is never stored.
    #[serde(skip)]
    pub data: Option<String>,
}

/// A text attached to a message, with the name it shows under.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attachment {
    /// The name it shows under, such as `pasted-text.txt`.
    pub name: String,
    pub text: String,
    /// The id the runtime kept the text under among the thread's files (L46), which its
    /// `attachment://` URI carries; empty until the message is sent, and in a message recorded
    /// before it, whose text the model reads in full.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
}

/// The scheme of the URI an attachment is read by (L46), as in the reference.
pub const ATTACHMENT_SCHEME: &str = "attachment://";

impl Attachment {
    /// A text to attach under the name, not kept yet.
    pub fn new(name: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            text: text.into(),
            id: String::new(),
        }
    }

    /// The URI `read_file` reads the attachment by, `attachment://<id>/<name>`; `None` before
    /// it is kept.
    pub fn uri(&self) -> Option<String> {
        (!self.id.is_empty()).then(|| format!("{ATTACHMENT_SCHEME}{}/{}", self.id, self.name))
    }

    /// The attachment as the model reads it (L46): an `<attachment>` element with its name, its
    /// size and the URI that `read_file` reads it by, as in the reference. An attachment that was
    /// never kept, as in a message recorded before, goes with its text.
    pub fn as_model_text(&self) -> String {
        let Some(uri) = self.uri() else {
            return self.as_inline_text();
        };
        let lines = self.text.lines().count();
        format!(
            "<attachment name=\"{}\" lines=\"{lines}\" uri=\"{uri}\">\nThe person attached \
             this text. Read it with `read_file` at `{uri}`, by line ranges when it is large.\n\
             </attachment>",
            self.name
        )
    }

    /// The attachment with its whole text inside an `<attachment>` element with its name, for an
    /// external agent, which has no `read_file` of the Trama.
    pub fn as_inline_text(&self) -> String {
        format!(
            "<attachment name=\"{}\">\n{}\n</attachment>",
            self.name, self.text
        )
    }
}

impl ContentBlock {
    /// Se o bloco chega ao modelo: os avisos de hook, de settings e de cache são só para a pessoa.
    pub const fn reaches_model(&self) -> bool {
        match self {
            Self::Hook(_) | Self::Settings(_) | Self::Cache(_) | Self::Machine(_) => false,
            Self::Text { .. }
            | Self::Thinking(_)
            | Self::ToolUse { .. }
            | Self::ToolResult { .. }
            | Self::External(_)
            | Self::Image(_)
            | Self::Attachment(_)
            | Self::Comments(_) => true,
        }
    }
}

/// O raciocínio de um bloco, na forma da API que o produziu, com o dado que essa API exige receber
/// de volta no turno seguinte. O dado opaco é guardado como veio, sem interpretar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "format", rename_all = "snake_case")]
pub enum Reasoning {
    /// Raciocínio sem dado para devolver, como o de uma API que não pede nada de volta ou o de um
    /// bloco que parou antes da assinatura.
    Plain { thinking: String },
    /// Bloco `thinking` da Messages da Anthropic. O texto vem vazio quando o modelo não o mostra.
    Anthropic { thinking: String, signature: String },
    /// Bloco `redacted_thinking` da Anthropic: só o dado cifrado, sem texto.
    AnthropicRedacted { data: String },
    /// Item `reasoning` da Responses, pedido com `store: false`.
    Responses {
        /// O id do item.
        id: String,
        /// O raciocínio cifrado.
        encrypted_content: String,
        /// Os trechos do resumo, em ordem.
        summary: Vec<String>,
    },
    /// Pensamento do Gemini com a `thoughtSignature` da parte. O texto vem vazio quando a
    /// assinatura chegou numa parte sem pensamento, como uma function call.
    Gemini { thinking: String, signature: String },
}

/// O conteúdo de uma mensagem como ele é gravado: os blocos dentro de um objeto, que pode ganhar
/// campos sem mudar de forma.
///
/// Versões: a v1 era a lista de blocos solta; a v2 põe a lista em `blocks`; a v3 diz em `format`
/// de que API veio cada raciocínio; a v4 aceita os blocos `external` de um agente externo; a v5
/// aceita os blocos `hook` dos avisos de hook; a v6 aceita os blocos `settings` dos avisos de
/// mudança nas settings; a v7 aceita os blocos `cache` dos eventos do cache do prompt; a v8
/// aceita os blocos `machine` das mudanças no uso da máquina. The v9 admits the `image` and
/// `attachment` blocks; the v10, the `comments` blocks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageContent {
    /// Os blocos, em ordem.
    pub blocks: Vec<ContentBlock>,
}

impl Evolving for MessageContent {
    const KIND: &'static str = "message_content";
    const CURRENT: u32 = 10;
    const STEPS: &'static [Step] = &[
        Step {
            from: 1,
            evolve: wrap_blocks,
        },
        Step {
            from: 2,
            evolve: tag_reasoning_format,
        },
        Step {
            from: 3,
            evolve: admit_external_blocks,
        },
        Step {
            from: 4,
            evolve: admit_hook_blocks,
        },
        Step {
            from: 5,
            evolve: admit_settings_blocks,
        },
        Step {
            from: 6,
            evolve: admit_cache_blocks,
        },
        Step {
            from: 7,
            evolve: admit_machine_blocks,
        },
        Step {
            from: 8,
            evolve: admit_image_blocks,
        },
        Step {
            from: 9,
            evolve: admit_comment_blocks,
        },
    ];
}

/// v1 → v2: a lista de blocos passa para o campo `blocks`.
fn wrap_blocks(value: Value) -> Result<Value, String> {
    if !value.is_array() {
        return Err("a v1 do conteúdo é uma lista de blocos".to_owned());
    }
    Ok(json!({ "blocks": value }))
}

/// v2 → v3: cada raciocínio ganha o `format`. A assinatura da v2 seguia a do `thinking` da
/// Anthropic, então o raciocínio assinado vira `anthropic`; sem assinatura, vira `plain`.
fn tag_reasoning_format(mut value: Value) -> Result<Value, String> {
    let blocks = value
        .get_mut("blocks")
        .and_then(Value::as_array_mut)
        .ok_or("a v2 do conteúdo é um objeto com a lista de blocos em blocks")?;
    for block in blocks.iter_mut().filter_map(Value::as_object_mut) {
        if block.get("type").and_then(Value::as_str) != Some("thinking") {
            continue;
        }
        let signed = block
            .get("signature")
            .is_some_and(|signature| !signature.is_null());
        if !signed {
            block.remove("signature");
        }
        let format = if signed { "anthropic" } else { "plain" };
        block.insert("format".to_owned(), format.into());
    }
    Ok(value)
}

/// v3 → v4: nada muda nos blocos da v3. A versão sobe para um binário que não conhece os blocos
/// externos recusar o conteúdo como mais novo, em vez de lê-lo como inválido.
fn admit_external_blocks(value: Value) -> Result<Value, String> {
    if !value.get("blocks").is_some_and(Value::is_array) {
        return Err("a v3 do conteúdo é um objeto com a lista de blocos em blocks".to_owned());
    }
    Ok(value)
}

/// v4 → v5: nada muda nos blocos da v4. A versão sobe para um binário que não conhece os avisos de
/// hook recusar o conteúdo como mais novo, em vez de lê-lo como inválido.
fn admit_hook_blocks(value: Value) -> Result<Value, String> {
    if !value.get("blocks").is_some_and(Value::is_array) {
        return Err("a v4 do conteúdo é um objeto com a lista de blocos em blocks".to_owned());
    }
    Ok(value)
}

/// v5 → v6: nada muda nos blocos da v5. A versão sobe para um binário que não conhece os avisos de
/// mudança nas settings recusar o conteúdo como mais novo, em vez de lê-lo como inválido.
fn admit_settings_blocks(value: Value) -> Result<Value, String> {
    if !value.get("blocks").is_some_and(Value::is_array) {
        return Err("a v5 do conteúdo é um objeto com a lista de blocos em blocks".to_owned());
    }
    Ok(value)
}

/// v6 → v7: nada muda nos blocos da v6. A versão sobe para um binário que não conhece os eventos
/// do cache do prompt recusar o conteúdo como mais novo, em vez de lê-lo como inválido.
fn admit_cache_blocks(value: Value) -> Result<Value, String> {
    if !value.get("blocks").is_some_and(Value::is_array) {
        return Err("a v6 do conteúdo é um objeto com a lista de blocos em blocks".to_owned());
    }
    Ok(value)
}

/// v7 → v8: a forma não muda; a v8 só passa a aceitar os blocos `machine`.
fn admit_machine_blocks(value: Value) -> Result<Value, String> {
    if !value.get("blocks").is_some_and(Value::is_array) {
        return Err("a v7 do conteúdo é um objeto com a lista de blocos em blocks".to_owned());
    }
    Ok(value)
}

/// v8 → v9: the shape does not change; the v9 only admits the `image` and `attachment` blocks.
fn admit_image_blocks(value: Value) -> Result<Value, String> {
    if !value.get("blocks").is_some_and(Value::is_array) {
        return Err("the v8 content is an object with the list of blocks in blocks".to_owned());
    }
    Ok(value)
}

/// v9 → v10: the shape does not change; the v10 only admits the `comments` blocks.
fn admit_comment_blocks(value: Value) -> Result<Value, String> {
    if !value.get("blocks").is_some_and(Value::is_array) {
        return Err("the v9 content is an object with the list of blocks in blocks".to_owned());
    }
    Ok(value)
}

/// Um item do transcript dentro de um turno.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    pub id: MessageId,
    pub thread_id: ThreadId,
    pub turn_id: TurnId,
    /// A posição da mensagem no turno, a partir de 0.
    pub seq: u32,
    /// Quem fala.
    pub role: Role,
    pub content: Vec<ContentBlock>,
    /// Quando a mensagem foi gravada.
    pub created_at: Timestamp,
}

#[cfg(test)]
#[path = "message_tests.rs"]
mod tests;
