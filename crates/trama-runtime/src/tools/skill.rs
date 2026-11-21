//! `skill`: o modelo carrega uma skill da listagem pelo nome (I10 do grill do M4b), e o corpo dela
//! entra como resultado da tool, que fica no transcript para os turnos seguintes. Cada invocação
//! fica gravada na thread.

use serde::Deserialize;
use serde_json::{Value, json};
use trama_llm::ToolDefinition;

use super::{Tool, ToolContext, ToolFuture, ToolOutput, parse};

pub const NAME: &str = "skill";

pub struct LoadSkill;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    name: String,
}

impl Tool for LoadSkill {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: NAME.to_owned(),
            description: "Loads a skill from the <available_skills> list of the system prompt and \
                          returns its instructions. Load a skill when the task matches its \
                          description, before starting the task, then follow the instructions. \
                          A loaded skill stays in the conversation; there is no need to load it \
                          again."
                .to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "name": {
                        "type": "string",
                        "description": "The skill name, as in the <name> of the listing.",
                    },
                },
                "required": ["name"],
                "additionalProperties": false,
            }),
        }
    }

    fn summary(&self, input: &Value) -> String {
        input["name"].as_str().unwrap_or_default().to_owned()
    }

    /// O corpo vai inteiro: um `SKILL.md` tem no máximo 100 KiB.
    fn pages_long_output(&self) -> bool {
        false
    }

    fn run(&self, input: Value, context: ToolContext) -> ToolFuture {
        Box::pin(async move {
            let input: Input = match parse(input) {
                Ok(input) => input,
                Err(error) => return ToolOutput::error(error),
            };
            match context.skills {
                Some(skills) => skills.load(&input.name).await.into(),
                None => ToolOutput::error(unknown(&input.name)),
            }
        })
    }
}

/// O erro de um nome que o modelo não pode carregar.
pub fn unknown(name: &str) -> String {
    format!(
        "No skill named `{name}` is available. Load only the skills listed in <available_skills>."
    )
}
