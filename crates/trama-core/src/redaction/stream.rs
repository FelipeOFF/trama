//! O redator incremental (J17): o texto que chega aos pedaços, como o do stream de um provider,
//! sai redigido como sairia inteiro, sem que um segredo partido entre dois pedaços deixe escapar
//! um pedaço dele.
//!
//! O redator segura o fim do texto que ainda pode ser o começo de um trecho a redigir, até o
//! pedaço seguinte decidir. Ele segura no máximo o comprimento do maior valor literal, ou o
//! limite de cada padrão: [`TOKEN_HOLD`](super::TOKEN_HOLD) num token e
//! [`PEM_HOLD`](super::PEM_HOLD) num bloco de chave privada, que fica preso até a linha `END`. O
//! fim do stream solta o resto, redigido; o fim de um stream cancelado ou que falhou troca também
//! o começo de um valor ou de um trecho de padrão que ficou preso pelo marcador dele, para o
//! parcial não guardar um prefixo do segredo.

use std::sync::Arc;

use regex_automata::hybrid::dfa::Cache;

use super::{Found, Snapshot, selected, write};

/// O redator de um texto que chega aos pedaços. Ele usa os valores e as regras do conjunto no
/// instante em que foi criado.
pub struct Stream {
    snapshot: Arc<Snapshot>,
    /// O que chegou e ainda não saiu.
    held: String,
    /// O último caractere que saiu, para as asserções dos padrões, como o `\b`, verem o que vinha
    /// antes do que ficou preso.
    before: Option<char>,
    /// O cache da DFA de cada padrão que vale, na ordem de conferência.
    caches: Vec<Option<Cache>>,
}

impl std::fmt::Debug for Stream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // O que está preso pode ser o começo de um segredo: só o tamanho aparece.
        f.debug_struct("Stream")
            .field("held", &self.held.len())
            .finish_non_exhaustive()
    }
}

impl Stream {
    pub(super) fn new(snapshot: Snapshot) -> Self {
        let caches = snapshot.rules.active().map(|_| None).collect();
        Self {
            snapshot: Arc::new(snapshot),
            held: String::new(),
            before: None,
            caches,
        }
    }

    /// Quantos bytes o redator segura agora.
    pub const fn held(&self) -> usize {
        self.held.len()
    }

    /// Junta o pedaço ao que estava preso e devolve, redigido, o que já não pode ser o começo de
    /// um segredo.
    pub fn push(&mut self, piece: &str) -> String {
        self.held.push_str(piece);
        let snapshot = Arc::clone(&self.snapshot);
        let found = self.found(&snapshot);
        let cut = self.cut(&found);
        self.release(cut, &found)
    }

    /// O fim do stream: solta o que estava preso, redigido.
    pub fn finish(&mut self) -> String {
        let snapshot = Arc::clone(&self.snapshot);
        let found = self.found(&snapshot);
        self.release(self.held.len(), &found)
    }

    /// O fim de um stream cancelado ou que falhou: solta o que estava preso, redigido, com o
    /// começo de um valor ou de um trecho de padrão que ficou no fim trocado pelo marcador dele.
    pub fn abort(&mut self) -> String {
        let snapshot = Arc::clone(&self.snapshot);
        let found = self.found(&snapshot);
        let held = std::mem::take(&mut self.held);
        let start = (0..held.len())
            .filter(|at| held.is_char_boundary(*at))
            .filter(|at| !covered(&found, *at) && !found.iter().any(|(start, ..)| start == at))
            .find_map(|at| {
                let before = held[..at].chars().next_back().or(self.before);
                self.started(&held[at..], before).map(|label| (at, label))
            });
        self.held = held;
        let Some((at, label)) = start else {
            return self.release(self.held.len(), &found);
        };
        let mut out = self.release(at, &found);
        out.push_str("[redacted:");
        out.push_str(&label);
        out.push(']');
        self.held.clear();
        out
    }

    /// Os trechos que a redação troca no que está preso, já sem sobreposição, com as posições no
    /// texto preso.
    fn found<'s>(&self, snapshot: &'s Snapshot) -> Vec<Found<'s>> {
        let mut text = String::with_capacity(self.held.len() + 4);
        text.extend(self.before);
        let context = text.len();
        text.push_str(&self.held);
        let found = snapshot
            .found(&text)
            .into_iter()
            .filter(|(start, ..)| *start >= context)
            .map(|(start, end, marker)| (start - context, end - context, marker))
            .collect();
        selected(found)
    }

    /// Onde o texto preso deixa de poder sair: o primeiro ponto, fora de um trecho já achado, que
    /// pode começar um segredo, dentro do limite de cada fonte.
    fn cut(&mut self, found: &[Found<'_>]) -> usize {
        let len = self.held.len();
        let longest = self.snapshot.longest();
        let reach = self
            .snapshot
            .rules
            .active()
            .map(super::Pattern::hold)
            .chain(std::iter::once(longest))
            .max()
            .unwrap_or(0);
        let held = std::mem::take(&mut self.held);
        let cut = (len.saturating_sub(reach)..len)
            .filter(|at| held.is_char_boundary(*at))
            .filter(|at| !covered(found, *at))
            .find(|at| {
                let before = held[..*at].chars().next_back().or(self.before);
                self.may_start(&held[*at..], before)
            })
            .unwrap_or(len);
        self.held = held;
        cut
    }

    /// Se o texto pode ser o começo de um valor ou de um trecho de padrão, dentro do limite de cada
    /// um.
    fn may_start(&mut self, rest: &str, before: Option<char>) -> bool {
        self.started(rest, before).is_some()
    }

    /// O rótulo do marcador do valor ou do padrão que o texto pode começar, dentro do limite de
    /// cada um: o nome do valor ou o tipo do padrão.
    fn started(&mut self, rest: &str, before: Option<char>) -> Option<String> {
        if let Some(name) = self.prefix_of(rest) {
            return Some(name);
        }
        let caches = &mut self.caches;
        self.snapshot
            .rules
            .active()
            .zip(caches.iter_mut())
            .find_map(|(pattern, cache)| {
                (rest.len() <= pattern.hold() && pattern.may_start(rest, before, cache))
                    .then(|| pattern.kind().to_owned())
            })
    }

    /// O nome de um valor que começa com o texto e é mais longo que ele.
    fn prefix_of(&self, rest: &str) -> Option<String> {
        self.snapshot
            .values
            .iter()
            .find(|(value, _)| value.len() > rest.len() && value.starts_with(rest))
            .map(|(_, name)| name.clone())
    }

    /// Solta, redigido, o texto preso até `cut`, e segura o resto.
    fn release(&mut self, cut: usize, found: &[Found<'_>]) -> String {
        let spans: Vec<Found<'_>> = found
            .iter()
            .copied()
            .filter(|(_, end, _)| *end <= cut)
            .collect();
        let out = write(&self.held[..cut], &spans).0.into_owned();
        if let Some(last) = self.held[..cut].chars().next_back() {
            self.before = Some(last);
        }
        self.held.drain(..cut);
        out
    }
}

/// Se a posição fica dentro de um trecho achado que começa antes dela: um trecho que começa ali
/// perderia para ele.
fn covered(found: &[Found<'_>], at: usize) -> bool {
    found.iter().any(|(start, end, _)| *start < at && at < *end)
}

/// O redator de bytes que chegam aos pedaços, como a saída de um terminal.
///
/// O texto em UTF-8 passa pelo [`Stream`], um caractere partido entre dois pedaços espera o resto,
/// e os bytes que não são texto passam como vieram, fechando o texto antes deles.
#[derive(Debug)]
pub struct ByteStream {
    stream: Stream,
    /// O começo de um caractere que ainda não chegou inteiro.
    partial: Vec<u8>,
}

impl ByteStream {
    pub(super) const fn new(stream: Stream) -> Self {
        Self {
            stream,
            partial: Vec::new(),
        }
    }

    /// Junta os bytes ao que estava preso e devolve, redigido, o que já pode sair.
    pub fn push(&mut self, bytes: &[u8]) -> Vec<u8> {
        let mut data = std::mem::take(&mut self.partial);
        data.extend_from_slice(bytes);
        let whole = data.len() - incomplete_tail(&data);
        self.partial = data.split_off(whole);
        let mut out = Vec::with_capacity(data.len());
        for chunk in data.utf8_chunks() {
            out.extend(self.stream.push(chunk.valid()).into_bytes());
            if !chunk.invalid().is_empty() {
                out.extend(self.stream.finish().into_bytes());
                out.extend_from_slice(chunk.invalid());
            }
        }
        out
    }

    /// O fim: solta o que estava preso, redigido, e o caractere incompleto como veio.
    pub fn finish(&mut self) -> Vec<u8> {
        let mut out = self.stream.finish().into_bytes();
        out.append(&mut self.partial);
        out
    }

    /// O fim de uma saída cancelada ou que falhou: como [`Stream::abort`], com o caractere
    /// incompleto como veio.
    pub fn abort(&mut self) -> Vec<u8> {
        let mut out = self.stream.abort().into_bytes();
        out.append(&mut self.partial);
        out
    }
}

/// Quantos bytes do fim são o começo de um caractere de UTF-8 que ainda não chegou inteiro.
fn incomplete_tail(data: &[u8]) -> usize {
    for back in 1..=data.len().min(3) {
        let byte = data[data.len() - back];
        if byte & 0b1100_0000 == 0b1000_0000 {
            continue;
        }
        let width = match byte {
            0xC0..=0xDF => 2,
            0xE0..=0xEF => 3,
            0xF0..=0xF7 => 4,
            _ => return 0,
        };
        return if back < width { back } else { 0 };
    }
    0
}
