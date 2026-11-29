//! O prompt de um turno e o handoff do transcript que a sessão ainda não viu (G07).

use std::fmt::Write as _;

use trama_core::external;
use trama_core::{ContentBlock, Message, Role, TurnId};

/// O que vai num prompt: o texto da pessoa, os arquivos que ele cita e, num turno da thread, o
/// transcript antes dele.
#[derive(Debug, Clone)]
pub struct Prompt<'a> {
    pub(crate) text: String,
    pub(crate) links: Vec<ResourceLink>,
    pub(crate) turn: Option<(TurnId, &'a [Message])>,
}

/// Um arquivo citado no prompt, que o agente recebe como um bloco `resource_link`, sem o
/// conteúdo, para ler pelas tools dele (R19).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResourceLink {
    /// O nome que o agente mostra, como o caminho relativo ao checkout.
    pub name: String,
    /// O `file://` absoluto do arquivo.
    pub uri: String,
}

impl<'a> Prompt<'a> {
    /// Só o texto, fora de um turno da thread: nada do transcript vai junto.
    pub fn new(text: impl Into<String>) -> Self {
        Prompt {
            text: text.into(),
            links: Vec::new(),
            turn: None,
        }
    }

    /// Os arquivos citados vão como blocos `resource_link`, depois do texto.
    #[must_use]
    pub fn with_links(mut self, links: Vec<ResourceLink>) -> Self {
        self.links = links;
        self
    }

    /// O prompt abre `turn` da thread, depois de `transcript`.
    ///
    /// Antes do texto, o agente recebe a parte do transcript que a sessão ainda não viu: tudo,
    /// numa sessão nova, ou o que veio depois do cursor dela, como os turnos de outro provider.
    #[must_use]
    pub const fn in_turn(mut self, turn: TurnId, transcript: &'a [Message]) -> Self {
        self.turn = Some((turn, transcript));
        self
    }
}

impl From<&str> for Prompt<'_> {
    fn from(text: &str) -> Self {
        Prompt::new(text)
    }
}

impl From<String> for Prompt<'_> {
    fn from(text: String) -> Self {
        Prompt::new(text)
    }
}

const INTRO: &str = "This session continues a Trama thread whose earlier conversation it hasn't \
seen. The transcript below is that conversation, for context only: its assistant messages may \
come from other agents or models.";

/// O handoff das mensagens de `transcript` depois do último turno que a sessão viu, ou `None`
/// quando não há nada que ela não tenha visto.
pub fn handoff(transcript: &[Message], cursor: Option<TurnId>) -> Option<String> {
    let start = cursor
        .and_then(|turn| {
            transcript
                .iter()
                .rposition(|message| message.turn_id == turn)
        })
        .map_or(0, |seen| seen + 1);
    let mut messages = String::new();
    for (continues, text) in transcript[start..].iter().filter_map(render) {
        if !messages.is_empty() {
            messages.push_str(if continues { "\n" } else { "\n\n" });
        }
        messages.push_str(&text);
    }
    if messages.is_empty() {
        return None;
    }
    Some(format!(
        "<trama-thread-history>\n{INTRO}\n\n<transcript>\n{messages}\n</transcript>\n</trama-thread-history>"
    ))
}

/// Uma mensagem do transcript em texto, ou `None` quando nada dela vai para o agente.
///
/// As instruções de sistema e o raciocínio são de outros providers e ficam de fora. Uma mensagem
/// só com resultados de tool não ganha cabeçalho e vem marcada como continuação: ela segue a
/// linha `[tool]` da anterior.
fn render(message: &Message) -> Option<(bool, String)> {
    let role = match message.role {
        Role::System => return None,
        Role::User => "[user]",
        Role::Assistant => "[assistant]",
    };
    let content = external::as_text(&message.content);
    let mut lines = Vec::new();
    let mut only_results = true;
    for block in content.iter() {
        match block {
            ContentBlock::Text { text } => lines.push(text.clone()),
            ContentBlock::Attachment(attachment) => lines.push(attachment.as_inline_text()),
            ContentBlock::Comments(comments) => lines.push(comments.as_model_text()),
            ContentBlock::Image(image) => lines.push(format!("[image {}]", image.asset)),
            ContentBlock::ToolUse { name, input, .. } => {
                lines.push(format!("[tool] {name} {input}"));
            }
            ContentBlock::ToolResult { content, .. } => {
                lines.push(format!("<tool_result>\n{content}\n</tool_result>"));
                continue;
            }
            ContentBlock::Thinking(_)
            | ContentBlock::External(_)
            | ContentBlock::Hook(_)
            | ContentBlock::Settings(_)
            | ContentBlock::Cache(_)
            | ContentBlock::Machine(_) => {
                continue;
            }
        }
        only_results = false;
    }
    if lines.is_empty() {
        return None;
    }
    let mut text = String::new();
    if !only_results {
        let _ = writeln!(text, "{role}");
    }
    text.push_str(&lines.join("\n"));
    Some((only_results, text))
}
