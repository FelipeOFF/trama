//! A pontuação de um caminho para uma consulta, por programação dinâmica sobre as letras.

use std::cmp::Reverse;

/// O que cada letra da consulta vale no caminho.
const MATCH: i32 = 16;
/// O custo da primeira posição de um buraco entre duas letras e de cada uma das seguintes.
const GAP_START: i32 = -3;
const GAP_EXTENSION: i32 = -1;
/// A letra no começo do caminho ou de um componente, depois da `/`.
const BOUNDARY_COMPONENT: i32 = 9;
/// A letra depois de outro separador, como `_`, `-` e `.`.
const BOUNDARY_WORD: i32 = 8;
/// A maiúscula do camelCase e o primeiro dígito depois de uma letra.
const BOUNDARY_CAMEL: i32 = 7;
/// A letra logo depois da anterior da consulta, fora de uma fronteira.
const CONSECUTIVE: i32 = 4;
/// A fronteira da primeira letra da consulta vale em dobro.
const FIRST_MULTIPLIER: i32 = 2;

/// Um valor abaixo de qualquer pontuação, que ainda soma sem estourar.
const NONE: i32 = i32::MIN / 2;

/// Um caminho que casa com a consulta e a pontuação dele: quanto maior, melhor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Match {
    pub path: String,
    pub score: i32,
}

/// Quanto `candidate` casa com `query`, sem diferença entre maiúsculas e minúsculas, ou `None`
/// quando as letras da consulta não estão em ordem nele. Uma consulta vazia casa com tudo, com 0.
pub fn score(query: &str, candidate: &str) -> Option<i32> {
    let query: Vec<char> = query.chars().map(fold).collect();
    if query.is_empty() {
        return Some(0);
    }
    let original: Vec<char> = candidate.chars().collect();
    let text: Vec<char> = original.iter().copied().map(fold).collect();
    if !in_order(&query, &text) {
        return None;
    }
    let bonuses: Vec<i32> = (0..text.len()).map(|at| bonus(&original, at)).collect();
    // `matched[j]`: a melhor pontuação com a letra atual da consulta em `j`. `gap[j]`: com ela
    // antes de `j` e um buraco até `j`, inclusive.
    let mut matched = vec![NONE; text.len()];
    let mut gap = vec![NONE; text.len()];
    for (position, &letter) in query.iter().enumerate() {
        let mut row = vec![NONE; text.len()];
        let mut row_gap = vec![NONE; text.len()];
        for at in 0..text.len() {
            if at > 0 {
                row_gap[at] = (row[at - 1] + GAP_START).max(row_gap[at - 1] + GAP_EXTENSION);
            }
            if text[at] != letter {
                continue;
            }
            row[at] = if position == 0 {
                MATCH + bonuses[at] * FIRST_MULTIPLIER
            } else if at == 0 {
                NONE
            } else {
                let consecutive = matched[at - 1] + bonuses[at].max(CONSECUTIVE);
                let after_gap = gap[at - 1] + bonuses[at];
                MATCH + consecutive.max(after_gap)
            };
        }
        matched = row;
        gap = row_gap;
    }
    matched.into_iter().max().filter(|best| *best > NONE / 2)
}

/// Os caminhos que casam com `query`, do melhor para o pior; no empate, o mais curto e, depois,
/// a ordem do texto.
pub fn rank<'a>(query: &str, candidates: impl IntoIterator<Item = &'a str>) -> Vec<Match> {
    let mut found: Vec<Match> = candidates
        .into_iter()
        .filter_map(|path| {
            score(query, path).map(|score| Match {
                path: path.to_owned(),
                score,
            })
        })
        .collect();
    found.sort_by(|a, b| {
        (Reverse(a.score), a.path.chars().count(), &a.path).cmp(&(
            Reverse(b.score),
            b.path.chars().count(),
            &b.path,
        ))
    });
    found
}

/// A letra em minúscula, para comparar sem diferença de caixa.
fn fold(letter: char) -> char {
    letter.to_lowercase().next().unwrap_or(letter)
}

/// Se as letras de `query` aparecem em ordem em `text`.
fn in_order(query: &[char], text: &[char]) -> bool {
    let mut letters = text.iter();
    query
        .iter()
        .all(|wanted| letters.any(|letter| letter == wanted))
}

/// O quanto vale uma letra da consulta na posição `at` do caminho, pela fronteira em que ela fica.
fn bonus(text: &[char], at: usize) -> i32 {
    let Some(&before) = at.checked_sub(1).and_then(|previous| text.get(previous)) else {
        return BOUNDARY_COMPONENT;
    };
    let current = text[at];
    if before == '/' || before == '\\' {
        BOUNDARY_COMPONENT
    } else if !before.is_alphanumeric() {
        BOUNDARY_WORD
    } else if camel(before, current) {
        BOUNDARY_CAMEL
    } else {
        0
    }
}

/// Se a letra `current` começa uma palavra do camelCase depois de `before`: uma maiúscula depois
/// de uma minúscula, ou um dígito depois de uma letra.
fn camel(before: char, current: char) -> bool {
    let upper = before.is_lowercase() && current.is_uppercase();
    let digit = !before.is_numeric() && current.is_numeric();
    upper || digit
}
