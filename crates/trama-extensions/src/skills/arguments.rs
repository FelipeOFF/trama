//! Os argumentos de uma skill invocada por `/nome args` (I11 do grill do M4b), trocados no corpo
//! como no Claude Code.
//!
//! - `$ARGUMENTS` vira os argumentos inteiros, como a pessoa os escreveu;
//! - `$ARGUMENTS[N]` e `$N` viram o argumento N, contado do zero, com as aspas do shell agrupando
//!   palavras; sem argumento nessa posição, o marcador fica como está;
//! - `$nome`, para cada nome de `arguments`, vira o argumento da posição do nome, ou nada.
//!
//! Um valor de argumento entra como texto e não é trocado de novo. Uma barra antes do `$` de um
//! marcador, como em `\$1.00`, deixa o marcador como texto, sem a barra. Quando nenhum marcador
//! recebe argumento, os argumentos vão no fim do corpo, depois de `ARGUMENTS:`.

/// O corpo com os argumentos `args` no lugar dos marcadores, para os nomes de `arguments`.
pub fn substitute(body: &str, args: &str, names: &[String]) -> String {
    let words = split(args);
    let mut substitution = Substitution {
        args,
        words: &words,
        names,
        text: String::with_capacity(body.len()),
        received: false,
    };
    let mut rest = body;
    while let Some(at) = rest.find(['$', '\\']) {
        substitution.text.push_str(&rest[..at]);
        rest = substitution.marker(&rest[at..]);
    }
    substitution.text.push_str(rest);
    if !substitution.received && !args.is_empty() {
        substitution.text.push_str("\n\nARGUMENTS: ");
        substitution.text.push_str(args);
    }
    substitution.text
}

/// Um marcador no corpo, depois do `$`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Marker {
    /// `$ARGUMENTS`.
    All,
    /// `$ARGUMENTS[N]` ou `$N`, com o índice quando ele cabe num `usize`.
    Indexed(Option<usize>),
    /// O `$nome` do argumento desta posição.
    Named(usize),
}

/// A troca em andamento: o texto até aqui e se algum marcador já recebeu argumento.
struct Substitution<'a> {
    args: &'a str,
    words: &'a [String],
    names: &'a [String],
    text: String,
    received: bool,
}

impl Substitution<'_> {
    /// Troca o marcador do começo de `rest`, que começa por `$` ou `\`, e devolve o que vem
    /// depois dele.
    fn marker<'r>(&mut self, rest: &'r str) -> &'r str {
        if let Some(escaped) = rest.strip_prefix("\\$")
            && let Some((_, len)) = marker(escaped, self.names)
        {
            self.text.push('$');
            self.text.push_str(&escaped[..len]);
            return &escaped[len..];
        }
        let (first, after) = rest.split_at(1);
        let Some((marker, len)) = (first == "$").then(|| marker(after, self.names)).flatten()
        else {
            self.text.push_str(first);
            return after;
        };
        let value = match marker {
            Marker::All => Some(self.args),
            Marker::Indexed(index) => index
                .and_then(|index| self.words.get(index))
                .map(String::as_str),
            Marker::Named(index) => Some(self.words.get(index).map_or("", String::as_str)),
        };
        match value {
            Some(value) => {
                self.text.push_str(value);
                self.received = true;
            }
            None => self.text.push_str(&rest[..=len]),
        }
        &after[len..]
    }
}

/// O marcador do começo de `after`, o texto logo depois de um `$`, com o tamanho dele.
fn marker(after: &str, names: &[String]) -> Option<(Marker, usize)> {
    let named = names
        .iter()
        .enumerate()
        .filter(|(_, name)| !name.is_empty() && after.starts_with(name.as_str()))
        .filter(|(_, name)| !after[name.len()..].starts_with(|c: char| c == '[' || is_word(c)))
        .max_by_key(|(_, name)| name.len());
    if let Some((index, name)) = named {
        return Some((Marker::Named(index), name.len()));
    }
    if let Some(arguments) = after.strip_prefix("ARGUMENTS") {
        let indexed = arguments
            .strip_prefix('[')
            .and_then(|inside| inside.split_once(']'))
            .filter(|(digits, _)| !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()));
        return Some(match indexed {
            Some((digits, _)) => (
                Marker::Indexed(digits.parse().ok()),
                "ARGUMENTS[]".len() + digits.len(),
            ),
            None => (Marker::All, "ARGUMENTS".len()),
        });
    }
    let digits = after.len() - after.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let followed = after[digits..].starts_with(is_word);
    (digits > 0 && !followed).then(|| (Marker::Indexed(after[..digits].parse().ok()), digits))
}

/// Se o caractere continua uma palavra, como no `\w` do JavaScript.
const fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// Os argumentos em palavras, com as aspas e a barra do shell: aspas simples guardam o texto como
/// está, aspas duplas aceitam `\"`, `\\`, `\$` e `` \` ``, e uma barra fora das aspas guarda o
/// caractere seguinte. Com uma aspa sem par, as palavras são só os trechos entre espaços.
pub fn split(args: &str) -> Vec<String> {
    words(args).unwrap_or_else(|| args.split_whitespace().map(str::to_owned).collect())
}

fn words(args: &str) -> Option<Vec<String>> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut chars = args.chars();
    while let Some(c) = chars.next() {
        if c.is_whitespace() {
            words.extend(word.take());
            continue;
        }
        let word = word.get_or_insert_with(String::new);
        match c {
            '\'' | '"' => quoted(&mut chars, c, word)?,
            '\\' => word.extend(chars.next()),
            c => word.push(c),
        }
    }
    words.extend(word);
    Some(words)
}

/// O trecho entre aspas até a aspa que fecha, ou `None` sem ela.
fn quoted(chars: &mut std::str::Chars<'_>, quote: char, word: &mut String) -> Option<()> {
    loop {
        match chars.next()? {
            c if c == quote => return Some(()),
            '\\' if quote == '"' => match chars.next()? {
                c @ ('"' | '\\' | '$' | '`') => word.push(c),
                c => {
                    word.push('\\');
                    word.push(c);
                }
            },
            c => word.push(c),
        }
    }
}

#[cfg(test)]
#[path = "arguments_tests.rs"]
mod tests;
