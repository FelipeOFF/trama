// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use std::collections::VecDeque;

use serde_json::json;
use trama_runtime::{
    ElicitationAnswer, ElicitationMode, ElicitationRequest, PermissionAnswer, PermissionKind,
    PermissionOption, PermissionRequest, RequestId,
};

use super::{Keyboard, Reply, confirmation, elicitation, permission};
use crate::keys::Key;

/// As teclas de um roteiro; depois da última, a pergunta deixa de valer.
struct Keys(VecDeque<Key>);

impl Keys {
    fn typed(text: &str) -> Self {
        Self(
            text.chars()
                .map(|character| match character {
                    '\n' => Key::Enter,
                    '\u{8}' => Key::Backspace,
                    '\u{1b}' => Key::Escape,
                    '\u{3}' => Key::Interrupt,
                    character => Key::Char(character),
                })
                .collect(),
        )
    }
}

impl Keyboard for Keys {
    fn key(&mut self) -> Option<Key> {
        self.0.pop_front()
    }
}

fn request() -> PermissionRequest {
    PermissionRequest {
        id: RequestId::Number(1),
        session_id: "sess-1".into(),
        title: "Editar main.rs?".to_owned(),
        description: Some("Troca o nome da função".to_owned()),
        subject: None,
        options: vec![PermissionOption {
            option_id: "allow".to_owned(),
            name: "Permitir".to_owned(),
            kind: PermissionKind::AllowOnce,
        }],
    }
}

fn url() -> ElicitationRequest {
    ElicitationRequest {
        id: RequestId::Number(2),
        session_id: "sess-1".into(),
        tool_call_id: None,
        message: "Entre".to_owned(),
        mode: ElicitationMode::Url {
            elicitation_id: "login-1".to_owned(),
            url: "https://example.com".to_owned(),
        },
    }
}

fn form() -> ElicitationRequest {
    ElicitationRequest {
        mode: ElicitationMode::Form {
            schema: json!({"type": "object", "properties": {"a": {"type": "string"}, "b": {"type": "string"}}}),
        },
        ..url()
    }
}

fn shown(out: Vec<u8>) -> String {
    String::from_utf8(out).unwrap()
}

#[test]
fn the_permission_shows_the_description_and_backspace_on_an_empty_line_shows_nothing() {
    let mut out = Vec::new();

    let reply = permission(&request(), &mut Keys::typed("\u{8}1\n"), &mut out);

    assert_eq!(
        reply,
        Reply::Answer(PermissionAnswer::Selected("allow".to_owned()))
    );
    assert_eq!(
        shown(out),
        "· o agente pede permissão: Editar main.rs?\n  Troca o nome da função\n  1. Permitir\n  \
         escolha (1-1, Esc cancela): 1\n"
    );
}

#[test]
fn a_question_that_stops_being_valid_says_so_and_sends_nothing() {
    let mut out = Vec::new();

    let reply = permission(&request(), &mut Keys::typed("1"), &mut out);

    assert_eq!(reply, Reply::Stopped);
    assert!(
        shown(out).ends_with("escolha (1-1, Esc cancela): 1\n  o pedido não está mais aberto\n")
    );
}

#[test]
fn ctrl_c_interrupts_the_question() {
    let reply = permission(&request(), &mut Keys::typed("\u{3}"), &mut Vec::new());

    assert_eq!(reply, Reply::Interrupted);
}

#[test]
fn a_url_can_be_declined_and_anything_else_is_asked_again() {
    let mut out = Vec::new();

    let reply = elicitation(&url(), &mut Keys::typed("talvez\nn\n"), &mut out);

    assert_eq!(reply, Reply::Answer(ElicitationAnswer::Decline));
    assert!(
        shown(out).contains(
            "talvez\n  aperte Enter para confirmar, n para recusar ou Esc para cancelar\n"
        )
    );
}

#[test]
fn a_url_is_cancelled_with_escape() {
    let reply = elicitation(&url(), &mut Keys::typed("\u{1b}"), &mut Vec::new());

    assert_eq!(reply, Reply::Answer(ElicitationAnswer::Cancel));
}

#[test]
fn a_form_stops_or_is_interrupted_in_the_middle_without_an_answer() {
    let stopped = elicitation(&form(), &mut Keys::typed("x\n"), &mut Vec::new());
    let interrupted = elicitation(&form(), &mut Keys::typed("x\n\u{3}"), &mut Vec::new());
    let skipped = elicitation(&form(), &mut Keys::typed("\n\n"), &mut Vec::new());

    assert_eq!(stopped, Reply::Stopped);
    assert_eq!(interrupted, Reply::Interrupted);
    assert_eq!(
        skipped,
        Reply::Answer(ElicitationAnswer::Accept(Some(serde_json::Map::new())))
    );
}

#[test]
fn a_confirmation_runs_only_with_yes_and_refuses_with_enter_or_no() {
    let mut out = Vec::new();
    for (typed, wanted) in [
        ("s\n", true),
        ("sim\n", true),
        ("\n", false),
        ("n\n", false),
    ] {
        let reply = confirmation("mesclar?", &mut Keys::typed(typed), &mut out);
        assert_eq!(reply, Reply::Answer(wanted), "{typed:?}");
    }
    let reply = confirmation("mesclar?", &mut Keys::typed("talvez\nN\n"), &mut out);
    assert_eq!(reply, Reply::Answer(false));
    let shown = String::from_utf8(out).unwrap();
    assert!(shown.contains("· confirme: mesclar?"), "{shown}");
    assert!(shown.contains("responda s ou n"), "{shown}");
    let reply = confirmation("mesclar?", &mut Keys::typed("\u{1b}"), &mut Vec::new());
    assert_eq!(reply, Reply::Answer(false));
}
