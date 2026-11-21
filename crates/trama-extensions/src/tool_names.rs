//! Os nomes das tools nativas nos hooks (I04 e I10 do grill do M4b).
//!
//! `terminal` vira `Bash`, `read_file` vira `Read`, `edit_file` vira `Edit`, `grep` vira `Grep`,
//! `fetch` vira `WebFetch` e `skill` vira `Skill`, com os campos principais do Claude Code no
//! `tool_input`: `command`, `file_path`, `pattern`, `url` e `skill`. O `file_path` vai absoluto,
//! como no Claude Code. O `updatedInput` de um hook volta pelos mesmos campos. O `apply_patch` e as
//! tools sem equivalente seguem com o nome do Trama e o input como está.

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

/// O nome com que um hook vê a tool nativa `tool`.
pub fn hook_name(tool: &str) -> &str {
    named(tool).map_or(tool, |named| named.claude)
}

/// O input da chamada como um hook o vê, numa tool do checkout em `root`.
pub fn hook_input(tool: &str, input: &Value, root: &Path) -> Value {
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

/// O input que um hook mandou no `updatedInput`, com os nomes da tool do Trama de volta. Um
/// `file_path` dentro do checkout volta relativo à raiz.
pub fn tool_input(tool: &str, mut input: Map<String, Value>, root: &Path) -> Value {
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

fn named(tool: &str) -> Option<&'static Named> {
    NAMES.iter().find(|named| named.trama == tool)
}

fn field(tool: &str) -> Option<&'static Field> {
    named(tool).and_then(|named| named.field.as_ref())
}
