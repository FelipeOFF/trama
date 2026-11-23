//! A volta de um marcador ao valor que ele esconde, nas tools de arquivo (J38).
//!
//! O modelo lê o arquivo redigido e edita com o que leu: um `[redacted:NOME]` no texto dele é o
//! valor que o arquivo tem ali. O i-ésimo marcador de um rótulo num texto do modelo vira o que a
//! i-ésima ocorrência desse marcador esconde na leitura redigida do arquivo; quando todas as
//! ocorrências escondem o mesmo, qualquer marcador do rótulo vira esse valor. Um marcador que o
//! arquivo já traz como texto, sem ser redigido, é uma ocorrência que esconde o próprio texto.
//!
//! Um trecho antigo não fica preso a essa ordem (J55): os marcadores de cada rótulo dele podem cair
//! em qualquer sequência de ocorrências seguidas, e cada [`Placement`] é uma dessas escolhas. A
//! tool fica com a única que faz o trecho casar uma vez. O texto novo segue as ocorrências que o
//! trecho antigo escolheu, na mesma ordem, e os marcadores que sobram seguem a ordem do arquivo.

use std::collections::BTreeMap;
use std::fmt;
use std::ops::Range;

use super::{REDACTED, Redacted};

/// O começo de todo marcador.
const OPENING: &str = "[redacted";

/// O máximo de posições que os marcadores de um trecho antigo podem ter, somadas as combinações
/// de todos os rótulos dele.
pub const MAX_PLACEMENTS: usize = 1024;

/// Os marcadores que a leitura redigida de um texto mostra, cada um com o que esconde, na ordem.
/// Fica só na memória.
#[derive(Clone, Default)]
pub struct Reading {
    occurrences: BTreeMap<String, Vec<String>>,
}

impl fmt::Debug for Reading {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // O que os marcadores escondem são os segredos: só os marcadores e as contagens aparecem.
        let counts: BTreeMap<&str, usize> = self
            .occurrences
            .iter()
            .map(|(marker, values)| (marker.as_str(), values.len()))
            .collect();
        f.debug_tuple("Reading").field(&counts).finish()
    }
}

impl Reading {
    /// A leitura de `original`, redigido como `redacted`.
    pub fn new(original: &str, redacted: &Redacted) -> Self {
        let hidden: BTreeMap<usize, (usize, &str)> = redacted
            .spans
            .iter()
            .map(|span| {
                let value = &original[span.original.clone()];
                (span.redacted.start, (span.redacted.end, value))
            })
            .collect();
        let mut occurrences: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (at, marker) in markers(&redacted.text) {
            let value = match hidden.get(&at.start) {
                Some(&(end, value)) if end == at.end => value,
                _ => marker,
            };
            occurrences
                .entry(marker.to_owned())
                .or_default()
                .push(value.to_owned());
        }
        Self { occurrences }
    }

    /// Um restaurador que numera os marcadores do zero, na ordem do arquivo.
    pub fn restorer(&self) -> Restorer<'_> {
        self.restorer_at(Placement::default())
    }

    /// Um restaurador que numera os marcadores do zero pela posição escolhida para um trecho
    /// antigo.
    pub const fn restorer_at(&self, placement: Placement) -> Restorer<'_> {
        Restorer {
            reading: self,
            placement,
            seen: BTreeMap::new(),
        }
    }

    /// Cada posição em que os marcadores dos textos de um trecho antigo podem cair: os de cada
    /// rótulo em ocorrências seguidas dele, em todas as combinações entre os rótulos. Um rótulo
    /// cujas ocorrências escondem todas o mesmo valor tem uma posição só.
    pub fn placements(&self, texts: &[&str]) -> Result<Vec<Placement>, Unplaced> {
        let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
        for (_, marker) in texts.iter().flat_map(|text| markers(text)) {
            *counts.entry(marker).or_default() += 1;
        }
        let mut placements = vec![Placement::default()];
        for (marker, count) in counts {
            let starts = self.starts(marker, count).ok_or_else(|| {
                Unplaced::Unmatched(Unmatched {
                    marker: marker.to_owned(),
                })
            })?;
            if placements.len().saturating_mul(starts.len()) > MAX_PLACEMENTS {
                return Err(Unplaced::TooMany);
            }
            placements = placements
                .iter()
                .flat_map(|placement| {
                    starts
                        .clone()
                        .map(|start| placement.with(marker, start, count))
                })
                .collect();
        }
        Ok(placements)
    }

    /// As ocorrências em que o primeiro de `count` marcadores seguidos pode cair.
    fn starts(&self, marker: &str, count: usize) -> Option<Range<usize>> {
        let values = self.occurrences.get(marker)?;
        let first = values.first()?;
        if values.iter().all(|value| value == first) {
            return Some(0..1);
        }
        (count <= values.len()).then(|| 0..values.len() - count + 1)
    }

    /// O que o marcador de número `index`, a partir de zero, esconde.
    fn value(&self, marker: &str, index: usize) -> Option<&str> {
        let values = self.occurrences.get(marker)?;
        if let Some(value) = values.get(index) {
            return Some(value);
        }
        let first = values.first()?;
        values
            .iter()
            .all(|value| value == first)
            .then_some(first.as_str())
    }
}

/// Onde os marcadores de um trecho antigo caem: para cada rótulo, a ocorrência do primeiro
/// marcador e quantos marcadores seguidos o trecho tem. A posição padrão é a ordem do arquivo.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Placement {
    starts: BTreeMap<String, (usize, usize)>,
}

impl Placement {
    fn with(&self, marker: &str, start: usize, count: usize) -> Self {
        let mut placement = self.clone();
        placement.starts.insert(marker.to_owned(), (start, count));
        placement
    }

    /// A ocorrência do marcador de número `nth`, a partir de zero: a escolhida para os que o
    /// trecho antigo tem, e a da ordem do arquivo para os que sobram.
    fn index(&self, marker: &str, nth: usize) -> usize {
        match self.starts.get(marker) {
            Some(&(start, count)) if nth < count => start + nth,
            _ => nth,
        }
    }
}

/// Por que os marcadores de um trecho antigo não têm posição.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unplaced {
    /// Um marcador sem correspondência na leitura.
    Unmatched(Unmatched),
    /// Mais posições que [`MAX_PLACEMENTS`].
    TooMany,
}

/// Troca os marcadores de um ou mais textos do modelo pelo que eles escondem, contando os
/// marcadores de cada rótulo desde o primeiro texto.
#[derive(Debug)]
pub struct Restorer<'r> {
    reading: &'r Reading,
    placement: Placement,
    seen: BTreeMap<String, usize>,
}

impl Restorer<'_> {
    /// O texto com cada marcador trocado pelo que esconde, ou o primeiro marcador sem
    /// correspondência.
    pub fn restore(&mut self, text: &str) -> Result<String, Unmatched> {
        let mut restored = String::with_capacity(text.len());
        let mut cursor = 0;
        for (at, marker) in markers(text) {
            let seen = self.seen.entry(marker.to_owned()).or_default();
            let index = self.placement.index(marker, *seen);
            let value = self.reading.value(marker, index).ok_or_else(|| Unmatched {
                marker: marker.to_owned(),
            })?;
            *seen += 1;
            restored.push_str(&text[cursor..at.start]);
            restored.push_str(value);
            cursor = at.end;
        }
        restored.push_str(&text[cursor..]);
        Ok(restored)
    }
}

/// Um marcador do texto do modelo que não corresponde a nenhuma ocorrência na leitura redigida.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unmatched {
    /// O marcador como está no texto, como `[redacted:NOME]`.
    pub marker: String,
}

impl Unmatched {
    /// O rótulo do marcador: o nome do valor ou o tipo do padrão; `None` em `[redacted]`.
    pub fn label(&self) -> Option<&str> {
        self.marker
            .strip_prefix("[redacted:")
            .and_then(|rest| rest.strip_suffix(']'))
    }
}

/// Se o texto tem algum marcador.
pub fn has_marker(text: &str) -> bool {
    markers(text).next().is_some()
}

/// Cada marcador do texto, com o trecho dele: `[redacted]` ou `[redacted:RÓTULO]`, com um rótulo
/// sem espaços e sem colchetes.
fn markers(text: &str) -> impl Iterator<Item = (Range<usize>, &str)> {
    text.match_indices(OPENING).filter_map(move |(start, _)| {
        let rest = &text[start + OPENING.len()..];
        let length = if rest.starts_with(']') {
            REDACTED.len()
        } else {
            let label = rest.strip_prefix(':')?;
            let end = label.find(|c: char| c == ']' || c == '[' || c.is_whitespace())?;
            if end == 0 || !label[end..].starts_with(']') {
                return None;
            }
            OPENING.len() + 1 + end + 1
        };
        let at = start..start + length;
        Some((at.clone(), &text[at]))
    })
}
