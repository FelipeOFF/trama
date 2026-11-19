//! Os pedidos do Claude Agent no `trama run` (H23, G12, G13).
//!
//! Num terminal interativo, cada pedido de permissão ou elicitation vira uma pergunta, uma de cada
//! vez, numa thread própria que lê as teclas do stdin enquanto o turno segue. Um pedido de que o
//! agente desiste, ou que o fim do turno interrompe, deixa de ser perguntado. Sem terminal, ou
//! com `--json`, quem mostra o pedido é o [`Output`](crate::output::Output), e ele vai ao agente
//! como `cancelled`.

use std::collections::HashSet;
use std::io::{self, Write};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;

use trama_runtime::{
    ElicitationAnswer, ElicitationPrompt, PermissionAnswer, PermissionPrompt, RequestId, TurnEvent,
};

use crate::output::Output;
use crate::questions::{self, Reply};
use crate::terminal::{self, Terminal};

/// Um pedido à espera da pessoa.
enum Request {
    Permission(Box<PermissionPrompt>),
    Elicitation(Box<ElicitationPrompt>),
}

impl Request {
    fn id(&self) -> RequestId {
        match self {
            Self::Permission(prompt) => prompt.request().id.clone(),
            Self::Elicitation(prompt) => prompt.request().id.clone(),
        }
    }
}

/// Os pedidos que deixaram de valer.
#[derive(Default)]
struct Closed {
    withdrawn: HashSet<RequestId>,
    /// O turno terminou: nenhum pedido vale mais.
    all: bool,
}

/// Quem pergunta à pessoa no terminal.
pub struct Asker {
    requests: Option<mpsc::Sender<Request>>,
    closed: Arc<Mutex<Closed>>,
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
        let closed = Arc::new(Mutex::new(Closed::default()));
        let shared = Arc::clone(&closed);
        let worker = std::thread::Builder::new()
            .name("trama-questions".to_owned())
            .spawn(move || {
                for request in queue {
                    answer(request, &shared);
                }
            })?;
        Ok(Self {
            requests: Some(requests),
            closed,
            worker: Some(worker),
        })
    }

    /// Fica com os eventos que são pedidos ou desistências do agente; devolve os outros.
    pub fn take(&self, event: TurnEvent) -> Option<TurnEvent> {
        let request = match event {
            TurnEvent::Permission(prompt) => Request::Permission(Box::new(prompt)),
            TurnEvent::Elicitation(prompt) => Request::Elicitation(Box::new(prompt)),
            TurnEvent::Withdrawn(id) => {
                lock(&self.closed).withdrawn.insert(id);
                return None;
            }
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
        lock(&self.closed).all = true;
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
            if matches!(event, TurnEvent::Permission(_) | TurnEvent::Elicitation(_)) {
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

fn lock(closed: &Mutex<Closed>) -> std::sync::MutexGuard<'_, Closed> {
    closed.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Pergunta o pedido à pessoa e manda a resposta ao agente.
fn answer(request: Request, closed: &Mutex<Closed>) {
    let id = request.id();
    let valid = || {
        let closed = lock(closed);
        !closed.all && !closed.withdrawn.contains(&id)
    };
    if !valid() {
        return;
    }
    let mut err = io::stderr();
    // Sem o terminal, o pedido sai de cena sem resposta e vai ao agente como `cancelled`.
    let Ok(mut keys) = Terminal::open(valid) else {
        return;
    };
    let interrupted = match request {
        Request::Permission(prompt) => settle(
            questions::permission(prompt.request(), &mut keys, &mut err),
            PermissionAnswer::Dismissed,
            |answer| prompt.answer(answer),
        ),
        Request::Elicitation(prompt) => settle(
            questions::elicitation(prompt.request(), &mut keys, &mut err),
            ElicitationAnswer::Cancel,
            |answer| prompt.answer(answer),
        ),
    };
    drop(keys);
    if interrupted {
        terminal::interrupt();
    }
}

/// Manda ao agente a resposta da pessoa, ou `cancelled` num Ctrl-C, e diz se houve Ctrl-C. Uma
/// resposta que não vai ao agente, porque o pedido não está mais aberto, não muda o turno.
fn settle<T, E>(reply: Reply<T>, cancelled: T, send: impl Fn(T) -> Result<(), E>) -> bool {
    match reply {
        Reply::Answer(answer) => {
            let _ = send(answer);
            false
        }
        Reply::Interrupted => {
            let _ = send(cancelled);
            true
        }
        Reply::Stopped => false,
    }
}
