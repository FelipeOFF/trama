//! How long the Trama waits for the person's login shell to print its environment (L179), the
//! setting `login_shell.timeout`: the app reads it when it opens, and the agents when they start.

use std::time::Duration;

use crate::settings::{Scope, Settings};
use crate::{Instance, SettingsError};

/// The section of the settings with the login shell's options.
const SECTION: &str = "login_shell";

/// The default of `login_shell.timeout`.
pub const DEFAULT_LOGIN_SHELL_TIMEOUT: Duration = Duration::from_secs(10);

/// How long to wait for the login shell, by `login_shell.timeout` in seconds.
pub fn timeout(settings: &Settings) -> Result<Duration, SettingsError> {
    Ok(settings
        .get_at::<u64>(&[SECTION, "timeout"])?
        .map_or(DEFAULT_LOGIN_SHELL_TIMEOUT, Duration::from_secs))
}

/// How long to wait for the login shell, by the instance's settings file. A file that cannot be
/// read or is not valid leaves the default, with a warning.
pub fn login_shell_timeout(instance: &Instance) -> Duration {
    Settings::load([(Scope::Instance, instance.settings())])
        .and_then(|settings| timeout(&settings))
        .unwrap_or_else(|error| {
            tracing::warn!(%error, "the login shell has the default timeout");
            DEFAULT_LOGIN_SHELL_TIMEOUT
        })
}
