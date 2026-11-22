//! O `.env` que o `trama secret import` lê: uma atribuição `NOME=valor` por linha, como o
//! `dotenv` e o `op run --env-file` leem.
//!
//! Linhas vazias e as que começam por `#` ficam de fora, e um `export ` antes do nome é aceito. O
//! valor sem aspas vai até o fim da linha, sem os espaços das pontas e sem o comentário que começa
//! num `#` depois de um espaço. Entre aspas simples o valor é literal; entre aspas duplas, `\n`,
//! `\r`, `\t`, `\"` e `\\` viram o caractere. Os dois tipos de aspas podem atravessar linhas.

use super::SecretName;

/// Uma atribuição do arquivo.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Assignment {
    pub name: SecretName,
    pub value: String,
}

/// Por que o arquivo não vale, com a linha, a partir de 1.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Invalid {
    pub line: usize,
    pub message: String,
}

/// As atribuições do arquivo, em ordem.
pub(super) fn parse(text: &str) -> Result<Vec<Assignment>, Invalid> {
    let mut cursor = Cursor {
        rest: text.strip_prefix('\u{feff}').unwrap_or(text),
        line: 1,
    };
    let mut assignments = Vec::new();
    loop {
        cursor.skip_while(char::is_whitespace);
        match cursor.peek() {
            None => return Ok(assignments),
            Some('#') => cursor.skip_line(),
            Some(_) => assignments.push(assignment(&mut cursor)?),
        }
    }
}

/// As atribuições que se leem, em ordem, como em [`parse`]: uma linha que não se lê fica de fora,
/// e a leitura segue na linha seguinte. É a leitura da redação dos `.env*` do checkout (J16 c).
pub fn readable(text: &str) -> Vec<(String, String)> {
    let mut cursor = Cursor {
        rest: text.strip_prefix('\u{feff}').unwrap_or(text),
        line: 1,
    };
    let mut assignments = Vec::new();
    loop {
        cursor.skip_while(char::is_whitespace);
        match cursor.peek() {
            None => return assignments,
            Some('#') => cursor.skip_line(),
            Some(_) => {
                let before = cursor;
                if let Ok(read) = assignment(&mut cursor) {
                    assignments.push((read.name.as_str().to_owned(), read.value));
                } else {
                    cursor = before;
                    cursor.skip_line();
                }
            }
        }
    }
}

fn assignment(cursor: &mut Cursor<'_>) -> Result<Assignment, Invalid> {
    let line = cursor.line;
    let invalid = |message: String| Invalid { line, message };
    let mut name = cursor.word();
    if name == "export" && cursor.peek().is_some_and(inline_space) {
        cursor.skip_while(inline_space);
        name = cursor.word();
    }
    cursor.skip_while(inline_space);
    if cursor.take() != Some('=') {
        return Err(invalid("falta o `=` de `NOME=valor`".to_owned()));
    }
    let name: SecretName = name
        .parse()
        .map_err(|error: super::InvalidName| invalid(error.to_string()))?;
    let value = value(cursor, line)?;
    Ok(Assignment { name, value })
}

/// O valor depois do `=`, até o fim da linha ou da aspa que fecha.
fn value(cursor: &mut Cursor<'_>, line: usize) -> Result<String, Invalid> {
    let unquoted = cursor.rest_of_line();
    let quote = unquoted.trim_start_matches(inline_space).chars().next();
    let Some(quote @ ('"' | '\'')) = quote else {
        cursor.skip_line();
        return Ok(without_comment(unquoted).trim().to_owned());
    };
    cursor.skip_while(inline_space);
    cursor.take();
    let value = quoted(cursor, quote).ok_or_else(|| Invalid {
        line,
        message: format!("a aspa {quote} aberta não fecha"),
    })?;
    cursor.skip_while(inline_space);
    if cursor
        .peek()
        .is_some_and(|after| !matches!(after, '#' | '\r' | '\n'))
    {
        return Err(Invalid {
            line,
            message: "sobra texto depois da aspa que fecha o valor".to_owned(),
        });
    }
    cursor.skip_line();
    Ok(value)
}

/// O valor entre aspas, sem elas, ou `None` quando a aspa não fecha.
fn quoted(cursor: &mut Cursor<'_>, quote: char) -> Option<String> {
    let mut value = String::new();
    loop {
        match cursor.take()? {
            closing if closing == quote => return Some(value),
            '\\' if quote == '"' => {
                let escaped = cursor.take()?;
                match escaped {
                    'n' => value.push('\n'),
                    'r' => value.push('\r'),
                    't' => value.push('\t'),
                    '"' | '\\' => value.push(escaped),
                    other => {
                        value.push('\\');
                        value.push(other);
                    }
                }
            }
            other => value.push(other),
        }
    }
}

/// O texto até o `#` que vem depois de um espaço, que abre um comentário.
fn without_comment(text: &str) -> &str {
    let mut previous = None;
    for (index, character) in text.char_indices() {
        if character == '#' && previous.is_some_and(char::is_whitespace) {
            return &text[..index];
        }
        previous = Some(character);
    }
    text
}

const fn inline_space(character: char) -> bool {
    matches!(character, ' ' | '\t')
}

/// O que falta ler do arquivo e a linha onde ele começa.
#[derive(Clone, Copy)]
struct Cursor<'a> {
    rest: &'a str,
    line: usize,
}

impl<'a> Cursor<'a> {
    fn peek(&self) -> Option<char> {
        self.rest.chars().next()
    }

    fn take(&mut self) -> Option<char> {
        let character = self.peek()?;
        self.rest = &self.rest[character.len_utf8()..];
        if character == '\n' {
            self.line += 1;
        }
        Some(character)
    }

    fn skip_while(&mut self, skip: impl Fn(char) -> bool) {
        while self.peek().is_some_and(&skip) {
            self.take();
        }
    }

    /// O nome até o `=`, um espaço ou o fim da linha.
    fn word(&mut self) -> &'a str {
        let end = self
            .rest
            .find(|character: char| character == '=' || character.is_whitespace())
            .unwrap_or(self.rest.len());
        let (word, rest) = self.rest.split_at(end);
        self.rest = rest;
        word
    }

    /// O resto da linha, sem a quebra, sem andar o cursor.
    fn rest_of_line(&self) -> &'a str {
        let line = self.rest.split('\n').next().unwrap_or_default();
        line.strip_suffix('\r').unwrap_or(line)
    }

    /// Anda até depois da próxima quebra de linha, ou até o fim.
    fn skip_line(&mut self) {
        while self.take().is_some_and(|character| character != '\n') {}
    }
}
