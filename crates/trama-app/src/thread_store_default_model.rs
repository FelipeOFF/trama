//! The thread's default model and its effort preferences (L187, L189, L190). Writes from the
//! composer are ordered and awaited before it submits a prompt.

use std::future::Future;

use gpui::{Context, Task};
use tokio::sync::watch;
use trama_core::{Effort, ThreadId};
use trama_runtime::{ModelSpec, Runtime, RuntimeError, ThreadDefaultModel};

use super::{ThreadStore, flatten};

/// The last model preferences read, and the write a prompt waits for.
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
            && (self.default_model.read.follows() || self.thread_model.is_none())
    }

    /// "Default": the thread leaves the model it chose and runs on the default model, which the
    /// runtime keeps before the next prompt goes.
    pub fn choose_default_model(&mut self, cx: &mut Context<Self>) {
        self.chosen_model = None;
        self.default_model.read.preferences.follows = true;
        self.keep_model_preference(
            |runtime, thread| async move { runtime.use_default_model(thread).await },
            cx,
        );
        self.load_context(cx);
        self.load_efforts(cx);
        cx.notify();
    }

    /// The model's selected level, before the catalog's default.
    pub fn next_effort(&self) -> Option<Effort> {
        let spec = self.next_model()?;
        let levels = &self.model_efforts()?.levels;
        self.chosen_model
            .as_ref()
            .and_then(|chosen| chosen.effort)
            .or_else(|| self.default_model.read.effort_for(spec, levels))
            .filter(|effort| levels.contains(effort))
    }

    /// Chooses an effort for the model the composer shows, keeping its selection mode (L190).
    pub fn choose_effort(&mut self, effort: Option<Effort>, cx: &mut Context<Self>) {
        let Some(spec) = self.next_model().cloned() else {
            return;
        };
        if let Some(chosen) = &mut self.chosen_model {
            chosen.effort = None;
        }
        let preferences = &mut self.default_model.read.preferences;
        if let Some(saved) = preferences
            .efforts
            .iter_mut()
            .find(|entry| entry.provider_id == spec.provider && entry.model_id == spec.model)
        {
            saved.effort = effort;
        } else {
            let mut model = spec.model_ref();
            model.effort = effort;
            preferences.efforts.push(model);
        }
        self.keep_model_preference(
            move |runtime, thread| async move { runtime.set_model_effort(thread, &spec, effort).await },
            cx,
        );
        cx.notify();
    }

    /// Saves a preference after any preceding choice and reads the new state.
    fn keep_model_preference<F>(
        &mut self,
        change: impl FnOnce(Runtime, ThreadId) -> F + Send + 'static,
        cx: &Context<Self>,
    ) where
        F: Future<Output = Result<(), RuntimeError>> + Send + 'static,
    {
        let runtime = self.host.runtime().clone();
        let thread = self.thread;
        let (done, pending) = watch::channel(());
        let previous = self.default_model.pending.replace(pending);
        let kept = self.host.spawn(async move {
            if let Some(mut previous) = previous {
                previous.changed().await.ok();
            }
            let kept = change(runtime, thread).await;
            drop(done);
            kept
        });
        self.default_model.loading = Some(cx.spawn(async move |this, cx| {
            if let Err(error) = flatten(kept.await) {
                tracing::warn!(%thread, %error, "the thread's model preference could not be saved");
            }
            this.update(cx, |this, cx| this.load_default_model(cx)).ok();
        }));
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
