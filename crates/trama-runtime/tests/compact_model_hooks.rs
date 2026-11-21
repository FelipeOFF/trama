//! Os hooks da compactação e da troca de modelo pela API do runtime (I01, I41 e I43 do grill do
//! M4b): o `PreCompact` antes do resumo e do Jev, que adia a compactação e instrui o resumo, o
//! `PreCompact` e o `PostCompact` juntos depois da compactação nativa, o `PostCompact` com o
//! método, o `PreModelSwitch` antes de gravar o prompt que pede outro modelo e o `PostModelSwitch`
//! quando o turno abre no modelo novo.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use common::anthropic::{
    compaction_block, listed, listing, message_end, message_start, text_block,
};
use common::{Env, KEY, Reply, TestServer, finish};
use serde_json::{Value, json};
use tempfile::TempDir;
use trama_core::{CompactionMethod, ContentBlock, HookEvent, HookNoticeKind, ThreadId};
use trama_runtime::{Prompt, TurnEvent, TurnOutcome};

/// Um modelo da Anthropic sem o beta de compactação: a thread nele é compactada por resumo.
const WITHOUT_NATIVE: &str = "claude-haiku-4-5";

/// Um turno de provider com hooks declarados nas settings da instância.
struct Scene {
    server: TestServer,
    env: Env,
    /// Onde os scripts de hook guardam o que receberam.
    scratch: TempDir,
}

impl Scene {
    async fn new() -> Self {
        let server = TestServer::start().await;
        let env = Env::new(&server).await;
        Self::with(server, env)
    }

    fn with(server: TestServer, env: Env) -> Self {
        Self {
            server,
            env,
            scratch: tempfile::tempdir().unwrap(),
        }
    }

    /// Um caminho na pasta dos scripts.
    fn scratch(&self, name: &str) -> PathBuf {
        self.scratch.path().join(name)
    }

    /// Grava as settings da instância com este bloco `hooks` e estas outras chaves.
    fn settings(&self, hooks: &Value, mut others: Value) {
        others["hooks"] = hooks.clone();
        let file = self.env.runtime.instance().settings();
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, others.to_string()).unwrap();
    }

    fn hooks(&self, hooks: &Value) {
        self.settings(hooks, json!({}));
    }

    /// Um hook que acrescenta cada entrada como uma linha de `<name>.jsonl` e responde com o corpo
    /// `answer`, em bash.
    fn recording(&self, name: &str, answer: &str) -> Value {
        self.recording_into(name, name, answer)
    }

    /// Como [`Scene::recording`], com o script `<script>.sh` gravando em `<name>.jsonl`.
    fn recording_into(&self, script: &str, name: &str, answer: &str) -> Value {
        let path = self.scratch(&format!("{script}.sh"));
        let inputs = self.inputs(name);
        fs::write(
            &path,
            format!(
                "#!/bin/bash\ninput=$(cat); echo \"$input\" >> '{}'\n{answer}\n",
                inputs.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        json!({ "type": "command", "command": format!("'{}'", path.display()) })
    }

    /// O arquivo com as entradas do hook [`Scene::recording`] `name`.
    fn inputs(&self, name: &str) -> PathBuf {
        self.scratch(&format!("{name}.jsonl"))
    }

    /// As entradas que o hook [`Scene::recording`] `name` recebeu, nenhuma se ele não rodou.
    fn received(&self, name: &str) -> Vec<Value> {
        lines(&self.inputs(name))
    }

    /// Lista o modelo sem compactação nativa com uma janela de 20 mil tokens, em que uma resposta
    /// de 100 KB passa do gatilho.
    fn small_window(&self) {
        let mut model = listed(WITHOUT_NATIVE, 32_000);
        model["max_input_tokens"] = json!(20_000);
        self.server
            .always("GET", "/v1/models", listing(vec![model]));
    }

    /// Abre a thread no modelo com o prompt e espera o turno terminar.
    async fn start(&self, text: &str, model: &str) -> (ThreadId, Vec<TurnEvent>, TurnOutcome) {
        let opened = self
            .env
            .runtime
            .open_workspace(self.env.project())
            .await
            .unwrap();
        let prompt = Prompt::text(text).with_model(model.parse().unwrap());
        let handle = self
            .env
            .runtime
            .start_thread(opened.opened.checkout.id, prompt)
            .await
            .unwrap();
        let thread = handle.thread();
        let (events, outcome) = finish(handle).await;
        (thread, events, outcome)
    }

    /// Manda o prompt à thread, no modelo pedido, e espera o turno terminar.
    async fn prompt(
        &self,
        thread: ThreadId,
        text: &str,
        model: Option<&str>,
    ) -> (Vec<TurnEvent>, TurnOutcome) {
        let mut prompt = Prompt::text(text);
        if let Some(model) = model {
            prompt = prompt.with_model(model.parse().unwrap());
        }
        finish(
            self.env
                .runtime
                .prompt_thread(thread, prompt)
                .await
                .unwrap()
                .started()
                .unwrap(),
        )
        .await
    }

    /// O corpo do request `index` ao provider.
    fn request(&self, index: usize) -> Value {
        self.server.requests()[index].json()
    }
}

/// Um grupo de hooks de um evento sem matcher.
fn every(hooks: &[Value]) -> Value {
    json!([{ "hooks": hooks }])
}

/// As linhas de um JSONL, nenhuma se o arquivo não existe.
fn lines(file: &Path) -> Vec<Value> {
    fs::read_to_string(file)
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

/// Uma resposta de texto, com que o modelo para.
fn said(text: &str) -> Reply {
    Reply::sse(message_start("msg_1", 10) + &text_block(0, &[text]) + &message_end("end_turn", 1))
}

/// Uma resposta longa, de uns `bytes` bytes.
fn long_text(bytes: usize) -> String {
    "palavra ".repeat(bytes / 8)
}

/// Confere que o request não leva mensagem vazia, como a que só guarda avisos de hook, que o
/// provider recusaria.
fn assert_no_empty_message(request: &Value) {
    for message in request["messages"].as_array().unwrap() {
        assert!(
            !message["content"].as_array().unwrap().is_empty(),
            "mensagem vazia no request: {request}"
        );
    }
}

/// O texto do primeiro bloco da primeira mensagem de um request.
fn first_text(request: &Value) -> String {
    request["messages"][0]["content"][0]["text"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn pre_compact_fires_before_the_summary_and_its_plain_text_instructs_it() {
    let scene = Scene::new().await;
    scene.hooks(&json!({
        "PreCompact": [{
            "matcher": "auto",
            "hooks": [scene.recording("pre", "echo 'Guarde as decisões de arquitetura'")],
        }],
    }));
    scene.small_window();
    let model = format!("anthropic/{WITHOUT_NATIVE}");
    scene.server.reply(said(&long_text(100_000)));
    scene
        .server
        .reply(said("<summary>\nResumo da conversa.\n</summary>"));
    scene.server.reply(said("Continuando."));
    let (thread, _, _) = scene.start("Escreva bastante", &model).await;
    assert!(
        scene.received("pre").is_empty(),
        "o PreCompact disparou sem compactação"
    );

    scene.prompt(thread, "Continue", None).await;

    let inputs = scene.received("pre");
    assert_eq!(inputs.len(), 1, "{inputs:?}");
    let input = &inputs[0];
    assert_eq!(input["hook_event_name"], "PreCompact");
    assert_eq!(input["session_id"], thread.to_string());
    assert_eq!(input["trigger"], "auto");
    assert_eq!(input["custom_instructions"], Value::Null);
    assert_eq!(input["trama_compaction_method"], "summary");
    let transcript = fs::read_to_string(input["transcript_path"].as_str().unwrap()).unwrap();
    assert!(
        transcript.contains("palavra palavra"),
        "o hook não viu o que vai sair do contexto"
    );
    let asked = first_text(&scene.request(1));
    assert!(
        asked.ends_with(&format!(
            "{}\n\nAdditional instructions:\nGuarde as decisões de arquitetura",
            trama_llm::COMPACTION_PROMPT
        )),
        "{asked}"
    );
}

/// Os avisos de hook que os eventos do turno trouxeram, com o evento, o tipo e o texto.
fn hook_events(events: &[TurnEvent]) -> Vec<(HookEvent, HookNoticeKind, String)> {
    events
        .iter()
        .filter_map(|event| match event {
            TurnEvent::Hook(notice) => Some((notice.event, notice.kind, notice.text.clone())),
            _ => None,
        })
        .collect()
}

/// Os avisos de hook gravados no transcript da thread, com o evento, o tipo e o texto.
async fn recorded_notices(
    scene: &Scene,
    thread: ThreadId,
) -> Vec<(HookEvent, HookNoticeKind, String)> {
    scene
        .env
        .runtime
        .transcript(thread)
        .await
        .unwrap()
        .turns
        .into_iter()
        .flat_map(|record| record.messages)
        .flat_map(|message| message.content)
        .filter_map(|block| match block {
            ContentBlock::Hook(notice) => Some((notice.event, notice.kind, notice.text)),
            _ => None,
        })
        .collect()
}

/// Os métodos das compactações que os eventos do turno avisaram.
fn compactions(events: &[TurnEvent]) -> Vec<CompactionMethod> {
    events
        .iter()
        .filter_map(|event| match event {
            TurnEvent::Compacted { method } => Some(*method),
            _ => None,
        })
        .collect()
}

/// Lista o modelo sem compactação nativa com uma janela de 70 mil tokens: o gatilho fica em 50
/// mil, e uma resposta de 240 KB passa do gatilho e ainda cabe na janela.
fn roomy_window(scene: &Scene) {
    let mut model = listed(WITHOUT_NATIVE, 32_000);
    model["max_input_tokens"] = json!(70_000);
    scene
        .server
        .always("GET", "/v1/models", listing(vec![model]));
}

/// Um hook `PreCompact` que bloqueia com `Ainda não` na primeira vez que roda e deixa seguir nas
/// outras.
fn blocking_once(scene: &Scene) -> Value {
    let flag = scene.scratch("blocked");
    scene.recording(
        "pre",
        &format!(
            "if [ ! -e '{flag}' ]; then touch '{flag}'; echo 'Ainda não' >&2; exit 2; fi",
            flag = flag.display()
        ),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pre_compact_block_postpones_the_summary_to_the_next_round() {
    let scene = Scene::new().await;
    scene.hooks(&json!({ "PreCompact": every(&[blocking_once(&scene)]) }));
    roomy_window(&scene);
    let model = format!("anthropic/{WITHOUT_NATIVE}");
    scene.server.reply(said(&long_text(240_000)));
    scene.server.reply(said("Sem resumo."));
    scene
        .server
        .reply(said("<summary>\nResumo da conversa.\n</summary>"));
    scene.server.reply(said("Com resumo."));
    let (thread, _, _) = scene.start("Escreva bastante", &model).await;

    let (postponed, _) = scene.prompt(thread, "Continue", None).await;

    assert!(compactions(&postponed).is_empty());
    assert_eq!(
        first_text(&scene.request(1)),
        "Escreva bastante",
        "o request foi compactado"
    );
    let blocked = (
        HookEvent::PreCompact,
        HookNoticeKind::Blocked,
        "Ainda não".to_owned(),
    );
    assert_eq!(hook_events(&postponed), std::slice::from_ref(&blocked));
    assert_eq!(recorded_notices(&scene, thread).await, [blocked]);

    let (compacted, _) = scene.prompt(thread, "De novo", None).await;

    assert_eq!(compactions(&compacted), [CompactionMethod::Summary]);
    assert_eq!(scene.received("pre").len(), 2);
    assert!(first_text(&scene.request(3)).contains("Resumo da conversa."));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pre_compact_block_does_not_hold_a_thread_that_no_longer_fits_the_window() {
    let scene = Scene::new().await;
    scene.hooks(&json!({ "PreCompact": every(&[scene.recording(
        "pre",
        "echo 'Nunca' >&2; exit 2",
    )]) }));
    scene.small_window();
    let model = format!("anthropic/{WITHOUT_NATIVE}");
    scene.server.reply(said(&long_text(100_000)));
    scene
        .server
        .reply(said("<summary>\nResumo da conversa.\n</summary>"));
    scene.server.reply(said("Continuando."));
    let (thread, _, _) = scene.start("Escreva bastante", &model).await;

    let (events, _) = scene.prompt(thread, "Continue", None).await;

    assert_eq!(compactions(&events), [CompactionMethod::Summary]);
    let noticed = [
        (
            HookEvent::PreCompact,
            HookNoticeKind::Blocked,
            "Nunca".to_owned(),
        ),
        (
            HookEvent::PreCompact,
            HookNoticeKind::Ignored,
            "a thread não cabe mais na janela do modelo, e a compactação seguiu".to_owned(),
        ),
    ];
    assert_eq!(hook_events(&events), noticed);
    assert_eq!(recorded_notices(&scene, thread).await, noticed);
    assert_no_empty_message(&scene.request(2));
}

/// Um modelo da Anthropic com a compactação nativa.
const NATIVE: &str = "claude-sonnet-5-5";

#[tokio::test(flavor = "multi_thread")]
async fn with_the_jev_pre_compact_fires_before_it_and_a_block_postpones_every_compaction() {
    let server = TestServer::start().await;
    let system_one = TestServer::start().await;
    let base_url = server.base_url();
    let env = Env::with(&server, move |options| {
        options.with_env(move |name| match name {
            "ANTHROPIC_API_KEY" => Some(KEY.to_owned()),
            "ANTHROPIC_BASE_URL" => Some(base_url.clone()),
            "TYPESAFE_API_KEY" => Some("chave-da-typesafe".to_owned()),
            _ => None,
        })
    })
    .await;
    let scene = Scene::with(server, env);
    scene.settings(
        &json!({ "PreCompact": every(&[scene.recording("pre", "echo 'Agora não' >&2; exit 2")]) }),
        json!({ "compaction": {
            "method": "jev",
            "jev": { "url": format!("{}/v1/systemone", system_one.base_url()) },
        } }),
    );
    let mut model = listed(NATIVE, 32_000);
    model["max_input_tokens"] = json!(70_000);
    scene
        .server
        .always("GET", "/v1/models", listing(vec![model]));
    scene.server.reply(said(&long_text(240_000)));
    scene.server.reply(said("Sem compactar."));
    let (thread, _, _) = scene
        .start("Escreva bastante", &format!("anthropic/{NATIVE}"))
        .await;

    let (events, _) = scene.prompt(thread, "Continue", None).await;

    let inputs = scene.received("pre");
    assert_eq!(inputs.len(), 1, "{inputs:?}");
    assert_eq!(inputs[0]["trama_compaction_method"], "jev");
    assert!(compactions(&events).is_empty());
    assert!(system_one.fixed_requests().is_empty(), "o Jev foi chamado");
    assert!(
        scene.request(1).get("context_management").is_none(),
        "a compactação nativa foi pedida no lugar do Jev"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn post_compact_fires_after_the_summary_with_the_method_and_the_summary() {
    let scene = Scene::new().await;
    scene.hooks(&json!({ "PostCompact": [{
        "matcher": "auto",
        "hooks": [scene.recording("post", "echo 'sem efeito'")],
    }] }));
    scene.small_window();
    let model = format!("anthropic/{WITHOUT_NATIVE}");
    scene.server.reply(said(&long_text(100_000)));
    scene
        .server
        .reply(said("<summary>\nResumo da conversa.\n</summary>"));
    scene.server.reply(said("Continuando."));
    let (thread, _, _) = scene.start("Escreva bastante", &model).await;
    assert!(scene.received("post").is_empty());

    let (events, _) = scene.prompt(thread, "Continue", None).await;

    let inputs = scene.received("post");
    assert_eq!(inputs.len(), 1, "{inputs:?}");
    assert_eq!(inputs[0]["hook_event_name"], "PostCompact");
    assert_eq!(inputs[0]["trigger"], "auto");
    assert_eq!(inputs[0]["compact_summary"], "Resumo da conversa.");
    assert_eq!(inputs[0]["trama_compaction_method"], "summary");
    assert!(hook_events(&events).is_empty(), "{events:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn after_a_native_compaction_pre_and_post_compact_fire_together_and_nothing_blocks_it() {
    let scene = Scene::new().await;
    scene.hooks(&json!({
        "PreCompact": every(&[scene.recording_into(
            "pre",
            "compact",
            "echo 'Ainda não' >&2; exit 2",
        )]),
        "PostCompact": every(&[scene.recording_into("post", "compact", "")]),
    }));
    scene.server.reply(Reply::sse(
        message_start("msg_1", 12)
            + &compaction_block(0, Some("Resumo da conversa."))
            + &text_block(1, &["Primeira"])
            + &message_end("end_turn", 3),
    ));
    scene.server.reply(said("Segunda"));

    let handle = scene.env.start("Oi").await;
    let thread = handle.thread();
    let (events, _) = finish(handle).await;

    let inputs = scene.received("compact");
    let fired: Vec<&Value> = inputs
        .iter()
        .map(|input| &input["hook_event_name"])
        .collect();
    assert_eq!(fired, ["PreCompact", "PostCompact"]);
    for input in &inputs {
        assert_eq!(input["trigger"], "auto");
        assert_eq!(input["trama_compaction_method"], "anthropic");
    }
    assert_eq!(inputs[0]["custom_instructions"], Value::Null);
    assert_eq!(inputs[1]["compact_summary"], "Resumo da conversa.");
    assert_eq!(compactions(&events), [CompactionMethod::Anthropic]);
    let noticed = [
        (
            HookEvent::PreCompact,
            HookNoticeKind::Blocked,
            "Ainda não".to_owned(),
        ),
        (
            HookEvent::PreCompact,
            HookNoticeKind::Ignored,
            "o provider já tinha compactado a thread".to_owned(),
        ),
    ];
    assert_eq!(hook_events(&events), noticed);
    assert_eq!(recorded_notices(&scene, thread).await, noticed);

    scene.prompt(thread, "De novo", None).await;

    assert_eq!(
        scene.request(1)["messages"][0]["content"][0],
        json!({ "type": "compaction", "content": "Resumo da conversa." }),
        "o bloqueio desfez a compactação"
    );
    assert_no_empty_message(&scene.request(1));
}
