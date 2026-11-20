//! Os nomes das tools nativas nos hooks (I04 do grill do M4b).
//!
//! `terminal` vira `Bash`, `read_file` vira `Read`, `edit_file` vira `Edit`, `grep` vira `Grep` e
//! `fetch` vira `WebFetch`, com os campos principais do Claude Code no `tool_input`: `command`,
//! `file_path`, `pattern` e `url`. O `file_path` vai absoluto, como no Claude Code. O `updatedInput` de um hook
//! volta pelos mesmos campos. O `apply_patch` e as tools sem equivalente seguem com o nome do
//! Trama e o input como está.
//!
//! As tools de resources MCP, que o modelo chama pelo `invoke_mcp_tool` (I45), aparecem com os
//! nomes de resource do Claude Code, `ListMcpResourcesTool` e `ReadMcpResourceTool`, e com os
//! argumentos da chamada, `server` e `uri`, no `tool_input`.

use std::path::Path;

use serde_json::{Map, Value};

/// As tools com nome no Claude Code: o nome do Trama, o do Claude Code e o campo de caminho que
/// vira `file_path`.
const NAMES: [(&str, &str, Option<&str>); 5] = [
    ("terminal", "Bash", None),
    ("read_file", "Read", Some("path")),
    ("edit_file", "Edit", Some("path")),
    ("grep", "Grep", None),
    ("fetch", "WebFetch", None),
];

/// O campo de caminho no Claude Code.
const FILE_PATH: &str = "file_path";

/// A tool que chama as tools MCP pelo id.
const INVOKE_MCP_TOOL: &str = "invoke_mcp_tool";

/// As tools de resources MCP: o id que o `invoke_mcp_tool` chama e o nome no Claude Code.
const RESOURCE_TOOLS: [(&str, &str); 2] = [
    ("list_mcp_resources", "ListMcpResourcesTool"),
    ("read_mcp_resource", "ReadMcpResourceTool"),
];

/// O nome com que um hook vê a chamada da tool `tool` com este input.
pub fn hook_name<'a>(tool: &'a str, input: &Value) -> &'a str {
    if let Some((_, claude)) = resource_tool(tool, input) {
        return claude;
    }
    NAMES
        .iter()
        .find(|(trama, _, _)| *trama == tool)
        .map_or(tool, |(_, claude, _)| claude)
}

/// O input da chamada como um hook o vê, numa tool do checkout em `root`.
pub fn hook_input(tool: &str, input: &Value, root: &Path) -> Value {
    if resource_tool(tool, input).is_some() {
        return match &input["arguments"] {
            Value::Object(arguments) => Value::Object(arguments.clone()),
            _ => Value::Object(Map::new()),
        };
    }
    let (Some(field), Some(members)) = (path_field(tool), input.as_object()) else {
        return input.clone();
    };
    let mut members = members.clone();
    if let Some(path) = members.remove(field) {
        let path = match path.as_str() {
            Some(path) => Value::String(root.join(path).display().to_string()),
            None => path,
        };
        members.insert(FILE_PATH.to_owned(), path);
    }
    Value::Object(members)
}

/// O input que um hook mandou no `updatedInput` da chamada com o input `original`, com os nomes
/// da tool do Trama de volta. Um `file_path` dentro do checkout volta relativo à raiz.
pub fn tool_input(
    tool: &str,
    original: &Value,
    mut input: Map<String, Value>,
    root: &Path,
) -> Value {
    if let Some((id, _)) = resource_tool(tool, original) {
        let mut call = Map::new();
        call.insert("tool_id".to_owned(), Value::String((*id).to_owned()));
        call.insert("arguments".to_owned(), Value::Object(input));
        return Value::Object(call);
    }
    if let Some(field) = path_field(tool)
        && let Some(path) = input.remove(FILE_PATH)
    {
        let path = match path.as_str().map(Path::new) {
            Some(path) => match path.strip_prefix(root) {
                Ok(inside) => Value::String(inside.display().to_string()),
                Err(_) => Value::String(path.display().to_string()),
            },
            None => path,
        };
        input.insert(field.to_owned(), path);
    }
    Value::Object(input)
}

/// A tool de resources que a chamada de `invoke_mcp_tool` com este input chama, se é uma.
fn resource_tool(tool: &str, input: &Value) -> Option<&'static (&'static str, &'static str)> {
    let id = (tool == INVOKE_MCP_TOOL).then(|| input["tool_id"].as_str())??;
    RESOURCE_TOOLS.iter().find(|(trama, _)| *trama == id)
}

fn path_field(tool: &str) -> Option<&'static str> {
    NAMES
        .iter()
        .find(|(trama, _, _)| *trama == tool)
        .and_then(|(_, _, field)| *field)
}
