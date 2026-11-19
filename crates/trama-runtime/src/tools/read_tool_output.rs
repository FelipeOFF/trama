//! `read_tool_output`: uma página de uma saída longa que uma tool anterior da thread guardou.

use serde::Deserialize;
use serde_json::{Value, json};
use trama_llm::ToolDefinition;

use super::pages::{Page, noted};
use super::{Tool, ToolContext, ToolFuture, ToolOutput, parse};

pub struct ReadToolOutput;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    output: String,
    #[serde(default = "first")]
    page: u32,
}

const fn first() -> u32 {
    1
}

impl Tool for ReadToolOutput {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: "read_tool_output".to_owned(),
            description: "Reads one numbered page from an earlier tool's retained output. A tool \
                          result too long for one page shows its first page and an `out_...` \
                          handle; read the other pages with that handle."
                .to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "output": {
                        "type": "string",
                        "description": "The short output handle shown by the earlier tool \
                                        result, such as `out_a1b2c3d4e5f6`.",
                    },
                    "page": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "The one-based page number to read. Defaults to 1.",
                    },
                },
                "required": ["output"],
                "additionalProperties": false,
            }),
        }
    }

    fn summary(&self, input: &Value) -> String {
        let output = input["output"].as_str().unwrap_or_default();
        match input["page"].as_u64() {
            Some(page) => format!("{output} page {page}"),
            None => output.to_owned(),
        }
    }

    fn pages_long_output(&self) -> bool {
        false
    }

    fn run(&self, input: Value, context: ToolContext) -> ToolFuture {
        Box::pin(async move { ToolOutput::from(read(input, &context).await) })
    }
}

async fn read(input: Value, context: &ToolContext) -> Result<String, String> {
    let input: Input = parse(input)?;
    let page = context
        .pages
        .page(input.output.clone(), input.page)
        .await
        .map_err(|error| format!("The retained output cannot be read: {error}"))?;
    let handle = &input.output;
    match page {
        Page::Found { content, pages } => Ok(noted(
            &content,
            &format!("Page {} of {pages} of `{handle}`.", input.page),
        )),
        Page::OutOfRange { pages } => Err(format!(
            "`{handle}` has {pages} pages; page {} does not exist.",
            input.page
        )),
        Page::Unknown => Err(format!(
            "There is no retained output `{handle}` in this thread; use the `out_…` handle shown \
             in an earlier tool result."
        )),
    }
}
