//! Os símbolos de um arquivo de código: as declarações, como funções, tipos e seções, com as
//! linhas onde cada uma começa e termina e o aninhamento entre elas. O `read_file` mostra o
//! outline de um arquivo grande com eles, e o `grep` expande o símbolo que envolve um resultado.
//!
//! O parser é heurístico e não tem dependência além do `regex`: cada linguagem reconhece as
//! declarações por expressões aplicadas no começo das linhas, e o fim de cada uma sai das chaves
//! ([`super::braces`]), da indentação ou dos títulos do Markdown. A linguagem vem da extensão do
//! arquivo; uma extensão desconhecida não tem símbolos.

use std::path::Path;

use regex::Regex;

use super::braces::{self, Braces, Syntax};

/// Um símbolo do arquivo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Symbol {
    /// A declaração como a linha a escreve, como `fn soma`, `impl Tool for Grep` ou `## Uso`.
    pub label: String,
    /// A primeira linha, contada de 1.
    pub start: usize,
    /// A última linha, inclusive.
    pub end: usize,
    /// Quantos símbolos envolvem este.
    pub depth: usize,
}

/// Quantas linhas depois da declaração o bloco dela pode começar, como numa assinatura longa.
const SIGNATURE_LINES: usize = 20;

/// Como uma linguagem marca onde um símbolo termina.
#[derive(Debug, Clone, Copy)]
enum Blocks {
    /// Na chave que fecha o bloco, ou no `;` de uma declaração sem corpo.
    Braces(Syntax),
    /// Antes da próxima linha com a mesma indentação ou menos, como em Python e Ruby.
    Indent,
    /// Antes do próximo título do mesmo nível ou acima, como no Markdown.
    Headings,
}

/// Uma forma de declaração: a expressão, com o grupo `label`, e se a declaração só vale com um
/// bloco, como uma função reconhecida só pelo tipo de retorno.
struct Declaration {
    pattern: &'static str,
    needs_body: bool,
}

const fn declaration(pattern: &'static str) -> Declaration {
    Declaration {
        pattern,
        needs_body: false,
    }
}

struct Language {
    extensions: &'static [&'static str],
    blocks: Blocks,
    declarations: &'static [Declaration],
}

/// As palavras que começam um comando, não uma declaração, nas linguagens em que uma função
/// começa pelo tipo de retorno.
const STATEMENTS: [&str; 20] = [
    "if", "for", "while", "switch", "catch", "return", "new", "else", "throw", "await", "yield",
    "case", "delete", "goto", "do", "sizeof", "typeof", "with", "using", "function",
];

const LANGUAGES: [Language; 7] = [
    Language {
        extensions: &["rs"],
        blocks: Blocks::Braces(Syntax::Rust),
        declarations: &[
            declaration(
                r#"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:(?:default|const|async|unsafe|extern(?:\s+"[^"]*")?)\s+)*(?P<label>(?:fn|struct|enum|union|trait|mod|type)\s+[A-Za-z_][A-Za-z0-9_]*)"#,
            ),
            declaration(
                r"^\s*(?:(?:default|unsafe)\s+)*(?P<label>impl\b[^{;]*?)\s*(?:\bwhere\b.*)?(?:\{.*)?$",
            ),
            declaration(r"^\s*(?P<label>macro_rules!\s*[A-Za-z_][A-Za-z0-9_]*)"),
        ],
    },
    Language {
        extensions: &["go"],
        blocks: Blocks::Braces(Syntax::CLike),
        declarations: &[
            declaration(r"^(?P<label>func\s+(?:\([^)]*\)\s*)?[A-Za-z_]\w*)"),
            declaration(r"^(?P<label>type\s+[A-Za-z_]\w*)\s+(?:struct|interface)\b"),
        ],
    },
    Language {
        extensions: &["py", "pyi"],
        blocks: Blocks::Indent,
        declarations: &[declaration(
            r"^\s*(?:async\s+)?(?P<label>(?:def|class)\s+[A-Za-z_]\w*)",
        )],
    },
    Language {
        extensions: &["rb"],
        blocks: Blocks::Indent,
        declarations: &[declaration(
            r"^\s*(?P<label>(?:def|class|module)\s+[\w:.?!=]+)",
        )],
    },
    Language {
        extensions: &["js", "jsx", "mjs", "cjs", "ts", "tsx", "mts", "cts"],
        blocks: Blocks::Braces(Syntax::JavaScript),
        declarations: &[
            declaration(
                r"^\s*(?:export\s+(?:default\s+)?)?(?:declare\s+)?(?:abstract\s+)?(?:async\s+)?(?P<label>(?:function\*?|class|interface|enum|namespace)\s+[A-Za-z_$][\w$]*)",
            ),
            declaration(
                r"^\s*(?:export\s+)?(?:declare\s+)?(?P<label>type\s+[A-Za-z_$][\w$]*)\s*(?:<[^=]*>)?\s*=",
            ),
            declaration(
                r"^\s*(?:export\s+)?(?P<label>(?:const|let|var)\s+[A-Za-z_$][\w$]*)\s*(?::[^=]+)?=\s*(?:async\s+)?(?:function\b|(?:\([^)]*\)|[A-Za-z_$][\w$]*)\s*(?::[^=]+)?=>)",
            ),
            Declaration {
                pattern: r"^\s+(?:(?:public|private|protected|static|readonly|override|abstract|async|get|set)\s+)*(?P<label>#?[A-Za-z_$][\w$]*)\s*(?:<[^>]*>)?\([^)]*\)\s*(?::\s*[^{=;]+)?\{\s*$",
                needs_body: true,
            },
        ],
    },
    Language {
        extensions: &[
            "java", "kt", "kts", "cs", "swift", "scala", "dart", "c", "h", "cc", "cpp", "cxx",
            "hpp", "hh", "hxx", "m", "mm", "php", "groovy",
        ],
        blocks: Blocks::Braces(Syntax::CLike),
        declarations: &[
            declaration(
                r"^\s*(?:(?:public|private|protected|internal|static|final|abstract|sealed|open|override|data|inline|export|async|partial|virtual|extern|const|readonly|unsafe|fileprivate|mutating|suspend|operator|implicit|lazy|case)\s+)*(?:@\w+\s+)*(?P<label>(?:class|interface|enum|struct|record|object|trait|namespace|protocol|extension|actor|union|fun|func|function|def)\s+[A-Za-z_~$][\w.$]*)",
            ),
            Declaration {
                pattern: r"^\s*(?:(?:public|private|protected|internal|static|final|abstract|override|virtual|async|extern|inline|const|unsafe|synchronized|native|default|constexpr|explicit)\s+)*(?:[\w<>\[\],.?*&:]+\s+)+[*&]?(?P<label>[A-Za-z_~]\w*)\s*\([^;]*$",
                needs_body: true,
            },
        ],
    },
    Language {
        extensions: &["md", "markdown", "mdx"],
        blocks: Blocks::Headings,
        declarations: &[declaration(r"^(?P<label>#{1,6}\s+.*?)\s*#*\s*$")],
    },
];

/// Os símbolos do arquivo em `path`, com o texto `text`, na ordem em que começam.
pub fn symbols(path: &Path, text: &str) -> Vec<Symbol> {
    let Some(language) = language(path) else {
        return Vec::new();
    };
    let lines: Vec<&str> = text.lines().collect();
    let found = match language.blocks {
        Blocks::Braces(syntax) => {
            let braces = braces::scan(text, syntax);
            let code: String = braces.code.iter().collect();
            in_braces(language, &code.lines().collect::<Vec<_>>(), &braces)
        }
        Blocks::Indent => by_indent(language, &lines),
        Blocks::Headings => by_headings(language, &lines),
    };
    nested(found)
}

/// Os símbolos que envolvem a linha `line`, contada de 1, de fora para dentro.
pub fn enclosing(symbols: &[Symbol], line: usize) -> Vec<&Symbol> {
    symbols
        .iter()
        .filter(|symbol| (symbol.start..=symbol.end).contains(&line))
        .collect()
}

fn language(path: &Path) -> Option<&'static Language> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    LANGUAGES
        .iter()
        .find(|language| language.extensions.contains(&extension.as_str()))
}

/// As declarações reconhecidas em cada linha, com a linha (contada de 0), o rótulo e se a
/// declaração só vale com um bloco.
fn declarations(language: &Language, lines: &[&str]) -> Vec<(usize, String, bool)> {
    let patterns: Vec<(Regex, bool)> = language
        .declarations
        .iter()
        .filter_map(|declaration| {
            Regex::new(declaration.pattern)
                .ok()
                .map(|regex| (regex, declaration.needs_body))
        })
        .collect();
    let mut found = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let signature = continued_signature(language, lines, index);
        let candidate = signature.as_deref().unwrap_or(line);
        let matched = patterns.iter().find_map(|(regex, needs_body)| {
            let label = regex.captures(candidate)?.name("label")?.as_str().trim();
            let statement = STATEMENTS.contains(&label)
                || (*needs_body && STATEMENTS.contains(&first_word(line)));
            (!statement).then(|| (label.to_owned(), *needs_body))
        });
        if let Some((label, needs_body)) = matched {
            found.push((index, label, needs_body));
        }
    }
    found
}

fn continued_signature(language: &Language, lines: &[&str], line: usize) -> Option<String> {
    if !matches!(language.blocks, Blocks::Braces(Syntax::JavaScript)) {
        return None;
    }
    let start = lines[line].trim_start();
    let start = start.strip_prefix("export ").unwrap_or(start);
    if !["const ", "let ", "var "]
        .iter()
        .any(|prefix| start.starts_with(prefix))
    {
        return None;
    }
    Some(lines[line..lines.len().min(line + SIGNATURE_LINES + 1)].join("\n"))
}

fn first_word(text: &str) -> &str {
    text.split_whitespace().next().unwrap_or_default()
}

/// Os símbolos de uma linguagem com chaves: cada declaração vai até a chave que fecha o primeiro
/// bloco depois dela, ou até o `;` de uma declaração sem corpo. O bloco precisa começar antes da
/// próxima declaração; sem bloco, a declaração fica na linha dela, como `data class A(val a: Int)`.
fn in_braces(language: &Language, lines: &[&str], braces: &Braces) -> Vec<Symbol> {
    let found = declarations(language, lines);
    let last_line = lines.len().saturating_sub(1);
    found
        .iter()
        .enumerate()
        .filter_map(|(index, (line, label, needs_body))| {
            let next = found
                .get(index + 1)
                .map_or(usize::MAX, |(next, _, _)| *next);
            let until = (line + SIGNATURE_LINES).min(next - 1);
            let end =
                match declaration_stop(language, braces, *line, until).map(|stop| stop.closes_at) {
                    Some(Some(close)) => close.min(last_line),
                    _ if *needs_body => return None,
                    Some(None) | None => *line,
                };
            Some(symbol(label.clone(), *line, end))
        })
        .collect()
}

fn declaration_stop(
    language: &Language,
    braces: &Braces,
    line: usize,
    until: usize,
) -> Option<braces::Stop> {
    let first = braces.first_stop(line, until)?;
    if !matches!(language.blocks, Blocks::Braces(Syntax::JavaScript)) || first.closes_at.is_none() {
        return Some(first);
    }
    let prefix: String = braces.code[braces.line_starts[line]..first.offset]
        .iter()
        .collect();
    let typed = prefix.rsplit_once(')').is_some_and(|(_, tail)| {
        let tail = tail.trim();
        tail.starts_with(':') && tail.ends_with([':', '<', '|', '&', ',', '('])
    });
    if !typed {
        return Some(first);
    }
    let mut after = first.after;
    for stop in braces.stops.iter().filter(|stop| {
        stop.offset >= first.after
            && stop.line <= until
            && stop.scope == first.scope
            && stop.depth == first.depth
    }) {
        let between: String = braces.code[after..stop.offset].iter().collect();
        after = stop.after;
        if !between.trim_end().ends_with(['|', '&', '<', ',']) {
            return Some(*stop);
        }
    }
    None
}

/// Os símbolos de uma linguagem por indentação: cada declaração vai até a última linha antes da
/// próxima com a mesma indentação ou menos. Na mesma indentação, uma linha que fecha parênteses
/// continua a assinatura, e um `end` fecha o bloco.
fn by_indent(language: &Language, lines: &[&str]) -> Vec<Symbol> {
    declarations(language, lines)
        .into_iter()
        .map(|(line, label, _)| {
            let own = indentation(lines[line]);
            let mut end = line;
            for (index, text) in lines.iter().enumerate().skip(line + 1) {
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let indent = indentation(text);
                if indent > own || (indent == own && trimmed.starts_with([')', ']', '}'])) {
                    end = index;
                    continue;
                }
                if indent == own && first_word(trimmed) == "end" {
                    end = index;
                }
                break;
            }
            symbol(label, line, end)
        })
        .collect()
}

fn indentation(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// Os títulos do Markdown: cada um vai até antes do próximo título do mesmo nível ou acima. Os
/// blocos de código cercados não têm títulos.
fn by_headings(language: &Language, lines: &[&str]) -> Vec<Symbol> {
    let mut fenced = false;
    let outside: Vec<&str> = lines
        .iter()
        .map(|line| {
            let fence =
                line.trim_start().starts_with("```") || line.trim_start().starts_with("~~~");
            let shown = if fenced || fence { "" } else { *line };
            fenced ^= fence;
            shown
        })
        .collect();
    let headings = declarations(language, &outside);
    let level = |label: &str| label.chars().take_while(|&c| c == '#').count();
    headings
        .iter()
        .map(|(line, label, _)| {
            let next = headings
                .iter()
                .find(|(other, heading, _)| other > line && level(heading) <= level(label))
                .map_or(lines.len(), |(other, _, _)| *other);
            let end = (*line..next)
                .rev()
                .find(|&index| !lines[index].trim().is_empty())
                .unwrap_or(*line);
            symbol(label.clone(), *line, end)
        })
        .collect()
}

/// Um símbolo com as linhas contadas de 0 convertidas para contadas de 1.
const fn symbol(label: String, start: usize, end: usize) -> Symbol {
    Symbol {
        label,
        start: start + 1,
        end: end + 1,
        depth: 0,
    }
}

/// Os símbolos em ordem, com a profundidade de cada um.
fn nested(mut found: Vec<Symbol>) -> Vec<Symbol> {
    found.sort_by(|a, b| a.start.cmp(&b.start).then(b.end.cmp(&a.end)));
    let mut open: Vec<usize> = Vec::new();
    for symbol in &mut found {
        while open.last().is_some_and(|&end| end < symbol.start) {
            open.pop();
        }
        symbol.depth = open.len();
        open.push(symbol.end);
    }
    found
}

#[cfg(test)]
#[path = "symbols_tests.rs"]
mod tests;
