//! O `if` de um hook: uma regra de permissão do Claude Code, como `Bash(git *)` ou `Edit(*.ts)`.
//!
//! A regra nomeia uma tool e, entre parênteses, o que a chamada precisa ter. No `Bash`, é um
//! padrão do comando, com `*` casando qualquer trecho, conferido em cada subcomando, inclusive os
//! de `$()` e de crases, sem as atribuições `VAR=x` do começo; um comando que não dá para quebrar
//! roda o hook. Nas tools de arquivo, é um padrão de caminho no estilo do `.gitignore`. No
//! `WebFetch`, `domain:` casa o host da URL. Nas outras tools, o que está entre parênteses não é
//! conferido e o hook roda, porque o filtro é o melhor esforço, como no Claude Code.

use std::path::{Path, PathBuf};

use regex::Regex;
use serde_json::Value;

/// O prefixo do nome de uma tool MCP no Claude Code, como em `mcp__servidor__tool`.
pub const MCP_PREFIX: &str = "mcp__";

/// Uma regra de permissão: a tool e, quando há, o que vai entre parênteses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    /// O nome da tool, como o hook a vê.
    pub tool: String,
    /// O que a chamada precisa ter, sem os parênteses.
    pub specifier: Option<String>,
}

/// Um `if` que não é uma regra de permissão.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("o `if` {rule:?} não é uma regra de permissão como `Bash(git *)`")]
pub struct InvalidRule {
    /// O texto do `if`.
    pub rule: String,
}

/// Onde a chamada de tool acontece, para os caminhos relativos de uma regra.
#[derive(Debug, Clone, Copy)]
pub struct Place<'a> {
    /// A raiz do checkout: o cwd do hook.
    pub root: &'a Path,
    /// O HOME do hook, para os padrões com `~/`.
    pub home: Option<&'a Path>,
}

impl Rule {
    /// A regra do texto de um `if`.
    pub fn parse(text: &str) -> Result<Self, InvalidRule> {
        let invalid = || InvalidRule {
            rule: text.to_owned(),
        };
        let text = text.trim();
        let (tool, specifier) = match text.split_once('(') {
            Some((tool, rest)) => {
                let specifier = rest.strip_suffix(')').ok_or_else(invalid)?;
                if !balanced(specifier) {
                    return Err(invalid());
                }
                (
                    tool,
                    Some(specifier.trim()).filter(|inner| !inner.is_empty()),
                )
            }
            None => (text, None),
        };
        if tool.is_empty()
            || tool.contains(|character: char| character.is_whitespace() || character == ')')
        {
            return Err(invalid());
        }
        Ok(Self {
            tool: tool.to_owned(),
            specifier: specifier.map(str::to_owned),
        })
    }

    /// Se a chamada da tool `tool`, com o input como o hook o vê, casa a regra.
    pub fn matches(&self, tool: &str, input: &Value, place: Place<'_>) -> bool {
        if !self.names(tool) {
            return false;
        }
        let Some(specifier) = self.specifier.as_deref().filter(|inner| *inner != "*") else {
            return true;
        };
        let text = |key: &str| input.get(key).and_then(Value::as_str);
        match tool {
            "Bash" => text("command").is_none_or(|command| command_matches(specifier, command)),
            "Read" | "Edit" | "Write" | "MultiEdit" | "NotebookEdit" | "Glob" | "Grep" => {
                let path = text("file_path")
                    .or_else(|| text("notebook_path"))
                    .or_else(|| text("path"))
                    .map_or_else(|| place.root.to_path_buf(), |path| place.root.join(path));
                path_matches(specifier, &path, place)
            }
            "WebFetch" => text("url").is_none_or(|url| url_matches(specifier, url)),
            _ => true,
        }
    }

    /// Se a regra nomeia a tool: o nome exato, ou, numa tool MCP, o servidor inteiro
    /// (`mcp__servidor` ou `mcp__servidor__*`).
    fn names(&self, tool: &str) -> bool {
        if self.tool == tool {
            return true;
        }
        let server = self.tool.strip_suffix("__*").unwrap_or(&self.tool);
        server.starts_with(MCP_PREFIX)
            && server.matches("__").count() == 1
            && tool
                .strip_prefix(server)
                .is_some_and(|rest| rest.starts_with("__"))
    }
}

/// Se os parênteses do texto fecham na ordem.
fn balanced(text: &str) -> bool {
    let mut depth = 0_usize;
    for character in text.chars() {
        match character {
            '(' => depth += 1,
            ')' => match depth.checked_sub(1) {
                Some(less) => depth = less,
                None => return false,
            },
            _ => {}
        }
    }
    depth == 0
}

/// Se algum subcomando do comando casa o padrão do `Bash`.
fn command_matches(specifier: &str, command: &str) -> bool {
    let pattern = CommandPattern::new(specifier);
    let Some(commands) = subcommands(command) else {
        return true;
    };
    if pattern.beyond_name && expands(command) {
        return true;
    }
    commands
        .iter()
        .any(|command| pattern.matches(without_assignments(command)))
}

/// O padrão de comando de uma regra `Bash(...)`.
struct CommandPattern {
    regex: Option<Regex>,
    /// Se o padrão diz mais que o nome do comando, como `git push *`.
    beyond_name: bool,
}

impl CommandPattern {
    fn new(specifier: &str) -> Self {
        // A forma antiga `prefixo:*` casa o prefixo, sozinho ou seguido de argumentos.
        let body = match specifier.strip_suffix(":*") {
            Some(prefix) => format!("{} *", prefix.trim_end()),
            None => specifier.to_owned(),
        };
        let words = body.split_whitespace().filter(|word| *word != "*").count();
        let mut pattern = String::from("^");
        let (head, optional_tail) = match body.strip_suffix(" *") {
            Some(head) => (head, true),
            None => (body.as_str(), false),
        };
        for (index, piece) in head.split('*').enumerate() {
            if index > 0 {
                pattern.push_str(".*");
            }
            pattern.push_str(&regex::escape(piece));
        }
        if optional_tail {
            pattern.push_str("(?:\\s.*)?");
        }
        pattern.push('$');
        Self {
            regex: Regex::new(&pattern).ok(),
            beyond_name: words > 1,
        }
    }

    fn matches(&self, command: &str) -> bool {
        self.regex
            .as_ref()
            .is_some_and(|regex| regex.is_match(command.trim()))
    }
}

/// Se o comando tem uma expansão que o filtro não resolve: `$()`, crases ou `$VAR`.
fn expands(command: &str) -> bool {
    command.contains('`')
        || command.split('$').skip(1).any(|after| {
            after.starts_with(|character: char| {
                character == '('
                    || character == '{'
                    || character == '_'
                    || character.is_ascii_alphabetic()
            })
        })
}

/// O comando sem as atribuições `VAR=valor` do começo.
fn without_assignments(command: &str) -> &str {
    let mut rest = command.trim_start();
    loop {
        let name_end = rest
            .find(|character: char| !(character == '_' || character.is_ascii_alphanumeric()))
            .unwrap_or(rest.len());
        let starts_name =
            rest.starts_with(|character: char| character == '_' || character.is_ascii_alphabetic());
        if !starts_name || !rest[name_end..].starts_with('=') {
            return rest;
        }
        let value = &rest[name_end + 1..];
        let Some(end) = word_end(value) else {
            return rest;
        };
        rest = value[end..].trim_start();
        if rest.is_empty() {
            return command.trim();
        }
    }
}

/// Onde termina a primeira palavra do texto, respeitando as aspas.
fn word_end(text: &str) -> Option<usize> {
    let mut quote = None;
    for (index, character) in text.char_indices() {
        match (quote, character) {
            (None, '\'' | '"') => quote = Some(character),
            (Some(open), _) if character == open => quote = None,
            (None, _) if character.is_whitespace() => return Some(index),
            _ => {}
        }
    }
    quote.is_none().then_some(text.len())
}

/// Os subcomandos do comando: os trechos entre `&&`, `||`, `;`, `|`, `&` e quebras de linha, e
/// os de dentro de `$()` e de crases. `None` quando o comando não fecha aspas, parênteses ou
/// crases.
fn subcommands(command: &str) -> Option<Vec<String>> {
    let mut found = Vec::new();
    Splitter::new(command, &mut found).split()?;
    Some(found)
}

/// Quem quebra um comando em subcomandos, caractere a caractere.
struct Splitter<'a> {
    characters: Vec<char>,
    index: usize,
    current: String,
    quote: Option<char>,
    found: &'a mut Vec<String>,
}

impl<'a> Splitter<'a> {
    fn new(command: &str, found: &'a mut Vec<String>) -> Self {
        Self {
            characters: command.chars().collect(),
            index: 0,
            current: String::new(),
            quote: None,
            found,
        }
    }

    fn split(mut self) -> Option<()> {
        while let Some(&character) = self.characters.get(self.index) {
            self.index += 1;
            if self.quote == Some('\'') {
                self.current.push(character);
                if character == '\'' {
                    self.quote = None;
                }
                continue;
            }
            self.step(character)?;
        }
        if self.quote.is_some() {
            return None;
        }
        push_command(&mut self.current, self.found);
        Some(())
    }

    /// Um caractere fora das aspas simples.
    fn step(&mut self, character: char) -> Option<()> {
        match character {
            '\\' => {
                self.current.push(character);
                if let Some(&next) = self.characters.get(self.index) {
                    self.current.push(next);
                    self.index += 1;
                }
            }
            '\'' if self.quote.is_none() => {
                self.quote = Some('\'');
                self.current.push(character);
            }
            '"' => {
                self.quote = if self.quote.is_some() {
                    None
                } else {
                    Some('"')
                };
                self.current.push(character);
            }
            '$' if self.characters.get(self.index) == Some(&'(') => self.substitution()?,
            '`' => self.backticks()?,
            ';' | '|' | '&' | '\n' if self.quote.is_none() => self.separator(character),
            _ => self.current.push(character),
        }
        Some(())
    }

    /// Um `$(...)`, logo depois do `$`.
    fn substitution(&mut self) -> Option<()> {
        let (inner, next) = enclosed(&self.characters, self.index + 1)?;
        self.nested(&inner, "$(", ")")?;
        self.index = next;
        Some(())
    }

    /// Um trecho entre crases, logo depois da que abre.
    fn backticks(&mut self) -> Option<()> {
        let rest = &self.characters[self.index..];
        let end = rest.iter().position(|&other| other == '`')? + self.index;
        let inner: String = self.characters[self.index..end].iter().collect();
        self.nested(&inner, "`", "`")?;
        self.index = end + 1;
        Some(())
    }

    /// Um separador de comandos: `;`, `|`, `||`, `&`, `&&` ou uma quebra de linha.
    fn separator(&mut self, character: char) {
        push_command(&mut self.current, self.found);
        if matches!(character, '|' | '&') && self.characters.get(self.index) == Some(&character) {
            self.index += 1;
        }
    }

    /// Um comando dentro de `$()` ou de crases: os subcomandos dele contam, e o texto fica no
    /// comando de fora.
    fn nested(&mut self, inner: &str, open: &str, close: &str) -> Option<()> {
        Splitter::new(inner, self.found).split()?;
        self.current.push_str(open);
        self.current.push_str(inner);
        self.current.push_str(close);
        Some(())
    }
}

/// O texto dentro de `$(...)` a partir de `start`, logo depois do parêntese que abre, e a posição
/// depois do que fecha.
fn enclosed(characters: &[char], start: usize) -> Option<(String, usize)> {
    let mut depth = 1_usize;
    let mut quote: Option<char> = None;
    for (offset, &character) in characters[start..].iter().enumerate() {
        match (quote, character) {
            (None, '\'' | '"') => quote = Some(character),
            (Some(open), _) if character == open => quote = None,
            (None, '(') => depth += 1,
            (None, ')') => {
                depth -= 1;
                if depth == 0 {
                    let end = start + offset;
                    return Some((characters[start..end].iter().collect(), end + 1));
                }
            }
            _ => {}
        }
    }
    None
}

fn push_command(current: &mut String, found: &mut Vec<String>) {
    let command = current.trim();
    if !command.is_empty() {
        found.push(command.to_owned());
    }
    current.clear();
}

/// Se o caminho casa o padrão de uma regra de arquivo, no estilo do `.gitignore`: `//` começa
/// na raiz do disco, `~/` no HOME, `/` e `./` na raiz do checkout, e um padrão sem `/` casa o
/// nome em qualquer pasta. Um padrão que casa uma pasta casa tudo dentro dela.
fn path_matches(specifier: &str, path: &Path, place: Place<'_>) -> bool {
    let (base, pattern, anchored): (PathBuf, &str, bool) =
        if let Some(rest) = specifier.strip_prefix("//") {
            (PathBuf::from("/"), rest, true)
        } else if let Some(rest) = specifier.strip_prefix("~/") {
            let Some(home) = place.home else {
                return false;
            };
            (home.to_path_buf(), rest, true)
        } else if let Some(rest) = specifier
            .strip_prefix("./")
            .or_else(|| specifier.strip_prefix('/'))
        {
            (place.root.to_path_buf(), rest, true)
        } else {
            let anchored = specifier.trim_end_matches('/').contains('/');
            (place.root.to_path_buf(), specifier, anchored)
        };
    let Ok(relative) = path.strip_prefix(&base) else {
        return false;
    };
    let Some(relative) = relative.to_str() else {
        return false;
    };
    let body = glob(pattern.trim_end_matches('/'));
    let full = if anchored {
        format!("^{body}(?:/.*)?$")
    } else {
        format!("^(?:.*/)?{body}(?:/.*)?$")
    };
    Regex::new(&full).is_ok_and(|regex| regex.is_match(relative))
}

/// A regex de um glob: `**` casa qualquer trecho, `*` e `?` não passam de uma pasta.
fn glob(pattern: &str) -> String {
    let mut regex = String::new();
    let mut characters = pattern.chars().peekable();
    while let Some(character) = characters.next() {
        match character {
            '*' if characters.peek() == Some(&'*') => {
                characters.next();
                if characters.peek() == Some(&'/') {
                    characters.next();
                    regex.push_str("(?:.*/)?");
                } else {
                    regex.push_str(".*");
                }
            }
            '*' => regex.push_str("[^/]*"),
            '?' => regex.push_str("[^/]"),
            other => regex.push_str(&regex::escape(&other.to_string())),
        }
    }
    regex
}

/// Se a URL casa a regra do `WebFetch`: `domain:host` casa o host, com `*` casando um trecho dele.
fn url_matches(specifier: &str, url: &str) -> bool {
    let Some(domain) = specifier.strip_prefix("domain:") else {
        return true;
    };
    let after_scheme = url.split_once("://").map_or(url, |(_, rest)| rest);
    let authority = after_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default();
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    let host = host
        .split(':')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let pattern: Vec<String> = domain
        .to_ascii_lowercase()
        .split('*')
        .map(regex::escape)
        .collect();
    Regex::new(&format!("^{}$", pattern.join(".*"))).is_ok_and(|regex| regex.is_match(&host))
}
