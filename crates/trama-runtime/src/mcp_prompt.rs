//! O prompt MCP que a pessoa invoca com `/servidor:prompt args` no começo do prompt (I36 do grill
//! do M4b), como uma skill que só ela invoca.
//!
//! O comando é um prompt quando o servidor está declarado no checkout, com o nome que conecta ou
//! um dos outros nomes do mesmo endpoint, e lista o prompt; o servidor é o do nome mais longo que
//! começa o comando seguido de `:`, como no `@servidor:uri`. Senão, ele segue literal, como um
//! `/nome` que não é skill. Os servidores sobem só quando o comando cita um servidor declarado. As
//! palavras dos argumentos, separadas como no shell, vão para os campos do prompt na ordem em que
//! o servidor os lista, e o último campo leva o resto delas; falta de um campo obrigatório recusa
//! o prompt antes dos hooks.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use trama_core::ThreadId;
use trama_extensions::skills::split_arguments;
use trama_mcp::{McpPrompt, PromptArgument, Servers};

use crate::mcp::{self, McpSettings};
use crate::runtime::Inner;
use crate::{RuntimeError, Settings};

/// Um prompt MCP achado pelo comando.
pub struct Found {
    servers: Arc<Servers>,
    /// O servidor, pelo nome com que conecta.
    server: String,
    prompt: McpPrompt,
}

/// O prompt do comando `name` (`servidor:prompt`) num checkout em `root`, com os servidores da
/// thread, ou `None` quando o comando não é um prompt de um servidor declarado.
pub async fn find(
    inner: &Inner,
    thread: ThreadId,
    root: &Path,
    settings: &Settings,
    name: &str,
) -> Result<Option<Found>, RuntimeError> {
    if !name.contains(':') {
        return Ok(None);
    }
    let mcp = McpSettings::read(settings)?;
    let expansion = mcp::Expansion::of(inner, Some(root)).await;
    let list = Box::pin(mcp.resolve(&expansion, inner.home.as_deref(), Some(root))).await;
    let Some((declared, prompt)) = list.prefixed(name).filter(|_| list.enabled) else {
        return Ok(None);
    };
    let server = declared.name.clone();
    let Some(servers) = mcp::prompt_servers(inner, Some(thread), root, (&list, mcp.timeouts))
    else {
        return Ok(None);
    };
    match trama_mcp::prompt(&servers, &server, prompt).await {
        Ok(Some(prompt)) => Ok(Some(Found {
            servers,
            server,
            prompt,
        })),
        Ok(None) => Ok(None),
        Err(reason) => Err(refused(name, reason)),
    }
}

impl Found {
    /// Os campos do prompt com as palavras de `args`, ou a recusa quando falta um obrigatório.
    pub fn fields(
        &self,
        command: &str,
        args: &str,
    ) -> Result<BTreeMap<String, String>, RuntimeError> {
        let fields = fields(&self.prompt.arguments, split_arguments(args));
        let missing = self
            .prompt
            .arguments
            .iter()
            .find(|argument| argument.required && !fields.contains_key(&argument.name));
        match missing {
            None => Ok(fields),
            Some(argument) => Err(refused(
                command,
                format!(
                    "falta o argumento obrigatório `{}`; use `{}`",
                    argument.name,
                    usage(command, &self.prompt.arguments)
                ),
            )),
        }
    }

    /// As mensagens do prompt com os campos, como o modelo as lê, com as imagens gravadas em
    /// `images`.
    pub async fn messages(
        &self,
        command: &str,
        fields: &BTreeMap<String, String>,
        images: &Path,
    ) -> Result<String, RuntimeError> {
        trama_mcp::get_prompt(
            &self.servers,
            &self.server,
            &self.prompt.name,
            fields,
            images,
        )
        .await
        .map_err(|reason| refused(command, reason))
    }
}

/// Os campos dos argumentos com as palavras, na ordem; o último leva o resto delas.
fn fields(arguments: &[PromptArgument], words: Vec<String>) -> BTreeMap<String, String> {
    let mut words = words.into_iter();
    let mut fields = BTreeMap::new();
    for (position, argument) in arguments.iter().enumerate() {
        let value = if position + 1 == arguments.len() {
            let rest: Vec<String> = words.by_ref().collect();
            (!rest.is_empty()).then(|| rest.join(" "))
        } else {
            words.next()
        };
        if let Some(value) = value {
            fields.insert(argument.name.clone(), value);
        }
    }
    fields
}

/// Como invocar o prompt: os obrigatórios entre `<>` e os opcionais entre `[]`.
fn usage(command: &str, arguments: &[PromptArgument]) -> String {
    let mut usage = format!("/{command}");
    for argument in arguments {
        let shown = if argument.required {
            format!(" <{}>", argument.name)
        } else {
            format!(" [{}]", argument.name)
        };
        usage.push_str(&shown);
    }
    usage
}

fn refused(command: &str, reason: String) -> RuntimeError {
    RuntimeError::McpPromptRefused {
        command: command.to_owned(),
        reason,
    }
}
