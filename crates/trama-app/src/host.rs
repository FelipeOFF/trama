//! The runtime inside the app (L02): the instance's [`Runtime`] on a tokio runtime of its own,
//! beside GPUI's executor.
//!
//! The host also owns the instance's socket (#139), through which the CLI runs its turns in the
//! app while it is open.
//!
//! The runtime needs tokio, and GPUI runs its own executor. The app starts the runtime's work on
//! the tokio runtime and awaits the [`JoinHandle`] from GPUI: the handle is a plain future, so
//! either executor can wait for it.

use std::future::Future;
use std::sync::Arc;

use tokio::task::JoinHandle;
use trama_core::ThreadId;
use trama_runtime::auth::{LoginError, SignIn};
use trama_runtime::ipc::{Server, Watch};
use trama_runtime::{CancellationToken, Instance, Options, Runtime};

/// How many tokio threads run the instance's work. The database has a thread of its own, so a
/// few threads are enough for the turns and the app's reads.
const WORKER_THREADS: usize = 2;

/// The instance's runtime and the tokio runtime it runs on.
#[derive(Debug)]
pub struct Host {
    /// The tokio runtime, until the host drops it.
    tokio: Option<tokio::runtime::Runtime>,
    /// Where the host starts the work, a handle on the tokio runtime.
    handle: tokio::runtime::Handle,
    runtime: Runtime,
    /// The instance's socket, unless another process owns it or it could not be opened.
    socket: Option<Server>,
    chatgpt_login: Arc<tokio::sync::Mutex<()>>,
}

impl Host {
    /// Opens the instance's runtime with the options, on a new tokio runtime. The runtime keeps the
    /// requests that wait for the person open (#138), so the thread's card can answer them after
    /// the turn's reader moved on, lets the agent run commands in the background (#175),
    /// which live while the app runs, and watches the native subagents of the instance (#189).
    pub fn open(instance: Instance, options: Options) -> Result<Self, crate::Error> {
        let tokio = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(WORKER_THREADS)
            .thread_name("trama-runtime")
            .enable_all()
            .build()?;
        let runtime = tokio.block_on(Runtime::open_with(
            instance,
            options
                .with_open_requests(true)
                .with_background_terminals(true)
                .with_subagent_recovery(true),
        ))?;
        let socket = {
            let _entered = tokio.enter();
            match Server::start(runtime.clone()) {
                Ok(socket) => socket,
                Err(error) => {
                    tracing::warn!(%error, "the app could not open the instance's socket");
                    None
                }
            }
        };
        Ok(Self {
            handle: tokio.handle().clone(),
            tokio: Some(tokio),
            runtime,
            socket,
            chatgpt_login: Arc::default(),
        })
    }

    /// Whether the host owns the instance's socket.
    pub const fn owns_socket(&self) -> bool {
        self.socket.is_some()
    }

    /// Follows the turn the app runs in the thread for a client of the socket, if it runs one.
    pub fn watch(&self, thread: ThreadId) -> Option<Watch> {
        self.socket.as_ref()?.watch(thread)
    }

    /// The instance's runtime.
    pub const fn runtime(&self) -> &Runtime {
        &self.runtime
    }

    /// Stops socket admission and runs the session hooks on the main thread's graceful exit.
    pub fn close(&self) {
        if let Some(socket) = &self.socket {
            socket.stop();
        }
        let notices = self.handle.block_on(async {
            self.runtime.stop_background_commands_on_shutdown().await;
            self.runtime.close().await
        });
        for notice in notices {
            tracing::info!(?notice, "SessionEnd hook notice");
        }
    }

    /// In the background, so the window does not wait (L142): turns on, once, the known agents
    /// that already have threads (L143), then installs or updates the adapter of each agent that
    /// is on and asks its login, and loads the catalogs of the providers with a credential.
    pub fn detect_agents(&self) {
        let runtime = self.runtime.clone();
        drop(self.spawn(async move {
            if let Err(error) = runtime.enable_agents_with_threads().await {
                tracing::warn!(%error, "the agents with threads were not turned on");
            }
            runtime.detect_agents().await;
        }));
    }

    /// Runs the future on the tokio runtime; GPUI awaits the handle.
    pub fn spawn<F>(&self, future: F) -> JoinHandle<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        self.handle.spawn(future)
    }

    /// The previous attempt releases its localhost callback before a new one can open it.
    pub(crate) fn sign_in_to_chatgpt(
        &self,
        cancel: CancellationToken,
        open_browser: impl FnOnce(&str) + Send + 'static,
    ) -> JoinHandle<Option<Result<SignIn, LoginError>>> {
        let runtime = self.runtime.clone();
        let login = Arc::clone(&self.chatgpt_login);
        self.spawn(async move {
            cancel
                .run_until_cancelled(async {
                    let _guard = login.lock().await;
                    if cancel.is_cancelled() {
                        return Err(LoginError::Cancelled);
                    }
                    runtime
                        .logins()
                        .chatgpt()
                        .sign_in(open_browser, cancel.clone())
                        .await
                })
                .await
        })
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        // The app can drop the host from inside an async task; a plain drop of the tokio runtime
        // would block there.
        drop(self.socket.take());
        if let Some(tokio) = self.tokio.take() {
            tokio.shutdown_background();
        }
    }
}
