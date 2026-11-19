//! O que entra num turno e o que sai dele: o prompt, os eventos e o desfecho.

use std::time::Duration;

use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use trama_acp::RequestId;
use trama_core::external::ExternalEvent;
use trama_core::{
    CompactionMethod, ContentBlock, FailureCategory, ThreadId, Timestamp, Turn, TurnId,
};
use trama_db::SyncWarning;
use trama_llm::CancellationToken;

use crate::{ElicitationPrompt, ModelSpec, PermissionPrompt, RuntimeError};

/// O que a pessoa manda a uma thread: os blocos e, quando ela escolhe, o modelo do turno.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prompt {
    content: Vec<ContentBlock>,
    model: Option<ModelSpec>,
}

impl Prompt {
    /// Um prompt com estes blocos.
    pub const fn new(content: Vec<ContentBlock>) -> Self {
        Self {
            content,
            model: None,
        }
    }

    /// O prompt com o modelo do turno, que fica sendo o da thread (H17).
    #[must_use]
    pub fn with_model(mut self, model: ModelSpec) -> Self {
        self.model = Some(model);
        self
    }

    /// O modelo pedido para o turno.
    pub const fn model(&self) -> Option<&ModelSpec> {
        self.model.as_ref()
    }

    /// Um prompt só com texto.
    pub fn text(text: impl Into<String>) -> Self {
        Self::new(vec![ContentBlock::Text { text: text.into() }])
    }

    pub(crate) fn into_content(self) -> Vec<ContentBlock> {
        self.content
    }
}

/// O que acontece num turno enquanto ele anda.
///
/// `index` identifica o bloco dentro da resposta: os pedaços com o mesmo índice são do mesmo
/// bloco.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum TurnEvent {
    /// Um pedaço do texto da resposta.
    Text { index: usize, text: String },
    /// Um pedaço do raciocínio do modelo.
    Thinking { index: usize, text: String },
    /// O modelo pediu uma tool, e ela começou a rodar com o input completo.
    ToolStarted {
        /// O id da chamada.
        id: String,
        /// O nome da tool.
        name: String,
        /// O que a chamada faz, em poucas palavras, como o caminho lido; vazio numa tool que não
        /// existe.
        summary: String,
    },
    /// O request falhou com um erro temporário e vai ser refeito depois da espera. O texto que
    /// chegou desde o início da tentativa foi descartado, e a próxima o substitui (F21). As tools
    /// que a tentativa pediu ficam: as que terminaram, com o resultado, e as que ainda rodavam,
    /// canceladas e sem saída (H14).
    Retrying {
        /// Quantas vezes o request já foi refeito, contando esta: 1 na primeira.
        attempt: u32,
        /// Quanto o turno espera antes de refazer o request.
        wait: Duration,
        /// A categoria da falha da tentativa descartada.
        category: FailureCategory,
        /// A mensagem da falha da tentativa descartada.
        message: String,
    },
    /// O provider avisou um limite de uso com horário de volta: o turno espera em `waiting` até
    /// `resume_at` e volta sozinho nele (H07, D17). Cancelar o turno durante a espera o encerra.
    Waiting { resume_at: Timestamp },
    /// O horário de volta chegou: o turno voltou a `streaming`, e o request é refeito do
    /// transcript.
    Resumed,
    /// A tool `name` rodou com a mesma entrada em 3 rodadas seguidas, sem mudança no disco: o
    /// modelo recebe um aviso no transcript, e mais 2 rodadas sem edição bem-sucedida encerram o
    /// turno (H15).
    RepeatedToolCall { name: String },
    /// Depois do aviso sobre a tool `name`, 2 rodadas passaram sem edição bem-sucedida: o turno
    /// termina `completed`, com o aviso de parada no transcript (H15).
    ToolLoopStopped { name: String },
    /// A thread foi compactada (H18): o marcador está gravado no turno, e os requests seguintes
    /// partem dele.
    Compacted { method: CompactionMethod },
    /// A compactação antes do request falhou, e o request segue sem ela.
    CompactionFailed { message: String },
    /// O Jev não compactou a thread (H25): falhou, faltou a chave da `TypeSafe`, o estado não coube
    /// ou a redução ficou abaixo de 25%. A compactação segue pelo método da referência.
    JevFallback { message: String },
    /// Uma atualização do agente externo, como um pedaço da resposta, o card de uma tool call ou
    /// o plano (G03). Ela já está aplicada ao conteúdo externo do turno.
    External(ExternalEvent),
    /// Um pedido de permissão do agente externo, que espera a escolha (G12).
    Permission(PermissionPrompt),
    /// Uma pergunta do agente externo, que espera a resposta (G13).
    Elicitation(ElicitationPrompt),
    /// O agente avisou que a página de uma elicitation em url terminou.
    ElicitationComplete { elicitation_id: String },
    /// O agente desistiu de um pedido antes da resposta; ele não espera mais a resposta.
    Withdrawn(RequestId),
    /// O checkout foi sincronizado com a árvore depois do turno do agente externo (G04), com os
    /// avisos do sync.
    Synced { warnings: Vec<SyncWarning> },
    /// O sync do checkout depois do turno do agente externo falhou; as mudanças dele entram no
    /// próximo sync.
    SyncFailed { message: String },
}

/// Como um turno terminou.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct TurnOutcome {
    /// O turno como ficou gravado: o estado final, o motivo de parada ou a falha e o uso.
    pub turn: Turn,
}

/// Um turno em execução: os eventos dele enquanto anda, o cancelamento e o desfecho.
#[derive(Debug)]
pub struct TurnHandle {
    thread: ThreadId,
    turn: TurnId,
    events: mpsc::UnboundedReceiver<TurnEvent>,
    cancel: CancellationToken,
    task: JoinHandle<Result<TurnOutcome, RuntimeError>>,
}

impl TurnHandle {
    pub(crate) const fn new(
        thread: ThreadId,
        turn: TurnId,
        events: mpsc::UnboundedReceiver<TurnEvent>,
        cancel: CancellationToken,
        task: JoinHandle<Result<TurnOutcome, RuntimeError>>,
    ) -> Self {
        Self {
            thread,
            turn,
            events,
            cancel,
            task,
        }
    }

    /// A thread do turno.
    pub const fn thread(&self) -> ThreadId {
        self.thread
    }

    /// O turno.
    pub const fn turn(&self) -> TurnId {
        self.turn
    }

    /// O próximo evento do turno, ou `None` depois que ele terminou.
    pub async fn next_event(&mut self) -> Option<TurnEvent> {
        self.events.recv().await
    }

    /// Cancela o turno: a resposta ou a espera do limite de uso para, cada tool que roda recebe a
    /// saída de cancelamento, o parcial fica gravado e o turno termina `cancelled` (H22).
    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    /// Espera o turno terminar e devolve o desfecho. Os eventos que ainda não foram lidos são
    /// descartados.
    pub async fn outcome(self) -> Result<TurnOutcome, RuntimeError> {
        drop(self.events);
        self.task.await.map_err(|_| RuntimeError::Stopped)?
    }
}
