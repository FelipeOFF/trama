//! Quando a thread é compactada (H18): o gatilho em tokens, pela janela do modelo, e o limite do
//! tamanho do request.

use trama_llm::Model;

/// O tamanho do request a partir do qual a thread é compactada, seja qual for a estimativa de
/// tokens.
pub const REQUEST_LIMIT_BYTES: usize = 4 * 1024 * 1024;

/// O gatilho mais baixo, quando a janela comporta.
const FLOOR: u64 = 50_000;

/// Quanto da janela o gatilho deixa livre, quando o piso permite.
const HEADROOM: u64 = 10_000;

/// O arredondamento do gatilho.
const STEP: u64 = 10_000;

/// A janela útil do modelo: a janela de contexto, menos o limite de saída quando o modelo conta a
/// resposta na janela e o limite cabe nela. Sem a janela no catálogo, não há janela útil.
pub fn usable_window(model: &Model) -> Option<u64> {
    let window = model.context_window?;
    let output = model.max_output_tokens.map_or(0, u64::from);
    Some(if model.output_in_window && output > 0 && output < window {
        window - output
    } else {
        window
    })
}

/// O gatilho da compactação em tokens de entrada: cerca de 75% da janela útil, arredondado para
/// 10 mil, com piso de min(janela útil, 50 mil) e teto na janela útil menos 10 mil, quando o
/// teto fica acima do piso.
pub fn compact_at(model: &Model) -> Option<u64> {
    let usable = usable_window(model)?;
    let rounded = (usable * 3 / 4 + STEP / 2) / STEP * STEP;
    let floor = usable.min(FLOOR);
    let ceiling = usable.saturating_sub(HEADROOM).max(floor);
    Some(rounded.clamp(floor, ceiling))
}

#[cfg(test)]
#[path = "trigger_tests.rs"]
mod tests;
