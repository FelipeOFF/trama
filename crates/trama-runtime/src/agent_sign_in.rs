//! The "Sign In" of a known agent (L194), as the reference's `sign_in_to_agent`.
//!
//! The agent's terminal login, the one it announces in its `initialize`, runs in a terminal of
//! the app, on a pty of its own, where the person signs in. When the terminal ends, the agent's
//! login is asked again, as "Refresh Account" does, and its state goes out to the readers.

use std::sync::Arc;

use tokio::sync::oneshot;
use trama_acp::AuthMethodKind;

use crate::known_agents::{self, AgentState, KnownAgent, LoginState};
use crate::{Runtime, RuntimeError, TerminalInfo, TerminalSize};

/// A sign-in under way: its terminal and the name of the agent's login method.
#[derive(Debug)]
#[non_exhaustive]
pub struct AgentSignIn {
    pub terminal: TerminalInfo,
    /// The method's name, as the agent announces it, for "Signing in to <agent> with <method>".
    pub method: String,
    terminals: Arc<crate::terminals::Terminals>,
    refreshed: oneshot::Receiver<Option<AgentState>>,
}

impl AgentSignIn {
    /// Waits for the account check started after this terminal closed.
    pub async fn refreshed(&mut self) -> Option<AgentState> {
        (&mut self.refreshed).await.ok().flatten()
    }
}

impl Drop for AgentSignIn {
    fn drop(&mut self) {
        self.terminals.forget_thread(self.terminal.thread);
    }
}

impl Runtime {
    /// Starts the terminal login of the known agent `id`, which must be on, and gives its
    /// terminal, which the app shows and the person types in. Once the terminal ends, the agent
    /// is checked again in the background.
    pub async fn start_agent_sign_in(
        &self,
        id: &str,
        size: TerminalSize,
    ) -> Result<AgentSignIn, RuntimeError> {
        let agent = known_agents::known(id).ok_or_else(|| RuntimeError::UnknownProvider {
            provider: id.to_owned(),
        })?;
        let name = agent.policy.name.to_owned();
        let settings = self.inner.live_settings(None)?;
        if !known_agents::enabled(&settings, id) {
            return Err(RuntimeError::AgentOff {
                id: id.to_owned(),
                name,
            });
        }
        let (login, method) = self
            .terminal_login(agent, &settings)
            .await
            .inspect_err(|error| self.sign_in_failed(agent.id, error))?;
        let dir = self
            .inner
            .home
            .clone()
            .unwrap_or_else(|| self.inner.instance.dir().to_path_buf());
        let terminals = Arc::clone(&self.inner.terminals);
        let (terminal, mut closed) = terminals
            .open_sign_in(login, dir, size)
            .map_err(|error| RuntimeError::SignInNotStarted {
                name,
                reason: error.to_string(),
            })
            .inspect_err(|error| self.sign_in_failed(agent.id, error))?;
        let runtime = self.clone();
        let (send, refreshed) = oneshot::channel();
        tokio::spawn(async move {
            let _ = closed.changed().await;
            let _ = send.send(runtime.refresh_agent_after_sign_in(agent).await);
        });
        Ok(AgentSignIn {
            terminal,
            method,
            terminals,
            refreshed,
        })
    }

    /// The failure goes to the agent's state as its reason only, which the state shows after
    /// "<agent> couldn't start:" (#237).
    fn sign_in_failed(&self, id: &str, error: &RuntimeError) {
        let reason = match error {
            RuntimeError::SignInNotStarted { reason, .. } => reason.clone(),
            other => other.to_string(),
        };
        self.login_changed(id, LoginState::Failed { reason });
    }

    /// The terminal login the agent announces, from a process started for it, as the startup
    /// check starts one.
    async fn terminal_login(
        &self,
        agent: &'static KnownAgent,
        settings: &crate::Settings,
    ) -> Result<(trama_acp::LoginCommand, String), RuntimeError> {
        let name = agent.policy.name.to_owned();
        let started = self
            .start_sign_in_probe(agent, settings)
            .await
            .ok_or_else(|| RuntimeError::SignInNotStarted {
                name: name.clone(),
                reason: self
                    .adapter_failure(agent.id)
                    .unwrap_or_else(|| "the agent was not installed".to_owned()),
            })?;
        let started = started.map_err(|error| RuntimeError::SignInNotStarted {
            name: name.clone(),
            reason: error.to_string(),
        })?;
        let method = started
            .auth_methods()
            .into_iter()
            .find(|method| method.kind == AuthMethodKind::Terminal)
            .ok_or(RuntimeError::NoTerminalSignIn { name })?;
        Ok((started.terminal_login(&method.id)?, method.name))
    }
}
