//! O `trama skills list`: as skills que um turno no diretório atual veria, com a origem de cada
//! uma, e o que está errado nas pastas e nos `SKILL.md` (I44).

use std::fmt::Write as _;
use std::io::{self, Write};

use serde_json::{Value, json};
use trama_runtime::{Instance, Runtime, RuntimeError, Skill, SkillCatalog, SkillSource};

use crate::args::{SkillsArgs, SkillsCommand};
use crate::output;

/// Por que o `trama skills list` não listou as skills.
#[derive(Debug, thiserror::Error)]
enum SkillsError {
    #[error("não foi possível ler o diretório atual: {0}")]
    CurrentDir(io::Error),
    #[error(transparent)]
    Runtime(#[from] RuntimeError),
}

/// Roda o comando e devolve o código de saída do processo.
pub async fn run(args: SkillsArgs) -> u8 {
    let SkillsCommand::List { json } = args.command;
    match catalog().await {
        Ok(catalog) => {
            let mut err = io::stderr().lock();
            for problem in catalog.problems() {
                let _ = writeln!(err, "aviso: skill em {problem}");
            }
            let shown = if json {
                format!("{}\n", list_json(catalog.skills()))
            } else {
                list_text(catalog.skills())
            };
            let mut out = io::stdout().lock();
            // Um stdout fechado, como num pipe, não muda o desfecho.
            let _ = out.write_all(shown.as_bytes());
            let _ = out.flush();
            output::COMPLETED
        }
        Err(error) => {
            let _ = writeln!(io::stderr(), "erro: {error}");
            output::FAILED
        }
    }
}

async fn catalog() -> Result<SkillCatalog, SkillsError> {
    let runtime = Runtime::open(Instance::from_env()?).await?;
    let dir = std::env::current_dir().map_err(SkillsError::CurrentDir)?;
    Ok(runtime.skills(dir).await?)
}

/// Uma linha por skill: o nome, a origem, quem a invoca, quando não são os dois, e o `SKILL.md`.
fn list_text(skills: &[Skill]) -> String {
    let mut text = String::new();
    for skill in skills {
        let invokers = match (skill.user_invocable, skill.model_invocable) {
            (true, true) => "",
            (true, false) => " (só por /nome)",
            (false, true) => " (só o modelo)",
            (false, false) => " (ninguém invoca)",
        };
        let _ = writeln!(
            text,
            "{}\t{}{invokers}\t{}",
            skill.name,
            source_name(skill.source),
            skill.file.display()
        );
    }
    text
}

const fn source_name(source: SkillSource) -> &'static str {
    match source {
        SkillSource::Personal => "pessoal",
        SkillSource::Project => "projeto",
        SkillSource::Plugin => "plugin",
        _ => source.as_str(),
    }
}

fn list_json(skills: &[Skill]) -> Value {
    Value::Array(
        skills
            .iter()
            .map(|skill| {
                json!({
                    "name": skill.name,
                    "description": skill.description,
                    "source": skill.source.as_str(),
                    "path": skill.file.display().to_string(),
                    "user_invocable": skill.user_invocable,
                    "model_invocable": skill.model_invocable,
                })
            })
            .collect(),
    )
}
