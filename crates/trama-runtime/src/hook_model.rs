//! O modelo que responde aos hooks `prompt` de uma thread (I16 do grill do M4b, H19 do M4).
//!
//! O hook usa o `model` dele, se tem um; senão, o modelo da thread, e num provider sem pedido
//! auxiliar, o modelo padrão, como o título da thread. O `model` do hook é
//! `provider/modelo[effort=NÍVEL]`, como a setting `model`; um id sem provider, como os do Claude
//! Code, é um modelo da Anthropic. O pedido leva o texto do hook numa mensagem `user`, sem tools e
//! sem raciocínio, e a resposta volta em texto. Uma falha do catálogo, do request ou da escolha do
//! modelo volta como o motivo, para o hook falhar.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use trama_core::{ContentBlock, Message, MessageId, ModelRef, Purpose, Role, ThreadId, TurnId};
use trama_db::RequestRound;
use trama_hooks::{PromptRequest, PromptSource};
use trama_llm::{Intent, Request};

use crate::auxiliary::{self, Origin};
use crate::model::{ModelSpec, TurnModel};
use crate::runtime::Inner;
use crate::thread_title::SentModel;

/// O provider de um `model` sem provider: os modelos do Claude Code são da Anthropic.
const CLAUDE_CODE_PROVIDER: &str = "anthropic";

/// O limite de saída do pedido: a decisão e o motivo cabem com folga.
const PROMPT_TOKENS: u32 = 4_096;

/// O motivo da falha de um hook `prompt` quando nenhum modelo pode responder.
const NO_MODEL: &str = "nenhum modelo pode responder ao hook: o da thread não ficou pronto ou não \
    aceita pedido auxiliar, e nenhum provider com credencial aceita";

/// O modelo dos hooks `prompt` de uma thread.
#[derive(Clone)]
pub struct HookModel {
    inner: Arc<Inner>,
    /// A raiz do workspace de onde vêm as settings da thread.
    settings_root: Option<PathBuf>,
    thread: ThreadId,
    /// O modelo da thread.
    model: ModelRef,
    /// O que o turno ou o envio já prepararam dele.
    known: SentModel,
    /// O turno que dispara os hooks e a rodada em curso dele; nenhum antes de o turno existir, como
    /// no `UserPromptSubmit`.
    turn: Option<(TurnId, Arc<AtomicU32>)>,
}

impl std::fmt::Debug for HookModel {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("HookModel")
            .field("thread", &self.thread)
            .field("model", &self.model)
            .finish_non_exhaustive()
    }
}

impl HookModel {
    /// O modelo dos hooks da thread `thread`, no modelo `model`, com as settings do workspace em
    /// `settings_root`.
    pub const fn new(
        inner: Arc<Inner>,
        settings_root: Option<PathBuf>,
        thread: ThreadId,
        model: ModelRef,
        known: SentModel,
    ) -> Self {
        Self {
            inner,
            settings_root,
            thread,
            model,
            known,
            turn: None,
        }
    }

    /// O mesmo modelo, para os hooks do turno `turn`, que está na rodada de `round`.
    #[must_use]
    pub fn in_turn(mut self, turn: TurnId, round: Arc<AtomicU32>) -> Self {
        self.turn = Some((turn, round));
        self
    }

    /// A interface com que os hooks `prompt` pedem a decisão ao modelo.
    pub fn source(&self) -> PromptSource {
        let model = self.clone();
        Arc::new(move |request| {
            let model = model.clone();
            Box::pin(async move { model.ask(request).await })
        })
    }

    async fn ask(&self, request: PromptRequest) -> Result<String, String> {
        let model = self.choose(request.model.as_deref()).await?;
        let message = Message {
            id: MessageId::new(),
            thread_id: self.thread,
            turn_id: TurnId::new(),
            seq: 0,
            role: Role::User,
            // A entrada do hook, como o prompt da pessoa no `UserPromptSubmit`, vai redigida.
            content: vec![ContentBlock::Text {
                text: self
                    .inner
                    .secrets
                    .redactions()
                    .text(&request.prompt)
                    .into_owned(),
            }],
            created_at: self.inner.clock.now(),
        };
        let output = model.max_output_tokens().min(PROMPT_TOKENS);
        let mut asked = Request::new(&model.model.id, vec![message], output);
        asked.system = Some(request.system);
        asked.thinking = model.model.thinking_off();
        asked.intent = Intent::Summary;
        asked.purpose = Purpose::HookPrompt;
        asked.thread = Some(self.thread);
        let origin = Origin {
            thread: Some(self.thread),
            round: self.turn.as_ref().map(|(turn, round)| RequestRound {
                turn: *turn,
                index: round.load(Ordering::Relaxed),
            }),
        };
        let content = auxiliary::answer(&self.inner, origin, &model, asked).await?;
        Ok(auxiliary::text(&content))
    }

    /// O modelo do pedido: o `declared` no hook, ou o da thread, ou o padrão.
    async fn choose(&self, declared: Option<&str>) -> Result<TurnModel, String> {
        let inner = &self.inner;
        let settings = inner
            .live_settings(self.settings_root.as_deref())
            .map_err(|error| error.to_string())?;
        let chosen = match declared {
            Some(declared) => {
                let spec = spec(declared)?;
                auxiliary::prepared(inner, &settings, &spec, None).await
            }
            None => auxiliary::model(inner, &settings, &self.model, self.known.clone()).await,
        };
        chosen
            .map_err(|error| error.to_string())??
            .ok_or_else(|| NO_MODEL.to_owned())
    }
}

/// O modelo que o hook declara: `provider/modelo`, ou só o id de um modelo da Anthropic.
fn spec(declared: &str) -> Result<ModelSpec, String> {
    let text = if declared.contains('/') {
        declared.to_owned()
    } else {
        format!("{CLAUDE_CODE_PROVIDER}/{declared}")
    };
    text.parse()
        .map_err(|error| format!("o `model` do hook não vale: {error}"))
}
