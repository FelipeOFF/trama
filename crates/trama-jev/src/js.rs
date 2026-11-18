//! A semântica de JavaScript que o algoritmo da lib observa: strings medidas e cortadas em
//! unidades UTF-16, o `\s` e o `trim` do JS, a conversão de número em texto e o `JSON.stringify`.
//!
//! Uma `String` do Rust não guarda metade de par substituto: quando um corte divide um par, a
//! metade que sobra vira U+FFFD. Só [`truncate_units`](crate::truncate_units) devolve a metade
//! exata, em unidades UTF-16.

use std::fmt::Write as _;

use serde_json::Value;

/// Um número inteiro como o `number` do JS: exato até 2^53, bem acima de qualquer índice ou
/// tamanho de transcript.
#[allow(
    clippy::cast_precision_loss,
    reason = "Índices e tamanhos ficam muito abaixo de 2^53, onde a conversão é exata."
)]
pub const fn num(n: usize) -> f64 {
    n as f64
}

/// O inteiro não negativo de um `f64` já truncado e limitado a `[0, max]`.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "O valor chega truncado e limitado a [0, max], com max abaixo de 2^53."
)]
const fn index(x: f64) -> usize {
    x as usize
}

/// O índice de lista que um `number` nomeia: só inteiros não negativos (`-0` conta como 0).
pub fn array_index(x: f64) -> Option<usize> {
    (x >= 0.0 && x.fract() == 0.0 && x < 9_007_199_254_740_992.0).then(|| index(x))
}

/// `Math.ceil` de uma soma de tokens, sempre finita e não negativa.
pub const fn ceil(x: f64) -> usize {
    index(x.ceil().max(0.0))
}

/// `String.prototype.length`: unidades UTF-16.
pub fn len(text: &str) -> usize {
    text.chars().map(char::len_utf16).sum()
}

/// Uma posição de `String.prototype.slice` já resolvida em `[0, len]`: `NaN` vira 0, a parte
/// fracionária cai e o valor negativo conta do fim.
pub fn slice_index(position: f64, len: usize) -> usize {
    if position.is_nan() {
        return 0;
    }
    let position = position.trunc();
    let len = num(len);
    let absolute = if position < 0.0 {
        (len + position).max(0.0)
    } else {
        position.min(len)
    };
    index(absolute)
}

/// As unidades `[start, end)` de `text`; a metade de um par cortado vira U+FFFD.
pub fn units_range(text: &str, start: usize, end: usize) -> String {
    let mut out = String::new();
    if start >= end {
        return out;
    }
    let mut at = 0;
    for c in text.chars() {
        let next = at + c.len_utf16();
        if next > start {
            if at >= end {
                break;
            }
            out.push(if at >= start && next <= end {
                c
            } else {
                '\u{FFFD}'
            });
        }
        at = next;
    }
    out
}

/// `text.slice(0, end)`.
pub fn head(text: &str, end: f64) -> String {
    units_range(text, 0, slice_index(end, len(text)))
}

/// `text.slice(-count)`, para `count` positivo.
pub fn tail(text: &str, count: usize) -> String {
    let len = len(text);
    units_range(text, len.saturating_sub(count), len)
}

/// O `\s` do JS, que também é o conjunto que o `trim` remove.
pub const fn is_space(c: char) -> bool {
    matches!(
        c,
        '\u{9}'..='\u{D}'
            | ' '
            | '\u{A0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200A}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202F}'
            | '\u{205F}'
            | '\u{3000}'
            | '\u{FEFF}'
    )
}

/// `text.trim().length === 0`.
pub fn is_blank(text: &str) -> bool {
    text.chars().all(is_space)
}

/// `text.replace(/\s+/g, ' ')`.
pub fn collapse_spaces(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_space = false;
    for c in text.chars() {
        if is_space(c) {
            if !in_space {
                out.push(' ');
            }
            in_space = true;
        } else {
            out.push(c);
            in_space = false;
        }
    }
    out
}

/// `Number.prototype.toString()`: os dígitos mais curtos que voltam ao mesmo valor, em notação
/// fixa entre 1e-7 e 1e21 e exponencial fora disso.
pub fn number(x: f64) -> String {
    if x.is_nan() {
        return "NaN".to_owned();
    }
    if x == 0.0 {
        return "0".to_owned();
    }
    if x.is_infinite() {
        return if x > 0.0 { "Infinity" } else { "-Infinity" }.to_owned();
    }
    if x < 0.0 {
        return format!("-{}", number(-x));
    }
    // `{:e}` do Rust já escreve os dígitos mais curtos que voltam ao valor.
    let scientific = format!("{x:e}");
    let (mantissa, exponent) = scientific.split_once('e').unwrap_or((&scientific, "0"));
    let digits = mantissa.replace('.', "");
    let point = exponent.parse::<i64>().unwrap_or(0) + 1;
    let count = i64::try_from(digits.len()).unwrap_or(i64::MAX);
    positioned(&digits, count, point)
}

/// Os dígitos `digits` (`count` deles) com a vírgula decimal depois de `point` dígitos.
fn positioned(digits: &str, count: i64, point: i64) -> String {
    let split = usize::try_from(point).unwrap_or(0);
    if count <= point && point <= 21 {
        format!("{digits}{}", "0".repeat(split - digits.len()))
    } else if 0 < point && point <= 21 {
        format!("{}.{}", &digits[..split], &digits[split..])
    } else if -6 < point && point <= 0 {
        let zeros = usize::try_from(-point).unwrap_or(0);
        format!("0.{}{digits}", "0".repeat(zeros))
    } else {
        let exponent = point - 1;
        let sign = if exponent < 0 { '-' } else { '+' };
        let (first, rest) = digits.split_at(1);
        let fraction = if rest.is_empty() {
            String::new()
        } else {
            format!(".{rest}")
        };
        format!("{first}{fraction}e{sign}{}", exponent.abs())
    }
}

/// `JSON.stringify` de um valor JSON, com os números escritos como o JS os escreve.
pub fn stringify(value: &Value) -> String {
    let mut out = String::new();
    write_value(&mut out, value);
    out
}

fn write_value(out: &mut String, value: &Value) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(flag) => out.push_str(if *flag { "true" } else { "false" }),
        Value::Number(n) => out.push_str(&n.as_f64().map_or_else(|| n.to_string(), number)),
        Value::String(text) => quote_into(out, text),
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_value(out, item);
            }
            out.push(']');
        }
        Value::Object(map) => {
            out.push('{');
            for (i, (key, item)) in map.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                quote_into(out, key);
                out.push(':');
                write_value(out, item);
            }
            out.push('}');
        }
    }
}

/// Uma string entre aspas, com os escapes do `JSON.stringify`.
pub fn quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    quote_into(&mut out, text);
    out
}

fn quote_into(out: &mut String, text: &str) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{8}' => out.push_str("\\b"),
            '\u{C}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c < ' ' => {
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

#[cfg(test)]
#[path = "js_tests.rs"]
mod tests;
