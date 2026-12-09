//! The default model of the thread (L187): the "Default" row of the model selector puts the thread
//! on it, and each turn without a model chosen then runs on the `model` setting, or on the H17
//! order, as it stands then. The store reads the model the default resolves to, for the row and
//! the footer's chip.

use gpui::{Context, Task};
use tokio::sync::watch;
use trama_runtime::{ModelSpec, ThreadDefaultModel};

use super::{ThreadStore, flatten};

/// The default model as last read, and the write of "Default" under way, which a prompt waits
/// for.
#[derive(Default)]
pub(super) struct DefaultModel {
    read: ThreadDefaultModel,
    loading: Option<Task<()>>,
    pub(super) pending: Option<watch::Receiver<()>>,
}

impl ThreadStore {
    /// The model the default resolves to now, once read.
    pub const fn default_model(&self) -> Option<&ModelSpec> {
        self.default_model.read.model.as_ref()
    }

    /// Whether the next turn runs on the default model: the thread is on it, or it has no turn
    /// yet, and no model is chosen for it.
    pub const fn uses_default_model(&self) -> bool {
        self.chosen_model.is_none()
            && (self.default_model.read.follows || self.thread_model.is_none())
    }

    /// "Default": the thread leaves the model it chose and runs on the default model, which the
    /// runtime keeps before the next prompt goes.
    pub fn choose_default_model(&mut self, cx: &mut Context<Self>) {
        self.chosen_model = None;
        self.default_model.read.follows = true;
        let runtime = self.host.runtime().clone();
        let thread = self.thread;
        let (done, pending) = watch::channel(());
        self.default_model.pending = Some(pending);
        let kept = self.host.spawn(async move {
            let kept = runtime.use_default_model(thread).await;
            drop(done);
            kept
        });
        self.default_model.loading = Some(cx.spawn(async move |this, cx| {
            if let Err(error) = flatten(kept.await) {
                tracing::warn!(%thread, %error, "the thread was not put on the default model");
            }
            this.update(cx, |this, cx| this.load_default_model(cx)).ok();
        }));
        self.load_context(cx);
        self.load_efforts(cx);
        cx.notify();
    }

    /// Reads again the model the default resolves to and whether the thread is on it.
    pub(super) fn load_default_model(&mut self, cx: &Context<Self>) {
        let runtime = self.host.runtime().clone();
        let thread = self.thread;
        let pending = self.default_model.pending.clone();
        let read = self.host.spawn(async move {
            if let Some(mut pending) = pending {
                pending.changed().await.ok();
            }
            runtime.thread_default_model(thread).await
        });
        self.default_model.loading = Some(cx.spawn(async move |this, cx| {
            let read = flatten(read.await);
            this.update(cx, |this, cx| {
                match read {
                    Ok(read) => this.default_model.read = read,
                    Err(error) => {
                        tracing::warn!(%thread, %error, "the default model could not be read");
                    }
                }
                this.load_efforts(cx);
                cx.notify();
            })
            .ok();
        }));
    }
}
