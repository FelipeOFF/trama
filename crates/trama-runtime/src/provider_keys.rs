//! The keys of the built-in providers, as Settings › LLM Providers puts, changes and removes them
//! (#228), as the reference's `set_api_key`, "Reset Key", "Paste API key from environment
//! variable" and "Import Existing Key".
//!
//! A key goes to the instance's encrypted credentials, where `trama auth login` keeps it, never
//! to the settings files. The environment variable of the provider still comes first when the
//! key is used (F19). Each change tells the readers of the instance that the providers changed,
//! so the model selector reads its catalog again at once.

use std::sync::Arc;

use serde_json::{Map, Value};
use trama_llm::credentials::{Credential, Credentials, ProviderId};

use crate::auth::{self, Found};
use crate::providers::{self, custom_endpoint};
use crate::tools::settings_file;
use crate::{InstanceEvent, Runtime, RuntimeError};

/// The key of a built-in provider, as the page shows it, without the key itself.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ProviderKey {
    pub provider: ProviderId,
    /// Where the credential the provider uses comes from, none without one, or why it could not
    /// be read.
    pub found: Result<Option<Found>, String>,
    /// Whether a key is stored for the provider, even when its environment variable comes
    /// first: "Reset Key" removes it.
    pub stored: bool,
    /// The first of the provider's environment variables with a value now, which "Paste API key
    /// from environment variable" takes; none when no variable has one.
    pub env_var: Option<&'static str>,
    /// Whether the `OpenCode` CLI's login on this computer keeps a key for the provider, which
    /// "Import Existing Key" takes.
    pub opencode: bool,
}

impl Runtime {
    /// Saves the fields owned by the Custom Provider form and keeps its key tied to the URL.
    pub async fn save_custom_provider(
        &self,
        id: String,
        section: Map<String, Value>,
        key: Option<String>,
    ) -> Result<(), String> {
        let section = Value::Object(section);
        let file = self.instance().settings();
        let result = self
            .with_credentials(move |credentials| {
                let endpoint =
                    custom_endpoint(&section).ok_or("Enter a valid HTTP or HTTPS base URL.")?;
                settings_file::edit_with_credentials(
                    &file,
                    |root| {
                        let providers = provider_sections(root);
                        if providers
                            .get(&id)
                            .and_then(custom_endpoint)
                            .is_some_and(|old| {
                                old.trim_end_matches('/') != endpoint.trim_end_matches('/')
                            })
                        {
                            credentials
                                .set_custom_key(&id, endpoint, None)
                                .map_err(|error| error.to_string())?;
                        }
                        replace_custom_fields(providers, &id, &section);
                        Ok(())
                    },
                    || {
                        if let Some(key) = key {
                            credentials
                                .set_custom_key(&id, endpoint, Some(key))
                                .map_err(|error| error.to_string())?;
                        }
                        Ok(())
                    },
                )
            })
            .await;
        self.notify_providers_changed();
        result
    }

    /// Removes the stored key before taking the provider out of settings.
    pub async fn remove_custom_provider(&self, id: String) -> Result<(), String> {
        let file = self.instance().settings();
        let result = self
            .with_credentials(move |credentials| {
                settings_file::edit_with_credentials(
                    &file,
                    |root| {
                        credentials
                            .remove(&ProviderId::Custom(id.clone()))
                            .map_err(|error| error.to_string())?;
                        provider_sections(root).remove(&id);
                        Ok(())
                    },
                    || Ok(()),
                )
            })
            .await;
        self.notify_providers_changed();
        result
    }

    /// The custom providers waiting for a key after changing their URL.
    pub async fn missing_custom_keys(&self) -> Vec<String> {
        self.with_credentials(|credentials| credentials.missing_custom_keys().unwrap_or_default())
            .await
    }

    /// The key of the provider: where its credential comes from, and what the page can import.
    pub async fn provider_key(&self, provider: &ProviderId) -> ProviderKey {
        let provider = provider.clone();
        self.with_credentials(move |credentials| {
            let found = credentials
                .resolve(&provider)
                .map(|resolved| resolved.map(auth::found))
                .map_err(|error| error.to_string());
            let stored = matches!(
                credentials.get(&provider),
                Ok(Some(Credential::ApiKey { .. }))
            );
            ProviderKey {
                stored,
                env_var: credentials.env_key(&provider).map(|(variable, _)| variable),
                opencode: credentials.opencode_key(&provider).is_some(),
                found,
                provider,
            }
        })
        .await
    }

    /// Keeps the key of the provider in place of the stored credential, trimmed. A blank key is
    /// refused and the stored one stays.
    pub async fn set_provider_key(
        &self,
        provider: &ProviderId,
        key: &str,
    ) -> Result<(), RuntimeError> {
        let key = key.trim().to_owned();
        if key.is_empty() {
            return Err(RuntimeError::EmptyApiKey);
        }
        let provider = provider.clone();
        self.with_credentials(move |credentials| {
            credentials.set(&provider, Credential::api_key(key))
        })
        .await?;
        self.notify_providers_changed();
        Ok(())
    }

    /// Removes the stored key of the provider ("Reset Key") and tells whether there was one. The
    /// environment variable, if set, still gives the provider a key.
    pub async fn reset_provider_key(&self, provider: &ProviderId) -> Result<bool, RuntimeError> {
        let removed = self.logins().remove(provider).await?;
        self.notify_providers_changed();
        Ok(removed)
    }

    /// Keeps the value of the provider's environment variable as its stored key ("Paste API key
    /// from environment variable"), and tells which variable it came from; none when no variable
    /// has a value, and nothing changes.
    pub async fn paste_env_key(
        &self,
        provider: &ProviderId,
    ) -> Result<Option<&'static str>, RuntimeError> {
        let provider = provider.clone();
        let pasted = self
            .with_credentials(move |credentials| {
                let Some((variable, key)) = credentials.env_key(&provider) else {
                    return Ok(None);
                };
                credentials.set(&provider, Credential::api_key(key))?;
                Ok::<_, RuntimeError>(Some(variable))
            })
            .await?;
        if pasted.is_some() {
            self.notify_providers_changed();
        }
        Ok(pasted)
    }

    /// Keeps the key the `OpenCode` CLI's login has for the provider as its stored key ("Import
    /// Existing Key"), and tells whether there was one.
    pub async fn import_opencode_key(&self, provider: &ProviderId) -> Result<bool, RuntimeError> {
        let provider = provider.clone();
        let imported = self
            .with_credentials(move |credentials| {
                let Some(key) = credentials.opencode_key(&provider) else {
                    return Ok(false);
                };
                credentials.set(&provider, Credential::api_key(key))?;
                Ok::<_, RuntimeError>(true)
            })
            .await?;
        if imported {
            self.notify_providers_changed();
        }
        Ok(imported)
    }

    /// Tells the readers of the instance that the providers changed, as a key, a login or a
    /// provider of the settings, so the model selector reads its catalog again (#228).
    pub fn notify_providers_changed(&self) {
        self.inner.events.send(InstanceEvent::ProvidersChanged);
    }

    /// Runs `operation` on the credentials off the runtime: the keychain may wait for the person.
    async fn with_credentials<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&Credentials) -> T + Send + 'static,
    ) -> T {
        let credentials: Arc<Credentials> = self.inner.providers.credentials();
        match tokio::task::spawn_blocking(move || operation(&credentials)).await {
            Ok(result) => result,
            Err(error) => std::panic::resume_unwind(error.into_panic()),
        }
    }
}

fn provider_sections(root: &mut Map<String, Value>) -> &mut Map<String, Value> {
    let providers = root
        .entry(providers::SECTION)
        .or_insert_with(|| Value::Object(Map::new()));
    if !providers.is_object() {
        *providers = Value::Object(Map::new());
    }
    match providers {
        Value::Object(providers) => providers,
        _ => unreachable!("provider sections are an object"),
    }
}

fn replace_custom_fields(providers: &mut Map<String, Value>, id: &str, section: &Value) {
    let mut values = providers
        .remove(id)
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default();
    for field in ["preset", "api", "base_url", "headers"] {
        values.remove(field);
    }
    if let Some(fields) = section.as_object() {
        values.extend(fields.clone());
    }
    providers.insert(id.to_owned(), Value::Object(values));
}
