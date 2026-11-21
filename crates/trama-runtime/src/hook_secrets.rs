//! Os segredos do cofre nos headers dos hooks `http` (I51, I55, I56 do grill do M4b).
//!
//! Uma variável dos headers que o `allowedEnvVars` do hook e o `httpHookAllowedEnvVars` deixam, e
//! que o ambiente não tem, vem do cofre: de uma fonte pessoal sempre, e de uma que chega com o
//! checkout só liberada para o workspace dele. No turno de provider, quem pede é o motor de hooks,
//! na hora do request. No turno do Claude Agent, quem roda o hook é o agente, que expande os
//! headers do ambiente dele e não lê o cofre: os hooks das settings do Trama vão à camada de flag
//! com o valor do cofre já no header.

use std::collections::HashMap;
use std::path::Path;

use serde_json::{Map, Value};
use trama_hooks::HttpPolicy;

use crate::hooks::{self, HOOKS_SETTING};
use crate::runtime::Inner;
use crate::secrets::{self, Expanded, Reach, SecretName, Secrets};
use crate::{Settings, SettingsScope};

/// O valor do cofre da variável `name` dos headers do hook `hook`, de uma fonte em `reach`:
/// `Ok(None)` sem o segredo no cofre, e o aviso quando ele fica vazio, sem liberação ou porque o
/// cofre não pôde ser lido.
pub async fn vault_header(
    secrets: &Secrets,
    name: &SecretName,
    reach: &Reach,
    hook: &str,
) -> Result<Option<String>, String> {
    let place = format!("dos headers do hook `{hook}`");
    match secrets.from_vault(name, reach).await {
        Ok(Expanded::Value(value)) => Ok(Some(value)),
        Ok(Expanded::Absent) => Ok(None),
        Ok(Expanded::Withheld) => Err(secrets::withheld(name, reach.workspace(), &place)),
        Err(error) => Err(format!("o `${{{name}}}` {place} ficou vazio: {error}")),
    }
}

/// Os blocos `hooks` das settings do Trama, do arquivo que vale mais para o que vale menos, com os
/// segredos do cofre nos headers dos hooks `http`, e os avisos dos que ficaram vazios, cada um uma
/// vez. Uma variável que o ambiente tem fica para o agente expandir.
pub async fn flag_blocks(
    inner: &Inner,
    settings: &Settings,
    root: &Path,
) -> (Vec<Value>, Vec<String>) {
    let claude = hooks::claude_settings(settings, inner.home.as_deref(), Some(root));
    let mut vault = HeaderVault {
        secrets: &inner.secrets,
        policy: hooks::http_policy(settings, claude.as_ref()),
        withheld: Vec::new(),
    };
    let workspace = secrets::workspace(&inner.db, root).await;
    let mut blocks = Vec::new();
    for (scope, _, block) in settings.each_file(HOOKS_SETTING).into_iter().rev() {
        let reach = match scope {
            SettingsScope::Instance => Reach::Personal,
            SettingsScope::Workspace => Reach::Workspace(workspace.clone()),
        };
        let mut block = block.clone();
        vault.block(&mut block, &reach).await;
        blocks.push(block);
    }
    (blocks, vault.withheld)
}

/// O cofre dos headers dos hooks `http` que vão ao agente.
struct HeaderVault<'a> {
    secrets: &'a Secrets,
    policy: HttpPolicy,
    withheld: Vec<String>,
}

impl HeaderVault<'_> {
    /// Os hooks `http` do bloco com os segredos do cofre nos headers.
    async fn block(&mut self, block: &mut Value, reach: &Reach) {
        let handlers: Vec<&mut Map<String, Value>> = block
            .as_object_mut()
            .into_iter()
            .flat_map(|events| events.values_mut())
            .filter_map(Value::as_array_mut)
            .flatten()
            .filter_map(|group| group.get_mut("hooks"))
            .filter_map(Value::as_array_mut)
            .flatten()
            .filter_map(Value::as_object_mut)
            .filter(|handler| handler.get("type").and_then(Value::as_str) == Some("http"))
            .collect();
        for handler in handlers {
            self.handler(handler, reach).await;
        }
    }

    async fn handler(&mut self, handler: &mut Map<String, Value>, reach: &Reach) {
        let allowed: Vec<String> = handler
            .get("allowedEnvVars")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
        let url = handler
            .get("url")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let Some(headers) = handler.get_mut("headers").and_then(Value::as_object_mut) else {
            return;
        };
        let mut values: HashMap<String, Option<String>> = HashMap::new();
        for value in headers.values_mut() {
            let Some(text) = value.as_str() else {
                continue;
            };
            for name in trama_hooks::header_variables(text) {
                let wanted = allowed.iter().any(|allowed| allowed == name)
                    && self.policy.allows_env_var(name);
                if wanted && !values.contains_key(name) {
                    let found = self.value(name, reach, &url).await;
                    values.insert(name.to_owned(), found);
                }
            }
            let replaced = trama_hooks::replace_header_variables(text, |name| {
                values.get(name).cloned().flatten()
            });
            *value = Value::String(replaced);
        }
    }

    /// O que o header leva no lugar da variável: o valor do cofre, ou vazio quando ele fica de
    /// fora; nada quando o ambiente a tem ou o cofre não, e o agente a expande sozinho.
    async fn value(&mut self, name: &str, reach: &Reach, url: &str) -> Option<String> {
        let name = name.parse::<SecretName>().ok()?;
        if self.secrets.in_environment(&name) {
            return None;
        }
        match vault_header(self.secrets, &name, reach, url).await {
            Ok(found) => found,
            Err(warning) => {
                if !self.withheld.contains(&warning) {
                    self.withheld.push(warning);
                }
                Some(String::new())
            }
        }
    }
}
