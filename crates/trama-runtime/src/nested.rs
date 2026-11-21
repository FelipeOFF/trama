//! Os arquivos de instrução aninhados (H16): o `AGENT.md` ou o `AGENTS.md` das pastas que o
//! modelo lê ou edita, anexados ao resultado da tool que as tocou.
//!
//! Valem as pastas do arquivo tocado e as acima dele dentro do checkout, menos a raiz do checkout
//! e a de cada repositório, cujas regras já estão no prompt de sistema. Cada arquivo entra uma
//! vez por turno e nunca repete um que já está no prompt. Um arquivo cujo caminho real sai do
//! repositório onde foi achado, ou do checkout fora de um repositório, fica de fora (H34).

use std::collections::HashSet;
use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use crate::tools::path;

/// Em cada pasta, vale o primeiro não vazio.
const FILES: [&str; 2] = ["AGENT.md", "AGENTS.md"];

const INTRO: &str = "These instruction files apply to the folders this call touched, outermost \
                     first. A more specific file overrides a broader one, and the person's \
                     explicit requests override both. Check what you already changed against \
                     them.";

/// Os aninhados de um turno. Sem checkout, como numa tool de teste, nada é anexado.
#[derive(Debug, Clone, Default)]
pub struct NestedInstructions(Option<Arc<Shared>>);

#[derive(Debug)]
struct Shared {
    /// A raiz do checkout, pelo caminho canônico.
    root: PathBuf,
    /// As raízes cujas regras do projeto estão no prompt: a do checkout e a de cada repositório.
    project_roots: HashSet<PathBuf>,
    /// Os arquivos que já estão no prompt ou que já foram anexados no turno.
    delivered: Mutex<HashSet<PathBuf>>,
}

/// Um arquivo anexado: o caminho relativo ao checkout e o texto.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    real: PathBuf,
    shown: String,
    text: String,
    /// Onde ele está e o arquivo tocado que o trouxe.
    attached: Attached,
}

/// Uma instrução aninhada que entrou no resultado de uma tool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attached {
    /// O arquivo, na pasta em que foi achado.
    pub path: PathBuf,
    /// O arquivo que a tool tocou, numa pasta abaixo da dele.
    pub trigger: PathBuf,
}

impl NestedInstructions {
    /// Os aninhados do checkout em `root`, com os repositórios em `repositories` e os arquivos de
    /// `in_prompt`, que o prompt de sistema já leva.
    pub fn new(
        root: &Path,
        repositories: &[PathBuf],
        in_prompt: impl IntoIterator<Item = PathBuf>,
    ) -> Self {
        let Ok(root) = root.canonicalize() else {
            return Self::default();
        };
        let project_roots = repositories
            .iter()
            .filter_map(|dir| dir.canonicalize().ok())
            .chain(std::iter::once(root.clone()))
            .collect();
        Self(Some(Arc::new(Shared {
            root,
            project_roots,
            delivered: Mutex::new(in_prompt.into_iter().collect()),
        })))
    }

    /// Lê os candidatos sem marcá-los como entregues: uma tool cancelada pode perder a saída.
    pub(crate) fn collect(&self, touched: &[PathBuf]) -> Vec<Found> {
        self.0
            .as_ref()
            .map_or_else(Vec::new, |shared| shared.candidates(touched))
    }

    /// Anexa os candidatos quando o executor aceita o resultado da tool e devolve o resultado com
    /// eles e os que entraram.
    pub(crate) fn attach(&self, output: String, candidates: Vec<Found>) -> (String, Vec<Attached>) {
        let Some(shared) = &self.0 else {
            return (output, Vec::new());
        };
        let found = shared.delivered(candidates);
        if found.is_empty() {
            return (output, Vec::new());
        }
        let mut attached = format!("{output}\n\n<nested-instructions>\n{INTRO}\n");
        for file in &found {
            let _ = write!(
                attached,
                "\n<instructions path=\"{}\">\n{}\n</instructions>\n",
                file.shown, file.text
            );
        }
        attached.push_str("</nested-instructions>");
        (
            attached,
            found.into_iter().map(|file| file.attached).collect(),
        )
    }
}

impl Shared {
    /// Os arquivos das pastas tocadas, de fora para dentro, sem repetir pasta.
    fn candidates(&self, touched: &[PathBuf]) -> Vec<Found> {
        let mut seen = HashSet::new();
        let mut found = Vec::new();
        for file in touched {
            let mut folders: Vec<&Path> = file
                .ancestors()
                .skip(1)
                .take_while(|dir| dir.starts_with(&self.root))
                .filter(|dir| !self.project_roots.contains(*dir))
                .collect();
            folders.reverse();
            for dir in folders {
                if seen.insert(dir.to_path_buf()) {
                    found.extend(self.first_in(dir, file));
                }
            }
        }
        found
    }

    /// O primeiro arquivo não vazio confinado ao repositório da pasta, ou ao checkout, que o
    /// arquivo tocado `trigger` trouxe.
    fn first_in(&self, dir: &Path, trigger: &Path) -> Option<Found> {
        let boundary = dir
            .ancestors()
            .find(|ancestor| self.project_roots.contains(*ancestor))?;
        let relative = dir.strip_prefix(boundary).ok()?;
        FILES.iter().find_map(|name| {
            let candidate = relative.join(name);
            let shown = dir.strip_prefix(&self.root).ok()?.join(name);
            let file = path::resolve(boundary, candidate.to_str()?).ok()?;
            let bytes = file.read(&file.real).ok()?;
            let text = String::from_utf8_lossy(&bytes).trim().to_owned();
            (!text.is_empty()).then(|| Found {
                real: file.real,
                shown: shown.display().to_string(),
                text,
                attached: Attached {
                    path: dir.join(name),
                    trigger: trigger.to_path_buf(),
                },
            })
        })
    }

    /// Os que ainda não entraram, marcados como entregues.
    fn delivered(&self, found: Vec<Found>) -> Vec<Found> {
        let mut delivered = self
            .delivered
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        found
            .into_iter()
            .filter(|file| delivered.insert(file.real.clone()))
            .collect()
    }
}
