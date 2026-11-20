//! O cercado de crases em volta do texto de um servidor MCP, como na referência (I33): o texto do
//! servidor fica separado do resto do resultado e não consegue fechar o bloco.

/// O texto cercado por uma sequência de crases maior que a maior que ele tem, com no mínimo três.
pub fn fenced(text: &str) -> String {
    fenced_as("", text)
}

/// Como [`fenced`], com a linguagem do bloco, como `json`, depois das crases que o abrem.
pub fn fenced_as(info: &str, text: &str) -> String {
    let fence = "`".repeat(longest_run(text).max(2) + 1);
    let mut block = String::with_capacity(text.len() + info.len() + 2 * fence.len() + 2);
    block.push_str(&fence);
    block.push_str(info);
    block.push('\n');
    block.push_str(text);
    if !text.is_empty() && !text.ends_with('\n') {
        block.push('\n');
    }
    block.push_str(&fence);
    block
}

fn longest_run(text: &str) -> usize {
    text.split(|character| character != '`')
        .map(str::len)
        .max()
        .unwrap_or(0)
}

#[cfg(test)]
#[path = "fence_tests.rs"]
mod tests;
