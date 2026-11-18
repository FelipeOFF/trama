//! Os arquivos de instrução do prompt de sistema (H16), lidos do disco no início de cada turno.
//!
//! Os pessoais vêm do diretório da instância, da pasta home e da `.claude` dentro dela; os do
//! projeto, da raiz do checkout e de cada repositório. Um arquivo que aparece por dois caminhos,
//! como por um symlink, entra só na primeira vez, pelo caminho canônico.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::regular_file;

/// Na raiz do checkout e na de cada repositório, vale o primeiro não vazio, nesta ordem, como na
/// referência.
const PROJECT_FILES: [&str; 9] = [
    ".rules",
    ".cursorrules",
    ".windsurfrules",
    ".clinerules",
    ".github/copilot-instructions.md",
    "AGENT.md",
    "AGENTS.md",
    "CLAUDE.md",
    "GEMINI.md",
];

/// No diretório da instância, vale o primeiro não vazio.
const INSTANCE_FILES: [&str; 2] = ["AGENT.md", "AGENTS.md"];

/// Na pasta home e na `.claude` dela, entram todos os que não estão vazios, nesta ordem.
const HOME_FILES: [&str; 3] = ["CLAUDE.md", "AGENTS.md", "AGENT.md"];

/// A pasta da pasta home com as instruções do Claude Code.
const CLAUDE_DIR: &str = ".claude";

/// Um arquivo de instrução: onde ele foi achado e o texto dele, sem os espaços das pontas.
pub struct Instruction {
    pub path: PathBuf,
    pub text: String,
}

/// As instruções do turno: as pessoais e as do projeto, cada grupo na ordem em que entra.
pub struct Instructions {
    pub personal: Vec<Instruction>,
    pub project: Vec<Instruction>,
}

impl Instructions {
    /// Lê as instruções pessoais do diretório da instância e da pasta home, se há uma, e as do
    /// projeto em cada uma das `roots`.
    pub fn load(instance: &Path, home: Option<&Path>, roots: &[&Path]) -> Self {
        let mut seen = Seen::default();
        let mut personal: Vec<_> = seen.first(instance, &INSTANCE_FILES).into_iter().collect();
        for dir in home
            .into_iter()
            .flat_map(|home| [home.to_path_buf(), home.join(CLAUDE_DIR)])
        {
            personal.extend(
                HOME_FILES
                    .iter()
                    .filter_map(|name| seen.read(&dir.join(name))),
            );
        }
        let project = roots
            .iter()
            .filter_map(|root| seen.first(root, &PROJECT_FILES))
            .collect();
        Self { personal, project }
    }
}

/// Os arquivos que já entraram, pelo caminho canônico.
#[derive(Default)]
struct Seen(HashSet<PathBuf>);

impl Seen {
    /// O primeiro arquivo não vazio de `names` em `dir`, se ele ainda não entrou.
    fn first(&mut self, dir: &Path, names: &[&str]) -> Option<Instruction> {
        let found = names.iter().find_map(|name| nonempty(&dir.join(name)))?;
        self.admit(found)
    }

    /// O arquivo em `path`, se ele não está vazio e ainda não entrou.
    fn read(&mut self, path: &Path) -> Option<Instruction> {
        self.admit(nonempty(path)?)
    }

    fn admit(&mut self, found: Instruction) -> Option<Instruction> {
        let canonical = fs::canonicalize(&found.path).unwrap_or_else(|_| found.path.clone());
        self.0.insert(canonical).then_some(found)
    }
}

/// O arquivo em `path`, se ele existe, pode ser lido e tem algo além de espaços.
fn nonempty(path: &Path) -> Option<Instruction> {
    let bytes = regular_file::read(path).ok()?;
    let text = String::from_utf8_lossy(&bytes).trim().to_owned();
    (!text.is_empty()).then(|| Instruction {
        path: path.to_path_buf(),
        text,
    })
}
