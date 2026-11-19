//! Os caminhos JSON Pointer (RFC 6901) da tool `trama_settings`: ler, trocar e tirar um valor das
//! settings de um arquivo.

use std::fmt;

use serde_json::{Map, Value};

/// Um JSON Pointer, separado nos nomes do caminho: `""` é a raiz, e `/sandbox/enabled` é a chave
/// `enabled` dentro de `sandbox`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pointer {
    names: Vec<String>,
}

impl Pointer {
    /// O ponteiro do texto, com `~1` lido como `/` e `~0` como `~`.
    pub fn parse(text: &str) -> Result<Self, String> {
        if text.is_empty() {
            return Ok(Self { names: Vec::new() });
        }
        let Some(rest) = text.strip_prefix('/') else {
            return Err(format!(
                "`{text}` is not a JSON Pointer: it must be empty or start with `/`."
            ));
        };
        let names = rest
            .split('/')
            .map(unescape)
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| {
                format!("`{text}` is not a JSON Pointer: `~` must be followed by `0` or `1`.")
            })?;
        Ok(Self { names })
    }

    /// Os nomes do caminho, da raiz para dentro.
    pub fn names(&self) -> &[String] {
        &self.names
    }

    pub const fn is_root(&self) -> bool {
        self.names.is_empty()
    }

    /// O valor no caminho, dentro de objetos e listas; a raiz não é um valor.
    pub fn get<'a>(&self, values: &'a Map<String, Value>) -> Option<&'a Value> {
        let (first, rest) = self.names.split_first()?;
        rest.iter()
            .try_fold(values.get(first)?, |value, name| match value {
                Value::Object(members) => members.get(name),
                Value::Array(items) => index(name, items.len()).and_then(|index| items.get(index)),
                _ => None,
            })
    }

    /// Põe `value` no caminho, no lugar do que havia, criando os objetos que faltam no meio dele.
    /// Um `null` no meio do caminho vira objeto. Numa lista, o caminho aponta um item que existe,
    /// ou acrescenta um com o índice do tamanho dela ou com `-`.
    pub fn set(&self, values: &mut Map<String, Value>, value: Value) -> Result<(), String> {
        if self.is_root() {
            return Err("`set` cannot replace the whole settings file; name a key.".to_owned());
        }
        let mut root = Value::Object(std::mem::take(values));
        let placed = self.place(&mut root, 0, value);
        if let Value::Object(members) = root {
            *values = members;
        }
        placed
    }

    fn place(&self, target: &mut Value, depth: usize, value: Value) -> Result<(), String> {
        let name = &self.names[depth];
        let last = depth + 1 == self.names.len();
        if target.is_null() {
            *target = Value::Object(Map::new());
        }
        let slot = match target {
            Value::Object(members) if last => {
                members.insert(name.clone(), value);
                return Ok(());
            }
            Value::Object(members) => members.entry(name.clone()).or_insert(Value::Null),
            Value::Array(items) => match index(name, items.len()) {
                Some(index) if last && index == items.len() => {
                    items.push(value);
                    return Ok(());
                }
                Some(index) if index < items.len() => &mut items[index],
                _ => return Err(self.missing_item(depth)),
            },
            _ => return Err(self.not_a_container(depth)),
        };
        if last {
            *slot = value;
            return Ok(());
        }
        self.place(slot, depth + 1, value)
    }

    /// Tira o valor do caminho e o devolve. O caminho precisa existir.
    pub fn unset(&self, values: &mut Map<String, Value>) -> Result<Value, String> {
        let Some((first, rest)) = self.names.split_first() else {
            return Err("`unset` cannot remove the whole settings file; name a key.".to_owned());
        };
        let removed = if rest.is_empty() {
            values.remove(first)
        } else {
            values
                .get_mut(first)
                .and_then(|value| self.remove(value, 1))
        };
        removed.ok_or_else(|| format!("`{self}` is not set in this settings file."))
    }

    fn remove(&self, target: &mut Value, depth: usize) -> Option<Value> {
        let name = &self.names[depth];
        let last = depth + 1 == self.names.len();
        match target {
            Value::Object(members) if last => members.remove(name),
            Value::Object(members) => self.remove(members.get_mut(name)?, depth + 1),
            Value::Array(items) => {
                let index = index(name, items.len()).filter(|index| *index < items.len())?;
                if last {
                    Some(items.remove(index))
                } else {
                    self.remove(&mut items[index], depth + 1)
                }
            }
            _ => None,
        }
    }

    /// O caminho até o nome `depth`, sem ele.
    fn prefix(&self, depth: usize) -> Self {
        Self {
            names: self.names[..depth].to_vec(),
        }
    }

    fn not_a_container(&self, depth: usize) -> String {
        format!(
            "`{self}` goes through `{}`, which is neither an object nor a list.",
            self.prefix(depth)
        )
    }

    fn missing_item(&self, depth: usize) -> String {
        format!(
            "`{self}` names an item that the list `{}` does not have; to append, use its length \
             or `-` as the index.",
            self.prefix(depth)
        )
    }
}

impl From<Vec<String>> for Pointer {
    fn from(names: Vec<String>) -> Self {
        Self { names }
    }
}

impl fmt::Display for Pointer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for name in &self.names {
            write!(f, "/{}", name.replace('~', "~0").replace('/', "~1"))?;
        }
        Ok(())
    }
}

/// O nome com os escapes do JSON Pointer desfeitos, ou `None` com um `~` sem `0` nem `1`.
fn unescape(name: &str) -> Option<String> {
    let mut text = String::with_capacity(name.len());
    let mut chars = name.chars();
    while let Some(char) = chars.next() {
        if char != '~' {
            text.push(char);
            continue;
        }
        match chars.next() {
            Some('0') => text.push('~'),
            Some('1') => text.push('/'),
            _ => return None,
        }
    }
    Some(text)
}

/// O índice de uma lista com `len` itens: um número sem zero à esquerda, ou `-`, o fim dela.
fn index(name: &str, len: usize) -> Option<usize> {
    if name == "-" {
        return Some(len);
    }
    let canonical = name == "0" || !name.starts_with('0');
    if !canonical || !name.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    name.parse().ok()
}

#[cfg(test)]
#[path = "pointer_tests.rs"]
mod tests;
