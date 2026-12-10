//! The "Sign In" of a known agent (L194), as the reference's `sign_in_to_agent`.
//!
//! The agent's terminal login, the one it announces in its `initialize`, runs in a terminal of
//! the app, on a pty of its own, where the person signs in. When the terminal ends, the agent's
//! login is asked again, as "Refresh Account" does, and its state goes out to the readers.

use tokio::sync::broadcast::error::RecvError;
use trama_acp::AuthMethodKind;

use crate::known_agents::{self, KnownAgent};
use crate::{InstanceEvent, Runtime, RuntimeError, TerminalInfo, TerminalSize};

/// A sign-in under way: its terminal and the name of the agent's login method.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct AgentSignIn {
    pub terminal: TerminalInfo,
    /// The method's name, as the agent announces it, for "Signing in to <agent> with <method>".
    pub method: String,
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
        let (login, method) = self.terminal_login(agent, &settings).await?;
        let dir = self
            .inner
            .home
            .clone()
            .unwrap_or_else(|| self.inner.instance.dir().to_path_buf());
        // Subscribed before the terminal starts, so its end is not missed.
        let events = self.subscribe();
        let terminal = self
            .inner
            .terminals
            .open_sign_in(login, dir, size)
            .map_err(|error| RuntimeError::SignInNotStarted {
                name,
                reason: error.to_string(),
            })?;
        let runtime = self.clone();
        let terminal_id = terminal.id;
        let thread = terminal.thread;
        tokio::spawn(async move {
            runtime.ended(thread, terminal_id, events).await;
            runtime.refresh_agent(agent.id).await;
        });
        Ok(AgentSignIn { terminal, method })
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

    /// Waits until the terminal of `thread` ends, or until it leaves the registry.
    async fn ended(
        &self,
        thread: trama_core::ThreadId,
        terminal: crate::TerminalId,
        mut events: tokio::sync::broadcast::Receiver<InstanceEvent>,
    ) {
        loop {
            let running = self
                .terminals(thread)
                .into_iter()
                .find(|info| info.id == terminal)
                .is_some_and(|info| info.running);
            if !running {
                return;
            }
            match events.recv().await {
                Ok(_) | Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => return,
            }
        }
    }
}
