//! Agent Connections (#228, L191), at the top of the page.
//!
//! As the reference's `RegistryAgentsSettingsView`: the agents the Trama knows and the declared
//! ones, each with its switch, `agents.<id>.enabled`, and the state of its adapter and login.
//!
//! Turning an agent on installs or updates its adapter and asks its login in the background, as
//! the detection of the opening does; turning it off keeps its state. "Refresh Account" asks the
//! login again. The reference's "Sign In" runs the agent's terminal login in a terminal inside
//! its window; the Trama asks the person to sign in outside it and check again, as its onboarding
//! (#214) does.

use gpui::{ClickEvent, Context};
use serde_json::{Map, Value};
use trama_runtime::{AdapterState, AgentState, LoginState, edit_settings_file};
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
pub const SIGN_IN_OUTSIDE: &str = "Sign in outside Trama, then check your sign-in.";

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
        return INTEGRATION_OFF.to_owned();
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
        if on {
            self.refresh_agent(id, cx);
        }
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
    }

    fn render_agent(&self, state: &AgentState, cx: &Context<Self>) -> impl IntoElement {
        let id: SharedString = state.id.clone().into();
        let on = state.enabled;
        let checking = matches!(state.login, LoginState::Checking)
            || matches!(
                state.adapter,
                AdapterState::Installing | AdapterState::Updating
            );
        let switch_id = id.clone();
        let refresh_id = id;
        let error = self
            .agent_error
            .as_ref()
            .filter(|(failed, _)| *failed == state.id)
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
                            .child(muted(integration_description(&state.name))),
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
            .child(self.render_account(state, checking, refresh_id, cx))
            .when_some(error, |this, error| {
                this.child(Label::new(error).size(LabelSize::Small).color(Color::Error))
            })
    }

    fn render_account(
        &self,
        state: &AgentState,
        checking: bool,
        id: SharedString,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let _ = self;
        let claude = state.id == CLAUDE_AGENT;
        let signed_out = matches!(state.login, LoginState::SignedOut | LoginState::Unknown);
        let (title, description): (String, String) = if claude {
            (
                SIGN_IN_TO_CLAUDE_AGENT.to_owned(),
                CLAUDE_AGENT_DESCRIPTION.to_owned(),
            )
        } else {
            (
                format!("{} Account", state.name),
                format!("Sign in to {} outside Trama.", state.name),
            )
        };
        let selector = format!("agent-refresh-{}", state.id);
        v_flex()
            .gap_1()
            .child(Label::new(title).size(LabelSize::Small))
            .child(muted(description))
            .when(!state.enabled, |this| this.child(muted(TURN_ON_TO_SIGN_IN)))
            .when(state.enabled && signed_out, |this| {
                let selector = format!("agent-sign-in-outside-{}", state.id);
                this.child(
                    div()
                        .debug_selector(move || selector)
                        .child(muted(SIGN_IN_OUTSIDE)),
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
