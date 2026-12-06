//! O que entra num turno e o que sai dele: o prompt, os eventos e o desfecho.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use trama_acp::RequestId;
use trama_core::external::ExternalEvent;
use trama_core::{
    CacheEvent, CompactionMethod, ContentBlock, FailureCategory, HookNotice, MachineLoad, Message,
    QueuedMessage, SettingsChange, ThreadId, Timestamp, Turn, TurnId,
};
use trama_db::{CheckoutThread, SyncWarning, TurnRecord};
use trama_llm::CancellationToken;

use crate::settings::Rejected;
use crate::{ElicitationPrompt, McpElicitationPrompt, ModelSpec, PermissionPrompt, RuntimeError};

/// O que a pessoa manda a uma thread: os blocos e, quando ela escolhe, o modelo do turno.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Prompt {
    content: Vec<ContentBlock>,
    model: Option<ModelSpec>,
    checkout: Option<crate::CheckoutMode>,
    #[serde(skip)]
    pub(crate) pending_delivery: Option<trama_db::PendingDelivery>,
}

impl Prompt {
    /// Um prompt com estes blocos.
    pub const fn new(content: Vec<ContentBlock>) -> Self {
        Self {
            content,
            model: None,
            checkout: None,
            pending_delivery: None,
        }
    }

    /// O prompt que abre uma thread nova no modo de checkout dado, no lugar do da setting
    /// `workspace.new_thread_checkout` (K14). Numa thread que já existe, o modo não muda.
    #[must_use]
    pub const fn with_checkout(mut self, mode: crate::CheckoutMode) -> Self {
        self.checkout = Some(mode);
        self
    }

    /// O modo de checkout pedido para a thread nova.
    pub const fn checkout(&self) -> Option<crate::CheckoutMode> {
        self.checkout
    }

    /// The persisted drafts this prompt delivers, which may belong to the parent of a fork.
    #[must_use]
    pub fn with_pending_comments(
        mut self,
        thread: trama_core::ThreadId,
        groups: Vec<trama_core::CommentGroup>,
    ) -> Self {
        if !groups.is_empty() {
            self.pending_delivery = Some(trama_db::PendingDelivery { thread, groups });
        }
        self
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

    pub(crate) fn content_mut(&mut self) -> &mut [ContentBlock] {
        &mut self.content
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
    /// A completed tool's result and timing are now in the transcript.
    ToolFinished {
        id: String,
        content: String,
        is_error: bool,
        duration_ms: u64,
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
    /// O turno leu a fila da thread (H21): cada mensagem dela virou uma mensagem `user` do turno,
    /// nesta ordem, e o próximo request a leva ao modelo.
    QueueRead { messages: Vec<Message> },
    /// The agent's background commands that ended (#175): the `user` message with their
    /// `<terminal-notification>`s, which the next request takes to the model.
    TerminalUpdates { message: Message },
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
    /// Um servidor MCP pergunta algo à pessoa no meio de uma chamada (I37). Sem resposta, a
    /// pergunta vai ao servidor como `decline` quando o último clone dela sai de cena.
    McpElicitation(McpElicitationPrompt),
    /// O agente avisou que a página de uma elicitation em url terminou.
    ElicitationComplete { elicitation_id: String },
    /// O agente desistiu de um pedido antes da resposta; ele não espera mais a resposta.
    Withdrawn(RequestId),
    /// Um subagente do agente externo começou a trabalhar: a thread filha dele, ligada à thread
    /// mãe, abriu um turno (H11).
    ChildStarted {
        /// A thread filha.
        thread: ThreadId,
        /// A thread mãe: a do turno ou a de outro subagente.
        parent: ThreadId,
        /// O título que o subagente deu a ela, se deu.
        title: Option<String>,
    },
    /// Uma atualização na sessão de um subagente, como um pedaço da resposta ou o card de uma tool
    /// call. Ela já está aplicada ao turno da thread filha dele, e não ao turno da mãe (H11).
    Child {
        /// A thread filha.
        thread: ThreadId,
        event: ExternalEvent,
    },
    /// O turno terminou, e a fila da thread abriu o próximo com as mensagens que sobraram nela
    /// (D15). O mesmo handle executa o turno novo: os eventos seguintes são dele, e cancelar passa
    /// a cancelar ele.
    NextTurn {
        /// O turno que terminou, como ficou gravado.
        ended: Turn,
        /// O turno que a fila abriu, com as mensagens dela.
        next: Box<TurnRecord>,
    },
    /// O checkout foi sincronizado com a árvore depois do turno do agente externo (G04), com os
    /// avisos do sync.
    Synced { warnings: Vec<SyncWarning> },
    /// O sync do checkout depois do turno do agente externo falhou; as mudanças dele entram no
    /// próximo sync.
    SyncFailed { message: String },
    /// Um hook mudou o turno (I19): bloqueou, acrescentou contexto, avisou, reescreveu ou falhou.
    /// O aviso também fica no transcript, redigido.
    Hook(HookNotice),
    /// Uma mudança nas settings não vale, e o turno segue com o que valia antes (H53): um arquivo
    /// que mudou para uma versão que não vale, que fica na última versão válida, ou um valor que o
    /// turno não consegue usar. Cada problema diz a chave e o arquivo. Sai uma vez por mudança.
    SettingsRejected { problems: Vec<String> },
    /// Um arquivo de settings da thread mudou os hooks, o `disableAllHooks` ou os servidores MCP
    /// (I46): o aviso traz o valor novo de cada chave, sem o que pode trazer um token, e se um hook
    /// `ConfigChange` barrou a mudança. Ele também fica no transcript. Sai uma vez por mudança.
    SettingsChanged(SettingsChange),
    /// Uma parte dos hooks de uma fonte não vale e fica de fora da rodada, e os outros hooks
    /// rodam: um evento, um grupo ou um hook que não vale, um arquivo do Claude Code que não é um
    /// objeto JSON ou um `disableAllHooks` que não é `true` nem `false`. Cada problema diz o que
    /// ficou de fora e o arquivo. Sai uma vez por turno.
    HooksLeftOut { problems: Vec<String> },
    /// Um servidor MCP declarado fica de fora do turno, e os outros conectam: um de um transporte
    /// que o Trama não fala, como SSE ou WebSocket. Cada problema diz o servidor, o arquivo e o
    /// motivo. Sai uma vez por turno.
    McpServersLeftOut { problems: Vec<String> },
    /// Um `${NOME}` dos headers de um hook `http` ficou vazio: o segredo do cofre não está
    /// liberado para o workspace da fonte do hook (I55), ou não pôde ser lido. O aviso diz o
    /// segredo, o hook e, sem liberação, o comando que libera. Sai uma vez por turno.
    SecretWithheld { warning: String },
    /// A conferência de um ambiente citado no prompt deixou um aviso, e o turno abriu (J27): a
    /// branch ou o commit do checkout remoto diferentes dos locais, um repositório que falta do
    /// lado de lá, o ambiente de login que caiu no da sessão ou uma reconexão. Sai uma vez por
    /// turno.
    EnvironmentNotice { notice: String },
    /// Outras threads têm turno aberto e reserva viva no mesmo checkout (#127, K07): sai quando o
    /// turno abre com elas e, no meio do turno, quando o conjunto muda, inclusive para vazio
    /// quando a thread fica sozinha. Cada família de threads vem uma vez, pela raiz, na ordem em
    /// que as raízes nasceram.
    CheckoutThreads { threads: Vec<CheckoutThread> },
    /// Um request da conversa que devia ler o cache do prompt não leu nada, e a quebra é certa
    /// (J36): o request levava um marcador explícito, o anterior do mesmo modelo leu ou gravou
    /// cache e começou dentro do TTL. O evento também fica no transcript.
    CacheBreak(CacheEvent),
    /// O nível de uso de algum recurso da máquina mudou (K28 do grill do M5b): os recursos fora
    /// do `ok`, os turnos abertos e os núcleos. Sem recursos, o uso voltou ao normal. Sai só na
    /// mudança, nunca a cada amostra.
    MachineLoad(MachineLoad),
    /// Um aviso do checkout isolado da thread (#129): onde a cópia nasceu, por que a thread ficou
    /// em `local`, as mudanças não commitadas que ficaram na pasta original ou um prepare que
    /// falhou. O texto é para a pessoa.
    IsolationNotice { notice: String },
    /// Uma tool do Trama pede a confirmação da pessoa antes de rodar, como a `merge_checkout`
    /// (K11). Sem resposta, a tool não roda quando o último clone do pedido sai de cena.
    Confirmation(crate::ConfirmationPrompt),
    /// The turn's model does not read images, so the images the person sent in the turn went as
    /// a note (L40). Sent once per turn.
    ImagesNotSent { count: usize },
}

impl From<Rejected> for TurnEvent {
    fn from(rejected: Rejected) -> Self {
        Self::SettingsRejected {
            problems: rejected.problems,
        }
    }
}

/// O que aconteceu com um prompt mandado a uma thread que já existe.
#[derive(Debug)]
#[must_use]
pub enum Sent {
    /// O prompt abriu um turno, que este runtime executa.
    Started(TurnHandle),
    /// A thread tinha um turno aberto, e o prompt entrou no fim da fila dela (D15). Quem executa
    /// o turno aberto a lê.
    Queued(QueuedMessage),
}

impl Sent {
    /// O turno, se o prompt abriu um.
    pub fn started(self) -> Option<TurnHandle> {
        match self {
            Self::Started(handle) => Some(handle),
            Self::Queued(_) => None,
        }
    }

    /// A mensagem na fila, se o prompt entrou nela.
    pub fn queued(self) -> Option<QueuedMessage> {
        match self {
            Self::Queued(queued) => Some(queued),
            Self::Started(_) => None,
        }
    }
}

/// O cancelamento do turno que um handle executa agora. Cada turno que a fila abre ganha o seu,
/// e um pedido de cancelamento vale só para o turno em curso.
#[derive(Debug, Clone)]
pub struct TurnCancellation(Arc<Mutex<(TurnId, CancellationToken)>>);

impl TurnCancellation {
    pub(crate) fn new(turn: TurnId) -> Self {
        Self(Arc::new(Mutex::new((turn, CancellationToken::new()))))
    }

    /// Cancels the indicated turn if this handle still runs it.
    pub fn cancel_turn(&self, turn: TurnId) {
        let current = self.lock();
        if current.0 == turn {
            current.1.cancel();
        }
    }

    /// Cancela o turno em curso.
    fn cancel(&self) {
        self.current().cancel();
    }

    /// O cancelamento do turno em curso.
    pub(crate) fn current(&self) -> CancellationToken {
        self.lock().1.clone()
    }

    /// Passa ao turno seguinte, com um cancelamento novo, e o devolve.
    pub(crate) fn renew(&self, turn: TurnId) -> CancellationToken {
        let token = CancellationToken::new();
        *self.lock() = (turn, token.clone());
        token
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, (TurnId, CancellationToken)> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Como um turno terminou.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct TurnOutcome {
    /// O turno como ficou gravado: o estado final, o motivo de parada ou a falha e o uso.
    pub turn: Turn,
}

/// Um turno em execução: os eventos dele enquanto anda, o cancelamento e o desfecho.
///
/// Quando a fila da thread abre o próximo turno no fim deste ([`TurnEvent::NextTurn`]), o handle
/// segue com ele, até a thread ficar sem turno aberto para este runtime executar.
#[derive(Debug)]
pub struct TurnHandle {
    thread: ThreadId,
    turn: TurnId,
    events: mpsc::UnboundedReceiver<TurnEvent>,
    cancel: TurnCancellation,
    task: JoinHandle<Result<TurnOutcome, RuntimeError>>,
}

impl TurnHandle {
    pub(crate) const fn new(
        thread: ThreadId,
        turn: TurnId,
        events: mpsc::UnboundedReceiver<TurnEvent>,
        cancel: TurnCancellation,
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

    /// O turno que o prompt abriu, o primeiro que o handle executa.
    pub const fn turn(&self) -> TurnId {
        self.turn
    }

    /// O próximo evento do turno, ou `None` depois que ele terminou.
    pub async fn next_event(&mut self) -> Option<TurnEvent> {
        self.events.recv().await
    }

    /// Cancela o turno em curso: a resposta ou a espera do limite de uso para, cada tool que roda
    /// recebe a saída de cancelamento, o parcial fica gravado e o turno termina `cancelled` (H22).
    /// O turno que a fila abre no fim dele é executado do mesmo jeito.
    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    /// Returns a control for cancelling a specific turn independently of the event reader.
    pub fn cancellation(&self) -> TurnCancellation {
        self.cancel.clone()
    }

    /// Whether the turn ended, with the ones the queue opened after it.
    pub(crate) fn is_finished(&self) -> bool {
        self.task.is_finished()
    }

    /// Espera o turno terminar, com os que a fila abriu depois dele, e devolve o desfecho do último.
    /// Os eventos que ainda não foram lidos são descartados.
    pub async fn outcome(self) -> Result<TurnOutcome, RuntimeError> {
        drop(self.events);
        self.task.await.map_err(|_| RuntimeError::Stopped)?
    }
}

#[cfg(test)]
mod tests {
    use super::{TurnCancellation, TurnId};

    #[test]
    fn cancellation_for_the_previous_turn_does_not_reach_its_successor() {
        let first = TurnId::new();
        let second = TurnId::new();
        let cancellation = TurnCancellation::new(first);
        let first_token = cancellation.current();
        cancellation.cancel_turn(first);
        assert!(first_token.is_cancelled());

        let second_token = cancellation.renew(second);
        cancellation.cancel_turn(first);
        assert!(!second_token.is_cancelled());
        cancellation.cancel_turn(second);
        assert!(second_token.is_cancelled());
    }
}
