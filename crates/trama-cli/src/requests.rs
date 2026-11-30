//! Os pedidos do Claude Agent e as perguntas dos servidores MCP no `trama run` (H23, G12, G13,
//! I37).
//!
//! Num terminal interativo, cada pedido de permissão ou elicitation vira uma pergunta, uma de cada
//! vez, numa thread própria que lê as teclas do stdin enquanto o turno segue. Um pedido de que o
//! agente desiste, ou que o fim do turno interrompe, deixa de ser perguntado. Sem terminal, ou
//! com `--json`, quem mostra o pedido é o [`Output`](crate::output::Output), e ele vai ao agente
//! como `cancelled`, ou ao servidor MCP como `decline`.
//!
//! Running alone without a terminal, the CLI leaves each request to the open app instead (#180),
//! as the reference does when the CLI is a client of its app: the request waits for the app's
//! answer, the first answer counts, and with no app open it is cancelled as before.

use std::collections::HashMap;
use std::io::{self, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread::JoinHandle;

use trama_runtime::{
    ConfirmationPrompt, ElicitationPrompt, McpElicitationPrompt, PermissionPrompt, Runtime,
    TurnEvent,
};

use crate::output::Output;
use crate::questions::{self, Reply};
use crate::terminal::{self, Terminal};

/// Um pedido à espera da pessoa.
pub enum Request {
    Permission(Box<PermissionPrompt>),
    Elicitation(Box<ElicitationPrompt>),
    McpElicitation(Box<McpElicitationPrompt>),
    Confirmation(Box<ConfirmationPrompt>),
}

/// Whether the event is a request that waits for the person.
pub const fn is_request(event: &TurnEvent) -> bool {
    matches!(
        event,
        TurnEvent::Permission(_)
            | TurnEvent::Elicitation(_)
            | TurnEvent::McpElicitation(_)
            | TurnEvent::Confirmation(_)
    )
}

/// The requests this process left to the app, while it waits for their answers there (#180).
pub struct LeftToApp {
    runtime: Runtime,
    next: u64,
    shown: HashMap<u64, TurnEvent>,
    heard: tokio::sync::mpsc::UnboundedSender<(u64, bool)>,
    hearing: tokio::sync::mpsc::UnboundedReceiver<(u64, bool)>,
    waiting: tokio::task::JoinSet<()>,
}

/// Reads requests from the subagents and the turns their reports wake in the local CLI.
pub struct Background {
    runtime: Runtime,
    changes: tokio::sync::broadcast::Receiver<trama_runtime::InstanceEvent>,
    send: tokio::sync::mpsc::UnboundedSender<TurnEvent>,
    events: tokio::sync::mpsc::UnboundedReceiver<TurnEvent>,
    following: tokio::task::JoinSet<()>,
}

impl Background {
    pub fn new(runtime: Runtime) -> Self {
        let changes = runtime.subscribe();
        let (send, events) = tokio::sync::mpsc::unbounded_channel();
        Self {
            runtime,
            changes,
            send,
            events,
            following: tokio::task::JoinSet::new(),
        }
    }

    pub async fn next(&mut self) -> TurnEvent {
        loop {
            while self.following.try_join_next().is_some() {}
            for mut turn in self.runtime.take_native_turns() {
                let send = self.send.clone();
                self.following.spawn(async move {
                    while let Some(event) = turn.next_event().await {
                        if is_request(&event) {
                            let _ = send.send(event);
                        }
                    }
                });
            }
            tokio::select! {
                Some(event) = self.events.recv() => return event,
                result = self.changes.recv() => {
                    if matches!(result, Err(tokio::sync::broadcast::error::RecvError::Closed)) {
                        return std::future::pending().await;
                    }
                }
            }
        }
    }
}

impl LeftToApp {
    pub fn new(runtime: Runtime) -> Self {
        let (heard, hearing) = tokio::sync::mpsc::unbounded_channel();
        Self {
            runtime,
            next: 0,
            shown: HashMap::new(),
            heard,
            hearing,
            waiting: tokio::task::JoinSet::new(),
        }
    }

    /// Leaves the request to the app; it shows once the CLI knows whether the app heard it.
    pub fn leave(&mut self, event: TurnEvent) {
        while self.waiting.try_join_next().is_some() {}
        let key = self.next;
        self.next += 1;
        self.shown.insert(key, event.clone());
        let runtime = self.runtime.clone();
        let heard = self.heard.clone();
        self.waiting.spawn(async move {
            runtime
                .wait_for_app(event, move |open| {
                    let _ = heard.send((key, open));
                })
                .await;
        });
    }

    /// The next request the CLI can show, with whether the app heard it.
    pub async fn heard(&mut self) -> (TurnEvent, bool) {
        loop {
            match self.hearing.recv().await {
                Some((key, open)) => {
                    if let Some(event) = self.shown.remove(&key) {
                        return (event, open);
                    }
                }
                None => std::future::pending().await,
            }
        }
    }
}

impl Request {
    fn is_pending(&self) -> bool {
        match self {
            Self::Permission(prompt) => prompt.is_pending(),
            Self::Elicitation(prompt) => prompt.is_pending(),
            Self::McpElicitation(prompt) => prompt.is_pending(),
            Self::Confirmation(prompt) => prompt.is_pending(),
        }
    }
}

/// Quem pergunta à pessoa no terminal.
pub struct Asker {
    requests: Option<mpsc::Sender<Request>>,
    interruptions: tokio::sync::mpsc::UnboundedReceiver<Request>,
    closed: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl Asker {
    /// Quem pergunta nos pedidos do turno: só num terminal interativo e sem `--json` (H23).
    pub fn for_turn(json: bool) -> Option<Self> {
        if json || !terminal::interactive() {
            return None;
        }
        Self::start().ok()
    }

    /// Começa a perguntar no terminal do stdin.
    fn start() -> io::Result<Self> {
        let (requests, queue) = mpsc::channel();
        let (interruptions, interrupted) = tokio::sync::mpsc::unbounded_channel();
        let closed = Arc::new(AtomicBool::new(false));
        let shared = Arc::clone(&closed);
        let worker = std::thread::Builder::new()
            .name("trama-questions".to_owned())
            .spawn(move || {
                for request in queue {
                    if answer(&request, &shared) {
                        let _ = interruptions.send(request);
                    }
                }
            })?;
        Ok(Self {
            requests: Some(requests),
            interruptions: interrupted,
            closed,
            worker: Some(worker),
        })
    }

    /// Um Ctrl-C mantém o pedido aberto até quem executa o turno cancelar. Descartar o pedido
    /// depois disso responde `cancelled`, sem deixar o agente concluir antes do cancelamento.
    pub async fn interrupted(&mut self) -> Request {
        match self.interruptions.recv().await {
            Some(request) => request,
            None => std::future::pending().await,
        }
    }

    /// Fica com os eventos que são pedidos ou desistências do agente; devolve os outros.
    pub fn take(&self, event: TurnEvent) -> Option<TurnEvent> {
        let request = match event {
            TurnEvent::Permission(prompt) => Request::Permission(Box::new(prompt)),
            TurnEvent::Elicitation(prompt) => Request::Elicitation(Box::new(prompt)),
            TurnEvent::McpElicitation(prompt) => Request::McpElicitation(Box::new(prompt)),
            TurnEvent::Confirmation(prompt) => Request::Confirmation(Box::new(prompt)),
            TurnEvent::Withdrawn(_) => return None,
            event => return Some(event),
        };
        if let Some(requests) = &self.requests {
            let _ = requests.send(request);
        }
        None
    }
}

impl Drop for Asker {
    /// O turno terminou: a pergunta aberta para, e o terminal volta ao modo de antes.
    fn drop(&mut self) {
        self.closed.store(true, Ordering::Release);
        drop(self.requests.take());
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// Mostra o evento do turno, ou o passa a quem pergunta quando ele é um pedido do agente. A
/// pergunta começa numa linha própria.
pub fn show<O: Write, E: Write>(
    asker: Option<&Asker>,
    output: &mut Output<O, E>,
    event: TurnEvent,
) {
    let event = match asker {
        Some(asker) => {
            if is_request(&event) {
                output.break_lines();
            }
            asker.take(event)
        }
        None => Some(event),
    };
    if let Some(event) = event {
        output.event(&event);
    }
}

/// Pergunta o pedido à pessoa e manda a resposta ao agente.
fn answer(request: &Request, closed: &AtomicBool) -> bool {
    let valid = || !closed.load(Ordering::Acquire) && request.is_pending();
    if !valid() {
        return false;
    }
    let mut err = io::stderr();
    // Sem o terminal, o pedido sai de cena sem resposta e vai ao agente como `cancelled`.
    let Ok(mut keys) = Terminal::open(valid) else {
        return false;
    };
    let interrupted = match request {
        Request::Permission(prompt) => settle(
            questions::permission(prompt.request(), &mut keys, &mut err),
            |answer| prompt.answer(answer),
        ),
        Request::Elicitation(prompt) => settle(
            questions::elicitation(prompt.request(), &mut keys, &mut err),
            |answer| prompt.answer(answer),
        ),
        Request::McpElicitation(prompt) => settle(
            questions::mcp_elicitation(prompt, &mut keys, &mut err),
            |answer| prompt.answer(answer).then_some(()).ok_or(()),
        ),
        Request::Confirmation(prompt) => settle(
            questions::confirmation(prompt.question(), &mut keys, &mut err),
            |answer| prompt.answer(answer).then_some(()).ok_or(()),
        ),
    };
    drop(keys);
    interrupted
}

/// Manda a resposta da pessoa e diz se houve Ctrl-C. O pedido interrompido espera o cancelamento
/// do turno antes de sair de cena.
fn settle<T, E>(reply: Reply<T>, send: impl Fn(T) -> Result<(), E>) -> bool {
    match reply {
        Reply::Answer(answer) => {
            let _ = send(answer);
            false
        }
        Reply::Interrupted => true,
        Reply::Stopped => false,
    }
}
