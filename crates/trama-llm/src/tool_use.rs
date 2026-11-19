//! As chamadas de tool de uma resposta, montadas a partir dos pedaços de input (F14).
//!
//! Serve a todo adapter cuja API manda o input de uma chamada em pedaços de texto JSON: cada
//! pedaço é juntado ao da mesma chamada e o acumulado sai fechado como JSON válido; no fim da
//! chamada, o texto inteiro é lido como JSON. A chamada de uma tool de input livre junta o texto
//! como chegou e sai com ele como input (H12).

use std::collections::HashMap;

use serde_json::{Map, Value};
use trama_core::FailureCategory;

use crate::stream::Step;
use crate::{Failure, StreamEvent};

/// As chamadas abertas de uma resposta, pelo índice do bloco.
#[derive(Debug, Default)]
pub struct ToolUses {
    open: HashMap<usize, Open>,
}

#[derive(Debug)]
struct Open {
    id: String,
    name: String,
    /// O input até aqui, como chegou.
    raw: String,
    /// Se o input é texto livre, e não JSON.
    text: bool,
}

impl ToolUses {
    /// Abre a chamada do bloco `index`.
    pub(crate) fn start(&mut self, index: usize, id: String, name: String) -> Step {
        self.open_call(index, id, name, false)
    }

    /// Abre a chamada de input livre do bloco `index`: o input é o texto, sem leitura de JSON.
    pub(crate) fn start_text(&mut self, index: usize, id: String, name: String) -> Step {
        self.open_call(index, id, name, true)
    }

    fn open_call(&mut self, index: usize, id: String, name: String, text: bool) -> Step {
        let open = Open {
            id: id.clone(),
            name: name.clone(),
            raw: String::new(),
            text,
        };
        self.open.insert(index, open);
        Step::Event(StreamEvent::ToolUseStart { index, id, name })
    }

    /// Junta um pedaço ao input da chamada e devolve o input acumulado, fechado como JSON, ou o
    /// texto até aqui, numa chamada de input livre.
    ///
    /// Nada sai para pedaço vazio, para índice sem chamada aberta ou quando nem fechado o
    /// acumulado é JSON.
    pub(crate) fn push(&mut self, index: usize, piece: &str) -> Option<Step> {
        if piece.is_empty() {
            return None;
        }
        let open = self.open.get_mut(&index)?;
        open.raw.push_str(piece);
        let input = if open.text {
            Value::String(open.raw.clone())
        } else {
            repair(&open.raw)?
        };
        Some(Step::Event(StreamEvent::ToolUseInput { index, input }))
    }

    /// Fecha a chamada do bloco `index` com o input final, ou falha `Internal` se ele não for
    /// JSON. `None` quando o bloco não é uma chamada aberta.
    pub(crate) fn finish(&mut self, index: usize) -> Option<Step> {
        let Open {
            id,
            name,
            raw,
            text,
        } = self.open.remove(&index)?;
        if text {
            return Some(Step::Event(StreamEvent::ToolUseDone {
                index,
                id,
                name,
                input: Value::String(raw),
            }));
        }
        let raw = raw.trim();
        // Uma tool sem parâmetros chega sem nenhum pedaço de input.
        let input = if raw.is_empty() {
            Ok(Value::Object(Map::new()))
        } else {
            serde_json::from_str(raw)
        };
        Some(match input {
            Ok(input) => Step::Event(StreamEvent::ToolUseDone {
                index,
                id,
                name,
                input,
            }),
            Err(error) => Step::Failed(Failure::new(
                FailureCategory::Internal,
                None,
                format!("o input da tool `{name}` ({id}) não é JSON válido: {error}"),
            )),
        })
    }

    /// Fecha todas as chamadas abertas, na ordem dos blocos, como [`ToolUses::finish`].
    pub(crate) fn finish_all(&mut self) -> Vec<Step> {
        let mut indices: Vec<usize> = self.open.keys().copied().collect();
        indices.sort_unstable();
        indices
            .into_iter()
            .filter_map(|index| self.finish(index))
            .collect()
    }
}

/// Lê um JSON cortado no meio, fechando o que ficou aberto. `None` quando nem assim ele é JSON.
pub fn repair(partial: &str) -> Option<Value> {
    serde_json::from_str(&close(partial)).ok()
}

/// O que vem a seguir dentro de um objeto ou array aberto.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Expect {
    /// Uma chave, depois de `{` ou `,`.
    Key,
    /// O `:` depois da chave.
    Colon,
    /// Um valor, depois de `:`, `[` ou `,`.
    Value,
    /// `,` ou o fecho, depois de um valor.
    Next,
}

#[derive(Debug)]
struct Frame {
    object: bool,
    expect: Expect,
}

/// O JSON cortado com o que falta para fechar.
///
/// Uma string aberta perde o escape que ainda não terminou e é fechada. Um literal pela metade
/// sai inteiro, e um número sai sem o sinal, ponto ou expoente que ficou pendurado. A chave sem
/// valor ganha `null`, a vírgula do fim sai, e os objetos e arrays abertos fecham.
fn close(partial: &str) -> String {
    let mut state = RepairState::default();
    for (at, c) in partial.char_indices() {
        state.read(at, c);
    }
    let RepairState {
        mut stack,
        string,
        scalar,
    } = state;

    let mut closed = partial.to_owned();
    if let Some(open) = string {
        closed.truncate(open.unfinished.unwrap_or(partial.len()));
        closed.push('"');
    } else if let Some(start) = scalar {
        let whole = whole_scalar(&partial[start..]);
        closed.truncate(start);
        if !whole.is_empty() {
            closed.push_str(whole);
            value_arrived(&mut stack);
        }
    }
    if let Some(top) = stack.last() {
        match (top.object, top.expect) {
            (_, Expect::Next) => {}
            (true, Expect::Colon) => closed.push_str(": null"),
            (true, Expect::Value) => closed.push_str("null"),
            // Depois de `{`, `[` ou de uma vírgula.
            _ => {
                if let Some(kept) = closed.trim_end().strip_suffix(',') {
                    closed.truncate(kept.len());
                }
            }
        }
    }
    for frame in stack.iter().rev() {
        closed.push(if frame.object { '}' } else { ']' });
    }
    closed
}

/// Marca que o objeto ou array aberto recebeu um valor.
const fn value_arrived(stack: &mut [Frame]) {
    if let Some(top) = stack.last_mut() {
        top.expect = Expect::Next;
    }
}

/// O literal inteiro de um começo de `true`, `false` ou `null`, ou o número sem o que ficou
/// pendurado no fim. Vazio quando nada do começo vale.
fn whole_scalar(start: &str) -> &str {
    for literal in ["true", "false", "null"] {
        if literal.starts_with(start) {
            return literal;
        }
    }
    start.trim_end_matches(['+', '-', '.', 'e', 'E'])
}

/// Uma string que ainda não fechou.
#[derive(Debug, Default)]
struct OpenString {
    /// Onde começa o que não pode ficar se a string fechar agora: um escape pela metade, ou um
    /// `\uD800`–`\uDBFF` esperando a outra metade do par.
    unfinished: Option<usize>,
    /// O escape em leitura, depois da `\`.
    escape: Option<Escape>,
}

#[derive(Debug, Clone, Copy)]
enum Escape {
    /// Logo depois da `\`.
    Started,
    /// Dentro de um `\u`, com os dígitos lidos e o valor até aqui.
    Unicode { digits: u8, value: u32 },
}

impl OpenString {
    /// Lê o caractere `c`, na posição `at`. Devolve `false` quando ele fecha a string.
    fn read(&mut self, at: usize, c: char) -> bool {
        match self.escape {
            Some(Escape::Started) => {
                if c == 'u' {
                    self.escape = Some(Escape::Unicode {
                        digits: 0,
                        value: 0,
                    });
                } else {
                    self.escape = None;
                    self.unfinished = None;
                }
                return true;
            }
            Some(Escape::Unicode { digits, value }) => {
                self.escape = None;
                if let Some(digit) = c.to_digit(16) {
                    let value = value * 16 + digit;
                    if digits < 3 {
                        self.escape = Some(Escape::Unicode {
                            digits: digits + 1,
                            value,
                        });
                    } else if !(0xD800..=0xDBFF).contains(&value) {
                        // O escape terminou. A primeira metade de um par, não: espera a segunda.
                        self.unfinished = None;
                    }
                    return true;
                }
                // Escape inválido: fica como está, e o JSON não fecha.
                self.unfinished = None;
            }
            None => {}
        }
        match c {
            '\\' => {
                self.escape = Some(Escape::Started);
                self.unfinished.get_or_insert(at);
                true
            }
            '"' => false,
            _ => {
                self.unfinished = None;
                true
            }
        }
    }
}

#[derive(Default)]
struct RepairState {
    stack: Vec<Frame>,
    string: Option<OpenString>,
    scalar: Option<usize>,
}

impl RepairState {
    fn read(&mut self, at: usize, c: char) {
        if let Some(open) = &mut self.string {
            if !open.read(at, c) {
                self.string = None;
            }
            return;
        }
        if self.scalar.is_some() {
            if c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.') {
                return;
            }
            self.scalar = None;
            value_arrived(&mut self.stack);
        }
        self.structural(at, c);
    }

    fn structural(&mut self, at: usize, c: char) {
        match c {
            '{' | '[' => {
                value_arrived(&mut self.stack);
                let object = c == '{';
                let expect = if object { Expect::Key } else { Expect::Value };
                self.stack.push(Frame { object, expect });
            }
            '}' | ']' => {
                self.stack.pop();
            }
            '"' | ':' | ',' => self.punctuation(c),
            ' ' | '\t' | '\n' | '\r' => {}
            _ => self.scalar = Some(at),
        }
    }

    fn punctuation(&mut self, c: char) {
        match c {
            '"' => {
                self.string = Some(OpenString::default());
                if let Some(top) = self.stack.last_mut() {
                    // Fechada no fim, a self.string já completa a chave ou o valor.
                    top.expect = match top.expect {
                        Expect::Key => Expect::Colon,
                        _ => Expect::Next,
                    };
                }
            }
            ':' => {
                if let Some(top) = self.stack.last_mut() {
                    top.expect = Expect::Value;
                }
            }
            ',' => {
                if let Some(top) = self.stack.last_mut() {
                    top.expect = if top.object {
                        Expect::Key
                    } else {
                        Expect::Value
                    };
                }
            }
            _ => {}
        }
    }
}
