// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use trama_core::external::{
    ExternalContent, ExternalEvent, MessageKind, Notice, NoticeSeverity, Patch, ToolCallPatch,
};

use super::{External, Shown};

fn text(text: &str) -> ExternalContent {
    ExternalContent::Text {
        text: text.to_owned(),
    }
}

fn chunk(kind: MessageKind, message: &str, piece: &str) -> ExternalEvent {
    ExternalEvent::MessageChunk {
        kind,
        message_id: message.to_owned(),
        content: text(piece),
    }
}

fn whole(kind: MessageKind, message: &str, content: Vec<ExternalContent>) -> ExternalEvent {
    ExternalEvent::Message {
        kind,
        message_id: message.to_owned(),
        content,
    }
}

fn shown_text(text: &str, separate: bool) -> Shown {
    Shown::Text {
        text: text.to_owned(),
        separate,
    }
}

#[test]
fn agent_messages_show_their_text_once_and_each_new_message_is_separated() {
    let mut external = External::new();

    let shown = [
        chunk(MessageKind::Agent, "msg-1", "Olá"),
        chunk(MessageKind::Agent, "msg-1", ", mundo"),
        whole(MessageKind::Agent, "msg-1", vec![text("Olá, mundo")]),
        whole(MessageKind::Agent, "msg-2", vec![text("Pronto"), text(".")]),
        chunk(MessageKind::User, "pessoa-1", "Oi"),
        whole(
            MessageKind::Agent,
            "msg-3",
            vec![ExternalContent::Audio {
                mime_type: "audio/wav".to_owned(),
                data: String::new(),
            }],
        ),
    ]
    .map(|event| external.show(&event));

    assert_eq!(
        shown,
        [
            Some(shown_text("Olá", false)),
            Some(shown_text(", mundo", false)),
            None,
            Some(shown_text("Pronto.", true)),
            None,
            None,
        ]
    );
}

#[test]
fn whole_messages_complete_or_replace_the_text_already_shown() {
    let mut external = External::new();
    let shown = [
        chunk(MessageKind::Agent, "msg-1", "Olá"),
        whole(MessageKind::Agent, "msg-1", vec![text("Olá, mundo")]),
        whole(MessageKind::Agent, "msg-1", vec![text("Olá, mundo")]),
        whole(MessageKind::Agent, "msg-1", vec![text("Corrigido")]),
        chunk(MessageKind::Agent, "msg-1", "."),
        whole(MessageKind::Agent, "msg-1", vec![text("Corrigido.")]),
        whole(MessageKind::Agent, "msg-1", vec![]),
        whole(MessageKind::Agent, "msg-1", vec![text("Novo")]),
    ]
    .map(|event| external.show(&event));
    assert_eq!(
        shown,
        [
            Some(shown_text("Olá", false)),
            Some(shown_text(", mundo", false)),
            None,
            Some(shown_text("Corrigido", true)),
            Some(shown_text(".", false)),
            None,
            None,
            Some(shown_text("Novo", true)),
        ]
    );
}

#[test]
fn a_thought_is_announced_once_per_message() {
    let mut external = External::new();

    let shown = [
        chunk(MessageKind::Thought, "pensa-1", "Hmm"),
        chunk(MessageKind::Thought, "pensa-1", "…"),
        whole(MessageKind::Thought, "pensa-2", vec![text("Outro")]),
    ]
    .map(|event| external.show(&event));

    let note = Some(Shown::Note("pensando…".to_owned()));
    assert_eq!(shown, [note.clone(), None, note]);
}

#[test]
fn a_tool_call_is_announced_by_its_title_the_first_time_it_has_one() {
    let mut external = External::new();
    let untitled = ToolCallPatch::new("call-1");
    let titled = ToolCallPatch {
        title: Patch::Set("Ler main.rs".to_owned()),
        ..ToolCallPatch::new("call-1")
    };

    let shown = [untitled, titled.clone(), titled].map(|patch| {
        let event = ExternalEvent::ToolCall(patch);
        external.show(&event)
    });

    assert_eq!(
        shown,
        [None, Some(Shown::Note("Ler main.rs".to_owned())), None]
    );
}

#[test]
fn notices_show_the_title_and_the_description() {
    let mut external = External::new();
    let notice = |description: Option<&str>| {
        ExternalEvent::Notice(Notice {
            severity: NoticeSeverity::Warning,
            title: "Limite perto".to_owned(),
            description: description.map(str::to_owned),
        })
    };

    let shown = [
        notice(Some("faltam 10%")),
        notice(None),
        ExternalEvent::Title(None),
    ]
    .map(|event| external.show(&event));

    assert_eq!(
        shown,
        [
            Some(Shown::Note("Limite perto: faltam 10%".to_owned())),
            Some(Shown::Note("Limite perto".to_owned())),
            None,
        ]
    );
}
