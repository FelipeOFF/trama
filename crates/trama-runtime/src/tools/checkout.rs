//! As tools de arquivo e a busca do turno, com a implementação do `trama-tools` (J28). No
//! `@localmachine`, o runtime as roda numa thread de bloqueio e anexa os arquivos de instrução
//! aninhados dos caminhos que elas tocaram (H16); num ambiente remoto, a chamada vai ao
//! `trama-remote` dele, que roda a mesma implementação no checkout de lá (R05).

use std::fmt::Write as _;

use serde_json::{Value, json};
use trama_llm::ToolDefinition;
use trama_remote_protocol::{ToolParams, ToolResult, method};
use trama_tools::{Definition, Seen, apply_patch, edit_file, grep, list_directory, read_file};

use super::{Tool, ToolContext, ToolFuture, ToolOutput, blocking};
use crate::environments::{self, Placement};

/// Uma tool do `trama-tools` que roda de forma síncrona.
type ObservedWrite = fn(Value, &trama_tools::Context, &dyn Fn(&[Seen])) -> trama_tools::Output;

/// Roda a tool no ambiente que o input pede: numa thread de bloqueio, no checkout local, ou no
/// `trama-remote` do ambiente, pelo `method` do protocolo.
fn placed(
    run: impl FnOnce(Value, &ToolContext) -> trama_tools::Output + Send + 'static,
    method: &'static str,
    input: Value,
    context: ToolContext,
) -> ToolFuture {
    match context.environments.placement(&input) {
        Err(error) => Box::pin(async move { ToolOutput::error(error) }),
        Ok(Placement::Local) => {
            let input = environments::without_environment(input);
            blocking(move || ToolOutput::of(run(input, &context), &context.instructions))
        }
        Ok(Placement::Remote { name, connection }) => Box::pin(async move {
            let input = environments::without_environment(input);
            let output = remote(&name, &connection, method, input, &context).await;
            context.environments.notify(&connection);
            output
        }),
    }
}

fn observed(run: ObservedWrite, value: Value, context: &ToolContext) -> trama_tools::Output {
    run(value, &context.checkout(), &|seen| {
        if let Some(edits) = &context.external_edits {
            edits.record_line_writes(seen);
        }
    })
}

/// A chamada no `trama-remote` do ambiente. O que ela tocou fica lá: nenhum arquivo de instrução
/// local se anexa, e nada entra na árvore nem nas linhas do tempo da thread (R15).
pub(super) async fn remote(
    name: &environments::EnvironmentName,
    connection: &environments::Connection,
    method: &str,
    input: Value,
    context: &ToolContext,
) -> ToolOutput {
    let cancel = context.cancel.clone();
    let called = connection
        .call_until::<ToolResult>(method, ToolParams { input }, cancel.cancelled())
        .await;
    match called {
        Ok(result) if result.is_error => ToolOutput::error(result.content),
        Ok(result) => ToolOutput::ok(result.content),
        Err(error) => ToolOutput::error(format!(
            "The call did not finish in the environment `@{name}`: {error}"
        )),
    }
}

/// A definição com o parâmetro `environment` (J47): um campo opcional no schema de input, ou,
/// no `apply_patch`, de input livre, a linha do ambiente na descrição.
pub fn with_environment(mut definition: ToolDefinition) -> ToolDefinition {
    if definition.is_freeform() {
        let _ = write!(
            definition.description,
            "\n\nTo apply the patch in another environment of this turn, put \
             `{} @<name>` on the line right after `*** Begin Patch`, with `@localmachine` or an \
             environment the turn's prompt cites. Without it, the patch applies in the turn's \
             main environment.",
            environments::PATCH_LINE
        );
        return definition;
    }
    if let Some(properties) = definition
        .input_schema
        .get_mut("properties")
        .and_then(Value::as_object_mut)
    {
        properties.insert(
            environments::PARAMETER.to_owned(),
            json!({
                "type": "string",
                "description": "Where the call runs: `@localmachine` or an environment the \
                                turn's prompt cites, like `@my_vps`. Defaults to the turn's main \
                                environment.",
            }),
        );
    }
    definition
}

/// A definição como o request a oferece.
pub fn offered(definition: Definition) -> ToolDefinition {
    ToolDefinition {
        name: definition.name,
        description: definition.description,
        input_schema: definition.input_schema,
    }
}

/// How `read_file` reads a text attached to the conversation (L46), as in the reference.
const ATTACHMENT_NOTE: &str = "\n\nTo read a text attached to the conversation, such as a large \
                               paste, use its exact `attachment://<id>/<filename>` URI as the \
                               path. `environment` is ignored for attachments. Attachments do \
                               not change and stay readable in later turns; prefer line ranges \
                               for a large one.";

pub struct ReadFile;

impl Tool for ReadFile {
    fn definition(&self) -> ToolDefinition {
        let mut definition = with_environment(offered(read_file::definition()));
        definition.description.push_str(ATTACHMENT_NOTE);
        definition
    }

    fn runs_in_environments(&self) -> bool {
        true
    }

    fn summary(&self, input: &Value) -> String {
        read_file::summary(input)
    }

    fn run(&self, input: Value, context: ToolContext) -> ToolFuture {
        let asked = input["path"].as_str().map(crate::attachments::located);
        match asked.flatten() {
            Some(located) => blocking(move || read_attachment(input, located, &context)),
            None => placed(
                |input, context| read_file::run(input, &context.checkout()),
                method::FILES_READ,
                input,
                context,
            ),
        }
    }
}

/// Reads a text attached to the thread's messages by its `attachment://` URI (L46), with the line
/// numbers, ranges and pages of any file. The environment is ignored: the attachment is the
/// thread's, as in the reference.
fn read_attachment(
    mut input: Value,
    located: Result<String, String>,
    context: &ToolContext,
) -> ToolOutput {
    let found = located
        .ok()
        .zip(context.attachment_files.as_ref())
        .filter(|(path, folder)| folder.join(path).is_file());
    let Some((path, folder)) = found else {
        return ToolOutput::error(format!(
            "`{}` is not an attachment of this thread; use the exact attachment:// reference \
             from the conversation.",
            input["path"].as_str().unwrap_or_default()
        ));
    };
    input = environments::without_environment(input);
    input["path"] = Value::String(path);
    let attachments = trama_tools::Context {
        workspace_root: folder.clone(),
        root: folder.clone(),
        members: Vec::new(),
        attached: Vec::new(),
        start: None,
        redactions: context.redactions.clone(),
        cancel: context.cancel.clone(),
    };
    let output = read_file::run(input, &attachments);
    if output.is_error {
        ToolOutput::error(output.content)
    } else {
        ToolOutput::ok(output.content)
    }
}

pub struct ListDirectory;

impl Tool for ListDirectory {
    fn definition(&self) -> ToolDefinition {
        with_environment(offered(list_directory::definition()))
    }

    fn runs_in_environments(&self) -> bool {
        true
    }

    fn summary(&self, input: &Value) -> String {
        list_directory::summary(input)
    }

    fn run(&self, input: Value, context: ToolContext) -> ToolFuture {
        placed(
            |input, context| list_directory::run(input, &context.checkout()),
            method::FILES_LIST,
            input,
            context,
        )
    }
}

pub struct Grep;

impl Tool for Grep {
    fn definition(&self) -> ToolDefinition {
        with_environment(offered(grep::definition()))
    }

    fn runs_in_environments(&self) -> bool {
        true
    }

    fn summary(&self, input: &Value) -> String {
        grep::summary(input)
    }

    fn run(&self, input: Value, context: ToolContext) -> ToolFuture {
        placed(
            |input, context| grep::run(input, &context.checkout()),
            method::FILES_GREP,
            input,
            context,
        )
    }
}

pub struct EditFile;

impl Tool for EditFile {
    fn definition(&self) -> ToolDefinition {
        with_environment(offered(edit_file::definition()))
    }

    fn runs_in_environments(&self) -> bool {
        true
    }

    fn summary(&self, input: &Value) -> String {
        edit_file::summary(input)
    }

    fn edits_files(&self) -> bool {
        true
    }

    fn run(&self, input: Value, context: ToolContext) -> ToolFuture {
        placed(
            |input, context| observed(edit_file::run_observing, input, context),
            method::FILES_EDIT,
            input,
            context,
        )
    }
}

pub struct ApplyPatch;

impl Tool for ApplyPatch {
    fn definition(&self) -> ToolDefinition {
        with_environment(offered(apply_patch::definition()))
    }

    fn runs_in_environments(&self) -> bool {
        true
    }

    fn summary(&self, input: &Value) -> String {
        apply_patch::summary(input)
    }

    fn edits_files(&self) -> bool {
        true
    }

    fn run(&self, input: Value, context: ToolContext) -> ToolFuture {
        placed(
            |input, context| observed(apply_patch::run_observing, input, context),
            method::FILES_PATCH,
            input,
            context,
        )
    }
}
