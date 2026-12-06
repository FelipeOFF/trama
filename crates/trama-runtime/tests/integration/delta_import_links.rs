//! As filhas e os forks do Delta no Trama (#195, L128): pelo `thread tree` ou pelo `parent` do
//! `data`, a filha de um subagente vira subagente nativo da mãe, sem processo vivo, e as outras
//! viram forks, com o transcript herdado uma vez só. A `Completion` de um subagente vira o
//! `<subagent-completion>` da mãe, a `Direct` vira o `<agent-message>`, e a tool que abriu o
//! subagente mostra o card dele. Rodar de novo não duplica nada, e uma mãe que entra depois liga
//! do mesmo jeito. Tudo sobre o Delta falso de `common::delta`.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;
use std::fs;

use serde_json::{Value, json};
use trama_core::external::ExternalBlock;
use trama_core::{ContentBlock, Role, ThreadId, ThreadStatus, Timestamp, TurnState};
use trama_db::ForkKind;
use trama_runtime::delta_import::formats::{RelatedThreadId, ThreadData};
use trama_runtime::delta_import::{
    CliOutput, ImportReport, ImportStatus, Outcome, Report, Target, convert, export, import,
};
use trama_runtime::{CancellationToken, MachineSample, Prompt, RuntimeError, SpawnStatus};

use crate::common::delta::{
    FakeCli, Transcript as Delta, delta_thread_id, listed, show_full, tree,
};
use crate::common::machine::FakeMachine;
use crate::common::server::is_title_request;
use crate::common::{Env, TestServer, finish};
use crate::isolation::{Scene, done, editing, repository};

const T0: i64 = 1_764_000_000_000;
const REPORT: &str = "<subagent-completion from=\"Auditoria\" status=\"completed\">\nTudo certo.\n\
                      </subagent-completion>";

/// A família: `mae`, no motor do Delta, que abriu o subagente `sub` com a `spawn_subthread` e
/// recebeu o relatório dele; e `fork`, um fork de `mae` que herda o primeiro turno dela.
struct Family {
    mae: (String, Value),
    sub: (String, Value),
    fork: (String, Value),
}

impl Family {
    fn new() -> Self {
        Self {
            mae: delta_thread_id(1, 100),
            sub: delta_thread_id(2, 200),
            fork: delta_thread_id(1, 300),
        }
    }

    /// A mãe, com o relatório do subagente do `kind` dado.
    fn mae(&self, kind: &Value) -> Delta {
        let spawn =
            json!({"thread_id": self.sub.0, "url": "delta://thread/x", "status": "started"});
        let direct = "<agent-message from=\"Auditoria\" sender_id=\"x\">\nMais uma coisa.\n\
                      </agent-message>";
        let mut delta = Delta::new();
        delta
            .user("Delegue a auditoria", T0)
            .turn(T0 + 1_000, Some(T0 + 5_000), "ag1")
            .named_tool(
                "call-spawn",
                "spawn_subthread",
                "{\"prompt\":\"Audite\"}",
                &spawn.to_string(),
            )
            .prose("Deleguei.")
            .agent_message(kind, &self.sub.1, "Auditoria", REPORT)
            .turn(T0 + 9_000, Some(T0 + 12_000), "ag1")
            .prose("A filha terminou.")
            .agent_message(
                &json!({"$variant": "Direct"}),
                &self.sub.1,
                "Auditoria",
                direct,
            )
            .prose("Anotado.")
            .unsupported("SessionMessage", "uma mensagem da sessão ACP");
        delta
    }

    fn sub() -> Delta {
        let mut delta = Delta::new();
        delta
            .user("Audite", T0 + 2_000)
            .turn(T0 + 2_000, Some(T0 + 4_000), "ag1")
            .prose("Tudo certo.");
        delta
    }

    /// O fork, cujo `buffer` começa com o turno herdado da mãe.
    fn fork(&self) -> Value {
        let mut delta = Delta::new();
        delta
            .user("Delegue a auditoria", T0)
            .turn(T0 + 1_000, Some(T0 + 5_000), "ag1")
            .prose("Deleguei.");
        let inherited = delta.end_anchor();
        delta
            .user("E se fosse de outro jeito?", T0 + 20_000)
            .turn(T0 + 20_000, Some(T0 + 21_000), "ag1")
            .prose("Outro jeito.");
        delta.data(&json!({
            "parent": {
                "thread_id": self.mae.1,
                "inherited_transcript_end": inherited,
                "kind": {"$variant": "Plain"},
                "agent_spawned": false
            }
        }))
    }

    /// As respostas do CLI, com a mãe dada ou, com `None`, uma mãe que o Delta não carrega.
    fn responses(&self, mae: Option<&Delta>) -> BTreeMap<String, CliOutput> {
        let ok = |value: Value| CliOutput::Success(value.to_string());
        let mut responses = BTreeMap::new();
        let mut thread = |id: &str, data: Value, children: &[(&str, &str, bool)]| {
            let data = if data.is_null() {
                CliOutput::Failure("Error: history holds no deltas for timeline".to_owned())
            } else {
                ok(data)
            };
            responses.insert(format!("thread data {id} --json"), data);
            responses.insert(
                format!("thread show {id} --format full"),
                ok(show_full(id, id, 2, 0)),
            );
            responses.insert(format!("thread tree {id} --json"), ok(tree(id, children)));
        };
        match mae {
            Some(mae) => thread(
                &self.mae.0,
                mae.data(&json!({})),
                &[(&self.sub.0, "plain", true)],
            ),
            None => thread(&self.mae.0, Value::Null, &[]),
        }
        let parent = json!({"parent": {"thread_id": self.mae.1, "agent_spawned": true}});
        thread(&self.sub.0, Self::sub().data(&parent), &[]);
        thread(&self.fork.0, self.fork(), &[]);
        responses.insert(
            "thread list --json".to_owned(),
            ok(json!([
                listed(&self.mae.0, "Mãe", false),
                listed(&self.sub.0, "Auditoria", false),
                listed(&self.fork.0, "Fork", false)
            ])),
        );
        responses
    }
}

fn completed() -> Value {
    json!({"$variant": "Completion", "$value": {"$variant": "Completed"}})
}

async fn imported(env: &Env, responses: BTreeMap<String, CliOutput>) -> ImportReport {
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let target = Target {
        checkout: opened.opened.checkout.id,
        primary: None,
    };
    let exported = export(&FakeCli::new(responses)).unwrap();
    import(&env.runtime, &exported, target, &CancellationToken::new())
        .await
        .unwrap()
}

fn entry<'a>(report: &'a ImportReport, id: &str) -> &'a trama_runtime::delta_import::ImportEntry {
    report.entries.iter().find(|entry| entry.id == id).unwrap()
}

fn thread_of(report: &ImportReport, id: &str) -> ThreadId {
    entry(report, id).status.thread().unwrap()
}

/// Os textos do lado da pessoa em cada turno.
async fn user_texts(env: &Env, thread: ThreadId) -> Vec<Vec<String>> {
    let transcript = env.runtime.transcript(thread).await.unwrap();
    transcript
        .turns
        .iter()
        .map(|turn| {
            turn.messages
                .iter()
                .filter(|message| message.role == Role::User)
                .flat_map(|message| &message.content)
                .filter_map(|block| match block {
                    ContentBlock::Text { text } => Some(text.clone()),
                    _ => None,
                })
                .collect()
        })
        .collect()
}

/// O card da tool `id` na thread.
async fn tool_card(
    env: &Env,
    thread: ThreadId,
    id: &str,
) -> trama_core::external::ExternalToolCall {
    let transcript = env.runtime.transcript(thread).await.unwrap();
    transcript
        .turns
        .iter()
        .flat_map(|turn| &turn.messages)
        .flat_map(|message| &message.content)
        .find_map(|block| match block {
            ContentBlock::External(ExternalBlock::ToolCall(card))
                if card.tool_call_id.as_str() == id =>
            {
                Some(card.clone())
            }
            _ => None,
        })
        .unwrap()
}

/// What the report of the first import says: the session message that stays out with why, and
/// the two new links.
fn assert_first_report(report: &ImportReport, family: &Family, mae: ThreadId) {
    let mae_entry = entry(report, &family.mae.0);
    assert_eq!(
        mae_entry.left_out.segments,
        BTreeMap::from([("SessionMessage".to_owned(), 1)])
    );
    assert!(
        mae_entry
            .left_out
            .describe()
            .starts_with("1 SessionMessage (mensagem da sessão ACP"),
        "{}",
        mae_entry.left_out.describe()
    );
    for id in [&family.sub.0, &family.fork.0] {
        let link = entry(report, id).link.unwrap();
        assert_eq!((link.parent, link.new), (mae, true));
    }
    let totals = report.totals();
    assert_eq!((totals.links, totals.linked, totals.unlinked), (2, 2, 0));
    let lines = report.json_lines();
    assert_eq!(lines[1]["parent"]["kind"], "subagent");
    assert_eq!(lines[1]["parent"]["linked"], "new");
    assert_eq!(lines[1]["parent"]["trama_parent"], mae.to_string());
    assert_eq!(lines[2]["parent"]["kind"], "fork");
    assert!(lines[2]["parent"]["inherited_transcript_end"].is_u64());
    assert_eq!(
        lines[0]["left_out"]["segment_reasons"]["SessionMessage"]
            .as_str()
            .map(|why| why.contains("ACP")),
        Some(true)
    );
    assert_eq!(lines[3]["totals"]["linked"], 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_import_links_the_subagent_and_the_fork_below_their_parent() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let family = Family::new();
    let responses = family.responses(Some(&family.mae(&completed())));

    let report = imported(&env, responses.clone()).await;

    let (mae, sub, fork) = (
        thread_of(&report, &family.mae.0),
        thread_of(&report, &family.sub.0),
        thread_of(&report, &family.fork.0),
    );
    let db = env.other_connection();
    let native = db.native_child(sub).unwrap().unwrap();
    assert_eq!(
        (native.parent, native.profile.as_str(), native.shared),
        (mae, "worker", false)
    );
    let subagents = db.native_subagents(mae).unwrap();
    assert_eq!(subagents.len(), 1);
    assert_eq!(subagents[0].thread, sub);
    assert!(!subagents[0].queued, "the imported child has no live work");
    assert_eq!(
        (
            subagents[0].status,
            subagents[0].started,
            subagents[0].stopped
        ),
        (ThreadStatus::Idle, true, false),
        "the card shows how its last turn ended"
    );
    assert_eq!(db.fork_origin(fork).unwrap(), Some((mae, ForkKind::Plain)));
    let fork_texts = user_texts(&env, fork).await;
    assert_eq!(
        fork_texts,
        [
            vec!["Delegue a auditoria".to_owned()],
            vec!["E se fosse de outro jeito?".to_owned()]
        ],
        "the inherited turn enters the fork once"
    );
    let texts = user_texts(&env, mae).await;
    assert_eq!(texts.len(), 2);
    assert_eq!(
        texts[1],
        [
            format!(
                "<subagent-completion from=\"{sub}\" status=\"completed\">\nTudo certo.\n</subagent-completion>"
            ),
            format!(
                "<agent-message from=\"Auditoria\" sender_id=\"{sub}\">\nMais uma coisa.\n</agent-message>"
            ),
        ]
    );
    let transcript = env.runtime.transcript(mae).await.unwrap();
    assert_eq!(transcript.turns[1].messages[0].role, Role::User);
    let card = tool_card(&env, mae, "call-spawn").await;
    assert_eq!(card.name.as_deref(), Some("spawn_subthread"));
    let output = card.raw_output.unwrap();
    assert_eq!(
        trama_runtime::spawn_result(output.as_str().unwrap()),
        Some((sub, SpawnStatus::Started))
    );
    assert_first_report(&report, &family, mae);
    let before = (
        env.runtime.transcript(mae).await.unwrap(),
        env.runtime.transcript(fork).await.unwrap(),
    );

    let again = imported(&env, responses).await;

    for id in [&family.mae.0, &family.sub.0, &family.fork.0] {
        assert!(
            matches!(entry(&again, id).status, ImportStatus::Unchanged(_)),
            "{id}: {:?}",
            entry(&again, id).status
        );
    }
    let totals = again.totals();
    assert_eq!((totals.links, totals.linked), (2, 0));
    assert_eq!(again.json_lines()[1]["parent"]["linked"], "unchanged");
    assert_eq!(
        (
            env.runtime.transcript(mae).await.unwrap(),
            env.runtime.transcript(fork).await.unwrap(),
        ),
        before
    );
    assert_eq!(db.native_subagents(mae).unwrap().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_imported_worker_edits_an_isolated_copy_of_the_parents_live_checkout() {
    let scene = Scene::new(json!({"permissions": {"allow": ["edit_file"]}})).await;
    repository(&scene.project());
    let family = Family::new();
    let responses = family.responses(Some(&family.mae(&completed())));
    let mut parent_only = responses.clone();
    parent_only.insert(
        "thread list --json".to_owned(),
        CliOutput::Success(json!([listed(&family.mae.0, "Mãe", false)]).to_string()),
    );
    let first = imported(&scene.env, parent_only).await;
    let mae = thread_of(&first, &family.mae.0);
    let runtime = &scene.env.runtime;
    let mother = runtime
        .isolate_thread(mae)
        .await
        .unwrap()
        .isolation
        .unwrap()
        .root;
    fs::write(mother.join("a.txt"), "from the parent\n").unwrap();

    let report = imported(&scene.env, responses).await;
    let child = thread_of(&report, &family.sub.0);
    assert_eq!(entry(&report, &family.sub.0).link.unwrap().parent, mae);
    assert!(runtime.thread_isolation(child).await.unwrap().is_none());

    scene.server.side(is_title_request, done());
    scene
        .server
        .reply(editing("a.txt", "from the parent", "from the child"));
    scene.server.reply(done());
    let sent = runtime
        .prompt_thread(child, Prompt::text("Edit a.txt"))
        .await
        .unwrap();
    let (_, outcome) = finish(sent.started().unwrap()).await;

    assert!(
        matches!(outcome.turn.state, TurnState::Completed { .. }),
        "{outcome:?}"
    );
    let copy = scene.copy(child).await;
    assert_ne!(copy, mother);
    assert_eq!(
        fs::read_to_string(copy.join("a.txt")).unwrap(),
        "from the child\n"
    );
    assert_eq!(
        fs::read_to_string(mother.join("a.txt")).unwrap(),
        "from the parent\n"
    );
    assert_eq!(
        fs::read_to_string(scene.project().join("a.txt")).unwrap(),
        "um\n"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn send_now_to_an_imported_worker_requires_its_copy_and_can_retry() {
    let machine = FakeMachine::default();
    machine.set(MachineSample {
        disk_free_gib: Some(1.0),
        ..MachineSample::default()
    });
    let scene = Scene::with(
        json!({"machine": {"disk_min_free_gib": 10}}),
        machine.clone(),
    )
    .await;
    fs::write(scene.project().join("a.txt"), "original").unwrap();
    let family = Family::new();
    let report = imported(
        &scene.env,
        family.responses(Some(&family.mae(&completed()))),
    )
    .await;
    let child = thread_of(&report, &family.sub.0);
    let runtime = &scene.env.runtime;

    let refused = runtime.send_now(child, Prompt::text("Continue")).await;
    assert!(
        matches!(&refused, Err(RuntimeError::IsolationRefused { thread, reason })
            if *thread == child && reason.contains("machine.disk_min_free_gib")),
        "{refused:?}"
    );
    assert!(runtime.thread_isolation(child).await.unwrap().is_none());
    assert_eq!(runtime.transcript(child).await.unwrap().turns.len(), 1);
    assert!(scene.server.requests().is_empty());

    machine.set(MachineSample {
        disk_free_gib: Some(99.0),
        ..MachineSample::default()
    });
    scene.server.side(is_title_request, done());
    scene.server.reply(done());
    let sent = runtime
        .send_now(child, Prompt::text("Continue"))
        .await
        .unwrap();
    let (_, outcome) = finish(sent.started().unwrap()).await;

    assert!(
        matches!(outcome.turn.state, TurnState::Completed { .. }),
        "{outcome:?}"
    );
    let copy = scene.copy(child).await;
    assert_ne!(copy, scene.project());
    assert_eq!(fs::read_to_string(copy.join("a.txt")).unwrap(), "original");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_parent_that_enters_in_a_later_import_links_its_children_then() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let family = Family::new();

    let first = imported(&env, family.responses(None)).await;

    let sub = entry(&first, &family.sub.0);
    let unlinked = sub.left_out.unlinked.as_ref().unwrap();
    assert_eq!(
        (unlinked.parent.id.as_str(), unlinked.reason.as_str()),
        (family.mae.0.as_str(), "a mãe não entrou no Trama")
    );
    assert_eq!(first.totals().unlinked, 2);
    assert!(
        sub.left_out
            .describe()
            .contains("a ligação de subagente com "),
        "{}",
        sub.left_out.describe()
    );

    let mut responses = family.responses(Some(&family.mae(&completed())));
    responses.insert(
        format!("thread data {} --json", family.sub.0),
        CliOutput::Failure("Error: history holds no deltas for timeline".to_owned()),
    );
    let second = imported(&env, responses).await;

    let mae = thread_of(&second, &family.mae.0);
    let sub = thread_of(&first, &family.sub.0);
    assert_eq!(second.totals().linked, 2);
    assert!(matches!(
        entry(&second, &family.sub.0).status,
        ImportStatus::Skipped(_)
    ));
    assert_eq!(entry(&second, &family.sub.0).link.unwrap().parent, mae);
    let db = env.other_connection();
    assert_eq!(db.native_child(sub).unwrap().unwrap().parent, mae);
    let card = tool_card(&env, mae, "call-spawn").await;
    assert_eq!(
        trama_runtime::spawn_result(card.raw_output.unwrap().as_str().unwrap()),
        Some((sub, SpawnStatus::Started)),
        "the child imported before names its thread in the parent's card"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_tree_links_an_already_imported_child_missing_from_the_new_list() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let family = Family::new();
    let first = imported(&env, family.responses(None)).await;
    let sub = thread_of(&first, &family.sub.0);
    let mut responses = family.responses(Some(&family.mae(&completed())));
    responses.insert(
        "thread list --json".to_owned(),
        CliOutput::Success(json!([listed(&family.mae.0, "Mãe", false)]).to_string()),
    );

    let second = imported(&env, responses).await;

    let parent = thread_of(&second, &family.mae.0);
    assert_eq!(thread_of(&second, &family.sub.0), sub);
    assert_eq!(second.totals().linked, 1);
    assert_eq!(
        env.other_connection()
            .native_child(sub)
            .unwrap()
            .unwrap()
            .parent,
        parent
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn structured_parent_refs_also_find_threads_only_in_the_database() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let family = Family::new();
    let mut first = family.responses(Some(&family.mae(&completed())));
    first.insert(
        "thread list --json".to_owned(),
        CliOutput::Success(json!([listed(&family.mae.0, "Mãe", false)]).to_string()),
    );
    let parent = thread_of(&imported(&env, first).await, &family.mae.0);
    let mut second = family.responses(None);
    second.insert(
        "thread list --json".to_owned(),
        CliOutput::Success(json!([listed(&family.fork.0, "Fork", false)]).to_string()),
    );

    let report = imported(&env, second).await;

    let fork = thread_of(&report, &family.fork.0);
    assert_eq!(report.totals().linked, 1);
    assert_eq!(
        env.other_connection().fork_origin(fork).unwrap(),
        Some((parent, ForkKind::Plain))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_report_the_parent_got_before_this_import_goes_first_in_its_turn() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let family = Family::new();
    let unknown = json!({"$variant": "Broadcast"});
    let first = imported(&env, family.responses(Some(&family.mae(&unknown)))).await;
    let mae = thread_of(&first, &family.mae.0);
    assert_eq!(
        entry(&first, &family.mae.0).left_out.segments["AgentMessage"],
        1
    );

    let second = imported(&env, family.responses(Some(&family.mae(&completed())))).await;

    assert!(matches!(
        entry(&second, &family.mae.0).status,
        ImportStatus::Updated(_)
    ));
    let transcript = env.runtime.transcript(mae).await.unwrap();
    let first_message = &transcript.turns[1].messages[0];
    assert_eq!(first_message.role, Role::User);
    let sub = thread_of(&second, &family.sub.0);
    assert_eq!(
        first_message.content,
        [ContentBlock::Text {
            text: format!(
                "<subagent-completion from=\"{sub}\" status=\"completed\">\nTudo certo.\n\
                 </subagent-completion>"
            )
        }]
    );
}

#[test]
fn the_preview_says_which_links_enter() {
    let family = Family::new();
    let whole = Report::of(
        &export(&FakeCli::new(
            family.responses(Some(&family.mae(&completed()))),
        ))
        .unwrap(),
    );
    let without_parent = Report::of(&export(&FakeCli::new(family.responses(None))).unwrap());

    let preview = |report: &Report, id: &str| match &report
        .entries
        .iter()
        .find(|entry| entry.id == id)
        .unwrap()
        .outcome
    {
        Outcome::Import(preview) => (**preview).clone(),
        Outcome::Skip(reason) => panic!("{reason:?}"),
    };
    let sub = preview(&whole, &family.sub.0);
    assert_eq!(
        (sub.parent.as_deref(), sub.agent_spawned),
        (Some(family.mae.0.as_str()), true)
    );
    assert!(sub.left_out.unlinked.is_none());
    let fork = preview(&whole, &family.fork.0);
    assert_eq!(
        (fork.parent.as_deref(), fork.agent_spawned),
        (Some(family.mae.0.as_str()), false),
        "the fork's parent comes from the structured id of its data"
    );
    let mae = preview(&whole, &family.mae.0);
    assert_eq!(mae.left_out.segments.get("AgentMessage"), None);
    let sub = preview(&without_parent, &family.sub.0);
    assert_eq!(
        sub.left_out.describe(),
        format!(
            "a ligação de subagente com {}: a mãe não entraria no Trama",
            family.mae.0
        )
    );
}

#[test]
fn a_structured_thread_id_names_the_listed_one_by_history_timeline_and_actor() {
    use base64::Engine as _;
    let (listed, reference) = delta_thread_id(7, 4_000_000_000);
    let uuid: RelatedThreadId = serde_json::from_value(reference).unwrap();
    let dashed: RelatedThreadId = serde_json::from_value(json!({
        "history_id": "07070707-0707-0707-0707-070707070707",
        "timeline_id": {
            "timestamp": 4_000_000_000_u64,
            "actor_id": {"$variant": "Uuid", "$value": "a1a1a1a1-a1a1-a1a1-a1a1-a1a1a1a1a1a1"}
        }
    }))
    .unwrap();
    let (other_timeline, _) = delta_thread_id(7, 5);
    let (other_history, _) = delta_thread_id(8, 4_000_000_000);
    let mut bytes = base64::engine::general_purpose::STANDARD
        .decode(&listed)
        .unwrap();
    assert!(uuid.names(&listed));
    assert!(dashed.names(&listed));
    assert!(!uuid.names(&other_timeline));
    assert!(!uuid.names(&other_history));
    assert!(!uuid.names("th-root"));
    assert!(RelatedThreadId::Text("th-root".to_owned()).names("th-root"));

    let length = bytes.len();
    bytes[length - 1] = 0xa2;
    assert!(!uuid.names(&base64_of(&bytes)));
    bytes.truncate(length - 20);
    assert!(!uuid.names(&base64_of(&bytes)), "the actor is required");
    bytes.extend([0x92, 0x00, 0xc4, 0x14]);
    bytes.extend([0xbb; 20]);
    let commit: RelatedThreadId = serde_json::from_value(json!({
        "history_id": "07".repeat(16),
        "timeline_id": {
            "timestamp": 4_000_000_000_u64,
            "actor_id": {"$variant": "Commit", "$value": "bb".repeat(20)}
        }
    }))
    .unwrap();
    assert!(commit.names(&base64_of(&bytes)));
    assert!(!uuid.names(&base64_of(&bytes)));
    bytes.push(0);
    assert!(
        !commit.names(&base64_of(&bytes)),
        "trailing fields are refused"
    );
}

fn base64_of(bytes: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

#[test]
fn a_message_between_agents_without_an_equivalent_stays_out_with_the_reason() {
    let sender = json!("th-sub");
    let mut delta = Delta::new();
    delta
        .user("Oi", T0)
        .turn(T0, Some(T0 + 1_000), "ag1")
        .prose("Olá")
        .agent_message(
            &json!({"$variant": "Completion", "$value": {"$variant": "Cancelled"}}),
            &sender,
            "Filha",
            "Parei no meio.",
        )
        .agent_message(&json!({"$variant": "Direct"}), &sender, "Filha", "")
        .agent_message(
            &json!({"$variant": "Completion"}),
            &sender,
            "",
            "Sem status.",
        )
        .agent_message(&json!({"$variant": "Broadcast"}), &sender, "Filha", "Todos")
        .agent_message(
            &json!({"$variant": "Direct"}),
            &sender,
            "",
            "<agent-message from=\"Outra\" sender_id=\"th-9\">\nOi de novo.\n</agent-message>",
        )
        .turn(T0 + 2_000, Some(T0 + 3_000), "ag1")
        .prose("Visto.");
    let data: ThreadData = serde_json::from_value(delta.data(&json!({}))).unwrap();

    let converted = convert::thread(&data, Timestamp::from_millis(1), &BTreeMap::new());

    assert_eq!(converted.left_out["AgentMessage"], 3);
    let texts: Vec<&str> = converted
        .turns
        .iter()
        .flat_map(|turn| &turn.segments)
        .filter(|segment| segment.role == Role::User)
        .flat_map(|segment| &segment.content)
        .filter_map(|block| match block {
            ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        texts,
        [
            "Oi",
            "<subagent-completion from=\"Filha\" status=\"cancelled\">\nParei no meio.\n</subagent-completion>",
            "<agent-message from=\"Outra\" sender_id=\"th-9\">\nOi de novo.\n</agent-message>",
        ]
    );
    assert_eq!(
        convert::left_out_reason("AgentMessage").map(|why| why.contains("mensagem entre agentes")),
        Some(true)
    );
    assert_eq!(convert::left_out_reason("Notice"), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_child_already_hanging_below_another_thread_keeps_that_link() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let family = Family::new();
    let first = imported(&env, family.responses(None)).await;
    let sub = thread_of(&first, &family.sub.0);
    let fork = thread_of(&first, &family.fork.0);
    let mut db = env.other_connection();
    db.link_imported_thread(sub, fork, &trama_db::ImportedLink::Fork)
        .unwrap();

    let second = imported(&env, family.responses(Some(&family.mae(&completed())))).await;

    let entry = entry(&second, &family.sub.0);
    assert_eq!(entry.link, None);
    assert_eq!(
        entry.left_out.unlinked.as_ref().unwrap().reason,
        "a thread já está ligada a outra no Trama"
    );
    assert_eq!(db.fork_origin(sub).unwrap().unwrap().0, fork);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cycle_in_the_trees_links_one_way_only() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let ok = |value: Value| CliOutput::Success(value.to_string());
    let mut responses = BTreeMap::new();
    for (id, other) in [("th-a", "th-b"), ("th-b", "th-a")] {
        let mut delta = Delta::new();
        delta.user(id, T0).turn(T0, Some(T0 + 1), "ag1").prose("ok");
        responses.insert(
            format!("thread data {id} --json"),
            ok(delta.data(&json!({}))),
        );
        responses.insert(
            format!("thread show {id} --format full"),
            ok(show_full(id, id, 2, 0)),
        );
        responses.insert(
            format!("thread tree {id} --json"),
            ok(tree(id, &[(other, "plain", false)])),
        );
    }
    responses.insert(
        "thread list --json".to_owned(),
        ok(json!([
            listed("th-a", "A", false),
            listed("th-b", "B", false)
        ])),
    );

    let report = imported(&env, responses).await;

    let linked = report
        .entries
        .iter()
        .filter(|entry| entry.link.is_some())
        .count();
    assert_eq!(linked, 1);
    let refused = report
        .entries
        .iter()
        .find_map(|entry| entry.left_out.unlinked.as_ref())
        .unwrap();
    assert_eq!(refused.reason, "a mãe é a própria thread ou uma filha dela");
}

#[test]
fn a_spawn_that_failed_to_start_and_a_report_named_by_title_find_the_child() {
    let family = Family::new();
    let exported = export(&FakeCli::new(
        family.responses(Some(&family.mae(&completed()))),
    ))
    .unwrap();
    let relatives = trama_runtime::delta_import::Family::of(&exported);
    let child = ThreadId::new();
    let trama = BTreeMap::from([(family.sub.0.clone(), child)]);
    let spawn = json!({"thread_id": family.sub.0, "status": "start_failed", "error": "sem vaga"});
    let title = format!("Filha {}", family.sub.0);
    let mut delta = Delta::new();
    delta
        .user("Delegue", T0)
        .turn(T0, Some(T0 + 1_000), "ag1")
        .named_tool("call-spawn", "spawn_subagent", "{}", &spawn.to_string())
        .named_tool(
            "other-spawn",
            "spawn_subthread",
            "{}",
            &json!({
                "thread_id": "not-the-child", "error": family.sub.0
            })
            .to_string(),
        )
        .agent_message(&completed(), &Value::Null, &title, "Feito.")
        .turn(T0 + 2_000, Some(T0 + 3_000), "ag1")
        .prose("Visto.");
    let data: ThreadData = serde_json::from_value(delta.data(&json!({}))).unwrap();

    let converted = convert::thread_among(
        &data,
        Timestamp::from_millis(1),
        &BTreeMap::new(),
        trama_runtime::delta_import::Relatives::new(&relatives, &family.mae.0, Some(&trama)),
    );

    let [
        trama_db::ImportedAddition::ToolCall {
            tool_call_id,
            name,
            raw_output,
            ..
        },
    ] = converted.additions.as_slice()
    else {
        panic!("{:?}", converted.additions);
    };
    assert_eq!(
        (tool_call_id.as_str(), name.as_deref()),
        ("call-spawn", Some("spawn_subthread"))
    );
    assert_eq!(
        trama_runtime::spawn_result(raw_output.as_str().unwrap()),
        Some((child, SpawnStatus::StartFailed("sem vaga".to_owned())))
    );
    let report = converted.turns[1].segments[0].content.clone();
    assert_eq!(
        report,
        [ContentBlock::Text {
            text: format!(
                "<subagent-completion from=\"{child}\" status=\"completed\">\nFeito.\n\
                 </subagent-completion>"
            )
        }]
    );
}
