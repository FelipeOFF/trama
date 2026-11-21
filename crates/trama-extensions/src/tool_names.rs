//! Os nomes das tools nativas nos hooks (I04 e I10 do grill do M4b).
//!
//! `terminal` vira `Bash`, `read_file` vira `Read`, `edit_file` vira `Edit`, `grep` vira `Grep`,
//! `fetch` vira `WebFetch` e `skill` vira `Skill`, com os campos principais do Claude Code no
//! `tool_input`: `command`, `file_path`, `pattern`, `url` e `skill`. O `file_path` vai absoluto,
//! como no Claude Code. O `updatedInput` de um hook volta pelos mesmos campos. O `apply_patch` e as
//! tools sem equivalente seguem com o nome do Trama e o input como está.
//!
//! Uma chamada a `invoke_mcp_tool` aparece com o nome da tool MCP no Claude Code,
//! `mcp__<servidor>__<tool>`, e com os argumentos da chamada no `tool_input` (I26); o
//! `updatedInput` volta para os argumentos. As tools de resources MCP, que o modelo chama pelo
//! mesmo `invoke_mcp_tool` (I45), aparecem com os nomes de resource do Claude Code,
//! `ListMcpResourcesTool` e `ReadMcpResourceTool`, e com os argumentos, `server` e `uri`.

use std::borrow::Cow;
use std::path::Path;

use serde_json::{Map, Value};

/// Uma tool nativa com nome no Claude Code.
struct Named {
    trama: &'static str,
    claude: &'static str,
    /// O campo do input que tem outro nome no Claude Code.
    field: Option<Field>,
}

/// Um campo do input com outro nome no Claude Code.
struct Field {
    trama: &'static str,
    claude: &'static str,
    /// Se o campo é um caminho do checkout, que vai absoluto ao hook e volta relativo.
    path: bool,
}

/// O caminho de uma tool de arquivo, que vira o `file_path` do Claude Code.
const FILE_PATH: Field = Field {
    trama: "path",
    claude: "file_path",
    path: true,
};

static NAMES: [Named; 6] = [
    Named {
        trama: "terminal",
        claude: "Bash",
        field: None,
    },
    Named {
        trama: "read_file",
        claude: "Read",
        field: Some(FILE_PATH),
    },
    Named {
        trama: "edit_file",
        claude: "Edit",
        field: Some(FILE_PATH),
    },
    Named {
        trama: "grep",
        claude: "Grep",
        field: None,
    },
    Named {
        trama: "fetch",
        claude: "WebFetch",
        field: None,
    },
    Named {
        trama: "skill",
        claude: "Skill",
        field: Some(Field {
            trama: "name",
            claude: "skill",
            path: false,
        }),
    },
];

/// A tool que chama as tools MCP pelo id.
const INVOKE_MCP_TOOL: &str = "invoke_mcp_tool";

/// As tools de resources MCP: o id que o `invoke_mcp_tool` chama e o nome no Claude Code.
const RESOURCE_TOOLS: [(&str, &str); 2] = [
    ("list_mcp_resources", "ListMcpResourcesTool"),
    ("read_mcp_resource", "ReadMcpResourceTool"),
];

/// O prefixo do nome de uma tool MCP no Claude Code.
pub const MCP_PREFIX: &str = "mcp__";

/// O nome com que um hook vê a chamada da tool `tool` com este input.
pub fn hook_name<'a>(tool: &'a str, input: &Value) -> Cow<'a, str> {
    if let Some((_, claude)) = resource_tool(tool, input) {
        return Cow::Borrowed(claude);
    }
    if let Some(id) = mcp_call(tool, input) {
        return Cow::Owned(format!("{MCP_PREFIX}{id}"));
    }
    Cow::Borrowed(named(tool).map_or(tool, |named| named.claude))
}

/// O input da chamada como um hook o vê, numa tool do checkout em `root`.
pub fn hook_input(tool: &str, input: &Value, root: &Path) -> Value {
    if resource_tool(tool, input).is_some() || mcp_call(tool, input).is_some() {
        return match &input["arguments"] {
            Value::Object(arguments) => Value::Object(arguments.clone()),
            _ => Value::Object(Map::new()),
        };
    }
    let (Some(field), Some(members)) = (field(tool), input.as_object()) else {
        return input.clone();
    };
    let mut members = members.clone();
    if let Some(value) = members.remove(field.trama) {
        let value = match value.as_str() {
            Some(path) if field.path => Value::String(root.join(path).display().to_string()),
            _ => value,
        };
        members.insert(field.claude.to_owned(), value);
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
    let id = resource_tool(tool, original)
        .map(|(id, _)| *id)
        .or_else(|| mcp_call(tool, original));
    if let Some(id) = id {
        let mut call = Map::new();
        call.insert("tool_id".to_owned(), Value::String(id.to_owned()));
        call.insert("arguments".to_owned(), Value::Object(input));
        return Value::Object(call);
    }
    if let Some(field) = field(tool)
        && let Some(value) = input.remove(field.claude)
    {
        let value = match value.as_str().map(Path::new) {
            Some(path) if field.path => Value::String(
                path.strip_prefix(root)
                    .unwrap_or(path)
                    .display()
                    .to_string(),
            ),
            _ => value,
        };
        input.insert(field.trama.to_owned(), value);
    }
    Value::Object(input)
}

/// A tool de resources que a chamada de `invoke_mcp_tool` com este input chama, se é uma.
fn resource_tool(tool: &str, input: &Value) -> Option<&'static (&'static str, &'static str)> {
    let id = (tool == INVOKE_MCP_TOOL).then(|| input["tool_id"].as_str())??;
    RESOURCE_TOOLS.iter().find(|(trama, _)| *trama == id)
}

/// O id da tool MCP que a chamada de `invoke_mcp_tool` com este input chama, quando ele tem o
/// servidor e a tool separados por `__`, como os que a busca dá.
fn mcp_call<'a>(tool: &str, input: &'a Value) -> Option<&'a str> {
    let id = (tool == INVOKE_MCP_TOOL).then(|| input["tool_id"].as_str())??;
    let (server, name) = id.split_once("__")?;
    (!server.is_empty() && !name.is_empty()).then_some(id)
}

fn named(tool: &str) -> Option<&'static Named> {
    NAMES.iter().find(|named| named.trama == tool)
}

fn field(tool: &str) -> Option<&'static Field> {
    named(tool).and_then(|named| named.field.as_ref())
}
