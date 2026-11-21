//! A skill que a pessoa invoca com `/nome args` no começo do prompt, pela API do runtime (I11 e I13
//! do grill do M4b): o corpo entra no prompt com os argumentos trocados, e um `/nome` que não é
//! skill segue literal.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

mod common;

use std::fs;
use std::path::{Path, PathBuf};

use common::agent::{FakeAgent, Script};
use common::anthropic::{block_start, delta, message_end, message_start, text_block};
use common::{Ending, Env, Reply, TestServer, finish, next};
use serde_json::{Value, json};
use trama_core::{ContentBlock, ThreadId, TurnState};
use trama_runtime::{ModelSpec, Prompt, Sent};

/// Um projeto aberto como workspace, com a pasta home e um modelo roteirizado.
struct Project {
    server: TestServer,
    env: Env,
}

impl Project {
    async fn new() -> Self {
        let server = TestServer::start().await;
        let env = Env::new(&server).await;
        env.runtime.open_workspace(env.project()).await.unwrap();
        Self { server, env }
    }

    /// Grava `text` no `SKILL.md` da skill `folder` nas pastas pessoais e devolve o caminho dele.
    fn skill(&self, folder: &str, text: &str) -> PathBuf {
        let dir = self.env.home().join(".agents/skills").join(folder);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("SKILL.md");
        fs::write(&file, text).unwrap();
        file
    }

    fn answer(&self) {
        self.server.reply(Reply::sse(
            message_start("msg_t", 10) + &text_block(0, &["Pronto."]) + &message_end("end_turn", 1),
        ));
    }

    /// Roda um turno numa thread nova com o prompt e devolve a thread.
    async fn turn(&self, prompt: &str) -> ThreadId {
        self.answer();
        let handle = self.env.start(prompt).await;
        let thread = handle.thread();
        let (_, outcome) = finish(handle).await;
        assert!(
            matches!(outcome.turn.state, TurnState::Completed { .. }),
            "{outcome:?}"
        );
        thread
    }

    /// Os textos da primeira mensagem do request `index`, o prompt como o modelo o recebeu.
    fn prompt(&self, index: usize) -> Vec<String> {
        self.user(index, 0)
    }

    /// Os textos da mensagem `message` do request `index`, que precisa ser da pessoa.
    fn user(&self, index: usize, message: usize) -> Vec<String> {
        let request = self.server.requests()[index].json();
        let message = &request["messages"][message];
        assert_eq!(message["role"], "user");
        match &message["content"] {
            Value::String(text) => vec![text.clone()],
            Value::Array(blocks) => blocks
                .iter()
                .map(|block| block["text"].as_str().unwrap().to_owned())
                .collect(),
            other => panic!("conteúdo inesperado: {other}"),
        }
    }

    /// As skills gravadas na thread, pelo nome e pelo turno, lidas por outra conexão.
    fn invocations(&self, thread: ThreadId) -> Vec<(String, trama_core::TurnId)> {
        self.env
            .other_connection()
            .skill_invocations(thread)
            .unwrap()
            .into_iter()
            .map(|invocation| (invocation.name, invocation.turn_id))
            .collect()
    }
}

const DEPLOY: &str = "---\ndescription: Publica\n---\nPublique em $0.";

/// Os textos dos blocos.
fn texts(content: &[ContentBlock]) -> Vec<String> {
    content
        .iter()
        .map(|block| match block {
            ContentBlock::Text { text } => text.clone(),
            other => panic!("bloco inesperado: {other:?}"),
        })
        .collect()
}

/// O bloco que o modelo recebe com a skill que a pessoa invocou.
fn invoked(name: &str, file: &Path, body: &str) -> String {
    format!(
        "The person invoked the skill `{name}` with `/{name}`. Its instructions are below, with \
         the arguments already in place; follow them directly, without loading the skill again \
         with the `skill` tool.\n\n<skill_content name=\"{name}\">\nThe skill's folder is `{}`; \
         relative paths in these instructions start there.\n\n{body}\n</skill_content>",
        file.parent().unwrap().display()
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn a_prompt_that_starts_with_a_skill_name_brings_the_body_with_the_arguments() {
    let project = Project::new().await;
    let file = project.skill(
        "deploy",
        "---\ndescription: Publica\narguments: [ambiente]\n---\n\
         Publique em $ambiente ($0), com $ARGUMENTS e $ARGUMENTS[1].",
    );

    let thread = project.turn("/deploy staging \"sem pressa\"").await;

    assert_eq!(
        project.prompt(0),
        [
            "/deploy staging \"sem pressa\"".to_owned(),
            invoked(
                "deploy",
                &file,
                "Publique em staging (staging), com staging \"sem pressa\" e sem pressa."
            ),
        ]
    );
    let invocations = project
        .env
        .other_connection()
        .skill_invocations(thread)
        .unwrap();
    assert_eq!(invocations.len(), 1);
    assert_eq!(invocations[0].name, "deploy");
    assert_eq!(invocations[0].path, file);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_name_that_is_no_skill_or_a_skill_only_the_model_invokes_goes_as_typed() {
    let project = Project::new().await;
    project.skill(
        "interna",
        "---\ndescription: Só o modelo\nuser-invocable: false\n---\nInterna.",
    );
    project.skill("deploy", DEPLOY);

    let unknown = project.turn("/nada a b").await;
    let internal = project.turn("/interna x").await;
    let path = project.turn("/ deploy").await;

    assert_eq!(project.prompt(0), ["/nada a b"]);
    assert_eq!(project.prompt(1), ["/interna x"]);
    assert_eq!(project.prompt(2), ["/ deploy"]);
    for thread in [unknown, internal, path] {
        assert_eq!(project.invocations(thread), []);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_skill_invoked_in_a_thread_that_exists_enters_the_turn_it_opens() {
    let project = Project::new().await;
    let file = project.skill("deploy", DEPLOY);
    let thread = project.turn("Oi").await;
    project.answer();

    let handle = project
        .env
        .runtime
        .prompt_thread(thread, Prompt::text("  /deploy prod"))
        .await
        .unwrap()
        .started()
        .unwrap();
    let turn = handle.turn();
    finish(handle).await;

    assert_eq!(
        project.user(1, 2),
        [
            "  /deploy prod".to_owned(),
            invoked("deploy", &file, "Publique em prod.")
        ]
    );
    assert_eq!(project.invocations(thread), [("deploy".to_owned(), turn)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_skill_sent_to_the_queue_is_expanded_there_and_recorded_on_the_open_turn() {
    let project = Project::new().await;
    let file = project.skill("deploy", DEPLOY);
    project.server.reply(
        Reply::sse(
            message_start("msg_1", 12)
                + &block_start(0, json!({ "type": "text", "text": "" }))
                + &delta(0, json!({ "type": "text_delta", "text": "Olá" })),
        )
        .ending(Ending::Hang),
    );
    let mut first = project.env.start("Oi").await;
    let thread = first.thread();
    next(&mut first).await;

    let sent = project
        .env
        .runtime
        .prompt_thread(thread, Prompt::text("/deploy prod"))
        .await
        .unwrap();

    let Sent::Queued(queued) = sent else {
        panic!("o prompt abriu um turno: {sent:?}");
    };
    assert_eq!(
        texts(&queued.content),
        [
            "/deploy prod".to_owned(),
            invoked("deploy", &file, "Publique em prod.")
        ]
    );
    assert_eq!(
        project.invocations(thread),
        [("deploy".to_owned(), first.turn())]
    );
    project.answer();
    first.cancel();
    finish(first).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn sending_a_skill_now_expands_it_in_the_turn_that_replaces_the_open_one() {
    let project = Project::new().await;
    let file = project.skill("deploy", DEPLOY);
    let thread = project.turn("Oi").await;
    project.answer();

    let handle = project
        .env
        .runtime
        .send_now(thread, Prompt::text("/deploy prod"))
        .await
        .unwrap();
    let turn = handle.turn();
    finish(handle).await;

    assert_eq!(
        project.user(1, 2),
        [
            "/deploy prod".to_owned(),
            invoked("deploy", &file, "Publique em prod.")
        ]
    );
    assert_eq!(project.invocations(thread), [("deploy".to_owned(), turn)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_external_agent_gets_the_command_as_typed_and_expands_its_own() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([Script::handshake()
        .new_session("sess-1", &[])
        .accept_prompt()
        .idle("sess-1", "end_turn")]);
    let command = fake.executable().display().to_string();
    let env = Env::with(&server, move |options| {
        options.with_setting("agents.agy", json!({ "command": command }))
    })
    .await;
    let dir = env.home().join(".agents/skills/deploy");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("SKILL.md"), DEPLOY).unwrap();
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();

    let handle = env
        .runtime
        .start_thread(
            opened.opened.checkout.id,
            Prompt::text("/deploy prod").with_model(ModelSpec::new("agy", "default")),
        )
        .await
        .unwrap();
    let thread = handle.thread();
    finish(handle).await;

    let prompt = &fake.params("session/prompt")[0]["prompt"];
    assert_eq!(prompt, &json!([{ "type": "text", "text": "/deploy prod" }]));
    let invocations = env.other_connection().skill_invocations(thread).unwrap();
    assert_eq!(invocations, []);
}
