//! O texto do bloco `<external-edits>` de uma pasta, o diff de um arquivo e os globs dos arquivos
//! gerados (K21, K22, K24 e K25). O texto vai ao modelo, então fica em inglês.

use std::fmt::Write as _;
use std::time::Duration;

use similar::{ChangeTag, TextDiff};
use trama_db::GitHead;

/// A etiqueta do bloco.
pub const TAG: &str = "external-edits";

/// Quanto o diff de um arquivo pode levar antes de se contentar com um resultado mais grosso.
const DIFF_TIMEOUT: Duration = Duration::from_secs(1);

/// O diff unificado de um arquivo, sem o cabeçalho dos nomes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diff {
    /// Os trechos, cada um com a linha `@@`.
    pub text: String,
    pub hunks: usize,
    /// As linhas que entraram mais as que saíram.
    pub lines: usize,
}

/// O diff de um texto para o outro; `None` quando algum lado não é UTF-8.
pub fn diff(old: &[u8], new: &[u8]) -> Option<Diff> {
    let (old, new) = (
        std::str::from_utf8(old).ok()?,
        std::str::from_utf8(new).ok()?,
    );
    let compared = TextDiff::configure()
        .timeout(DIFF_TIMEOUT)
        .diff_lines(old, new);
    let lines = compared
        .iter_all_changes()
        .filter(|change| change.tag() != ChangeTag::Equal)
        .count();
    let hunks = compared.grouped_ops(3).len();
    let text = compared.unified_diff().context_radius(3).to_string();
    Some(Diff { text, hunks, lines })
}

/// Se o caminho casa com algum dos globs: com `/`, o glob casa com o caminho relativo inteiro;
/// sem `/`, com o nome do arquivo. `*` casa com qualquer trecho sem `/`, e `?`, com um caractere.
pub fn generated(path: &str, globs: &[String]) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    globs.iter().any(|glob| {
        let target = if glob.contains('/') { path } else { name };
        matches(glob.as_bytes(), target.as_bytes())
    })
}

fn matches(glob: &[u8], text: &[u8]) -> bool {
    match glob.split_first() {
        None => text.is_empty(),
        Some((b'*', rest)) => (0..=text.len())
            .take_while(|&skip| skip == 0 || text[skip - 1] != b'/')
            .any(|skip| matches(rest, &text[skip..])),
        Some((b'?', rest)) => text
            .split_first()
            .is_some_and(|(first, tail)| *first != b'/' && matches(rest, tail)),
        Some((first, rest)) => text
            .split_first()
            .is_some_and(|(head, tail)| head == first && matches(rest, tail)),
    }
}

/// Um arquivo mudado por fora, com o diff quando ele vai.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edited {
    /// O caminho como as tools o aceitam.
    pub path: String,
    /// A thread do Trama que gravou o conteúdo novo, como o modelo a vê.
    pub by: Option<String>,
    /// O diff, quando a thread viu o arquivo e ele cabe nos limites.
    pub diff: Option<String>,
    /// Quantos trechos mudaram, quando se sabe.
    pub hunks: Option<usize>,
}

/// Uma pasta varrida que não é a raiz do checkout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Named {
    /// Um membro do workspace virtual, pelo apelido.
    Member(String),
    /// Um repositório interno da raiz, pelo caminho relativo a ela (K25).
    Repository(String),
}

impl Named {
    /// O primeiro trecho dos caminhos que as tools aceitam.
    pub fn prefix(&self) -> &str {
        match self {
            Self::Member(alias) => alias,
            Self::Repository(path) => path,
        }
    }

    /// O atributo do bloco.
    fn attribute(&self) -> String {
        match self {
            Self::Member(alias) => format!(" member=\"{}\"", escaped(alias)),
            Self::Repository(path) => format!(" repository=\"{}\"", escaped(path)),
        }
    }
}

/// O HEAD do git que se moveu, com as contagens do que o git mudou.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HeadMoved {
    pub from: GitHead,
    pub to: GitHead,
    pub edited: usize,
    pub created: usize,
    pub deleted: usize,
    pub renamed: usize,
}

/// O que mudou numa pasta, pronto para o texto.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    /// Como o bloco nomeia a pasta, fora da raiz do checkout.
    pub named: Option<Named>,
    pub edited: Vec<Edited>,
    /// Os criados, com a thread que os gravou.
    pub created: Vec<(String, Option<String>)>,
    pub deleted: Vec<String>,
    /// Os renomeados, de onde para onde.
    pub renamed: Vec<(String, String)>,
    pub head: Option<HeadMoved>,
}

impl Report {
    pub const fn is_empty(&self) -> bool {
        self.edited.is_empty()
            && self.created.is_empty()
            && self.deleted.is_empty()
            && self.renamed.is_empty()
            && self.head.is_none()
    }
}

/// O bloco da pasta, com no máximo `max_bytes`: passado o teto, um diff vai só pelo nome, e um
/// nome que não cabe entra na contagem do fim.
pub fn render(report: &Report, max_bytes: usize) -> String {
    let member = report
        .named
        .as_ref()
        .map(Named::attribute)
        .unwrap_or_default();
    let mut block = Budget {
        text: format!("<{TAG}{member}>\n"),
        max: max_bytes,
        omitted: 0,
    };
    for edited in &report.edited {
        let by = edited
            .by
            .as_ref()
            .map(|by| format!(" thread=\"{}\"", escaped(by)))
            .unwrap_or_default();
        let hunks = edited
            .hunks
            .map(|hunks| format!(" hunks=\"{hunks}\""))
            .unwrap_or_default();
        let path = escaped(&edited.path);
        let named = format!("<edited file=\"{path}\"{by}{hunks}/>\n");
        let diffed = edited.diff.as_ref().map(|diff| {
            let diff = if diff.ends_with('\n') {
                diff.clone()
            } else {
                format!("{diff}\n")
            };
            format!("<edited file=\"{path}\"{by}>\n{diff}</edited>\n")
        });
        if !diffed.is_some_and(|diffed| block.add(&diffed)) {
            block.add_or_count(&named);
        }
    }
    let created: Vec<String> = report
        .created
        .iter()
        .map(|(path, by)| {
            let path = escaped(path);
            match by {
                Some(by) => format!("{path} (by thread {})", quoted(by)),
                None => path,
            }
        })
        .collect();
    block.section("created", &created);
    let deleted: Vec<String> = report.deleted.iter().map(|path| escaped(path)).collect();
    block.section("deleted", &deleted);
    let renamed: Vec<String> = report
        .renamed
        .iter()
        .map(|(from, to)| format!("{} -> {}", escaped(from), escaped(to)))
        .collect();
    block.section("renamed", &renamed);
    if let Some(head) = &report.head {
        block.text.push_str(&head_line(head));
    }
    if block.omitted > 0 {
        let _ = writeln!(block.text, "<omitted files=\"{}\"/>", block.omitted);
    }
    let _ = write!(block.text, "</{TAG}>");
    block.text
}

/// O texto do bloco enquanto ele cresce, com o que ficou de fora pelo teto.
struct Budget {
    text: String,
    max: usize,
    omitted: usize,
}

impl Budget {
    /// Acrescenta o trecho se ele cabe no teto.
    fn add(&mut self, piece: &str) -> bool {
        let fits = self.text.len() + piece.len() <= self.max;
        if fits {
            self.text.push_str(piece);
        }
        fits
    }

    /// Acrescenta o trecho, ou conta o arquivo dele como omitido.
    fn add_or_count(&mut self, piece: &str) {
        if !self.add(piece) {
            self.omitted += 1;
        }
    }

    /// Uma seção só de caminhos, com os que cabem no teto.
    fn section(&mut self, name: &str, lines: &[String]) {
        if lines.is_empty() {
            return;
        }
        let open = format!("<{name}>\n");
        let close = format!("</{name}>\n");
        let mut body = String::new();
        let mut omitted = 0;
        for line in lines {
            let fits = self.text.len() + open.len() + body.len() + line.len() + 1 + close.len()
                <= self.max;
            if fits {
                body.push_str(line);
                body.push('\n');
            } else {
                omitted += 1;
            }
        }
        self.omitted += omitted;
        if !body.is_empty() {
            self.text.push_str(&open);
            self.text.push_str(&body);
            self.text.push_str(&close);
        }
    }
}

/// A linha do HEAD que se moveu, com as contagens e sem o log dos commits.
fn head_line(head: &HeadMoved) -> String {
    let mut line = String::from("<git-head-moved");
    let attributes = [
        ("from-branch", head.from.branch.as_deref()),
        ("to-branch", head.to.branch.as_deref()),
        ("from-commit", head.from.commit.as_deref().map(short)),
        ("to-commit", head.to.commit.as_deref().map(short)),
    ];
    for (name, value) in attributes {
        if let Some(value) = value {
            let _ = write!(line, " {name}=\"{}\"", escaped(value));
        }
    }
    let _ = writeln!(
        line,
        " edited=\"{}\" created=\"{}\" deleted=\"{}\" renamed=\"{}\"/>",
        head.edited, head.created, head.deleted, head.renamed
    );
    line
}

/// Os 12 primeiros caracteres do commit.
fn short(commit: &str) -> &str {
    commit.get(..12).unwrap_or(commit)
}

/// O texto com os caracteres especiais de um atributo trocados.
fn escaped(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// O texto entre aspas, como dado.
fn quoted(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_default()
}

#[cfg(test)]
#[path = "block_tests.rs"]
mod tests;
