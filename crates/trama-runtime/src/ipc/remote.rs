//! The prompts a client of the app's socket rebuilds from the wire (#139): they look like the ones
//! of a turn this process runs, and their answer goes back to the app over the connection.
//!
//! A prompt of the app's turn that the client drops without an answer stays open in the app,
//! where its card still answers it: the client never answers for the person.

use std::sync::{Mutex, PoisonError};

use tokio::sync::{mpsc, oneshot, watch};
use trama_llm::CancellationToken;

use super::wire::Answer;

/// Where a rebuilt prompt sends its answer: the connection to the app, under the prompt's key.
#[derive(Debug, Clone)]
pub struct Remote {
    key: u64,
    answers: mpsc::UnboundedSender<(u64, Answer)>,
    closed: CancellationToken,
    receipt: Option<AnswerReceipt>,
}

/// The result of a reply to a request owned by the standalone CLI.
#[derive(Debug, Clone)]
pub struct AnswerReceipt(watch::Receiver<Option<bool>>);

impl AnswerReceipt {
    pub(crate) const fn new(receiver: watch::Receiver<Option<bool>>) -> Self {
        Self(receiver)
    }

    /// Whether the CLI took the app's reply. Closing the connection without a result is a
    /// rejection.
    pub async fn accepted(mut self) -> bool {
        self.0
            .wait_for(Option::is_some)
            .await
            .is_ok_and(|result| *result == Some(true))
    }
}

impl Remote {
    pub(crate) const fn new(
        key: u64,
        answers: mpsc::UnboundedSender<(u64, Answer)>,
        closed: CancellationToken,
    ) -> Self {
        Self {
            key,
            answers,
            closed,
            receipt: None,
        }
    }

    pub(crate) fn with_receipt(mut self, receipt: AnswerReceipt) -> Self {
        self.receipt = Some(receipt);
        self
    }

    pub(crate) fn receipt(&self) -> Option<AnswerReceipt> {
        self.receipt.clone()
    }

    pub(crate) fn is_pending(&self) -> bool {
        !self.closed.is_cancelled() && !self.answers.is_closed()
    }

    /// Sends the answer to the app; false once the connection is gone.
    pub(crate) fn send(&self, answer: Answer) -> bool {
        self.is_pending() && self.answers.send((self.key, answer)).is_ok()
    }
}

/// Where the answer of a prompt goes, until it gets one.
#[derive(Debug)]
enum Reply<T> {
    /// To the code of this process that asked.
    Here(oneshot::Sender<T>),
    /// To the app, which asked over its socket, in the answer's wire form.
    App(Remote, fn(T) -> Answer),
}

/// The answer a prompt still waits for, divided among its clones. When the last clone leaves
/// without an answer, the code of this process that asked gets `unanswered`; the app gets
/// nothing, and its request stays open.
#[derive(Debug)]
pub struct Waiting<T> {
    reply: Mutex<Option<Reply<T>>>,
    unanswered: fn() -> T,
    /// Fires on the answer, or when the last clone leaves without one (#138).
    settled: CancellationToken,
}

impl<T> Waiting<T> {
    /// The answer goes to `sender`, or `unanswered()` when nobody answers.
    pub(crate) fn here(sender: oneshot::Sender<T>, unanswered: fn() -> T) -> Self {
        Self {
            reply: Mutex::new(Some(Reply::Here(sender))),
            unanswered,
            settled: CancellationToken::new(),
        }
    }

    /// The answer goes to the app, wrapped by `wire`.
    pub(crate) fn app(remote: Remote, wire: fn(T) -> Answer, unanswered: fn() -> T) -> Self {
        Self {
            reply: Mutex::new(Some(Reply::App(remote, wire))),
            unanswered,
            settled: CancellationToken::new(),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Reply<T>>> {
        self.reply.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether the prompt still waits for its answer.
    pub(crate) fn is_pending(&self) -> bool {
        match self.lock().as_ref() {
            Some(Reply::Here(sender)) => !sender.is_closed(),
            Some(Reply::App(remote, _)) => remote.is_pending(),
            None => false,
        }
    }

    /// Sends the answer; false when the prompt no longer waited for one.
    pub(crate) fn send(&self, answer: T) -> bool {
        let reply = self.lock().take();
        let sent = match reply {
            Some(Reply::Here(sender)) => sender.send(answer).is_ok(),
            Some(Reply::App(remote, wire)) => remote.send(wire(answer)),
            None => false,
        };
        if sent {
            self.settled.cancel();
        }
        sent
    }

    /// What fires when the prompt gets its answer, or no clone of it is left.
    pub(crate) fn settled(&self) -> CancellationToken {
        self.settled.clone()
    }

    pub(crate) fn receipt(&self) -> Option<AnswerReceipt> {
        match self.lock().as_ref()? {
            Reply::Here(_) => None,
            Reply::App(remote, _) => remote.receipt(),
        }
    }
}

impl<T> Drop for Waiting<T> {
    fn drop(&mut self) {
        let reply = self.lock().take();
        if let Some(Reply::Here(sender)) = reply {
            let _ = sender.send((self.unanswered)());
        }
        self.settled.cancel();
    }
}
