//! O trecho dos comentários do Delta pela citação entregue (L130): o alvo de um comentário é um
//! fragmento de uma inserção do CRDT que nenhuma âncora resolvida do `thread data` alcança, como
//! numa thread real do Claude Agent. O trecho sai do `<quote>` (e do `<context>`) que o Delta
//! entregou ao agente na mensagem da pessoa, que o `show --format full` imprime. Tudo sintético:
//! a forma das âncoras e dos blocos segue a thread real, sem o texto dela.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;

use serde_json::{Value, json};
use trama_core::{AGENT_AUTHOR, CommentGroup, Role, Timestamp};
use trama_db::ImportedAddition;
use trama_runtime::delta_import::formats::{ShowFull, ThreadData};
use trama_runtime::delta_import::{CliOutput, CommentsLeft, convert, export};

use crate::common::delta::{FakeCli, Transcript as Delta, listed, tree};

const T0: i64 = 1_764_000_000_000;

/// Uma âncora de alvo como a do Delta real: um fragmento no `buffer` da thread, numa inserção
/// que nenhuma âncora resolvida alcança, sem `$resolved_offset`.
fn orphan(insertion: u64, offset: u64) -> Value {
    json!({
        "$variant": "Fragment",
        "$value": {
            "buffer_id": {"$variant": "History", "$value": {"$variant": "Main", "$value": "b0"}},
            "fragment_id": {
                "insertion_id": {
                    "delta_id": {"timestamp": insertion, "actor_id": {"$variant": "Uuid", "$value": "f1ad"}},
                    "is_base": false
                },
                "offset": offset
            },
            "bias": {"$variant": "Right"}
        }
    })
}

/// Uma âncora resolvida no `buffer` do conjunto de comentários.
fn text_anchor(offset: usize) -> Value {
    json!({
        "$variant": "Fragment",
        "$value": {
            "buffer_id": {"$variant": "Scratch", "$value": {"$variant": "Field", "$value": "2600"}},
            "fragment_id": {"insertion_id": {"delta_id": {"timestamp": 99}}, "offset": offset},
            "bias": {"$variant": "Left"}
        },
        "$resolved_offset": offset
    })
}

/// O `buffer` do conjunto de comentários e a faixa do texto de cada um.
struct Texts {
    buffer: String,
}

impl Texts {
    fn push(&mut self, text: &str) -> std::ops::Range<usize> {
        let start = self.buffer.len();
        self.buffer.push_str(text);
        start..self.buffer.len()
    }
}

fn comment(
    id: &str,
    insertion: u64,
    text: std::ops::Range<usize>,
    creator: &str,
    at: i64,
) -> Value {
    json!({
        "key": id,
        "value": {
            "id": id,
            "legacy_root": id,
            "target": {"start": orphan(insertion, 6), "end": orphan(insertion + 1, 4)},
            "text": {"start": text_anchor(text.start), "end": text_anchor(text.end)},
            "creator": {"$variant": "Uuid", "$value": creator},
            "target_was_auto_selected": false,
            "meta": null,
            "delivery_policy": {"$variant": "CreatorSelectedDraft"},
            "created_at_ms": at,
            "source_reference": null
        }
    })
}

/// O bloco que o Delta entrega ao agente para cada cadeia, como o `show --format full` imprime.
fn block(context: &str, comment: &str) -> String {
    format!(
        "<comments>\n  <context>{context}</context>\n  <comment from=\"Felipe\">{comment}</comment>\n</comments>"
    )
}

/// A thread e o `show --format full` dela.
///
/// A pessoa pergunta se o main está vazio; o agente responde. Com "Obrigado", a pessoa entrega
/// três comentários: `c1` sobre "vazio" na resposta, e dois com o mesmo texto, `c2` sobre "Sim"
/// e `c3` sobre "main" na pergunta, que o `<context>` (com um corte) distingue do "main" da
/// resposta. O agente responde a `c1` com um `<comment-reply>` que cita "vazio" de novo, e a
/// pessoa entrega `c4` sobre o "vazio" da resposta, depois da citação dentro da resposta ao
/// comentário.
fn thread() -> (Value, Value) {
    let mut delta = Delta::new();
    delta
        .user("O main está vazio?", T0)
        .turn(T0 + 1_000, Some(T0 + 9_000), "ag1")
        .prose("Sim, o main está vazio.")
        .user("Obrigado", T0 + 20_000)
        .turn(T0 + 21_000, Some(T0 + 29_000), "ag1");
    let reply_at = delta.end_anchor();
    delta
        .prose("<comment-reply>\n<quote>vazio</quote>\nPorque nada foi criado.\n</comment-reply>\nMais algo?")
        .user("E o lib?", T0 + 40_000);
    let mut texts = Texts {
        buffer: String::new(),
    };
    let comments = json!([
        comment(
            "c1",
            900,
            texts.push("qual vazio?"),
            "pessoa-1",
            T0 + 15_000
        ),
        comment("c2", 910, texts.push("ok"), "pessoa-1", T0 + 16_000),
        comment("c3", 920, texts.push("ok"), "pessoa-1", T0 + 17_000),
        comment(
            "c1r",
            900,
            texts.push("Porque nada foi criado."),
            "agente-1",
            T0 + 25_000
        ),
        comment("c4", 930, texts.push("e o lib?"), "pessoa-1", T0 + 35_000),
    ]);
    let thanks = delta.segments[2]["key"].clone();
    let lib = delta.segments[4]["key"].clone();
    let mut data = delta.data(&json!({
        "comment_set": {"buffer": texts.buffer, "comments": comments, "in_progress": []},
        "comment_deliveries": [
            {"key": "c1", "value": thanks},
            {"key": "c2", "value": thanks},
            {"key": "c3", "value": thanks},
            {"key": "c4", "value": lib},
        ],
        "agent_comment_replies": [{"key": reply_at, "value": "c1r"}],
        "agent_actors": [{
            "key": {"$variant": "Uuid", "$value": "agente-1"},
            "value": {"model": null, "identity": null}
        }]
    }));
    for segment in data["messages"].as_array_mut().unwrap() {
        if segment["value"]["$variant"] == "User" {
            segment["value"]["$value"]["author_uuid"] =
                json!({"$variant": "Uuid", "$value": "pessoa-1"});
            segment["value"]["$value"]["author_name"] = json!("Felipe");
        }
    }
    let message = |number: u64, text: &str| {
        let start = delta.buffer.find(text).unwrap();
        json!({
            "number": number, "role": "user", "start_byte": start,
            "end_byte": start + text.len(), "created_at_utc": "2026-11-30T12:00:00.000Z"
        })
    };
    let thanks_comments = [
        block("<quote>vazio</quote>", "qual vazio?"),
        block("<quote>Sim</quote>", "ok"),
        block(
            "<omitted-context bytes=\"1\"/> <quote>main</quote> está vazio?",
            "ok",
        ),
    ]
    .join("\n\n");
    let show = json!([{
        "id": "th-c",
        "name": "Comentários",
        "buffer": delta.buffer,
        "transcript_sections": [],
        "messages": [message(1, "O main está vazio?"), message(3, "Obrigado"), message(5, "E o lib?")],
        "generated_title": null,
        "summary": null,
        "comments": [
            {"message": 3, "comments": thanks_comments},
            {"message": 5, "comments": block("<quote>vazio</quote>", "e o lib?")},
        ],
        "participant_names": ["Felipe"]
    }]);
    (data, show)
}

fn shown(show: &Value) -> ShowFull {
    serde_json::from_value(show[0].clone()).unwrap()
}

/// Os grupos de comentários da conversão, pela chave, com a mensagem que entregou, o segmento
/// comentado e o papel dele.
fn groups(
    additions: &[ImportedAddition],
) -> BTreeMap<String, (String, String, Role, CommentGroup)> {
    additions
        .iter()
        .filter_map(|addition| match addition {
            ImportedAddition::Comments {
                key,
                segment,
                target,
                target_role,
                group,
                ..
            } => Some((
                key.clone(),
                (segment.clone(), target.clone(), *target_role, group.clone()),
            )),
            _ => None,
        })
        .collect()
}

#[test]
fn a_target_without_a_resolved_anchor_takes_the_quote_delivered_with_the_comment() {
    let (data, show) = thread();
    let data = ThreadData::from_value(data)
        .unwrap()
        .with_show(&shown(&show));

    let converted = convert::thread(&data, Timestamp::from_millis(1), &BTreeMap::new());

    assert_eq!(converted.comments_left, CommentsLeft::default());
    let question = converted.turns[0].segments[0].key.clone();
    let answer = converted.turns[0].segments[2].key.clone();
    let thanks = converted.turns[1].segments[0].key.clone();
    let lib = converted.turns[2].segments[0].key.clone();
    let groups = groups(&converted.additions);
    let place = |key: &str| {
        let (delivered, target, role, group) = &groups[key];
        (
            delivered.clone(),
            target.clone(),
            *role,
            group.quote.clone(),
            group.offset,
        )
    };
    assert_eq!(
        place("comment:c1"),
        (
            thanks.clone(),
            answer.clone(),
            Role::Assistant,
            "vazio".to_owned(),
            "Sim, o main está ".len()
        )
    );
    assert_eq!(
        place("comment:c2"),
        (
            thanks.clone(),
            answer.clone(),
            Role::Assistant,
            "Sim".to_owned(),
            0
        )
    );
    assert_eq!(
        place("comment:c3"),
        (thanks, question, Role::User, "main".to_owned(), "O ".len())
    );
    assert_eq!(
        place("comment:c4"),
        (
            lib,
            answer,
            Role::Assistant,
            "vazio".to_owned(),
            "Sim, o main está ".len()
        )
    );
    let chain: Vec<(String, String)> = groups["comment:c1"]
        .3
        .comments
        .iter()
        .map(|entry| (entry.from.clone(), entry.text.clone()))
        .collect();
    assert_eq!(
        chain,
        [
            ("Felipe".to_owned(), "qual vazio?".to_owned()),
            (
                AGENT_AUTHOR.to_owned(),
                "Porque nada foi criado.".to_owned()
            ),
        ]
    );
}

/// Os textos entregues em que `c4` não tem a citação: sem bloco, blocos incompletos, um bloco
/// de outro comentário e uma citação que atravessa duas mensagens.
const WITHOUT_QUOTE: [&str; 3] = [
    "Pessoa: revise isto",
    concat!(
        "<comments><comment from=\"x\">e o lib?</comment></comments>",
        "<comments><context><quote>vazio</quote></comments>",
        "<comments><context>vazio</context><comment from=\"x\">e o lib?</comment></comments>",
        "<comments><context><quote>vazio</context><comment from=\"x\">e o lib?</comment></comments>",
        "<comments><context><quote>lib</quote></context><comment from=\"x\">outro</comment>",
        "<comment from=\"y\">sem fecho</comments>",
        "<comments><context><quote>lib</quote></context><comment from=\"y\"</comments>",
        "<comments><context><quote>vazio</quote></context>",
    ),
    "<comments>\n  <context><quote>vazio?\n\n\nSim</quote></context>\n  <comment from=\"Felipe\">e o lib?</comment>\n</comments>",
];

#[test]
fn without_the_delivered_quote_in_one_imported_text_the_comment_stays_out_as_unresolved() {
    for delivered in WITHOUT_QUOTE {
        let (data, mut show) = thread();
        show[0]["comments"][1]["comments"] = json!(delivered);
        let data = ThreadData::from_value(data)
            .unwrap()
            .with_show(&shown(&show));

        let converted = convert::thread(&data, Timestamp::from_millis(1), &BTreeMap::new());

        assert_eq!(
            converted.comments_left,
            CommentsLeft {
                unresolved: 1,
                ..CommentsLeft::default()
            },
            "{delivered}"
        );
        assert!(!groups(&converted.additions).contains_key("comment:c4"));
    }
}

#[test]
fn a_passage_inside_the_agents_reply_to_another_comment_stays_out_with_its_reason() {
    let (mut data, mut show) = thread();
    let mut texts = data["comment_set"]["buffer"].as_str().unwrap().to_owned();
    let start = texts.len();
    texts.push_str("por quê?");
    data["comment_set"]["buffer"] = json!(texts);
    data["comment_set"]["comments"]
        .as_array_mut()
        .unwrap()
        .push(comment(
            "c5",
            940,
            start..texts.len(),
            "pessoa-1",
            T0 + 36_000,
        ));
    let lib = data["comment_deliveries"][3]["value"].clone();
    data["comment_deliveries"]
        .as_array_mut()
        .unwrap()
        .push(json!({"key": "c5", "value": lib}));
    let delivered = show[0]["comments"][1]["comments"]
        .as_str()
        .unwrap()
        .to_owned();
    show[0]["comments"][1]["comments"] = json!(format!(
        "{delivered}\n\n{}",
        block("<quote>nada foi criado</quote>", "por quê?")
    ));
    let data = ThreadData::from_value(data)
        .unwrap()
        .with_show(&shown(&show));

    let converted = convert::thread(&data, Timestamp::from_millis(1), &BTreeMap::new());

    assert_eq!(
        converted.comments_left,
        CommentsLeft {
            in_reply: 1,
            ..CommentsLeft::default()
        }
    );
    assert_eq!(
        converted.comments_left.describe(),
        ["1 comentário(s) sobre a resposta do agente a outro comentário"]
    );
    assert_eq!(converted.comments_left.json()["in_reply"], 1);
    assert_eq!(groups(&converted.additions).len(), 4);
}

#[test]
fn the_export_reads_the_delivered_quotes_from_the_show() {
    let (data, show) = thread();
    let ok = |value: Value| CliOutput::Success(value.to_string());
    let cli = FakeCli::new(BTreeMap::from([
        (
            "thread list --json".to_owned(),
            ok(json!([listed("th-c", "Comentários", false)])),
        ),
        ("thread data th-c --json".to_owned(), ok(data)),
        ("thread show th-c --format full".to_owned(), ok(show)),
        ("thread tree th-c --json".to_owned(), ok(tree("th-c", &[]))),
    ]));

    let exported = export(&cli).unwrap();

    let content = exported.threads[0].content.as_ref().unwrap();
    let converted = convert::thread(&content.data, Timestamp::from_millis(1), &BTreeMap::new());
    assert_eq!(converted.comments_left, CommentsLeft::default());
    assert_eq!(groups(&converted.additions).len(), 4);
}
