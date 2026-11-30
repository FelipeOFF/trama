//! A skill que a pessoa invoca com `/nome args` no começo do prompt, pela API do runtime (I11 e I13
//! do grill do M4b): o corpo entra no prompt com os argumentos trocados, e um `/nome` que não é
//! skill segue literal. Antes, o `UserPromptExpansion` vê o comando e pode recusar o prompt ou
//! acrescentar contexto.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::path::{Path, PathBuf};

use common::agent::{FakeAgent, Script};
use common::anthropic::{block_start, delta, message_end, message_start, text_block};
use common::xprotect;
use common::{Ending, Env, Reply, TestServer, finish, next};
use serde_json::{Value, json};
use trama_core::{ContentBlock, HookNoticeKind, ThreadId, TurnState};
use trama_runtime::{ModelSpec, Prompt, RuntimeError, Sent, TurnEvent};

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
        let request = common::without_checkout_path(&self.server.requests()[index].json());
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
        .unwrap()
        .started()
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

    let prompt = common::without_path_prompt(&fake.params("session/prompt")[0]["prompt"]);
    assert_eq!(prompt, json!([{ "type": "text", "text": "/deploy prod" }]));
    let invocations = env.other_connection().skill_invocations(thread).unwrap();
    assert_eq!(invocations, []);
}

/// Grava as settings da instância com este bloco `hooks`.
fn instance_hooks(env: &Env, hooks: &Value) {
    let file = env.runtime.instance().settings();
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, json!({ "hooks": hooks }).to_string()).unwrap();
}

/// Um script em `dir`, com o corpo em bash, e o hook `command` que o roda pelo bash.
fn script(dir: &Path, name: &str, body: &str) -> Value {
    let path = dir.join(name);
    fs::write(&path, format!("#!/bin/bash\n{body}\n")).unwrap();
    json!({ "type": "command", "command": xprotect::bash(&path) })
}

#[tokio::test(flavor = "multi_thread")]
async fn the_expansion_hook_sees_the_command_and_its_context_goes_with_the_prompt() {
    let project = Project::new().await;
    let file = project.skill("deploy", DEPLOY);
    let scratch = tempfile::tempdir().unwrap();
    let stdin = scratch.path().join("stdin.json");
    let other = scratch.path().join("outra");
    let json_hook = script(
        scratch.path(),
        "json.sh",
        &format!(
            "cat > '{}'\necho '{{\"hookSpecificOutput\": {{\"hookEventName\": \
             \"UserPromptExpansion\", \"additionalContext\": \"Siga o checklist.\"}}}}'",
            stdin.display()
        ),
    );
    let text_hook = script(scratch.path(), "texto.sh", "echo 'Avise o time.'");
    let unmatched = script(
        scratch.path(),
        "outra.sh",
        &format!("touch '{}'", other.display()),
    );
    instance_hooks(
        &project.env,
        &json!({ "UserPromptExpansion": [
            { "matcher": "deploy", "hooks": [json_hook, text_hook] },
            { "matcher": "revisa", "hooks": [unmatched] },
        ] }),
    );
    project.answer();

    let handle = project.env.start("/deploy prod").await;
    let thread = handle.thread();
    let (events, _) = finish(handle).await;

    let reminder = |text: &str| {
        format!(
            "<system-reminder>\nUserPromptExpansion hook additional context: {text}\n\
             </system-reminder>"
        )
    };
    assert_eq!(
        project.prompt(0),
        [
            "/deploy prod".to_owned(),
            invoked("deploy", &file, "Publique em prod."),
            reminder("Siga o checklist."),
            reminder("Avise o time."),
        ]
    );
    let received: Value = serde_json::from_str(&fs::read_to_string(&stdin).unwrap()).unwrap();
    assert_eq!(
        received,
        json!({
            "session_id": thread.to_string(),
            "transcript_path": project
                .env
                .instance()
                .join("transcripts")
                .join(format!("{thread}.jsonl"))
                .display()
                .to_string(),
            "cwd": fs::canonicalize(project.env.project()).unwrap().display().to_string(),
            "hook_event_name": "UserPromptExpansion",
            "expansion_type": "slash_command",
            "command_name": "deploy",
            "command_args": "prod",
            "command_source": "personal",
            "prompt": "/deploy prod",
        })
    );
    assert!(!other.exists(), "o hook de outro comando rodou");
    let notices: Vec<(HookNoticeKind, String)> = events
        .iter()
        .filter_map(|event| match event {
            TurnEvent::Hook(notice) => Some((notice.kind, notice.text.clone())),
            _ => None,
        })
        .collect();
    let expected = [
        (HookNoticeKind::Context, "Siga o checklist.".to_owned()),
        (HookNoticeKind::Context, "Avise o time.".to_owned()),
    ];
    assert_eq!(notices, expected);
    let transcript = project.env.runtime.transcript(thread).await.unwrap();
    let recorded: Vec<(HookNoticeKind, String)> =
        common::conversation(&transcript.turns[0].messages)[0]
            .content
            .iter()
            .filter_map(|block| match block {
                ContentBlock::Hook(notice) => Some((notice.kind, notice.text.clone())),
                _ => None,
            })
            .collect();
    assert_eq!(recorded, expected);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_expansion_hook_that_blocks_refuses_the_prompt_and_nothing_is_recorded() {
    let project = Project::new().await;
    project.skill("deploy", DEPLOY);
    let scratch = tempfile::tempdir().unwrap();
    let exit_two = script(
        scratch.path(),
        "exit2.sh",
        "echo 'sem aprovação' >&2\nexit 2",
    );
    instance_hooks(
        &project.env,
        &json!({ "UserPromptExpansion": [{ "matcher": "deploy", "hooks": [exit_two] }] }),
    );
    let opened = project
        .env
        .runtime
        .open_workspace(project.env.project())
        .await
        .unwrap();

    let refused = project
        .env
        .runtime
        .start_thread(opened.opened.checkout.id, Prompt::text("/deploy prod"))
        .await;

    let Err(error) = refused else {
        panic!("o prompt foi enviado");
    };
    assert!(
        matches!(&error, RuntimeError::ExpansionRefused { command, reason }
            if command == "deploy" && reason == "sem aprovação"),
        "{error:?}"
    );
    assert_eq!(
        error.to_string(),
        "um hook UserPromptExpansion recusou o `/deploy`, e o prompt não foi enviado: sem aprovação"
    );
    let threads = project
        .env
        .other_connection()
        .list_threads(opened.opened.workspace.id, true)
        .unwrap();
    assert_eq!(threads, []);
    assert_eq!(project.server.requests().len(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_block_decision_refuses_the_prompt_to_a_thread_that_exists() {
    let project = Project::new().await;
    project.skill("deploy", DEPLOY);
    let thread = project.turn("Oi").await;
    let scratch = tempfile::tempdir().unwrap();
    let block = script(
        scratch.path(),
        "bloqueia.sh",
        "echo '{\"decision\": \"block\"}'",
    );
    instance_hooks(
        &project.env,
        &json!({ "UserPromptExpansion": [{ "hooks": [block] }] }),
    );
    let before = project.env.runtime.transcript(thread).await.unwrap().turns;

    let refused = project
        .env
        .runtime
        .prompt_thread(thread, Prompt::text("/deploy prod"))
        .await;

    let Err(error) = refused else {
        panic!("o prompt foi enviado");
    };
    assert_eq!(
        error.to_string(),
        "um hook UserPromptExpansion recusou o `/deploy`, e o prompt não foi enviado"
    );
    // A conferência das settings antes do hook grava a versão aceita delas (I70); o prompt não.
    assert_eq!(
        project.env.runtime.transcript(thread).await.unwrap().turns,
        before
    );
    assert_eq!(project.invocations(thread), []);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_expansion_hook_that_asks_to_stop_refuses_the_prompt_with_its_reason() {
    let project = Project::new().await;
    project.skill("deploy", DEPLOY);
    let scratch = tempfile::tempdir().unwrap();
    let stop = script(
        scratch.path(),
        "para.sh",
        "echo '{\"continue\": false, \"stopReason\": \"fora do horário\"}'",
    );
    instance_hooks(
        &project.env,
        &json!({ "UserPromptExpansion": [{ "matcher": "deploy", "hooks": [stop] }] }),
    );
    let opened = project
        .env
        .runtime
        .open_workspace(project.env.project())
        .await
        .unwrap();

    let refused = project
        .env
        .runtime
        .start_thread(opened.opened.checkout.id, Prompt::text("/deploy prod"))
        .await;

    let Err(error) = refused else {
        panic!("o prompt foi enviado");
    };
    assert_eq!(
        error.to_string(),
        "um hook UserPromptExpansion recusou o `/deploy`, e o prompt não foi enviado: fora do \
         horário"
    );
    assert_eq!(project.server.requests().len(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_expansion_hook_that_fails_lets_the_skill_expand_with_a_notice() {
    let project = Project::new().await;
    let file = project.skill("deploy", DEPLOY);
    let scratch = tempfile::tempdir().unwrap();
    let broken = script(scratch.path(), "quebra.sh", "echo 'quebrei' >&2\nexit 1");
    instance_hooks(
        &project.env,
        &json!({ "UserPromptExpansion": [{ "matcher": "deploy", "hooks": [broken] }] }),
    );
    project.answer();

    let handle = project.env.start("/deploy prod").await;
    let (events, _) = finish(handle).await;

    assert_eq!(
        project.prompt(0),
        [
            "/deploy prod".to_owned(),
            invoked("deploy", &file, "Publique em prod.")
        ]
    );
    let failed = events.iter().any(|event| {
        matches!(event, TurnEvent::Hook(notice)
            if notice.kind == HookNoticeKind::Failed && notice.text == "saiu com o código 1: quebrei")
    });
    assert!(failed, "{events:?}");
}
