//! O que a compactação da thread pede ao modelo (H18).

/// O pedido de resumo da compactação.
///
/// Pede o resumo da conversa, entre `<summary></summary>`, para continuar o trabalho numa janela
/// de contexto nova. Proíbe tools, porque o request da compactação leva as tools da thread e o
/// modelo às vezes chama uma no lugar do resumo.
pub const COMPACTION_PROMPT: &str = "Summarize the conversation so far inside <summary></summary> \
tags, so the work can continue in a new context window without redoing anything or asking again \
for what was already given. Keep, stated exactly: what was asked for, decided, ruled out or set \
as a constraint or preference. Keep what has been done and where things stand now, what is still \
open or comes next, and the problems that came up and how they were handled. Keep details that \
would be hard to recover, such as file paths, names, numbers, commands, errors and exact wording. \
Keep what the person said close to their own words; condense your own explanations to what they \
concluded or produced. Do not call any tools while writing this summary; respond with text only.";
