//! A listagem das skills para o modelo (I10, I53): o bloco `<available_skills>`, com o nome, a
//! descrição e a origem de cada skill que o modelo pode invocar, dentro de um orçamento em
//! caracteres. Quando a listagem passa do orçamento, as descrições saem uma a uma, das skills
//! menos invocadas primeiro, e os nomes ficam todos, como no Claude Code.

use std::collections::HashMap;

use super::Skill;

/// O maior tamanho da descrição de uma skill na listagem, em caracteres, com o `when_to_use`,
/// como no Claude Code.
pub const MAX_DESCRIPTION_CHARS: usize = 1536;

const OPEN: &str = "<available_skills>\n";
const CLOSE: &str = "</available_skills>";

/// O bloco das skills que o modelo pode invocar, na ordem do catálogo, ou `None` sem nenhuma.
pub fn listing(
    skills: &[Skill],
    budget: usize,
    invocations: &HashMap<String, u64>,
) -> Option<String> {
    let listed: Vec<&Skill> = skills
        .iter()
        .filter(|skill| skill.model_invocable)
        .collect();
    if listed.is_empty() {
        return None;
    }
    let full: Vec<String> = listed.iter().map(|skill| entry(skill, true)).collect();
    let bare: Vec<String> = listed.iter().map(|skill| entry(skill, false)).collect();
    let mut size = OPEN.len() + CLOSE.len() + full.iter().map(|text| chars(text)).sum::<usize>();
    let mut described = vec![true; listed.len()];
    let mut order: Vec<usize> = (0..listed.len()).collect();
    order.sort_by_key(|&index| invocations.get(&listed[index].name).copied().unwrap_or(0));
    for index in order {
        if size <= budget {
            break;
        }
        described[index] = false;
        size -= chars(&full[index]) - chars(&bare[index]);
    }
    let entries = described
        .iter()
        .zip(full.into_iter().zip(bare))
        .map(|(described, (full, bare))| if *described { full } else { bare });
    Some(format!("{OPEN}{}{CLOSE}", entries.collect::<String>()))
}

/// A entrada de uma skill, com a descrição ou sem ela.
fn entry(skill: &Skill, described: bool) -> String {
    let description = if described {
        format!("<description>{}</description>\n", escape(&summary(skill)))
    } else {
        String::new()
    };
    format!(
        "<skill>\n<name>{}</name>\n{description}<source>{}</source>\n</skill>\n",
        escape(&skill.name),
        skill.source.as_str()
    )
}

/// A descrição com o `when_to_use`, numa linha, cortada no tamanho da listagem.
pub fn summary(skill: &Skill) -> String {
    let joined = match &skill.when_to_use {
        Some(when) => format!("{} {when}", skill.description),
        None => skill.description.clone(),
    };
    let line = joined.split_whitespace().collect::<Vec<_>>().join(" ");
    if chars(&line) <= MAX_DESCRIPTION_CHARS {
        return line;
    }
    let mut cut: String = line.chars().take(MAX_DESCRIPTION_CHARS - 1).collect();
    cut.push('…');
    cut
}

fn chars(text: &str) -> usize {
    text.chars().count()
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
#[path = "listing_tests.rs"]
mod tests;
