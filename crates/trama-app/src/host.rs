//! The runtime inside the app (L02): the instance's [`Runtime`] on a tokio runtime of its own,
//! beside GPUI's executor.
//!
//! The runtime needs tokio, and GPUI runs its own executor. The app starts the runtime's work on
//! the tokio runtime and awaits the [`JoinHandle`] from GPUI: the handle is a plain future, so
//! either executor can wait for it.

use std::future::Future;

use tokio::task::JoinHandle;
use trama_runtime::{Instance, Options, Runtime};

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
}

impl Host {
    /// Opens the instance's runtime with the options, on a new tokio runtime. The runtime keeps the
    /// requests that wait for the person open (#138), so the thread's card can answer them after
    /// the turn's reader moved on.
    pub fn open(instance: Instance, options: Options) -> Result<Self, crate::Error> {
        let tokio = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(WORKER_THREADS)
            .thread_name("trama-runtime")
            .enable_all()
            .build()?;
        let runtime = tokio.block_on(Runtime::open_with(
            instance,
            options.with_open_requests(true),
        ))?;
        Ok(Self {
            handle: tokio.handle().clone(),
            tokio: Some(tokio),
            runtime,
        })
    }

    /// The instance's runtime.
    pub const fn runtime(&self) -> &Runtime {
        &self.runtime
    }

    /// Runs the future on the tokio runtime; GPUI awaits the handle.
    pub fn spawn<F>(&self, future: F) -> JoinHandle<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        self.handle.spawn(future)
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        // The app can drop the host from inside an async task; a plain drop of the tokio runtime
        // would block there.
        if let Some(tokio) = self.tokio.take() {
            tokio.shutdown_background();
        }
    }
}
