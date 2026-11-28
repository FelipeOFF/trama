//! Where the thread works, as the reference's "Work In" menu (#160): an empty thread of a project
//! chooses an isolated checkout or the local checkout for its first turn, over the
//! `workspace.new_thread_checkout` setting. Once the agent used the project, the choice is fixed.

use gpui::Context;
use trama_core::TurnState;
use trama_runtime::{CheckoutMode, TurnRecord};

use super::ThreadStore;

impl ThreadStore {
    /// Where the thread works, or will work from its first turn; `None` for a thread without a
    /// project or before its place is read.
    pub fn work_in(&self) -> Option<CheckoutMode> {
        let place = self.place.as_ref()?;
        place.project.as_ref()?;
        if place.isolated {
            return Some(CheckoutMode::Isolated);
        }
        if self.agent_used_project() {
            return Some(CheckoutMode::Local);
        }
        Some(self.checkout_choice.unwrap_or(place.new_thread_checkout))
    }

    /// Whether "Work In" can no longer change: the agent already used the project.
    pub fn work_in_locked(&self) -> bool {
        self.place.as_ref().is_some_and(|place| place.isolated)
            || self.agent_used_project()
            || self.submissions.is_some()
    }

    /// Chooses where the empty thread's first turn works.
    pub fn choose_work_in(&mut self, mode: CheckoutMode, cx: &mut Context<Self>) {
        if self.work_in_locked() || self.work_in() == Some(mode) {
            return;
        }
        self.checkout_choice = Some(mode);
        cx.notify();
    }

    /// The checkout mode the next prompt asks for: the person's choice, while the thread is empty.
    pub(super) fn first_checkout(&self) -> Option<CheckoutMode> {
        self.checkout_choice.filter(|_| {
            !self.agent_used_project() && !self.place.as_ref().is_some_and(|place| place.isolated)
        })
    }

    pub(crate) const fn restore_work_in(&mut self, mode: Option<CheckoutMode>) {
        self.checkout_choice = mode;
    }

    pub(super) fn refresh_first_checkout(&mut self, turns: &[TurnRecord], cx: &Context<Self>) {
        let started = |turns: &[TurnRecord]| {
            turns
                .first()
                .is_some_and(|record| record.turn.state != TurnState::Pending)
        };
        // Virtual workspaces keep the same checkout ID even when the first turn gets a copy.
        if self.loaded && !started(&self.recorded) && started(turns) {
            self.load_place(cx);
        }
    }

    fn agent_used_project(&self) -> bool {
        !self.recorded.is_empty() || !self.live.is_empty() || self.has_open_turn()
    }
}
