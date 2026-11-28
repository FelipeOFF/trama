//! O redator incremental (J17): o texto que chega aos pedaços, como o do stream de um provider,
//! sai redigido como sairia inteiro, sem que um segredo partido entre dois pedaços deixe escapar
//! um pedaço dele.
//!
//! O redator segura o fim do texto que ainda pode ser o começo de um trecho a redigir, até o
//! pedaço seguinte decidir. Ele segura no máximo o comprimento do maior valor literal, ou o
//! limite de cada padrão: [`TOKEN_HOLD`](super::TOKEN_HOLD) num token e
//! [`PEM_HOLD`](super::PEM_HOLD) num bloco de chave privada, que fica preso até a linha `END`. Um
//! bloco que passa do teto não sai cru: sai como o marcador, e o resto dele é descartado até a
//! linha `END` (J53). O fim do stream solta o resto, redigido, com um bloco ainda aberto trocado
//! pelo marcador; o fim de um stream cancelado ou que falhou troca também o começo de um valor ou
//! de um trecho de padrão que ficou preso pelo marcador dele, para o parcial não guardar um
//! prefixo do segredo.

use std::sync::Arc;

use regex::Regex;
use regex_automata::hybrid::dfa::Cache;

use super::{Found, Redactions, Snapshot, selected, write};

/// O redator de um texto que chega aos pedaços.
///
/// It keeps its initial rules and incorporates checkout values learned as the turn runs.
pub struct Stream {
    snapshot: Arc<Snapshot>,
    scope: Option<Redactions>,
    /// O que chegou e ainda não saiu.
    held: String,
    /// O último caractere que saiu, para as asserções dos padrões, como o `\b`, verem o que vinha
    /// antes do que ficou preso.
    before: Option<char>,
    /// O cache da DFA de cada padrão que vale, na ordem de conferência.
    caches: Vec<Option<Cache>>,
    /// O bloco que passou do teto e já saiu como o marcador: o texto que chega é descartado até a
    /// linha que o fecha.
    discarding: Option<Discarding>,
}

/// O resto de um bloco que passou do teto, descartado até a linha que o fecha.
struct Discarding {
    closing: Regex,
    /// O fim do que chegou, onde a linha que fecha o bloco pode ter começado.
    tail: String,
}

/// Quanto do fim do texto descartado fica, para achar a linha que fecha o bloco partida entre dois
/// pedaços.
const CLOSING_WINDOW: usize = 1024;

/// O maior começo de uma linha que abre um bloco, que o redator segura antes de ela chegar
/// inteira.
const OPENING_LINE: usize = 256;

impl std::fmt::Debug for Stream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // O que está preso pode ser o começo de um segredo: só o tamanho aparece.
        f.debug_struct("Stream")
            .field("held", &self.held.len())
            .finish_non_exhaustive()
    }
}

impl Stream {
    pub(super) fn new(snapshot: Snapshot, scope: Option<Redactions>) -> Self {
        let caches = snapshot.rules.active().map(|_| None).collect();
        Self {
            snapshot: Arc::new(snapshot),
            scope,
            held: String::new(),
            before: None,
            caches,
            discarding: None,
        }
    }

    fn current_snapshot(&mut self) -> Arc<Snapshot> {
        if let Some(updated) = self
            .scope
            .as_ref()
            .and_then(|scope| scope.updated_checkout(&self.snapshot))
        {
            self.snapshot = Arc::new(updated);
        }
        Arc::clone(&self.snapshot)
    }

    /// Quantos bytes o redator segura agora.
    pub const fn held(&self) -> usize {
        self.held.len()
    }

    /// Junta o pedaço ao que estava preso e devolve, redigido, o que já não pode ser o começo de
    /// um segredo.
    pub fn push(&mut self, piece: &str) -> String {
        let Some(piece) = self.discarded(piece) else {
            return String::new();
        };
        self.held.push_str(&piece);
        let snapshot = self.current_snapshot();
        let found = self.found(&snapshot);
        if let Some(out) = self.past_ceiling(&found) {
            return out;
        }
        let cut = self.cut(&found);
        self.release(cut, &found)
    }

    /// O fim do stream: solta o que estava preso, redigido, com um bloco ainda aberto trocado pelo
    /// marcador dele.
    pub fn finish(&mut self) -> String {
        if self.discarding.take().is_some() {
            return String::new();
        }
        let snapshot = self.current_snapshot();
        let found = self.found(&snapshot);
        match self.open_block(&found, 0..self.held.len()) {
            Some((at, label)) => self.marked(at, &label, &found),
            None => self.release(self.held.len(), &found),
        }
    }

    /// O pedaço que segue depois do resto descartado de um bloco que passou do teto: nada enquanto
    /// a linha que o fecha não chega, e o que vem depois dela quando chega.
    fn discarded(&mut self, piece: &str) -> Option<String> {
        let Some(discarding) = self.discarding.as_mut() else {
            return Some(piece.to_owned());
        };
        discarding.tail.push_str(piece);
        if let Some(end) = discarding
            .closing
            .find(&discarding.tail)
            .map(|found| found.end())
        {
            let after = discarding.tail[end..].to_owned();
            self.discarding = None;
            self.before = Some('-');
            return Some(after);
        }
        let mut keep = discarding.tail.len().saturating_sub(CLOSING_WINDOW);
        while !discarding.tail.is_char_boundary(keep) {
            keep += 1;
        }
        discarding.tail.drain(..keep);
        None
    }

    /// Com o texto preso maior que o teto, um bloco aberto antes do trecho que ainda pode ficar
    /// preso sai como o marcador dele, e o resto passa a ser descartado até a linha que o fecha.
    fn past_ceiling(&mut self, found: &[Found<'_>]) -> Option<String> {
        let len = self.held.len();
        let reach = self.reach();
        if len <= reach {
            return None;
        }
        let (at, label) = self.open_block(found, 0..len - reach)?;
        let closing = self
            .snapshot
            .rules
            .active()
            .find(|pattern| pattern.kind() == label)
            .and_then(|pattern| pattern.closing().cloned())?;
        let out = self.marked(at, &label, found);
        self.discarding = Some(Discarding {
            closing,
            tail: String::new(),
        });
        Some(out)
    }

    /// Solta, redigido, o texto preso até `at`, seguido do marcador com o rótulo, e descarta o
    /// resto.
    fn marked(&mut self, at: usize, label: &str, found: &[Found<'_>]) -> String {
        let mut out = self.release(at, found);
        out.push_str("[redacted:");
        out.push_str(label);
        out.push(']');
        self.held.clear();
        out
    }

    /// O primeiro bloco aberto que começa em `range` no texto preso, fora de um trecho já achado:
    /// com a linha que o abre inteira, a posição e o tipo do padrão de bloco que ele ainda pode
    /// virar, sem o teto.
    fn open_block(
        &mut self,
        found: &[Found<'_>],
        range: std::ops::Range<usize>,
    ) -> Option<(usize, String)> {
        let held = std::mem::take(&mut self.held);
        let mut start = range.start.min(held.len());
        while !held.is_char_boundary(start) {
            start += 1;
        }
        let mut block: Option<(usize, String)> = None;
        let before_held = self.before;
        let caches = &mut self.caches;
        for (pattern, cache) in self.snapshot.rules.active().zip(caches.iter_mut()) {
            let Some(opening) = pattern.opening() else {
                continue;
            };
            let candidate = opening
                .find_iter(&held[start..])
                .map(|line| start + line.start())
                .take_while(|at| *at < range.end)
                .filter(|at| !covered(found, *at) && !found.iter().any(|(start, ..)| start == at))
                .find(|at| {
                    let before = held[..*at].chars().next_back().or(before_held);
                    pattern.may_start(&held[*at..], before, cache)
                });
            if let Some(at) = candidate
                && block.as_ref().is_none_or(|(first, _)| at < *first)
            {
                block = Some((at, pattern.kind().to_owned()));
            }
        }
        self.held = held;
        block
    }

    /// O maior trecho que o redator segura sem a linha inteira que abre um bloco: o maior valor
    /// com nome, o limite de um padrão que não é de bloco ou o começo da linha de um bloco.
    fn near_reach(&self) -> usize {
        self.snapshot
            .rules
            .active()
            .map(|pattern| {
                if pattern.closing().is_some() {
                    OPENING_LINE
                } else {
                    pattern.hold()
                }
            })
            .chain(std::iter::once(self.snapshot.longest()))
            .max()
            .unwrap_or(0)
    }

    /// O maior trecho que o redator segura: o maior valor com nome ou o limite de um padrão.
    fn reach(&self) -> usize {
        self.snapshot
            .rules
            .active()
            .map(super::Pattern::hold)
            .chain(std::iter::once(self.snapshot.longest()))
            .max()
            .unwrap_or(0)
    }

    /// O fim de um stream cancelado ou que falhou: solta o que estava preso, redigido, com o
    /// começo de um valor ou de um trecho de padrão que ficou no fim trocado pelo marcador dele.
    pub fn abort(&mut self) -> String {
        if self.discarding.take().is_some() {
            return String::new();
        }
        let snapshot = self.current_snapshot();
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
        self.marked(at, &label, &found)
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
        // Um bloco com a linha que o abre inteira é achado pela linha; o resto, que só pode ser o
        // começo de um valor, de um token ou da linha de um bloco, fica perto do fim.
        let block = self
            .open_block(found, len.saturating_sub(self.reach())..len)
            .map(|(at, _)| at);
        let near = self.near_reach();
        let held = std::mem::take(&mut self.held);
        let cut = (len.saturating_sub(near)..len)
            .filter(|at| held.is_char_boundary(*at))
            .filter(|at| !covered(found, *at))
            .find(|at| {
                let before = held[..*at].chars().next_back().or(self.before);
                self.may_start(&held[*at..], before)
            })
            .unwrap_or(len);
        self.held = held;
        block.map_or(cut, |block| block.min(cut))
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
