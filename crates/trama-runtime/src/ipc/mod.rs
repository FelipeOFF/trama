//! The app's socket (L02, #139): with the desktop app open, the CLI runs its turns through it.
//!
//! The open app owns a Unix socket of the instance, `app.sock` in its directory, and holds the
//! lock of `app.lock` beside it while it serves: one process at a time owns the endpoint. The CLI
//! tries the socket before it opens a runtime of its own. With no app, or an app that does not
//! answer, it runs alone, as before; the turn leases and the coordination through the database
//! stay, for the CLI alone and the environments' MCP server.
//!
//! The protocol follows the envelope of the remote protocol: JSON-RPC 2.0, one message per line.
//! The client asks for threads and turns ([`wire::method`]); the app tells it, in notifications,
//! the events of the turns it started for the client and how they ended. A turn the app runs for
//! a client is the app's: it runs to the end when the client leaves, and the app's views follow it
//! live through [`Server::watch`].
//!
//! A CLI that runs alone still tells the app the requests that wait for the person, when an app
//! is open or opens while they wait, and the app answers them over the same socket (#138,
//! `publish`).

mod client;
mod publish;
mod remote;
mod server;
pub mod wire;

use std::path::PathBuf;

pub use client::Client;
pub(crate) use publish::Published;
pub use remote::AnswerReceipt;
pub(crate) use remote::{Remote, Waiting};
pub use server::{Server, Watch};
pub(crate) use wire::Answer;
pub use wire::{ErrorKind, WorkspaceNotes};

use crate::Instance;

/// The socket's file in the instance's directory.
const SOCKET: &str = "app.sock";

/// The file whose lock the owner of the socket holds.
const LOCK: &str = "app.lock";

impl Instance {
    /// The app's socket, `app.sock` in the instance's directory.
    pub fn socket(&self) -> PathBuf {
        self.dir().join(SOCKET)
    }

    fn socket_lock(&self) -> PathBuf {
        self.dir().join(LOCK)
    }
}
