//! As perguntas do Claude Agent e dos servidores MCP à pessoa no terminal (H23, I37): o pedido de
//! permissão com as opções do agente, a elicitation de form campo a campo e a de url, que mostra
//! o link e espera a confirmação. Esc ou Ctrl-D responde `cancelled`.

use std::io::Write;

use trama_runtime::{
    ElicitationAnswer, ElicitationMode, ElicitationRequest, McpElicitationPrompt, PermissionAnswer,
    PermissionRequest, PermissionSubject,
};

use crate::keys::Key;
use trama_runtime::elicitation_form::{self as form, Field, choice};

/// De onde vêm as teclas da pessoa.
pub trait Keyboard {
    /// A próxima tecla, ou `None` quando a pergunta deixou de valer: o agente desistiu dela ou o
    /// turno terminou.
    fn key(&mut self) -> Option<Key>;
}

/// Como a pessoa saiu de uma pergunta.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply<T> {
    /// A resposta que vai ao agente, inclusive a de quem cancelou.
    Answer(T),
    /// A pessoa apertou Ctrl-C: o pedido vai como `cancelled`, e o Ctrl-C segue para o processo.
    Interrupted,
    /// A pergunta deixou de valer antes da resposta.
    Stopped,
}

/// O que a pessoa digitou numa linha.
enum Input {
    Line(String),
    Cancel,
    Interrupt,
    Stop,
}

/// Lê uma linha, mostrando o que a pessoa digita.
fn read_line(keys: &mut impl Keyboard, out: &mut impl Write) -> Input {
    let mut line = String::new();
    loop {
        let input = match keys.key() {
            None => Input::Stop,
            Some(Key::Char(character)) => {
                line.push(character);
                let _ = write!(out, "{character}");
                let _ = out.flush();
                continue;
            }
            Some(Key::Backspace) => {
                if line.pop().is_some() {
                    let _ = write!(out, "\u{8} \u{8}");
                    let _ = out.flush();
                }
                continue;
            }
            Some(Key::Enter) => Input::Line(std::mem::take(&mut line)),
            Some(Key::Escape | Key::End) => Input::Cancel,
            Some(Key::Interrupt) => Input::Interrupt,
        };
        let _ = writeln!(out);
        return input;
    }
}

/// Pergunta até a pessoa dar uma resposta que `parse` aceita, mostrando o motivo de cada recusa.
fn ask<T>(
    keys: &mut impl Keyboard,
    out: &mut impl Write,
    label: &str,
    cancelled: T,
    mut parse: impl FnMut(&str) -> Result<T, String>,
) -> Reply<T> {
    loop {
        let _ = write!(out, "  {label}: ");
        let _ = out.flush();
        match read_line(keys, out) {
            Input::Line(text) => match parse(text.trim()) {
                Ok(answer) => return Reply::Answer(answer),
                Err(reason) => {
                    let _ = writeln!(out, "  {reason}");
                }
            },
            Input::Cancel => {
                let _ = writeln!(out, "  pedido cancelado");
                return Reply::Answer(cancelled);
            }
            Input::Interrupt => return Reply::Interrupted,
            Input::Stop => {
                let _ = writeln!(out, "  o pedido não está mais aberto");
                return Reply::Stopped;
            }
        }
    }
}

/// Mostra o pedido de permissão com as opções do agente e lê a escolha.
pub fn permission(
    request: &PermissionRequest,
    keys: &mut impl Keyboard,
    out: &mut impl Write,
) -> Reply<PermissionAnswer> {
    let _ = writeln!(out, "· o agente pede permissão: {}", request.title);
    if let Some(description) = &request.description {
        let _ = writeln!(out, "  {description}");
    }
    if let Some(PermissionSubject::Command { command, cwd, .. }) = &request.subject {
        let _ = writeln!(out, "  $ {command}  (em {})", cwd.display());
    }
    for (number, option) in (1..).zip(&request.options) {
        let _ = writeln!(out, "  {number}. {}", option.name);
    }
    let count = request.options.len();
    let label = format!("escolha (1-{count}, Esc cancela)");
    ask(keys, out, &label, PermissionAnswer::Dismissed, |text| {
        let index = choice(text, count)?;
        Ok(PermissionAnswer::Selected(
            request.options[index].option_id.clone(),
        ))
    })
}

/// Pergunta se uma tool do Trama pode rodar, como a `merge_checkout` (K11). Só `s` ou `sim`
/// confirma; Enter, `n` e Esc recusam.
pub fn confirmation(question: &str, keys: &mut impl Keyboard, out: &mut impl Write) -> Reply<bool> {
    let _ = writeln!(out, "· confirme: {question}");
    ask(
        keys,
        out,
        "s confirma, Enter ou n recusa",
        false,
        |text| match text.to_lowercase().as_str() {
            "s" | "sim" => Ok(true),
            "" | "n" | "não" | "nao" => Ok(false),
            _ => Err("responda s ou n".to_owned()),
        },
    )
}

/// Mostra a pergunta do agente: o formulário campo a campo, ou o link da página, que espera a
/// confirmação.
pub fn elicitation(
    request: &ElicitationRequest,
    keys: &mut impl Keyboard,
    out: &mut impl Write,
) -> Reply<ElicitationAnswer> {
    question("o agente", &request.message, &request.mode, keys, out)
}

/// Mostra a pergunta de um servidor MCP, como a do agente (I37).
pub fn mcp_elicitation(
    prompt: &McpElicitationPrompt,
    keys: &mut impl Keyboard,
    out: &mut impl Write,
) -> Reply<ElicitationAnswer> {
    let who = format!("o servidor MCP `{}`", prompt.server());
    question(&who, prompt.message(), prompt.mode(), keys, out)
}

/// Mostra a pergunta de `who`: o formulário campo a campo, ou o link da página, que espera a
/// confirmação.
fn question(
    who: &str,
    message: &str,
    mode: &ElicitationMode,
    keys: &mut impl Keyboard,
    out: &mut impl Write,
) -> Reply<ElicitationAnswer> {
    match mode {
        ElicitationMode::Form { schema } => {
            let _ = writeln!(out, "· {who} pergunta: {message}");
            fill(&form::fields(schema), keys, out)
        }
        ElicitationMode::Url { url, .. } => {
            let _ = writeln!(out, "· {who} pede que você abra uma página: {message}");
            let _ = writeln!(out, "  {url}");
            ask(
                keys,
                out,
                "Enter confirma, n recusa, Esc cancela",
                ElicitationAnswer::Cancel,
                |text| match text.to_lowercase().as_str() {
                    "" | "s" | "sim" => Ok(ElicitationAnswer::Accept(None)),
                    "n" | "não" | "nao" => Ok(ElicitationAnswer::Decline),
                    _ => Err(
                        "aperte Enter para confirmar, n para recusar ou Esc para cancelar"
                            .to_owned(),
                    ),
                },
            )
        }
    }
}

/// Pergunta os campos em ordem; cancelar um cancela o formulário.
fn fill(
    fields: &[Field],
    keys: &mut impl Keyboard,
    out: &mut impl Write,
) -> Reply<ElicitationAnswer> {
    let mut answers = serde_json::Map::new();
    for field in fields {
        for line in field.header() {
            let _ = writeln!(out, "  {line}");
        }
        match ask(keys, out, &field.label(), None, |text| {
            field.parse(text).map(Some)
        }) {
            Reply::Answer(Some(Some(value))) => {
                answers.insert(field.name.clone(), value);
            }
            Reply::Answer(Some(None)) => {}
            Reply::Answer(None) => return Reply::Answer(ElicitationAnswer::Cancel),
            Reply::Interrupted => return Reply::Interrupted,
            Reply::Stopped => return Reply::Stopped,
        }
    }
    Reply::Answer(ElicitationAnswer::Accept(Some(answers)))
}

#[cfg(test)]
#[path = "questions_tests.rs"]
mod tests;
