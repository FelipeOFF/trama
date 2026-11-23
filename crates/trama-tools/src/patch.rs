//! O formato de patch do `apply_patch` (H12): as seções de arquivo entre `*** Begin Patch` e
//! `*** End Patch`, e as mudanças de uma seção aplicadas ao texto atual do arquivo.
//!
//! Cada trecho de uma atualização traz as linhas que ele espera achar no arquivo: o contexto e as
//! que saem. Um trecho que não acha essas linhas é recusado como conteúdo velho, e um que as acha
//! em mais de um lugar pede um `@@` que diga qual.

use std::fmt::Write;

const BEGIN: &str = "*** Begin Patch";
const END: &str = "*** End Patch";
const ADD: &str = "*** Add File: ";
const DELETE: &str = "*** Delete File: ";
const UPDATE: &str = "*** Update File: ";
const MOVE: &str = "*** Move to: ";
const END_OF_FILE: &str = "*** End of File";

/// Uma seção do patch: o que acontece com um arquivo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Section {
    /// Cria o arquivo com estas linhas.
    Add { path: String, lines: Vec<String> },
    /// Apaga o arquivo.
    Delete { path: String },
    /// Muda o arquivo com estes trechos e, com `to`, o move para outro caminho.
    Update {
        path: String,
        to: Option<String>,
        chunks: Vec<Chunk>,
    },
}

impl Section {
    /// O caminho que a seção toca primeiro.
    pub fn path(&self) -> &str {
        match self {
            Self::Add { path, .. } | Self::Delete { path } | Self::Update { path, .. } => path,
        }
    }
}

/// Um trecho de uma atualização.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Chunk {
    /// A linha do `@@`, que diz depois de qual linha do arquivo o trecho começa.
    pub anchor: Option<String>,
    /// As linhas que o trecho espera no arquivo: o contexto e as que saem.
    pub old: Vec<String>,
    /// As linhas que ficam no lugar delas: o contexto e as que entram.
    pub new: Vec<String>,
    /// Se o trecho termina no fim do arquivo.
    pub at_end: bool,
    /// O tipo de cada linha do trecho, na ordem do patch.
    pub kinds: Vec<Kind>,
}

/// O tipo de uma linha de um trecho.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Uma linha de contexto, que fica: está no `old` e no `new`.
    Context,
    /// Uma linha que sai: está só no `old`.
    Removed,
    /// Uma linha que entra: está só no `new`.
    Added,
}

impl Chunk {
    /// O trecho com o texto de cada linha trocado: o `@@` e as linhas de contexto e as que saem
    /// por `old`, o lado antigo, e as linhas de contexto e as que entram por `new`, o lado novo,
    /// cada lado na ordem do patch (J55). Uma linha de contexto que fica diferente nos dois lados
    /// vira a que sai e a que entra. Uma linha trocada por um texto com quebras vira várias linhas
    /// do mesmo tipo.
    pub fn mapped<E>(
        &self,
        mut old: impl FnMut(&str) -> Result<String, E>,
        mut new: impl FnMut(&str) -> Result<String, E>,
    ) -> Result<Self, E> {
        let anchor = self.anchor.as_deref().map(&mut old).transpose()?;
        let mut mapped = Self {
            anchor,
            at_end: self.at_end,
            ..Self::default()
        };
        let (mut removed, mut added) = (self.old.iter(), self.new.iter());
        for &kind in &self.kinds {
            match kind {
                Kind::Context => {
                    let before = old(removed.next().map_or("", String::as_str))?;
                    let after = new(added.next().map_or("", String::as_str))?;
                    if before == after {
                        mapped.push_text(Kind::Context, &before);
                    } else {
                        mapped.push_text(Kind::Removed, &before);
                        mapped.push_text(Kind::Added, &after);
                    }
                }
                Kind::Removed => {
                    let text = old(removed.next().map_or("", String::as_str))?;
                    mapped.push_text(kind, &text);
                }
                Kind::Added => {
                    let text = new(added.next().map_or("", String::as_str))?;
                    mapped.push_text(kind, &text);
                }
            }
        }
        Ok(mapped)
    }

    /// Acrescenta as linhas do texto, todas do mesmo tipo.
    fn push_text(&mut self, kind: Kind, text: &str) {
        for line in text.split('\n') {
            self.push(kind, line.strip_suffix('\r').unwrap_or(line));
        }
    }

    fn push(&mut self, kind: Kind, line: &str) {
        if kind != Kind::Added {
            self.old.push(line.to_owned());
        }
        if kind != Kind::Removed {
            self.new.push(line.to_owned());
        }
        self.kinds.push(kind);
    }
}

/// Lê o patch inteiro. O erro explica ao modelo o que veio errado.
pub fn parse(patch: &str) -> Result<Vec<Section>, String> {
    let lines: Vec<&str> = patch.trim().lines().collect();
    if lines.first().map(|line| line.trim_end()) != Some(BEGIN) {
        return Err(format!("The first line of the patch must be `{BEGIN}`."));
    }
    if lines.last().map(|line| line.trim_end()) != Some(END) {
        return Err(format!(
            "The patch ended before `{END}`, so it is incomplete."
        ));
    }
    let mut reader = Reader {
        lines: &lines[1..lines.len() - 1],
        at: 0,
    };
    let mut sections = Vec::new();
    while let Some(line) = reader.next() {
        sections.push(reader.section(line)?);
    }
    if sections.is_empty() {
        return Err("The patch has no file sections.".to_owned());
    }
    Ok(sections)
}

struct Reader<'a> {
    lines: &'a [&'a str],
    at: usize,
}

impl<'a> Reader<'a> {
    fn next(&mut self) -> Option<&'a str> {
        let line = self.lines.get(self.at)?;
        self.at += 1;
        Some(line)
    }

    fn peek(&self) -> Option<&'a str> {
        self.lines.get(self.at).copied()
    }

    /// Se a próxima linha abre outra seção.
    fn at_header(&self) -> bool {
        self.peek()
            .is_some_and(|line| [ADD, DELETE, UPDATE].iter().any(|h| line.starts_with(h)))
    }

    fn section(&mut self, header: &str) -> Result<Section, String> {
        if let Some(path) = header.strip_prefix(ADD) {
            return self.add(path.trim());
        }
        if let Some(path) = header.strip_prefix(DELETE) {
            return Ok(Section::Delete {
                path: path.trim().to_owned(),
            });
        }
        if let Some(path) = header.strip_prefix(UPDATE) {
            return self.update(path.trim());
        }
        Err(format!(
            "`{header}` is not a file section; each section starts with `{ADD}`, `{DELETE}` or \
             `{UPDATE}`."
        ))
    }

    fn add(&mut self, path: &str) -> Result<Section, String> {
        let mut lines = Vec::new();
        while !self.at_header() {
            let Some(line) = self.next() else { break };
            let Some(added) = line.strip_prefix('+') else {
                return Err(format!(
                    "Every line of `{ADD}{path}` must start with `+`; `{line}` does not."
                ));
            };
            lines.push(added.to_owned());
        }
        Ok(Section::Add {
            path: path.to_owned(),
            lines,
        })
    }

    fn update(&mut self, path: &str) -> Result<Section, String> {
        let to = self
            .peek()
            .and_then(|line| line.strip_prefix(MOVE))
            .map(|to| to.trim().to_owned());
        if to.is_some() {
            self.at += 1;
        }
        let mut chunks = Vec::new();
        while !self.at_header() {
            let Some(line) = self.next() else { break };
            change(path, line, &mut chunks)?;
        }
        if chunks.is_empty() && to.is_none() {
            return Err(format!(
                "`{UPDATE}{path}` has no changes; add the lines to change, or `{MOVE}` to rename."
            ));
        }
        Ok(Section::Update {
            path: path.to_owned(),
            to,
            chunks,
        })
    }
}

/// Junta uma linha de mudança ao trecho em curso, ou abre um trecho novo num `@@`.
fn change(path: &str, line: &str, chunks: &mut Vec<Chunk>) -> Result<(), String> {
    if line.trim_end() == "@@" || line.starts_with("@@ ") {
        let anchor = line.strip_prefix("@@ ").map(str::to_owned);
        chunks.push(Chunk {
            anchor,
            ..Chunk::default()
        });
        return Ok(());
    }
    if chunks.is_empty() {
        chunks.push(Chunk::default());
    }
    let last = chunks.len() - 1;
    let chunk = &mut chunks[last];
    if line.trim_end() == END_OF_FILE {
        chunk.at_end = true;
        return Ok(());
    }
    let (kind, text) = line.split_at(line.chars().next().map_or(0, char::len_utf8));
    match kind {
        " " | "" => chunk.push(Kind::Context, text),
        "-" => chunk.push(Kind::Removed, text),
        "+" => chunk.push(Kind::Added, text),
        _ => {
            return Err(format!(
                "In `{UPDATE}{path}`, `{line}` is not a change line; each starts with a space \
                 (context), `-` (removed) or `+` (added)."
            ));
        }
    }
    Ok(())
}

/// O texto do arquivo depois dos trechos, cada um com uma forma só.
#[cfg(test)]
pub fn apply(path: &str, text: &str, chunks: &[Chunk]) -> Result<String, String> {
    let choices: Vec<&[Chunk]> = chunks.iter().map(std::slice::from_ref).collect();
    apply_choosing(path, text, &choices)
}

/// O texto do arquivo depois dos trechos, ou o motivo de não aplicá-los, com cada trecho dado por
/// uma ou mais formas, uma para cada posição dos marcadores dele (J55). Vale a única forma que acha
/// um lugar, e acha um só; mais de um lugar entre todas as formas é ambíguo. O arquivo mantém a
/// quebra de linha que usa (`\n` ou `\r\n`) e a falta dela no fim.
pub fn apply_choosing<C: AsRef<[Chunk]>>(
    path: &str,
    text: &str,
    chunks: &[C],
) -> Result<String, String> {
    let lines: Vec<&str> = text.lines().collect();
    let mut result: Vec<&str> = Vec::with_capacity(lines.len());
    let mut cursor = 0;
    for (number, choices) in chunks.iter().enumerate() {
        let (chunk, at) = choose(&lines, cursor, choices.as_ref()).map_err(|missing| {
            let number = number + 1;
            match missing {
                Missing::Anchor(anchor) => {
                    stale(path, number, &format!("the `@@ {anchor}` line is"))
                }
                Missing::Lines => stale(path, number, "its context and removed lines are"),
                Missing::Ambiguous(many) => format!(
                    "Chunk {number} of `{path}` matches {many} places in the file. Add an `@@` \
                     line with the line just before it, or more context, so that it matches once."
                ),
            }
        })?;
        result.extend(&lines[cursor..at]);
        result.extend(chunk.new.iter().map(String::as_str));
        cursor = at + chunk.old.len();
    }
    result.extend(&lines[cursor..]);
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut patched = result.join(newline);
    if !result.is_empty() && (text.is_empty() || text.ends_with('\n')) {
        patched.push_str(newline);
    }
    Ok(patched)
}

/// O texto de um arquivo novo.
pub fn added(lines: &[String]) -> String {
    let mut text = String::new();
    for line in lines {
        let _ = writeln!(text, "{line}");
    }
    text
}

fn stale(path: &str, number: usize, what: &str) -> String {
    format!(
        "Stale content: chunk {number} of `{path}` does not match the file as it is now; {what} \
         not where the patch expects. Read the file again and make a new patch from its current \
         contents; do not retry this patch unchanged."
    )
}

/// Por que um trecho não achou o lugar dele.
enum Missing<'a> {
    /// A linha do `@@` não está no arquivo.
    Anchor(&'a str),
    /// As linhas que o trecho espera não estão no arquivo.
    Lines,
    /// As linhas estão em mais de um lugar.
    Ambiguous(usize),
}

/// A forma do trecho que acha um lugar a partir de `cursor`, e esse lugar. Formas iguais contam
/// uma vez; a linha do `@@` só falta quando falta em todas.
fn choose<'a>(
    lines: &[&str],
    cursor: usize,
    choices: &'a [Chunk],
) -> Result<(&'a Chunk, usize), Missing<'a>> {
    let mut tried: Vec<&Chunk> = Vec::new();
    let mut found = None;
    let mut places = 0;
    let mut anchor = None;
    let mut anchored = false;
    for chunk in choices {
        if tried
            .iter()
            .any(|seen| seen.anchor == chunk.anchor && seen.old == chunk.old)
        {
            continue;
        }
        tried.push(chunk);
        match place(lines, cursor, chunk) {
            Ok(at) => {
                found.get_or_insert((chunk, at));
                places += 1;
                anchored = true;
            }
            Err(Missing::Ambiguous(many)) => {
                places += many;
                anchored = true;
            }
            Err(Missing::Lines) => anchored = true,
            Err(Missing::Anchor(missing)) => {
                anchor.get_or_insert(missing);
            }
        }
    }
    match (found, places) {
        (Some(found), 1) => Ok(found),
        (_, 0) => Err(match anchor.filter(|_| !anchored) {
            Some(missing) => Missing::Anchor(missing),
            None => Missing::Lines,
        }),
        (_, many) => Err(Missing::Ambiguous(many)),
    }
}

/// Onde o trecho começa, a partir de `cursor`: depois da linha do `@@`, quando há uma.
fn place<'a>(lines: &[&str], cursor: usize, chunk: &'a Chunk) -> Result<usize, Missing<'a>> {
    let start = match &chunk.anchor {
        Some(anchor) => find_anchor(lines, cursor, anchor).ok_or(Missing::Anchor(anchor))? + 1,
        None => cursor,
    };
    locate(lines, start, chunk).map_err(|found| match found {
        0 => Missing::Lines,
        many => Missing::Ambiguous(many),
    })
}

fn find_anchor(lines: &[&str], from: usize, anchor: &str) -> Option<usize> {
    let anchor = anchor.trim();
    (from..lines.len()).find(|&at| lines[at].trim() == anchor)
}

/// Onde o trecho começa: o único lugar, a partir de `from`, onde estão as linhas que ele
/// espera. As linhas são comparadas inteiras e, se não aparecem assim, sem os espaços do fim.
/// O erro é quantos lugares têm as linhas: nenhum ou mais de um.
fn locate(lines: &[&str], from: usize, chunk: &Chunk) -> Result<usize, usize> {
    // Um trecho que só acrescenta entra logo depois do `@@`, ou no fim do arquivo.
    if chunk.old.is_empty() {
        return Ok(if chunk.anchor.is_some() {
            from
        } else {
            lines.len()
        });
    }
    let exact = |line: &str, expected: &String| line == expected;
    let loose = |line: &str, expected: &String| line.trim_end() == expected.trim_end();
    for same in [&exact as &dyn Fn(&str, &String) -> bool, &loose] {
        let found = matches(lines, from, chunk, same);
        match found.len() {
            0 => {}
            1 => return Ok(found[0]),
            many => return Err(many),
        }
    }
    Err(0)
}

fn matches(
    lines: &[&str],
    from: usize,
    chunk: &Chunk,
    same: &dyn Fn(&str, &String) -> bool,
) -> Vec<usize> {
    let size = chunk.old.len();
    if lines.len() < size {
        return Vec::new();
    }
    let candidates = from..=lines.len() - size;
    candidates
        .filter(|&at| !chunk.at_end || at + size == lines.len())
        .filter(|&at| {
            lines[at..at + size]
                .iter()
                .zip(&chunk.old)
                .all(|(line, expected)| same(line, expected))
        })
        .collect()
}

#[cfg(test)]
#[path = "patch_tests.rs"]
mod tests;
