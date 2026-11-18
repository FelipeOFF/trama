//! Um tokenizador de HTML tolerante, o bastante para o `fetch` converter uma página em Markdown:
//! tags com atributos, texto com as entidades decodificadas e o conteúdo cru de `script`, `style`,
//! `textarea` e `title` num texto só. Comentários, doctype e instruções somem.
//!
//! Não monta árvore nem corrige o aninhamento: quem lê os tokens decide o que fazer com uma tag
//! fechada fora de ordem.

use std::borrow::Cow;

/// Um pedaço do HTML.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Token<'a> {
    /// Uma tag de abertura, com o nome e os atributos em minúsculas e os valores decodificados.
    Open {
        name: String,
        attributes: Vec<(String, String)>,
    },
    /// Uma tag de fechamento, com o nome em minúsculas.
    Close { name: String },
    /// Texto, com as entidades decodificadas; cru dentro dos elementos de texto cru.
    Text(Cow<'a, str>),
}

/// Os elementos cujo conteúdo é texto cru até a tag de fechamento.
const RAW_TEXT: [&str; 4] = ["script", "style", "textarea", "title"];

/// Os tokens de um documento HTML, em ordem.
pub struct Tokens<'a> {
    html: &'a str,
    at: usize,
    /// O elemento de texto cru aberto, cujo conteúdo vem em seguida.
    raw: Option<String>,
}

impl<'a> Tokens<'a> {
    pub const fn new(html: &'a str) -> Self {
        Self {
            html,
            at: 0,
            raw: None,
        }
    }

    fn rest(&self) -> &'a str {
        &self.html[self.at..]
    }

    /// O conteúdo do elemento de texto cru aberto, até a tag que o fecha ou o fim do documento.
    fn raw_text(&mut self, name: &str) -> Token<'a> {
        let rest = self.rest();
        let end = find_raw_close(rest, &format!("</{name}")).unwrap_or(rest.len());
        self.at += end;
        Token::Text(Cow::Borrowed(&rest[..end]))
    }

    /// O texto até o próximo `<` que começa uma tag, um comentário ou uma declaração.
    fn text(&mut self) -> Token<'a> {
        let rest = self.rest();
        let end = rest
            .char_indices()
            .skip(1)
            .find(|&(index, _)| starts_markup(&rest[index..]))
            .map_or(rest.len(), |(index, _)| index);
        self.at += end;
        Token::Text(decode(&rest[..end]))
    }

    /// Pula um comentário, um doctype ou uma instrução de processamento.
    fn skip_declaration(&mut self) {
        let rest = self.rest();
        let end = if let Some(comment) = rest.strip_prefix("<!--") {
            comment.find("-->").map_or(rest.len(), |end| end + 7)
        } else {
            rest.find('>').map_or(rest.len(), |end| end + 1)
        };
        self.at += end;
    }

    fn close_tag(&mut self) -> Token<'a> {
        let rest = &self.rest()[2..];
        let name = tag_name(rest);
        self.at += 2 + rest.find('>').map_or(rest.len(), |end| end + 1);
        Token::Close { name }
    }

    fn open_tag(&mut self) -> Token<'a> {
        let rest = &self.rest()[1..];
        let name = tag_name(rest);
        let (attributes, length) = attributes(&rest[name.len()..]);
        self.at += 1 + name.len() + length;
        if RAW_TEXT.contains(&name.as_str()) {
            self.raw = Some(name.clone());
        }
        Token::Open { name, attributes }
    }
}

impl<'a> Iterator for Tokens<'a> {
    type Item = Token<'a>;

    fn next(&mut self) -> Option<Token<'a>> {
        loop {
            let rest = self.rest();
            if rest.is_empty() {
                return None;
            }
            if let Some(name) = self.raw.take() {
                return Some(self.raw_text(&name));
            }
            match markup(rest) {
                Markup::Declaration => self.skip_declaration(),
                Markup::Close => return Some(self.close_tag()),
                Markup::Open => return Some(self.open_tag()),
                Markup::Text => return Some(self.text()),
            }
        }
    }
}

/// O que começa no ponto atual do documento.
enum Markup {
    Declaration,
    Close,
    Open,
    Text,
}

fn markup(rest: &str) -> Markup {
    let mut chars = rest.chars();
    if chars.next() != Some('<') {
        return Markup::Text;
    }
    match chars.next() {
        Some('!' | '?') => Markup::Declaration,
        Some('/') if chars.next().is_some_and(|c| c.is_ascii_alphabetic()) => Markup::Close,
        Some(c) if c.is_ascii_alphabetic() => Markup::Open,
        _ => Markup::Text,
    }
}

fn starts_markup(rest: &str) -> bool {
    !matches!(markup(rest), Markup::Text)
}

/// O nome da tag no começo de `rest`, em minúsculas.
fn tag_name(rest: &str) -> String {
    let end = rest
        .find(|c: char| c.is_whitespace() || c == '>' || c == '/')
        .unwrap_or(rest.len());
    rest[..end].to_ascii_lowercase()
}

/// Os atributos de uma tag até o `>` que a fecha, e quantos bytes eles ocupam com o `>`.
fn attributes(tag: &str) -> (Vec<(String, String)>, usize) {
    let mut found = Vec::new();
    let mut at = 0;
    loop {
        at += whitespace(&tag[at..]);
        let rest = &tag[at..];
        if rest.is_empty() {
            return (found, at);
        }
        if rest.starts_with('>') {
            return (found, at + 1);
        }
        if rest.starts_with('/') {
            at += 1;
            continue;
        }
        let (attribute, length) = attribute(rest);
        found.push(attribute);
        at += length;
    }
}

/// Um atributo no começo de `rest` e quantos bytes ele ocupa.
fn attribute(rest: &str) -> ((String, String), usize) {
    let name_end = rest
        .find(|c: char| c.is_whitespace() || matches!(c, '=' | '>' | '/'))
        .unwrap_or(rest.len())
        .max(1);
    let name = rest[..name_end].to_ascii_lowercase();
    let after_name = name_end + whitespace(&rest[name_end..]);
    if !rest[after_name..].starts_with('=') {
        return ((name, String::new()), name_end);
    }
    let value_start = after_name + 1 + whitespace(&rest[after_name + 1..]);
    let (value, length) = value(&rest[value_start..]);
    ((name, decode(value).into_owned()), value_start + length)
}

/// O valor de um atributo, entre aspas ou não, e quantos bytes ele ocupa com as aspas.
fn value(rest: &str) -> (&str, usize) {
    if let Some(quote @ ('"' | '\'')) = rest.chars().next() {
        let inner = &rest[1..];
        inner
            .find(quote)
            .map_or((inner, rest.len()), |end| (&inner[..end], end + 2))
    } else {
        let end = rest
            .find(|c: char| c.is_whitespace() || c == '>')
            .unwrap_or(rest.len());
        (&rest[..end], end)
    }
}

fn whitespace(rest: &str) -> usize {
    rest.len() - rest.trim_start().len()
}

fn find_raw_close(haystack: &str, needle: &str) -> Option<usize> {
    haystack
        .as_bytes()
        .windows(needle.len())
        .enumerate()
        .find(|(at, window)| {
            window.eq_ignore_ascii_case(needle.as_bytes())
                && haystack
                    .as_bytes()
                    .get(at + needle.len())
                    .is_some_and(|byte| byte.is_ascii_whitespace() || matches!(byte, b'>' | b'/'))
        })
        .map(|(at, _)| at)
}

/// As entidades com nome que a decodificação conhece; as outras ficam como vieram.
const ENTITIES: [(&str, &str); 32] = [
    ("amp", "&"),
    ("lt", "<"),
    ("gt", ">"),
    ("quot", "\""),
    ("apos", "'"),
    ("nbsp", "\u{a0}"),
    ("copy", "©"),
    ("reg", "®"),
    ("trade", "™"),
    ("hellip", "…"),
    ("mdash", "—"),
    ("ndash", "–"),
    ("lsquo", "‘"),
    ("rsquo", "’"),
    ("ldquo", "“"),
    ("rdquo", "”"),
    ("laquo", "«"),
    ("raquo", "»"),
    ("middot", "·"),
    ("bull", "•"),
    ("times", "×"),
    ("divide", "÷"),
    ("deg", "°"),
    ("plusmn", "±"),
    ("para", "¶"),
    ("sect", "§"),
    ("euro", "€"),
    ("pound", "£"),
    ("yen", "¥"),
    ("cent", "¢"),
    ("larr", "←"),
    ("rarr", "→"),
];

/// O texto com as entidades decodificadas: as com nome de [`ENTITIES`] e as numéricas.
pub fn decode(text: &str) -> Cow<'_, str> {
    if !text.contains('&') {
        return Cow::Borrowed(text);
    }
    let mut decoded = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(amp) = rest.find('&') {
        decoded.push_str(&rest[..amp]);
        rest = &rest[amp..];
        if let Some((character, length)) = entity(rest) {
            decoded.push(character);
            rest = &rest[length..];
        } else {
            decoded.push('&');
            rest = &rest[1..];
        }
    }
    decoded.push_str(rest);
    Cow::Owned(decoded)
}

/// A entidade no começo de `text`, que começa com `&`, e quantos bytes ela ocupa com o `;`.
fn entity(text: &str) -> Option<(char, usize)> {
    let end = text[1..]
        .char_indices()
        .take(32)
        .find(|&(_, c)| c == ';')?
        .0
        + 1;
    let name = &text[1..end];
    let character = if let Some(number) = name.strip_prefix('#') {
        numeric(number)?
    } else {
        let (_, value) = ENTITIES.iter().find(|(known, _)| *known == name)?;
        value.chars().next()?
    };
    Some((character, end + 1))
}

/// O caractere de uma entidade numérica, decimal ou hexadecimal com `x`.
fn numeric(number: &str) -> Option<char> {
    let code = match number.strip_prefix(['x', 'X']) {
        Some(hex) => u32::from_str_radix(hex, 16).ok()?,
        None => number.parse().ok()?,
    };
    char::from_u32(code)
}

#[cfg(test)]
#[path = "html_tests.rs"]
mod tests;
