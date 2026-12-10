//! The onboarding "Choose your LLM provider" (#214, L146), as the reference's
//! `LlmProviderOnboarding`: on the first opening, a card over the whole window offers the
//! provider of the models.
//!
//! - "`ChatGPT`" signs in to the `ChatGPT` subscription in the browser, as `trama auth login chatgpt`.
//! - "Claude Agent" turns the Claude Agent on and asks its login; the person signs in outside the
//!   Trama and checks the sign-in again.
//! - "Set Up Later" closes the card without a model.
//!
//! The reference keeps whether the onboarding ended in the state of its workspace
//! (`llm_onboarding_completed`); the Trama keeps it in the instance's settings,
//! `onboarding.llm_provider_completed`, so it does not come back by itself. A provider signed in
//! here becomes the default model, the `model` setting, as the reference's
//! `complete_llm_onboarding_with_default_model` makes it the workspace's: the first thread, on
//! "Default" (L189), runs on it. The reference also creates its welcome thread at that point; the
//! Trama has none yet (#163).
//!
//! The reference's third choice, "Zed", the models hosted by Zed, has no counterpart in the Trama.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{
    App, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable, Global, Task,
    WeakEntity, Window, px,
};
use serde_json::{Map, Value};
use trama_runtime::auth::SignIn;
use trama_runtime::{
    AdapterState, AgentState, CancellationToken, LoginState, ModelSpec, edit_settings_file,
};
use ui::{TintColor, prelude::*};

use crate::Host;
use crate::style::{self, color};

/// The key context of the onboarding, as the reference's.
pub const ONBOARDING_CONTEXT: &str = "LlmProviderOnboarding";

/// The key of whether the onboarding ended, with a provider or "Set Up Later".
pub const COMPLETED_KEY: &str = "onboarding.llm_provider_completed";

/// The reference's texts of the onboarding.
pub const CHOOSE_YOUR_LLM_PROVIDER: &str = "Choose your LLM provider";
pub const CHATGPT: &str = "ChatGPT";
pub const CHATGPT_DESCRIPTION: &str = "Use your ChatGPT Plus or Pro subscription.";
pub const CLAUDE_AGENT: &str = "Claude Agent";
pub const CLAUDE_AGENT_DESCRIPTION: &str = "Use your Claude subscription directly in Trama.";
pub const SET_UP_LATER: &str = "Set Up Later";
pub const SET_UP_LATER_DESCRIPTION: &str = "Set up Grok, OpenRouter, and more later.";
pub const OPEN_BROWSER: &str = "Open Browser";
pub const CANCEL: &str = "Cancel";
pub const CHATGPT_SIGN_IN_FAILED: &str = "ChatGPT sign-in didn't complete. Please try again.";
pub const CLAUDE_AGENT_INTRODUCTION: &str = "Trama installs Claude Agent and runs it through the Agent Client Protocol (ACP), using your Claude account.";
pub const CONNECT_CLAUDE_AGENT: &str = "Connect Claude Agent";
pub const CHECKING_YOUR_ACCOUNT: &str = "Checking your account";
pub const CLAUDE_AGENT_READY: &str = "Claude Agent is ready.";
pub const SIGN_IN_OUTSIDE: &str = "Sign in outside Trama, then check your sign-in.";
pub const CHECK_SIGN_IN: &str = "Check Sign-in";
pub const SIGN_IN_TO_CLAUDE_AGENT: &str = "Sign In to Claude Agent";
pub const SIGNING_IN: &str = "Sign in in the terminal below.";
pub const CLAUDE_AGENT_FAILED: &str = "Claude Agent couldn't start.";
pub const RETRY: &str = "Retry";
pub const GETTING_READY: &str = "Getting Trama ready";
pub const COULD_NOT_FINISH: &str = "Trama couldn't finish setting up";

/// The Claude Agent's id, in the settings and in the model.
const CLAUDE_AGENT_ID: &str = "claude-agent";
/// The model the Claude Agent runs when it is the default: its own default choice.
const CLAUDE_AGENT_MODEL: &str = "default";
/// The `ChatGPT` subscription's provider.
const CHATGPT_ID: &str = "chatgpt";

const CARD_WIDTH: f32 = 440.;

#[derive(Default)]
struct OpenOnboardings(HashMap<PathBuf, WeakEntity<LlmOnboarding>>);

impl Global for OpenOnboardings {}

pub(crate) fn open(host: Arc<Host>, cx: &mut App) -> Option<Entity<LlmOnboarding>> {
    let file = host.runtime().instance().settings();
    let open = &mut cx.default_global::<OpenOnboardings>().0;
    if open.get(&file).and_then(WeakEntity::upgrade).is_some() || completed(&file) {
        return None;
    }
    let view = cx.new(|cx| LlmOnboarding::new(host, cx));
    cx.default_global::<OpenOnboardings>()
        .0
        .insert(file, view.downgrade());
    Some(view)
}

/// Whether the onboarding ended, from the instance's settings file. A file that cannot be read
/// counts as ended, so a broken file does not put the card over the window at every opening.
pub fn completed(file: &Path) -> bool {
    match trama_runtime::Settings::load([(trama_runtime::SettingsScope::Instance, file)]) {
        Ok(settings) => settings
            .get::<bool>(COMPLETED_KEY)
            .ok()
            .flatten()
            .unwrap_or(false),
        Err(error) => {
            tracing::warn!(%error, "the onboarding's setting could not be read");
            true
        }
    }
}

/// Sets `section.key` in the instance's settings file, creating the section.
fn set_in(root: &mut Map<String, Value>, section: &str, key: &str, value: Value) {
    let entry = root
        .entry(section)
        .or_insert_with(|| Value::Object(Map::new()));
    if !entry.is_object() {
        *entry = Value::Object(Map::new());
    }
    if let Value::Object(entry) = entry {
        entry.insert(key.to_owned(), value);
    }
}

/// Ends the onboarding in the settings file, with the default model of the provider signed in.
fn complete_in(file: &Path, model: Option<&ModelSpec>) -> Result<(), String> {
    edit_settings_file(file, |root| {
        if let Some(model) = model {
            root.insert("model".to_owned(), Value::String(model.to_string()));
        }
        set_in(
            root,
            "onboarding",
            "llm_provider_completed",
            Value::Bool(true),
        );
    })
    .map(drop)
}

/// Turns the Claude Agent on in the settings file.
fn turn_on_claude_agent(file: &Path) -> Result<(), String> {
    edit_settings_file(file, |root| {
        let agents = root
            .entry("agents")
            .or_insert_with(|| Value::Object(Map::new()));
        if !agents.is_object() {
            *agents = Value::Object(Map::new());
        }
        if let Value::Object(agents) = agents {
            set_in(agents, CLAUDE_AGENT_ID, "enabled", Value::Bool(true));
        }
    })
    .map(drop)
}

/// A choice of the first screen, in the reference's order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    ChatGpt,
    ClaudeAgent,
    Later,
}

impl Choice {
    const ALL: [Self; 3] = [Self::ChatGpt, Self::ClaudeAgent, Self::Later];

    /// The reference's id of the choice.
    const fn selector(self) -> &'static str {
        match self {
            Self::ChatGpt => "llm-onboarding-choice-chatgpt",
            Self::ClaudeAgent => "llm-onboarding-choice-claude-code",
            Self::Later => "llm-onboarding-choice-later",
        }
    }

    const fn texts(self) -> (&'static str, &'static str) {
        match self {
            Self::ChatGpt => (CHATGPT, CHATGPT_DESCRIPTION),
            Self::ClaudeAgent => (CLAUDE_AGENT, CLAUDE_AGENT_DESCRIPTION),
            Self::Later => (SET_UP_LATER, SET_UP_LATER_DESCRIPTION),
        }
    }

    const fn icon(self) -> IconName {
        match self {
            Self::ChatGpt => IconName::AiOpenAiGptSub,
            Self::ClaudeAgent => IconName::AiClaude,
            Self::Later => IconName::ArrowRight,
        }
    }
}

/// Where the Claude Agent's setup is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClaudeStep {
    /// What the Trama does, with "Connect Claude Agent".
    Introduction,
    /// The agent is installed or asked its login.
    Checking,
    /// The agent answered without a login: the person signs in, in a terminal of the card
    /// (L194), or outside the Trama and checks again.
    SignIn,
    /// The agent's terminal login runs in the card; its end checks the login again.
    SigningIn,
    /// The agent did not install or start.
    Failed,
}

/// The screen of the onboarding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Choices,
    /// The `ChatGPT` login waits for the browser, with the page it opened, once it did.
    ChatGpt {
        page: Option<String>,
    },
    ClaudeAgent(ClaudeStep),
    /// The default model of the provider signed in is being read, for `provider`.
    Finishing {
        provider: String,
    },
    /// The default model could not be read, for `provider`.
    FinishFailed {
        provider: String,
    },
    SaveFailed {
        model: Option<ModelSpec>,
    },
}

/// The onboarding ended: the window takes the card away. "Set Up Later" opens nothing else
/// (L193).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Completed;

/// The onboarding's card.
pub struct LlmOnboarding {
    host: Arc<Host>,
    settings_file: PathBuf,
    step: Step,
    selected: usize,
    selected_control: usize,
    /// The failure of the last login, over the choices.
    error: Option<&'static str>,
    cancel: Option<CancellationToken>,
    task: Option<Task<()>>,
    focus: FocusHandle,
    /// The terminal of the Claude Agent's sign-in, while it runs (L194).
    terminal: Option<Entity<crate::terminal::InlineTerminal>>,
}

impl std::fmt::Debug for LlmOnboarding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LlmOnboarding")
            .field("step", &self.step)
            .finish_non_exhaustive()
    }
}

impl EventEmitter<Completed> for LlmOnboarding {}

impl Focusable for LlmOnboarding {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Drop for LlmOnboarding {
    fn drop(&mut self) {
        if let Some(cancel) = self.cancel.take() {
            cancel.cancel();
        }
    }
}

impl LlmOnboarding {
    pub fn new(host: Arc<Host>, cx: &mut Context<Self>) -> Self {
        let settings_file = host.runtime().instance().settings();
        Self {
            host,
            settings_file,
            step: Step::Choices,
            selected: 0,
            selected_control: 0,
            error: None,
            cancel: None,
            task: None,
            focus: cx.focus_handle(),
            terminal: None,
        }
    }

    /// The screen it shows.
    pub const fn step(&self) -> &Step {
        &self.step
    }

    fn set_step(&mut self, step: Step, cx: &mut Context<Self>) {
        self.step = step;
        self.selected_control = 0;
        cx.notify();
    }

    /// Back to the choices, stopping the login under way.
    pub fn back_to_choices(&mut self, cx: &mut Context<Self>) {
        self.back(cx);
    }

    /// Back to the choices, stopping the login under way.
    fn back(&mut self, cx: &mut Context<Self>) {
        if let Some(cancel) = self.cancel.take() {
            cancel.cancel();
        }
        self.task = None;
        self.stop_sign_in(cx);
        self.set_step(Step::Choices, cx);
    }

    /// Goes on with the choice, as clicking it.
    pub fn choose(&mut self, choice: Choice, cx: &mut Context<Self>) {
        self.error = None;
        match choice {
            Choice::ChatGpt => self.sign_in_to_chatgpt(cx),
            Choice::ClaudeAgent => self.set_step(Step::ClaudeAgent(ClaudeStep::Introduction), cx),
            Choice::Later => self.complete(None, cx),
        }
    }

    /// Ends the onboarding, with the default model of the provider signed in, if any.
    fn complete(&mut self, model: Option<ModelSpec>, cx: &mut Context<Self>) {
        match complete_in(&self.settings_file, model.as_ref()) {
            Ok(()) => cx.emit(Completed),
            Err(error) => {
                tracing::warn!(%error, "the end of the onboarding could not be saved");
                self.set_step(Step::SaveFailed { model }, cx);
            }
        }
    }

    /// Signs in to the `ChatGPT` subscription: the login opens its page in the browser and waits
    /// for the browser to come back to it.
    fn sign_in_to_chatgpt(&mut self, cx: &mut Context<Self>) {
        let cancel = CancellationToken::new();
        self.cancel = Some(cancel.clone());
        let (opened, page) = tokio::sync::oneshot::channel::<String>();
        let signing = self.host.sign_in_to_chatgpt(cancel, move |url| {
            let _ = opened.send(url.to_owned());
        });
        self.set_step(Step::ChatGpt { page: None }, cx);
        self.task = Some(cx.spawn(async move |this, cx| {
            if let Ok(page) = page.await {
                this.update(cx, |this, cx| {
                    cx.open_url(&page);
                    this.set_step(Step::ChatGpt { page: Some(page) }, cx);
                })
                .ok();
            }
            let signed_in = matches!(signing.await, Ok(Some(Ok(SignIn::SignedIn { .. }))));
            this.update(cx, |this, cx| {
                this.cancel = None;
                if signed_in {
                    this.finish(CHATGPT_ID.to_owned(), cx);
                } else if matches!(this.step, Step::ChatGpt { .. }) {
                    this.error = Some(CHATGPT_SIGN_IN_FAILED);
                    this.set_step(Step::Choices, cx);
                }
            })
            .ok();
        }));
    }

    fn open_browser(&mut self, cx: &mut Context<Self>) {
        if let Step::ChatGpt { page: Some(page) } = &self.step {
            cx.open_url(page);
        }
    }

    fn retry_finish(&mut self, cx: &mut Context<Self>) {
        match &self.step {
            Step::FinishFailed { provider } => self.finish(provider.clone(), cx),
            Step::SaveFailed { model } => self.complete(model.clone(), cx),
            _ => {}
        }
    }

    /// Reads the default model of the provider signed in, and ends the onboarding with it.
    fn finish(&mut self, provider: String, cx: &mut Context<Self>) {
        self.set_step(
            Step::Finishing {
                provider: provider.clone(),
            },
            cx,
        );
        let runtime = self.host.runtime().clone();
        let id = provider.clone();
        let read = self
            .host
            .spawn(async move { runtime.provider_default_model(&id).await });
        self.task = Some(cx.spawn(async move |this, cx| {
            let model = match read.await {
                Ok(Ok(model)) => model,
                Ok(Err(error)) => {
                    tracing::warn!(%error, "the provider's default model could not be read");
                    None
                }
                Err(_) => None,
            };
            this.update(cx, |this, cx| match model {
                Some(model) => this.complete(Some(model), cx),
                None => this.set_step(Step::FinishFailed { provider }, cx),
            })
            .ok();
        }));
    }

    /// Turns the Claude Agent on and asks its login, installing it if needed.
    fn connect_claude_agent(&mut self, cx: &mut Context<Self>) {
        if let Err(error) = turn_on_claude_agent(&self.settings_file) {
            tracing::warn!(%error, "the Claude Agent could not be turned on");
            self.set_step(Step::ClaudeAgent(ClaudeStep::Failed), cx);
            return;
        }
        self.set_step(Step::ClaudeAgent(ClaudeStep::Checking), cx);
        let runtime = self.host.runtime().clone();
        let checked = self
            .host
            .spawn(async move { runtime.refresh_agent(CLAUDE_AGENT_ID).await });
        self.task = Some(cx.spawn(async move |this, cx| {
            let state = checked.await.ok().flatten();
            this.update(cx, |this, cx| {
                if !matches!(this.step, Step::ClaudeAgent(ClaudeStep::Checking)) {
                    return;
                }
                match claude_step(state.as_ref()) {
                    Some(step) => this.set_step(Step::ClaudeAgent(step), cx),
                    None => this.complete(
                        Some(ModelSpec::new(CLAUDE_AGENT_ID, CLAUDE_AGENT_MODEL)),
                        cx,
                    ),
                }
            })
            .ok();
        }));
    }

    /// Runs the Claude Agent's terminal login in a terminal of the card (L194). When it ends,
    /// the runtime asks the login again, and the card goes on with what it says.
    fn sign_in_to_claude_agent(&mut self, cx: &mut Context<Self>) {
        self.set_step(Step::ClaudeAgent(ClaudeStep::SigningIn), cx);
        let runtime = self.host.runtime().clone();
        let mut events = runtime.subscribe();
        let size = trama_runtime::TerminalSize {
            columns: 60,
            rows: crate::terminal::TERMINAL_ROWS,
        };
        let started = self
            .host
            .spawn(async move { runtime.start_agent_sign_in(CLAUDE_AGENT_ID, size).await });
        self.task = Some(cx.spawn(async move |this, cx| {
            let Ok(Ok(started)) = started.await else {
                this.update(cx, |this, cx| {
                    this.set_step(Step::ClaudeAgent(ClaudeStep::Failed), cx);
                })
                .ok();
                return;
            };
            let info = started.terminal;
            let (thread, id) = (info.thread, info.id);
            let opened = this.update(cx, |this, cx| {
                let host = Arc::clone(&this.host);
                this.terminal = Some(
                    cx.new(|cx| crate::terminal::InlineTerminal::for_terminal(host, info, cx)),
                );
                cx.notify();
                Arc::clone(&this.host)
            });
            let Ok(host) = opened else { return };
            // The terminal ends, then the runtime's new check leaves `Checking`.
            let mut ended = false;
            loop {
                if !ended {
                    ended = !host
                        .runtime()
                        .terminals(thread)
                        .iter()
                        .any(|terminal| terminal.id == id && terminal.running);
                }
                if ended {
                    let state = host.runtime().agent_states().ok().and_then(|states| {
                        states.into_iter().find(|state| state.id == CLAUDE_AGENT_ID)
                    });
                    if state
                        .as_ref()
                        .is_some_and(|state| state.login != LoginState::Checking)
                    {
                        this.update(cx, |this, cx| {
                            this.terminal = None;
                            match claude_step(state.as_ref()) {
                                Some(step) => this.set_step(Step::ClaudeAgent(step), cx),
                                None => this.complete(
                                    Some(ModelSpec::new(CLAUDE_AGENT_ID, CLAUDE_AGENT_MODEL)),
                                    cx,
                                ),
                            }
                        })
                        .ok();
                        return;
                    }
                }
                if events.recv().await.is_err_and(|error| {
                    matches!(error, tokio::sync::broadcast::error::RecvError::Closed)
                }) {
                    return;
                }
            }
        }));
    }

    /// Stops the sign-in's terminal, if one runs.
    fn stop_sign_in(&mut self, cx: &Context<Self>) {
        if let Some(terminal) = self.terminal.take() {
            self.host.runtime().stop_terminal(terminal.read(cx).id());
        }
    }

    /// The terminal of the Claude Agent's sign-in, while it runs.
    pub const fn sign_in_terminal(&self) -> Option<&Entity<crate::terminal::InlineTerminal>> {
        self.terminal.as_ref()
    }

    fn confirm(&mut self, cx: &mut Context<Self>) {
        if self.step == Step::Choices {
            self.choose(Choice::ALL[self.selected], cx);
        } else if let Some(control) = self.step.controls().get(self.selected_control) {
            (control.run)(self, cx);
        }
    }

    fn move_selection(&mut self, forward: bool, cx: &mut Context<Self>) {
        let (selected, count) = if self.step == Step::Choices {
            (&mut self.selected, Choice::ALL.len())
        } else {
            (&mut self.selected_control, self.step.controls().len())
        };
        if count > 0 {
            let offset = if forward { 1 } else { count - 1 };
            *selected = (*selected + offset) % count;
            cx.notify();
        }
    }
}

/// Where the setup goes after the agent's state: none when the agent is ready.
const fn claude_step(state: Option<&AgentState>) -> Option<ClaudeStep> {
    let Some(state) = state else {
        return Some(ClaudeStep::Failed);
    };
    match (&state.adapter, &state.login) {
        (
            AdapterState::Failed {
                installed: None, ..
            },
            _,
        )
        | (_, LoginState::Failed { .. }) => Some(ClaudeStep::Failed),
        (_, LoginState::SignedOut) => Some(ClaudeStep::SignIn),
        (_, LoginState::SignedIn | LoginState::NotRequired | LoginState::Unknown) => None,
        _ => Some(ClaudeStep::Failed),
    }
}

/// The keys of the onboarding's choices, as the reference's: ⇥ and ⇧⇥ move between them, and ↩
/// goes on with the selected one.
pub fn key_bindings() -> [gpui::KeyBinding; 3] {
    [
        gpui::KeyBinding::new("tab", menu::SelectNext, Some(ONBOARDING_CONTEXT)),
        gpui::KeyBinding::new("shift-tab", menu::SelectPrevious, Some(ONBOARDING_CONTEXT)),
        gpui::KeyBinding::new("enter", menu::Confirm, Some(ONBOARDING_CONTEXT)),
    ]
}

struct Control {
    id: &'static str,
    label: &'static str,
    run: fn(&mut LlmOnboarding, &mut Context<LlmOnboarding>),
}

impl Control {
    const BACK: Self = Self::new(
        "llm-onboarding-claude-code-back",
        "Back",
        LlmOnboarding::back,
    );
    const CANCEL: Self = Self::new("llm-onboarding-cancel-chatgpt", CANCEL, LlmOnboarding::back);
    const OPEN_BROWSER: Self = Self::new(
        "llm-onboarding-open-browser",
        OPEN_BROWSER,
        LlmOnboarding::open_browser,
    );
    const CONNECT: Self = Self::new(
        "claude-code-onboarding-continue",
        CONNECT_CLAUDE_AGENT,
        LlmOnboarding::connect_claude_agent,
    );
    const SIGN_IN: Self = Self::new(
        "claude-code-onboarding-sign-in",
        SIGN_IN_TO_CLAUDE_AGENT,
        LlmOnboarding::sign_in_to_claude_agent,
    );
    const CHECK_SIGN_IN: Self = Self::new(
        "claude-code-onboarding-check-sign-in",
        CHECK_SIGN_IN,
        LlmOnboarding::connect_claude_agent,
    );
    const RETRY_CLAUDE: Self = Self::new(
        "claude-code-onboarding-retry",
        RETRY,
        LlmOnboarding::connect_claude_agent,
    );
    const RETRY_FINISH: Self =
        Self::new("llm-onboarding-finish", RETRY, LlmOnboarding::retry_finish);
    const FINISH_BACK: Self = Self::new("llm-onboarding-finish-back", "Back", LlmOnboarding::back);

    const fn new(
        id: &'static str,
        label: &'static str,
        run: fn(&mut LlmOnboarding, &mut Context<LlmOnboarding>),
    ) -> Self {
        Self { id, label, run }
    }

    fn render(&self, selected: bool, cx: &Context<LlmOnboarding>) -> impl IntoElement {
        let Self { id, label, run } = *self;
        div().debug_selector(move || id.to_owned()).child(
            Button::new(id, label)
                .size(ButtonSize::Medium)
                .style(if selected {
                    ButtonStyle::Tinted(TintColor::Accent)
                } else if label == "Back" || label == CANCEL {
                    ButtonStyle::Subtle
                } else {
                    ButtonStyle::Filled
                })
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| run(this, cx))),
        )
    }
}

impl Step {
    const fn controls(&self) -> &'static [Control] {
        match self {
            Self::Choices => &[],
            Self::ChatGpt { page: Some(_) } => &[Control::OPEN_BROWSER, Control::CANCEL],
            Self::ChatGpt { page: None } | Self::Finishing { .. } => &[Control::CANCEL],
            Self::ClaudeAgent(ClaudeStep::Introduction) => &[Control::CONNECT, Control::BACK],
            Self::ClaudeAgent(ClaudeStep::Checking | ClaudeStep::SigningIn) => &[Control::BACK],
            Self::ClaudeAgent(ClaudeStep::SignIn) => {
                &[Control::SIGN_IN, Control::CHECK_SIGN_IN, Control::BACK]
            }
            Self::ClaudeAgent(ClaudeStep::Failed) => &[Control::RETRY_CLAUDE, Control::BACK],
            Self::FinishFailed { .. } | Self::SaveFailed { .. } => {
                &[Control::RETRY_FINISH, Control::FINISH_BACK]
            }
        }
    }
}

fn muted(text: &'static str) -> impl IntoElement {
    Label::new(text).size(LabelSize::Small).color(Color::Muted)
}

impl LlmOnboarding {
    fn render_choice(&self, at: usize, choice: Choice, cx: &Context<Self>) -> impl IntoElement {
        let (name, description) = choice.texts();
        let selector = choice.selector();
        h_flex()
            .id(selector)
            .debug_selector(move || selector.to_owned())
            .w_full()
            .px_3()
            .py_2()
            .gap_3()
            .rounded_md()
            .border_1()
            .border_color(color(style::BORDER_VARIANT))
            .cursor_pointer()
            .when(self.selected == at, |this| {
                this.bg(color(style::ROW_SELECTED))
            })
            .hover(|this| this.bg(color(style::ROW_HOVER)))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.selected = at;
                this.choose(choice, cx);
            }))
            .child(
                Icon::new(choice.icon())
                    .size(IconSize::Medium)
                    .color(Color::Muted),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(Label::new(name))
                    .child(muted(description)),
            )
    }

    fn render_choices(&self, cx: &Context<Self>) -> AnyElement {
        v_flex()
            .gap_2()
            .when_some(self.error, |this, error| {
                this.child(
                    div()
                        .debug_selector(|| "llm-onboarding-error".to_owned())
                        .child(Label::new(error).size(LabelSize::Small).color(Color::Error)),
                )
            })
            .children(
                Choice::ALL
                    .into_iter()
                    .enumerate()
                    .map(|(at, choice)| self.render_choice(at, choice, cx)),
            )
            .into_any_element()
    }

    fn render_claude_agent(&self, step: ClaudeStep) -> AnyElement {
        let body = match step {
            ClaudeStep::Introduction => v_flex().child(muted(CLAUDE_AGENT_INTRODUCTION)),
            ClaudeStep::Checking => v_flex().gap_3().child(
                div()
                    .debug_selector(|| "claude-code-onboarding-checking".to_owned())
                    .child(muted(CHECKING_YOUR_ACCOUNT)),
            ),
            ClaudeStep::SignIn => v_flex()
                .gap_3()
                .child(Label::new(CLAUDE_AGENT_READY).size(LabelSize::Small))
                .child(muted(SIGN_IN_OUTSIDE)),
            ClaudeStep::SigningIn => v_flex().gap_3().child(muted(SIGNING_IN)).when_some(
                self.terminal.clone(),
                |this, terminal| {
                    this.child(
                        div()
                            .debug_selector(|| "claude-code-onboarding-terminal".to_owned())
                            .h(px(260.))
                            .child(terminal),
                    )
                },
            ),
            ClaudeStep::Failed => v_flex().child(
                Label::new(CLAUDE_AGENT_FAILED)
                    .size(LabelSize::Small)
                    .color(Color::Error),
            ),
        };
        v_flex()
            .gap_3()
            .child(Label::new(CLAUDE_AGENT))
            .child(body)
            .into_any_element()
    }

    fn render_body(&self, cx: &Context<Self>) -> AnyElement {
        match self.step {
            Step::Choices => self.render_choices(cx),
            Step::ChatGpt { .. } => Label::new(CHATGPT).into_any_element(),
            Step::ClaudeAgent(step) => self.render_claude_agent(step),
            Step::Finishing { .. } => v_flex()
                .debug_selector(|| "llm-onboarding-getting-ready".to_owned())
                .child(muted(GETTING_READY))
                .into_any_element(),
            Step::FinishFailed { .. } | Step::SaveFailed { .. } => Label::new(COULD_NOT_FINISH)
                .size(LabelSize::Small)
                .color(Color::Error)
                .into_any_element(),
        }
    }
}

impl Render for LlmOnboarding {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let controls = self
            .step
            .controls()
            .iter()
            .enumerate()
            .map(|(index, control)| control.render(index == self.selected_control, cx));
        let body = v_flex().gap_3().child(self.render_body(cx)).when(
            !self.step.controls().is_empty(),
            |body| {
                body.child(
                    v_flex()
                        .gap_3()
                        .when(matches!(self.step, Step::ChatGpt { .. }), |buttons| {
                            buttons.flex_row()
                        })
                        .children(controls),
                )
            },
        );
        div()
            .id("llm-onboarding")
            .debug_selector(|| "llm-onboarding".to_owned())
            .key_context(ONBOARDING_CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &menu::SelectNext, _, cx| {
                this.move_selection(true, cx);
            }))
            .on_action(cx.listener(|this, _: &menu::SelectPrevious, _, cx| {
                this.move_selection(false, cx);
            }))
            .on_action(cx.listener(|this, _: &menu::Confirm, _, cx| this.confirm(cx)))
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(color(style::CONTENT_BACKGROUND))
            .child(
                v_flex()
                    .w(px(CARD_WIDTH))
                    .p_6()
                    .gap_5()
                    .rounded_lg()
                    .shadow_lg()
                    .border_1()
                    .border_color(color(style::BORDER_VARIANT))
                    .bg(color(style::SIDEBAR_BACKGROUND))
                    .child(
                        div()
                            .font_family(style::PROSE_FONT)
                            .font_weight(gpui::FontWeight::LIGHT)
                            .text_size(px(40.))
                            .line_height(px(40.))
                            .text_color(color(style::TEXT_MUTED))
                            .child("τ"),
                    )
                    .child(Headline::new(CHOOSE_YOUR_LLM_PROVIDER).size(HeadlineSize::Small))
                    .child(body),
            )
    }
}
