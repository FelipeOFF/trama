//! Agent Connections (#228, L191), at the top of the page.
//!
//! As the reference's `RegistryAgentsSettingsView`: the agents the Trama knows and the declared
//! ones, each with its switch, `agents.<id>.enabled`, and the state of its adapter and login.
//!
//! Turning an agent on installs or updates its adapter and asks its login in the background, as
//! the detection of the opening does; turning it off keeps its state. "Refresh Account" asks the
//! login again. "Sign In" runs the agent's terminal login in a terminal under its row, as the
//! reference's `sign_in_to_agent` (L194); when the terminal ends, the runtime asks the login again
//! and the terminal goes away.

use gpui::{ClickEvent, Context, Entity, px};
use serde_json::{Map, Value};
use trama_core::ThreadId;
use trama_runtime::{
    AdapterState, AgentState, KNOWN_AGENTS, LocalServerState, LocalServerStatus, LoginState,
    TerminalSize, edit_settings_file,
};
use ui::{Switch, ToggleState, prelude::*};

use super::{LlmProvidersPage, muted, section_header};

/// The reference's texts of Agent Connections.
pub const AGENT_CONNECTIONS: &str = "Agent Connections";
pub const INTEGRATION_OFF: &str =
    "Integration is off. Turn it on to check your account on this computer.";
pub const TURN_ON_TO_SIGN_IN: &str = "Turn on the integration to sign in.";
pub const REFRESH_ACCOUNT: &str = "Refresh Account";
pub const SIGN_IN_TO_CLAUDE_AGENT: &str = "Sign In to Claude Agent";
pub const CLAUDE_AGENT_DESCRIPTION: &str = "Use your Claude subscription directly in Trama.";
pub const SIGN_IN: &str = "Sign In";
pub const CANCEL_SIGN_IN: &str = "Cancel";
pub const CLOSE_SIGN_IN: &str = "Close";

fn render_local_server(state: &LocalServerState) -> impl IntoElement {
    let (status, label) = match state.status {
        LocalServerStatus::NotProbed => ("not-probed", "Waiting for first probe"),
        LocalServerStatus::Responding => ("responding", "Responding"),
        LocalServerStatus::NoResponse => ("no-response", "No response"),
        LocalServerStatus::DiscoverySkipped => ("skipped", "Automatic discovery skipped"),
    };
    let id = state.id;
    v_flex()
        .py_3()
        .gap_0p5()
        .debug_selector(move || format!("agent-local-{status}-{id}"))
        .child(Label::new(state.name))
        .child(muted(label))
}

/// The title over the sign-in's terminal, as the reference's.
pub fn signing_in(agent: &str, method: &str) -> String {
    format!("Signing in to {agent} with {method}")
}

/// Why the sign-in did not finish, as the reference's.
pub fn sign_in_failed(code: Option<i32>) -> String {
    match code {
        Some(code) => format!("The sign-in didn't finish: the login exited with code {code}"),
        None => "The sign-in didn't finish.".to_owned(),
    }
}

/// The size the sign-in terminal starts with, until its view measures its width.
const SIGN_IN_SIZE: TerminalSize = TerminalSize {
    columns: 80,
    rows: crate::terminal::TERMINAL_ROWS,
};
/// The height of the sign-in terminal's card: its rows and its header.
const SIGN_IN_HEIGHT: f32 = 260.;

/// The sign-in of an agent while its terminal runs.
pub struct SignIn {
    _session: trama_runtime::AgentSignIn,
    pub agent: String,
    /// "Signing in to <agent> with <method>".
    pub title: String,
    /// The id that names the terminal's events.
    pub thread: ThreadId,
    pub terminal: Entity<crate::terminal::InlineTerminal>,
    /// Why the login did not finish, once it ended without success: the terminal stays until
    /// "Close".
    pub failure: Option<String>,
}

impl std::fmt::Debug for SignIn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SignIn")
            .field("agent", &self.agent)
            .finish_non_exhaustive()
    }
}

/// The text of an agent's "Sign In", as the reference's.
pub fn sign_in_label(state: &AgentState) -> String {
    if state.id == CLAUDE_AGENT {
        SIGN_IN_TO_CLAUDE_AGENT.to_owned()
    } else {
        format!("{SIGN_IN} to {}", state.name)
    }
}

const CLAUDE_AGENT: &str = "claude-agent";

/// The title of an agent's switch, as the reference's.
pub fn integration_title(name: &str) -> String {
    format!("{name} Integration")
}

/// The description of an agent's switch, as the reference's.
pub fn integration_description(name: &str) -> String {
    format!("Allow Trama to download and run the {name} integration.")
}

/// What the row says of the agent now, as the reference's `AgentConnections::state`.
pub fn status(state: &AgentState) -> String {
    let name = &state.name;
    if !state.enabled {
        return if state.adapter == AdapterState::Declared {
            "Integration is off."
        } else {
            INTEGRATION_OFF
        }
        .to_owned();
    }
    match (&state.adapter, &state.login) {
        (AdapterState::Installing, _) => {
            format!("Downloading {name}… The first installation can take a few minutes.")
        }
        (AdapterState::Updating, _) => format!("Installing {name}…"),
        (AdapterState::Failed { reason, .. }, _) | (_, LoginState::Failed { reason }) => {
            format!("{name} couldn't start: {reason}")
        }
        (_, LoginState::Checking) => format!("Starting {name}…"),
        (_, LoginState::SignedIn) => "Account: signed in".to_owned(),
        (_, LoginState::NotRequired) => "Running. No account needed.".to_owned(),
        (_, LoginState::SignedOut) => format!("{name} is not signed in."),
        (_, LoginState::Unknown) => format!("Running. {name} hasn't reported its account."),
        _ => format!("{name} hasn't been checked yet."),
    }
}

/// Turns the agent's switch in the instance's settings file.
fn set_enabled(file: &std::path::Path, id: &str, on: bool) -> Result<(), String> {
    edit_settings_file(file, |root| {
        let agents = root
            .entry("agents")
            .or_insert_with(|| Value::Object(Map::new()));
        if !agents.is_object() {
            *agents = Value::Object(Map::new());
        }
        if let Value::Object(agents) = agents {
            let entry = agents
                .entry(id.to_owned())
                .or_insert_with(|| Value::Object(Map::new()));
            if !entry.is_object() {
                *entry = Value::Object(Map::new());
            }
            if let Value::Object(entry) = entry {
                entry.insert("enabled".to_owned(), Value::Bool(on));
            }
        }
    })
    .map(drop)
}

impl LlmProvidersPage {
    /// Reads the agents' states again.
    pub(super) fn reload_agents(&mut self, cx: &mut Context<Self>) {
        match self.host.runtime().agent_states() {
            Ok(states) => self.agents = states,
            Err(error) => tracing::warn!(%error, "the agents' states could not be read"),
        }
        match self.host.runtime().local_server_states() {
            Ok(states) => self.local_servers = states.to_vec(),
            Err(error) => tracing::warn!(%error, "the local servers' states could not be read"),
        }
        cx.notify();
    }

    /// Turns the agent on or off; on, it is checked as at the opening.
    pub fn set_agent_enabled(&mut self, id: &str, on: bool, cx: &mut Context<Self>) {
        let file = self.host.runtime().instance().settings();
        if let Err(error) = set_enabled(&file, id, on) {
            self.agent_error = Some((id.to_owned(), error.into()));
            cx.notify();
            return;
        }
        self.agent_error = None;
        self.host.runtime().notify_providers_changed();
        self.reload_agents(cx);
        if on && KNOWN_AGENTS.iter().any(|agent| agent.id == id) {
            self.refresh_agent(id, cx);
        }
    }

    /// Runs the agent's terminal login in a terminal under its row ("Sign In", L194).
    pub fn sign_in_to_agent(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.sign_in.is_some() || self.sign_in_start.is_some() {
            return;
        }
        self.agent_error = None;
        let runtime = self.host.runtime().clone();
        let agent = id.to_owned();
        let started = self
            .host
            .spawn(async move { runtime.start_agent_sign_in(&agent, SIGN_IN_SIZE).await });
        let id = id.to_owned();
        self.sign_in_start = Some(cx.spawn(async move |this, cx| {
            let started = started.await;
            this.update(cx, |this, cx| {
                this.sign_in_start = None;
                match started {
                    Ok(Ok(started)) => {
                        let host = std::sync::Arc::clone(&this.host);
                        let info = started.terminal.clone();
                        let thread = info.thread;
                        let name = this
                            .agents
                            .iter()
                            .find(|state| state.id == id)
                            .map_or_else(|| id.clone(), |state| state.name.clone());
                        let terminal = cx.new(|cx| {
                            crate::terminal::InlineTerminal::for_terminal(host, info, cx)
                        });
                        this.sign_in = Some(SignIn {
                            title: signing_in(&name, &started.method),
                            _session: started,
                            agent: id,
                            thread,
                            terminal,
                            failure: None,
                        });
                        this.sign_in_changed(thread, cx);
                    }
                    Ok(Err(error)) => this.agent_error = Some((id, error.to_string().into())),
                    Err(error) => this.agent_error = Some((id, error.to_string().into())),
                }
                this.reload_agents(cx);
            })
            .ok();
        }));
        cx.notify();
    }

    /// Stops the sign-in's terminal ("Cancel"); the runtime then asks the login again.
    pub fn cancel_sign_in(&mut self, cx: &mut Context<Self>) {
        self.close_sign_in(cx);
    }

    /// Takes away the terminal of a sign-in that did not finish ("Close").
    pub fn close_sign_in(&mut self, cx: &mut Context<Self>) {
        self.sign_in = None;
        cx.notify();
    }

    /// Takes the sign-in's terminal away once it ended.
    pub(super) fn sign_in_changed(&mut self, thread: ThreadId, cx: &mut Context<Self>) {
        let Some(sign_in) = &self.sign_in else {
            return;
        };
        if sign_in.thread != thread {
            return;
        }
        let Some(ended) = self
            .host
            .runtime()
            .terminals(thread)
            .into_iter()
            .find(|info| !info.running)
        else {
            return;
        };
        if ended.exit_code == Some(0) {
            self.sign_in = None;
        } else if let Some(sign_in) = &mut self.sign_in {
            sign_in.failure = Some(sign_in_failed(ended.exit_code));
        }
        self.reload_agents(cx);
    }

    /// The sign-in running now, if one is.
    pub const fn agent_sign_in(&self) -> Option<&SignIn> {
        self.sign_in.as_ref()
    }

    /// Asks the agent's login again ("Refresh Account").
    pub fn refresh_agent(&mut self, id: &str, cx: &mut Context<Self>) {
        let runtime = self.host.runtime().clone();
        let id = id.to_owned();
        let checked = self
            .host
            .spawn(async move { runtime.refresh_agent(&id).await });
        cx.spawn(async move |this, cx| {
            let _ = checked.await;
            this.update(cx, Self::reload_agents).ok();
        })
        .detach();
        self.reload_agents(cx);
    }

    pub(super) fn render_agents(&self, cx: &Context<Self>) -> impl IntoElement {
        v_flex()
            .debug_selector(|| "llm-providers-section-agents".to_owned())
            .child(section_header(AGENT_CONNECTIONS))
            .children(self.agents.iter().map(|state| self.render_agent(state, cx)))
            .children(self.local_servers.iter().map(render_local_server))
    }

    fn render_agent(&self, state: &AgentState, cx: &Context<Self>) -> impl IntoElement {
        let declared = state.adapter == AdapterState::Declared;
        let id: SharedString = state.id.clone().into();
        let on = state.enabled;
        let checking = matches!(state.login, LoginState::Checking)
            || matches!(
                state.adapter,
                AdapterState::Installing | AdapterState::Updating
            );
        let switch_id = id.clone();
        let refresh_id = id;
        // The failure the status already tells is not repeated under it (#237).
        let error = self
            .agent_error
            .as_ref()
            .filter(|(failed, error)| *failed == state.id && error.as_ref() != status(state))
            .map(|(_, error)| error.clone());
        let selector = |name: &str| format!("agent-{name}-{}", state.id);
        v_flex()
            .id(SharedString::from(selector("row")))
            .debug_selector({
                let selector = selector("row");
                move || selector
            })
            .py_3()
            .gap_2()
            .child(
                h_flex()
                    .gap_4()
                    .justify_between()
                    .child(
                        v_flex()
                            .gap_0p5()
                            .child(Label::new(integration_title(&state.name)))
                            .child(muted(if declared {
                                "Allow Trama to run the command defined in Settings.".to_owned()
                            } else {
                                integration_description(&state.name)
                            })),
                    )
                    .child(
                        div()
                            .debug_selector({
                                let selector = selector("switch");
                                move || selector
                            })
                            .child(
                                Switch::new(
                                    SharedString::from(selector("switch")),
                                    if on {
                                        ToggleState::Selected
                                    } else {
                                        ToggleState::Unselected
                                    },
                                )
                                .on_click(cx.listener(
                                    move |this, toggle: &ToggleState, _, cx| {
                                        this.set_agent_enabled(
                                            &switch_id,
                                            *toggle == ToggleState::Selected,
                                            cx,
                                        );
                                    },
                                )),
                            ),
                    ),
            )
            .child(
                div()
                    .debug_selector({
                        let selector = selector("status");
                        move || selector
                    })
                    .child(muted(status(state))),
            )
            .when(!declared, |this| {
                this.child(self.render_account(state, checking, refresh_id, cx))
            })
            .when_some(error, |this, error| {
                this.child(
                    div()
                        .debug_selector({
                            let selector = selector("error");
                            move || selector
                        })
                        .child(Label::new(error).size(LabelSize::Small).color(Color::Error)),
                )
            })
    }

    fn render_account(
        &self,
        state: &AgentState,
        checking: bool,
        id: SharedString,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let claude = state.id == CLAUDE_AGENT;
        let signed_out = matches!(
            state.login,
            LoginState::SignedOut | LoginState::Unknown | LoginState::Unchecked
        );
        let (title, description): (String, String) = if claude {
            (
                SIGN_IN_TO_CLAUDE_AGENT.to_owned(),
                CLAUDE_AGENT_DESCRIPTION.to_owned(),
            )
        } else {
            (
                format!("{} Account", state.name),
                format!("Manage the account the {} integration uses.", state.name),
            )
        };
        let selector = format!("agent-refresh-{}", state.id);
        let signing = self
            .sign_in
            .as_ref()
            .filter(|sign_in| sign_in.agent == state.id);
        let sign_in_id = id.clone();
        let sign_in_selector = format!("agent-sign-in-{}", state.id);
        let terminal_selector = format!("agent-sign-in-terminal-{}", state.id);
        v_flex()
            .gap_1()
            .child(Label::new(title).size(LabelSize::Small))
            .child(muted(description))
            .when(!state.enabled, |this| this.child(muted(TURN_ON_TO_SIGN_IN)))
            .when_some(signing, |this, sign_in| {
                this.child(Label::new(sign_in.title.clone()).size(LabelSize::Small))
                    .child(
                        div()
                            .debug_selector(move || terminal_selector)
                            .h(px(SIGN_IN_HEIGHT))
                            .child(sign_in.terminal.clone()),
                    )
                    .child(Self::render_sign_in_end(sign_in, cx))
            })
            .when(signing.is_none(), |this| {
                this.child(
                    div()
                        .self_start()
                        .debug_selector(move || sign_in_selector)
                        .child(
                            Button::new(
                                SharedString::from(format!("sign-in-{id}")),
                                sign_in_label(state),
                            )
                            .style(ButtonStyle::Outlined)
                            .disabled(
                                !state.enabled
                                    || checking
                                    || self.sign_in_start.is_some()
                                    || self.sign_in.is_some()
                                    || (!signed_out && !failed(state)),
                            )
                            .on_click(cx.listener(
                                move |this, _: &ClickEvent, _, cx| {
                                    this.sign_in_to_agent(&sign_in_id, cx);
                                },
                            )),
                        ),
                )
            })
            .child(
                div().self_start().debug_selector(move || selector).child(
                    Button::new(SharedString::from(format!("refresh-{id}")), REFRESH_ACCOUNT)
                        .style(ButtonStyle::Outlined)
                        .disabled(!state.enabled || checking)
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.refresh_agent(&id, cx);
                        })),
                ),
            )
    }
}

impl LlmProvidersPage {
    /// Under the sign-in's terminal: "Cancel" while it runs; why it did not finish and "Close"
    /// once it ended without success.
    fn render_sign_in_end(sign_in: &SignIn, cx: &Context<Self>) -> AnyElement {
        let Some(failure) = sign_in.failure.clone() else {
            return div()
                .self_start()
                .debug_selector(|| "cancel-agent-sign-in".to_owned())
                .child(
                    Button::new("cancel-agent-sign-in", CANCEL_SIGN_IN)
                        .style(ButtonStyle::Outlined)
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.cancel_sign_in(cx);
                        })),
                )
                .into_any_element();
        };
        v_flex()
            .gap_1()
            .child(
                div()
                    .debug_selector(|| "agent-sign-in-error".to_owned())
                    .child(
                        Label::new(failure)
                            .size(LabelSize::Small)
                            .color(Color::Error),
                    ),
            )
            .child(
                div()
                    .self_start()
                    .debug_selector(|| "close-agent-sign-in".to_owned())
                    .child(
                        Button::new("close-agent-sign-in", CLOSE_SIGN_IN)
                            .style(ButtonStyle::Outlined)
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.close_sign_in(cx);
                            })),
                    ),
            )
            .into_any_element()
    }
}

/// Whether the agent's last check failed, which a sign-in may fix.
const fn failed(state: &AgentState) -> bool {
    matches!(state.login, LoginState::Failed { .. })
}
