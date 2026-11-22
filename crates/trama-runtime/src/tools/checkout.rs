//! As tools de arquivo e a busca do turno local, com a implementação do `trama-tools` (J28): o
//! runtime só as roda numa thread de bloqueio e anexa os arquivos de instrução aninhados dos
//! caminhos que elas tocaram (H16).

use serde_json::Value;
use trama_llm::ToolDefinition;
use trama_tools::{Definition, apply_patch, edit_file, grep, list_directory, read_file};

use super::{Tool, ToolContext, ToolFuture, ToolOutput, blocking};

/// Uma tool do `trama-tools` que roda de forma síncrona.
type Run = fn(Value, &trama_tools::Context) -> trama_tools::Output;

/// Roda a tool numa thread de bloqueio, com o checkout da chamada.
fn local(run: Run, input: Value, context: ToolContext) -> ToolFuture {
    blocking(move || ToolOutput::of(run(input, &context.checkout()), &context.instructions))
}

/// A definição como o request a oferece.
pub fn offered(definition: Definition) -> ToolDefinition {
    ToolDefinition {
        name: definition.name,
        description: definition.description,
        input_schema: definition.input_schema,
    }
}

pub struct ReadFile;

impl Tool for ReadFile {
    fn definition(&self) -> ToolDefinition {
        offered(read_file::definition())
    }

    fn summary(&self, input: &Value) -> String {
        read_file::summary(input)
    }

    fn run(&self, input: Value, context: ToolContext) -> ToolFuture {
        local(read_file::run, input, context)
    }
}

pub struct ListDirectory;

impl Tool for ListDirectory {
    fn definition(&self) -> ToolDefinition {
        offered(list_directory::definition())
    }

    fn summary(&self, input: &Value) -> String {
        list_directory::summary(input)
    }

    fn run(&self, input: Value, context: ToolContext) -> ToolFuture {
        local(list_directory::run, input, context)
    }
}

pub struct Grep;

impl Tool for Grep {
    fn definition(&self) -> ToolDefinition {
        offered(grep::definition())
    }

    fn summary(&self, input: &Value) -> String {
        grep::summary(input)
    }

    fn run(&self, input: Value, context: ToolContext) -> ToolFuture {
        local(grep::run, input, context)
    }
}

pub struct EditFile;

impl Tool for EditFile {
    fn definition(&self) -> ToolDefinition {
        offered(edit_file::definition())
    }

    fn summary(&self, input: &Value) -> String {
        edit_file::summary(input)
    }

    fn edits_files(&self) -> bool {
        true
    }

    fn run(&self, input: Value, context: ToolContext) -> ToolFuture {
        local(edit_file::run, input, context)
    }
}

pub struct ApplyPatch;

impl Tool for ApplyPatch {
    fn definition(&self) -> ToolDefinition {
        offered(apply_patch::definition())
    }

    fn summary(&self, input: &Value) -> String {
        apply_patch::summary(input)
    }

    fn edits_files(&self) -> bool {
        true
    }

    fn run(&self, input: Value, context: ToolContext) -> ToolFuture {
        local(apply_patch::run, input, context)
    }
}
