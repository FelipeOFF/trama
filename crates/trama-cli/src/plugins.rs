//! O `trama plugins list`: os plugins que o Claude Code instalou para o diretório atual, se estão
//! ligados e o que cada um traz, e o que ficou de fora deles (I44). Só lê.

use std::fmt::Write as _;
use std::io::{self, Write};

use serde_json::{Value, json};
use trama_runtime::{Plugin, Plugins};

use crate::args::{PluginsArgs, PluginsCommand};
use crate::extensions::{self, OpenError};
use crate::output;

/// Roda o comando e devolve o código de saída do processo.
pub async fn run(args: PluginsArgs) -> u8 {
    let PluginsCommand::List { json } = args.command;
    match list().await {
        Ok(plugins) => {
            let plugins = plugins.unwrap_or_else(|| {
                extensions::warn([
                    "a `claude_code.enabled` desligada deixa de fora as fontes do Claude Code, e \
                     nenhum plugin carrega",
                ]);
                Plugins::default()
            });
            extensions::warn(problems(&plugins));
            let shown = if json {
                format!("{}\n", list_json(plugins.all()))
            } else {
                list_text(plugins.all())
            };
            extensions::print(&shown);
            output::COMPLETED
        }
        Err(error) => {
            let _ = writeln!(io::stderr(), "erro: {error}");
            output::FAILED
        }
    }
}

async fn list() -> Result<Option<Plugins>, OpenError> {
    let (runtime, dir) = extensions::open().await?;
    Ok(runtime.plugins(dir).await?)
}

/// O que ficou de fora: do registro, de cada plugin e dos servidores MCP dele.
fn problems(plugins: &Plugins) -> Vec<String> {
    let mut problems: Vec<String> = plugins.problems().iter().map(ToString::to_string).collect();
    for plugin in plugins.all() {
        problems.extend(plugin.problems.iter().map(ToString::to_string));
        problems.extend(plugin.mcp_servers().1.iter().map(ToString::to_string));
    }
    problems
}

/// Uma linha por plugin, com o id, se está ligado, a versão e a pasta, e uma linha recuada para
/// cada tipo de componente que ele traz.
fn list_text(plugins: &[Plugin]) -> String {
    let mut text = String::new();
    for plugin in plugins {
        let _ = writeln!(
            text,
            "{}\t{}\t{}\t{}",
            plugin.id,
            state(plugin),
            plugin.version.as_deref().unwrap_or("-"),
            plugin.root.display()
        );
        let hooks = plugin.hook_count();
        if hooks > 0 {
            let _ = writeln!(text, "\thooks: {hooks}");
        }
        let components = [
            ("skills", plugin.skill_names()),
            ("servidores MCP", mcp_names(plugin)),
            ("agents, que o Trama não carrega", plugin.agents()),
        ];
        for (kind, names) in components {
            if !names.is_empty() {
                let _ = writeln!(text, "\t{kind}: {}", names.join(", "));
            }
        }
    }
    text
}

/// Se o plugin está ligado e onde isso foi decidido.
fn state(plugin: &Plugin) -> String {
    let word = if plugin.enabled {
        "ligado"
    } else {
        "desligado"
    };
    match &plugin.decided_in {
        Some(file) => format!("{word} em {}", file.display()),
        None if plugin.enabled => word.to_owned(),
        None => format!("{word} pelo manifesto"),
    }
}

fn mcp_names(plugin: &Plugin) -> Vec<String> {
    plugin
        .mcp_servers()
        .0
        .into_iter()
        .map(|(name, _)| name)
        .collect()
}

fn list_json(plugins: &[Plugin]) -> Value {
    Value::Array(
        plugins
            .iter()
            .map(|plugin| {
                let options: Vec<Value> = plugin
                    .options
                    .iter()
                    .map(|option| json!({ "key": option.key, "sensitive": option.sensitive }))
                    .collect();
                json!({
                    "id": plugin.id,
                    "name": plugin.name,
                    "enabled": plugin.enabled,
                    "decided_in": plugin.decided_in.as_ref().map(|file| file.display().to_string()),
                    "version": plugin.version,
                    "root": plugin.root.display().to_string(),
                    "data": plugin.data.display().to_string(),
                    "hooks": plugin.hook_count(),
                    "skills": plugin.skill_names(),
                    "mcp_servers": mcp_names(plugin),
                    "agents": plugin.agents(),
                    "options": options,
                })
            })
            .collect(),
    )
}
