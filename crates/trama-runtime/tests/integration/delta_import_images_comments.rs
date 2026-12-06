//! As imagens e os comentários das threads do Delta (#193): a referência `![…](delta-img://…)` na
//! mensagem da pessoa vira o anexo de imagem com os bytes da cópia do banco, e os comentários do
//! `comment_set` entram na mensagem da pessoa que os entregou, presos à mensagem e ao trecho
//! comentados, com o autor e o horário. Rodar de novo não duplica, e uma thread importada antes
//! deles os recebe depois. Tudo sobre o Delta falso de `common::delta`, com um PNG sintético.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;

use serde_json::{Value, json};
use trama_core::{AGENT_AUTHOR, ContentBlock, Role, Timestamp};
use trama_db::ImportedAddition;
use trama_runtime::CancellationToken;
use trama_runtime::delta_import::formats::ThreadData;
use trama_runtime::delta_import::{
    CliOutput, CommentsLeft, Export, ImagesLeft, ImportReport, ImportStatus, Target, convert,
    export, import,
};

use crate::common::delta::{FakeCli, Transcript as Delta, listed, show_full, tree};
use crate::common::{Env, TestServer};

const T0: i64 = 1_764_000_000_000;
/// Um PNG sintético: a assinatura e alguns bytes.
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDRsintetico";
const OID: &str = "0a1b2c";

/// A thread `th-img`: a pessoa manda uma imagem, o agente responde, e a pessoa entrega um
/// comentário sobre a resposta com a mensagem seguinte.
fn thread_with_image() -> Delta {
    let mut delta = Delta::new();
    delta
        .user("Veja ![tela](delta-img://1) e diga", T0)
        .turn(T0 + 1_000, Some(T0 + 9_000), "ag1")
        .prose("O main está vazio.")
        .user("Obrigado", T0 + 20_000);
    delta
}

/// Uma âncora sem `$resolved_offset`, como o alvo de um comentário: o fragmento da âncora
/// `base`, `by` bytes adiante na mesma inserção.
fn unresolved(base: &Value, by: u64) -> Value {
    let mut anchor = base.clone();
    let object = anchor.as_object_mut().unwrap();
    object.remove("$resolved_offset");
    let offset = &mut object["$value"]["fragment_id"]["offset"];
    *offset = json!(offset.as_u64().unwrap() + by);
    anchor
}

/// Uma âncora resolvida no `buffer` do conjunto de comentários.
fn comment_anchor(offset: usize) -> Value {
    json!({
        "$variant": "Fragment",
        "$value": {
            "buffer_id": {"$variant": "Comments"},
            "fragment_id": {"insertion_id": {"delta_id": {"timestamp": 99}}, "offset": offset},
            "bias": {"$variant": "Left"}
        },
        "$resolved_offset": offset
    })
}

fn comment(
    id: &str,
    target: &Value,
    text: std::ops::Range<usize>,
    creator: &str,
    at: i64,
) -> Value {
    json!({
        "key": id,
        "value": {
            "id": id,
            "legacy_root": id,
            "target": target,
            "text": {"start": comment_anchor(text.start), "end": comment_anchor(text.end)},
            "creator": {"$variant": "Uuid", "$value": creator},
            "target_was_auto_selected": false,
            "meta": null,
            "delivery_policy": {"$variant": "WithNextMessage"},
            "created_at_ms": at,
            "source_reference": null
        }
    })
}

/// O `data` da thread, com a imagem e, quando `comments`, os comentários: `c1` da pessoa sobre
/// "vazio" na resposta, entregue com "Obrigado", `c2`, a resposta do agente, e `c3`, sobre um
/// arquivo, que fica de fora.
fn data(delta: &Delta, comments: bool) -> Value {
    let mut extra = json!({
        "harness_selection": "Delta",
        "model": {"provider": "zed.dev", "model": "gpt-5.6-sol"},
        "image_blobs": [
            {"key": "delta-img://1", "value": {"oid": OID}},
            {"key": "delta-img://sem-bytes", "value": "ffff"}
        ]
    });
    if comments {
        // The answer's turn anchor sits right before "\n\nO main está vazio.".
        let turn = &delta.segments[1]["key"];
        let turn_at = turn["$resolved_offset"].as_u64().unwrap();
        let vazio = delta.buffer.find("vazio").unwrap() as u64;
        let target = json!({
            "start": unresolved(turn, vazio - turn_at),
            "end": unresolved(turn, vazio - turn_at + 5),
        });
        let file = json!({
            "start": {"$variant": "Diff", "$value": {"key": {"path": "src/main.rs"}}, "$resolved_offset": 1},
            "end": {"$variant": "Diff", "$value": {"key": {"path": "src/main.rs"}}, "$resolved_offset": 3},
        });
        let thanks = delta.segments[2]["key"].clone();
        extra["comment_set"] = json!({
            "buffer": "qual vazio?a de login",
            "comments": [
                comment("c1", &target, 0..11, "pessoa-1", T0 + 15_000),
                comment("c2", &target, 11..21, "agente-1", T0 + 25_000),
                comment("c3", &file, 0..4, "pessoa-1", T0 + 16_000),
            ],
            "in_progress": []
        });
        extra["comment_deliveries"] = json!([
            {"key": "c1", "value": thanks},
            {"key": "c3", "value": thanks},
        ]);
        extra["agent_comment_replies"] = json!([
            {"key": delta.segments[2]["key"], "value": "c2"}
        ]);
        extra["agent_actors"] = json!([{
            "key": {"$variant": "Uuid", "$value": "agente-1"},
            "value": {"model": null, "identity": null}
        }]);
    }
    let mut data = delta.data(&extra);
    for segment in data["messages"].as_array_mut().unwrap() {
        if segment["value"]["$variant"] == "User" {
            segment["value"]["$value"]["author_uuid"] =
                json!({"$variant": "Uuid", "$value": "pessoa-1"});
            segment["value"]["$value"]["author_name"] = json!("Felipe");
        }
    }
    data
}

fn blobs() -> BTreeMap<String, Vec<u8>> {
    BTreeMap::from([(OID.to_owned(), PNG.to_vec())])
}

#[test]
fn the_image_and_the_comments_join_the_messages_of_their_segments() {
    let delta = thread_with_image();
    let data = ThreadData::from_value(data(&delta, true)).unwrap();

    let converted = convert::thread(&data, Timestamp::from_millis(1), &blobs());

    assert_eq!(
        (converted.images_left.clone(), converted.comments_left),
        (
            ImagesLeft {
                missing: 1,
                ..ImagesLeft::default()
            },
            CommentsLeft {
                file: 1,
                ..CommentsLeft::default()
            }
        )
    );
    let person = converted.turns[0].segments[0].key.clone();
    let answer = converted.turns[0].segments[2].key.clone();
    let thanks = converted.turns[1].segments[0].key.clone();
    assert!(answer.ends_with("#text"), "{answer}");
    let [
        ImportedAddition::Image {
            segment,
            reference,
            image,
            ..
        },
        ImportedAddition::Comments {
            key,
            segment: delivered_by,
            target,
            target_role,
            group,
            comments,
        },
    ] = converted.additions.as_slice()
    else {
        panic!("{:?}", converted.additions);
    };
    assert_eq!(segment, &person);
    assert_eq!(reference, "![tela](delta-img://1)");
    assert_eq!(image.media_type, "image/png");
    assert_eq!(
        std::path::Path::new(&image.asset).extension(),
        Some(std::ffi::OsStr::new("png"))
    );
    assert_eq!(converted.assets, [(image.clone(), PNG.to_vec())]);
    assert_eq!(key, "comment:c1");
    assert_eq!(
        (delivered_by, target, *target_role),
        (&thanks, &answer, Role::Assistant)
    );
    assert_eq!(*comments, 2);
    assert_eq!(group.quote, "vazio");
    assert_eq!(group.offset, "O main está ".len());
    assert_eq!(group.before, "O main está ");
    assert_eq!(group.after, ".");
    let chain: Vec<(&str, &str, Option<Timestamp>)> = group
        .comments
        .iter()
        .map(|entry| (entry.from.as_str(), entry.text.as_str(), entry.created_at))
        .collect();
    assert_eq!(
        chain,
        [
            (
                "Felipe",
                "qual vazio?",
                Some(Timestamp::from_millis(T0 + 15_000))
            ),
            (
                AGENT_AUTHOR,
                "a de login",
                Some(Timestamp::from_millis(T0 + 25_000))
            ),
        ]
    );
}

#[test]
fn an_image_without_bytes_a_reference_or_a_known_type_stays_out_with_its_reason() {
    let mut delta = Delta::new();
    delta.user("Sem imagem no texto", T0);
    let data = ThreadData::from_value(data(&delta, false)).unwrap();
    let not_an_image = BTreeMap::from([(OID.to_owned(), b"texto".to_vec())]);

    let unreferenced = convert::thread(&data, Timestamp::from_millis(1), &blobs());
    let unknown_type = convert::thread(
        &ThreadData::from_value(self::data(&thread_with_image(), false)).unwrap(),
        Timestamp::from_millis(1),
        &not_an_image,
    );

    assert_eq!(
        unreferenced.images_left,
        ImagesLeft {
            missing: 1,
            unreferenced: 1,
            ..ImagesLeft::default()
        }
    );
    assert!(unreferenced.additions.is_empty());
    assert_eq!(
        unknown_type.images_left,
        ImagesLeft {
            missing: 1,
            unsupported: 1,
            ..ImagesLeft::default()
        }
    );
    assert!(unknown_type.assets.is_empty());
}

#[test]
fn an_image_cited_outside_the_persons_message_says_in_which_variant() {
    let mut in_prose = Delta::new();
    in_prose
        .user("Veja", T0)
        .turn(T0 + 1_000, Some(T0 + 9_000), "ag1")
        .prose("Aqui está ![tela](delta-img://1)");
    let mut in_agent_message = Delta::new();
    in_agent_message
        .user("Veja", T0)
        .unsupported("AgentMessage", "o subagente mandou ![tela](delta-img://1)");

    let left = |delta: &Delta| {
        let data = ThreadData::from_value(data(delta, false)).unwrap();
        convert::thread(&data, Timestamp::from_millis(1), &blobs()).images_left
    };

    let outside = |variant: &str| ImagesLeft {
        missing: 1,
        outside: BTreeMap::from([(variant.to_owned(), 1)]),
        ..ImagesLeft::default()
    };
    assert_eq!(left(&in_prose), outside("AssistantTurn"));
    assert_eq!(left(&in_agent_message), outside("AgentMessage"));
    let mut repeated = Delta::new();
    repeated
        .user("Veja ![tela](delta-img://1)", T0)
        .turn(T0 + 1_000, Some(T0 + 9_000), "ag1")
        .prose("Aqui está ![tela](delta-img://1)")
        .unsupported("AgentMessage", "o subagente mandou ![tela](delta-img://1)");
    assert_eq!(
        left(&repeated).outside,
        BTreeMap::from([
            ("AgentMessage".to_owned(), 1),
            ("AssistantTurn".to_owned(), 1)
        ])
    );
    let mut plain = Delta::new();
    plain.user("URL delta-img://1 e imagem ![outra](delta-img://10)", T0);
    assert_eq!(left(&plain).unreferenced, 1);
    assert!(left(&plain).outside.is_empty());
    let both = {
        let mut both = left(&in_prose);
        both.add(&left(&in_agent_message));
        both
    };
    assert_eq!(both.total(), 4);
    assert_eq!(
        both.describe(),
        [
            "2 imagem(ns) sem os bytes na cópia do banco",
            "1 imagem(ns) citada(s) fora de uma mensagem da pessoa, num segmento AgentMessage",
            "1 imagem(ns) citada(s) fora de uma mensagem da pessoa, num segmento AssistantTurn",
        ]
    );
    assert_eq!(
        both.json(),
        json!({
            "total": 4,
            "missing": 2,
            "unsupported": 0,
            "outside_user_message": {"AgentMessage": 1, "AssistantTurn": 1},
            "unreferenced": 0,
            "unwritten": 0,
        })
    );
}

#[test]
fn repeated_image_references_each_belong_to_the_message_that_contains_them() {
    let mut delta = Delta::new();
    delta
        .user("![x](delta-img://1) ![x](delta-img://1)", T0)
        .user("![x](delta-img://1)", T0 + 1_000);
    let data = ThreadData::from_value(data(&delta, false)).unwrap();

    let converted = convert::thread(&data, Timestamp::from_millis(1), &blobs());

    assert_eq!(converted.additions.len(), 3);
    assert_eq!(converted.assets.len(), 1);
    assert_eq!(converted.images_left.missing, 1);
    assert_ne!(converted.additions[0].key(), converted.additions[1].key());
    assert_ne!(converted.additions[1].key(), converted.additions[2].key());
}

#[test]
fn the_comment_offset_skips_reply_markup_and_never_targets_the_markup_itself() {
    let mut delta = Delta::new();
    delta
        .user("Veja", T0)
        .turn(T0 + 1_000, Some(T0 + 9_000), "ag1")
        .prose("<comment-reply>Resposta guardada</comment-reply>\nO main está vazio.")
        .user("Obrigado", T0 + 20_000);
    let mut value = data(&delta, true);
    let turn = &delta.segments[1]["key"];
    let start = delta.buffer.find("Resposta guardada").unwrap() as u64
        - turn["$resolved_offset"].as_u64().unwrap();
    let target = json!({
        "start": unresolved(turn, start),
        "end": unresolved(turn, start + 8),
    });
    value["comment_set"]["comments"]
        .as_array_mut()
        .unwrap()
        .push(comment("c4", &target, 0..4, "pessoa-1", T0 + 15_000));
    value["comment_deliveries"]
        .as_array_mut()
        .unwrap()
        .push(json!({
            "key": "c4", "value": delta.segments[2]["key"],
        }));

    let converted = convert::turns(
        &ThreadData::from_value(value).unwrap(),
        Timestamp::from_millis(1),
    );

    assert_eq!(
        converted.comments_left,
        CommentsLeft {
            file: 1,
            in_reply: 1,
            ..CommentsLeft::default()
        }
    );
    let [ImportedAddition::Comments { group, .. }] = converted.additions.as_slice() else {
        panic!("{:?}", converted.additions);
    };
    assert_eq!(group.offset, "O main está ".len());
    assert_eq!(group.quote, "vazio");
}

#[test]
fn a_comment_never_delivered_or_without_a_resolvable_target_stays_out() {
    let delta = thread_with_image();
    let mut value = data(&delta, true);
    value["comment_deliveries"] = json!([]);
    value["comment_set"]["comments"]
        .as_array_mut()
        .unwrap()
        .push(json!({"key": "sem-valor"}));
    let mut lost = value["comment_set"]["comments"][0].clone();
    lost["value"]["id"] = json!("c4");
    lost["value"]["target"]["start"]["$value"]["fragment_id"]["insertion_id"] = json!("outra");
    value["comment_set"]["comments"]
        .as_array_mut()
        .unwrap()
        .push(lost);

    let converted = convert::thread(
        &ThreadData::from_value(value).unwrap(),
        Timestamp::from_millis(1),
        &blobs(),
    );

    assert_eq!(
        converted.comments_left,
        CommentsLeft {
            file: 1,
            unresolved: 0,
            in_reply: 0,
            undelivered: 3,
            unreadable: 1,
        }
    );
    assert_eq!(converted.additions.len(), 1);
}

fn responses(main: &Value) -> BTreeMap<String, CliOutput> {
    let ok = |value: Value| CliOutput::Success(value.to_string());
    BTreeMap::from([
        (
            "thread list --json".to_owned(),
            ok(json!([listed("th-img", "Imagem", false)])),
        ),
        ("thread data th-img --json".to_owned(), ok(main.clone())),
        (
            "thread show th-img --format full".to_owned(),
            ok(show_full("th-img", "Imagem", 3, 1)),
        ),
        (
            "thread tree th-img --json".to_owned(),
            ok(tree("th-img", &[])),
        ),
    ])
}

async fn imported(env: &Env, main: &Value, blobs: BTreeMap<String, Vec<u8>>) -> ImportReport {
    let cli = FakeCli::new(responses(main));
    let mut exported: Export = export(&cli).unwrap();
    exported.blobs = blobs;
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let target = Target {
        checkout: opened.opened.checkout.id,
        primary: None,
    };
    import(&env.runtime, &exported, target, &CancellationToken::new())
        .await
        .unwrap()
}

/// O transcript da thread importada: a imagem e os comentários nos lugares certos.
async fn assert_in_place(env: &Env, thread: trama_core::ThreadId) {
    let transcript = env.runtime.transcript(thread).await.unwrap();
    let first = &transcript.turns[0].messages;
    let ContentBlock::Image(image) = &first[0].content[1] else {
        panic!("{:?}", first[0].content);
    };
    assert_eq!(env.runtime.image(thread, &image.asset).await.unwrap(), PNG);
    assert_eq!(
        first[0].content[0],
        ContentBlock::Text {
            text: "Veja ".to_owned()
        }
    );
    let answer = first[1].id;
    let thanks = &transcript.turns[1].messages[0];
    let Some(ContentBlock::Comments(comments)) = thanks.content.last() else {
        panic!("{:?}", thanks.content);
    };
    assert_eq!(comments.groups.len(), 1);
    assert_eq!(comments.groups[0].message, answer);
    assert_eq!(comments.groups[0].comments.len(), 2);
    let threads = env.runtime.comment_threads(thread).await.unwrap();
    assert_eq!(threads.len(), 1);
    assert_eq!(threads[0].delivered_in, thanks.id);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_import_brings_the_images_and_the_comments_once() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let main = data(&thread_with_image(), true);

    let report = imported(&env, &main, blobs()).await;

    let ImportStatus::Imported(created) = &report.entries[0].status else {
        panic!("{report:?}");
    };
    assert_eq!((created.images, created.comments), (1, 2));
    assert_in_place(&env, created.thread).await;
    let lines = report.json_lines();
    assert_eq!(
        (lines[0]["images"].clone(), lines[0]["comments"].clone()),
        (json!(1), json!(2))
    );
    assert_eq!(lines[0]["left_out"]["images"]["total"], 1);
    assert_eq!(lines[0]["left_out"]["images"]["missing"], 1);
    assert_eq!(
        lines[0]["left_out"]["comments"],
        json!({"total": 1, "file": 1, "unresolved": 0, "in_reply": 0, "undelivered": 0, "unreadable": 0})
    );
    let totals = &lines[1]["totals"];
    assert_eq!(
        (totals["images"].clone(), totals["comments"].clone()),
        (json!(1), json!(2))
    );
    assert_eq!(totals["left_out"]["images"]["missing"], 1);
    assert_eq!(lines[1]["images_error"], Value::Null);
    let before = env.runtime.transcript(created.thread).await.unwrap();

    let again = imported(&env, &main, blobs()).await;

    assert_eq!(
        again.entries[0].status,
        ImportStatus::Unchanged(created.thread)
    );
    assert_eq!(
        env.runtime.transcript(created.thread).await.unwrap(),
        before
    );
    assert_eq!(again.totals().images, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thread_imported_before_receives_only_its_images_and_comments() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let first = imported(&env, &data(&thread_with_image(), false), BTreeMap::new()).await;
    let ImportStatus::Imported(created) = &first.entries[0].status else {
        panic!("{first:?}");
    };
    assert_eq!(first.entries[0].left_out.images.missing, 2);

    let report = imported(&env, &data(&thread_with_image(), true), blobs()).await;

    let ImportStatus::Updated(updated) = &report.entries[0].status else {
        panic!("{report:?}");
    };
    assert_eq!(
        (
            updated.thread,
            updated.turns,
            updated.segments,
            updated.images,
            updated.comments
        ),
        (created.thread, 0, 0, 1, 2)
    );
    assert_in_place(&env, created.thread).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_later_reply_extends_the_delivered_group_without_importing_a_pending_comment() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let mut delta = thread_with_image();
    let mut first = data(&delta, true);
    first["comment_set"]["comments"]
        .as_array_mut()
        .unwrap()
        .remove(1);
    first["agent_comment_replies"] = json!([]);
    let report = imported(&env, &first, blobs()).await;
    let thread = report.entries[0].status.thread().unwrap();
    assert_eq!(report.totals().comments, 1);

    delta
        .turn(T0 + 24_000, Some(T0 + 27_000), "ag1")
        .prose("Claro.\n<comment-reply>a de login</comment-reply>\nFim.");
    let mut grown = data(&delta, true);
    let target = grown["comment_set"]["comments"][0]["value"]["target"].clone();
    grown["comment_set"]["comments"]
        .as_array_mut()
        .unwrap()
        .push(comment("c4", &target, 0..4, "pessoa-1", T0 + 28_000));

    let report = imported(&env, &grown, blobs()).await;

    assert_eq!(report.totals().comments, 1);
    assert_eq!(
        report.totals().comments_left,
        CommentsLeft {
            file: 1,
            undelivered: 1,
            ..CommentsLeft::default()
        }
    );
    assert_in_place(&env, thread).await;
    let transcript = env.runtime.transcript(thread).await.unwrap();
    let content = serde_json::to_string(&transcript.turns[1].messages[1].content).unwrap();
    assert!(content.contains("Claro.") && content.contains("Fim."));
    assert!(!content.contains("comment-reply") && !content.contains("a de login"));
    assert_eq!(
        imported(&env, &grown, blobs()).await.entries[0].status,
        ImportStatus::Unchanged(thread)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn comments_can_be_delivered_in_a_message_without_text() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let mut delta = Delta::new();
    delta
        .user("Veja", T0)
        .turn(T0 + 1_000, Some(T0 + 9_000), "ag1")
        .prose("O main está vazio.")
        .user("", T0 + 20_000);

    let report = imported(&env, &data(&delta, true), blobs()).await;

    assert_eq!(report.totals().comments, 2);
    let thread = report.entries[0].status.thread().unwrap();
    let transcript = env.runtime.transcript(thread).await.unwrap();
    let delivery = &transcript.turns[1].messages[0];
    assert_eq!(delivery.role, Role::User);
    assert!(matches!(
        delivery.content.last(),
        Some(ContentBlock::Comments(_))
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_image_that_fails_to_write_is_reported_and_imported_on_retry() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let main = data(&thread_with_image(), true);
    let first = imported(&env, &main, BTreeMap::new()).await;
    let thread = first.entries[0].status.thread().unwrap();
    let folder = env.runtime.instance().thread_files(thread);
    std::fs::create_dir_all(&folder).unwrap();
    let assets = folder.join("assets");
    std::fs::write(&assets, "um arquivo ocupa a pasta").unwrap();

    let failed = imported(&env, &main, blobs()).await;

    assert_eq!(failed.entries[0].status, ImportStatus::Unchanged(thread));
    assert_eq!(
        failed.totals().images_left,
        ImagesLeft {
            missing: 1,
            unwritten: 1,
            ..ImagesLeft::default()
        }
    );
    assert!(
        failed.entries[0]
            .left_out
            .describe()
            .contains("1 imagem(ns) que o Trama não gravou"),
        "{}",
        failed.entries[0].left_out.describe()
    );
    assert!(
        failed
            .images_error
            .unwrap()
            .contains("não foi possível gravar a imagem")
    );
    std::fs::remove_file(assets).unwrap();

    let retried = imported(&env, &main, blobs()).await;

    assert_eq!(retried.totals().images, 1);
    assert_in_place(&env, thread).await;
}

#[test]
fn a_copy_without_a_readable_database_leaves_the_images_out_with_the_reason() {
    let dir = tempfile::tempdir().unwrap();
    let database = dir.path().join("data.sqlite");
    std::fs::write(&database, "banco").unwrap();
    let cli = FakeCli::new(responses(&data(&thread_with_image(), false)));
    let mut exported = export(&cli).unwrap();

    exported.read_images(&database);

    assert!(exported.blobs.is_empty());
    let error = exported.images_error.unwrap();
    assert!(error.contains("não foi possível ler as imagens"), "{error}");
    let mut empty = Export::default();
    empty.read_images(&database);
    assert_eq!(empty.images_error, None);
}
