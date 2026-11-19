//! As teclas que a pessoa aperta num terminal sem modo canônico: os bytes lidos viram teclas.

/// O byte do Esc, que também abre as sequências de controle, como as das setas.
const ESCAPE: u8 = 0x1b;

/// Uma tecla.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Enter,
    Backspace,
    /// O Esc sozinho. As sequências que começam com ele, como as setas, não viram tecla.
    Escape,
    /// Ctrl-D, ou o fim da entrada.
    End,
    /// Ctrl-C.
    Interrupt,
}

/// Junta os bytes lidos do terminal em teclas, guardando um caractere UTF-8 que chegou pela
/// metade para a próxima leitura.
#[derive(Debug, Default)]
pub struct Decoder {
    partial: Vec<u8>,
    escape: Option<Sequence>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sequence {
    Start,
    Csi,
    Ss3,
}

impl Decoder {
    /// As teclas de um pedaço lido de uma vez. Uma sequência de controle pode atravessar leituras;
    /// o Esc sozinho só vira tecla quando a entrada fica ociosa.
    pub fn keys(&mut self, chunk: &[u8]) -> Vec<Key> {
        let mut keys = Vec::new();
        for &byte in chunk {
            if let Some(sequence) = self.escape.take() {
                self.escape = match (sequence, byte) {
                    (Sequence::Start, b'[') => Some(Sequence::Csi),
                    (Sequence::Start, b'O') => Some(Sequence::Ss3),
                    (Sequence::Csi, byte) if !(0x40..=0x7e).contains(&byte) => Some(Sequence::Csi),
                    _ => None,
                };
                continue;
            }
            if byte == ESCAPE {
                self.escape = Some(Sequence::Start);
                continue;
            }
            keys.extend(self.key(byte));
        }
        keys
    }

    /// Sem outro byte no intervalo de leitura, o Esc pendente é a tecla sozinha.
    pub fn idle(&mut self) -> Option<Key> {
        (self.escape.take() == Some(Sequence::Start)).then_some(Key::Escape)
    }

    fn key(&mut self, byte: u8) -> Option<Key> {
        match byte {
            b'\r' | b'\n' => Some(Key::Enter),
            0x7f | 0x08 => Some(Key::Backspace),
            0x04 => Some(Key::End),
            0x03 => Some(Key::Interrupt),
            byte if byte < 0x20 => None,
            byte => self.text(byte).map(Key::Char),
        }
    }

    /// O caractere que o byte completa, se completa um.
    fn text(&mut self, byte: u8) -> Option<char> {
        self.partial.push(byte);
        match std::str::from_utf8(&self.partial) {
            Ok(text) => {
                let character = text.chars().next();
                self.partial.clear();
                character
            }
            Err(error) if error.error_len().is_some() => {
                self.partial.clear();
                None
            }
            Err(_) => None,
        }
    }
}

#[cfg(test)]
#[path = "keys_tests.rs"]
mod tests;
