//! Porte em Rust do [fast-jev-compaction](https://github.com/tamaratran/fast-jev-compaction),
//! de tamaratran e colaboradores, sob a licença MIT (o texto está em
//! `LICENSE-fast-jev-compaction`, na raiz do crate). O porte segue o commit `e3f262a` da lib.
//!
//! A compactação não reescreve nada: tira da thread as tool calls e os resultados que o Jev, o
//! modelo da `TypeSafe`, diz que não importam mais, e o resto fica literal.
//!
//! 1. Cada `tool_use` é pareado com o seu `tool_result` pelo `tool_use_id`. As calls da primeira
//!    mensagem e das `preserve_recent_messages` mais novas são fixas.
//! 2. O estado mandado ao Jev é a conversa inteira, com cada resultado trocado por uma nota.
//! 3. O estado encolhe em estágios até caber em `max_state_tokens` ([`fit_state`]).
//! 4. Cada call não fixa recebe duas perguntas `noul`: se a call fica e se o resultado fica.
//! 5. As perguntas vão em lotes que cabem em `max_request_tokens`, com o estado inteiro em cada
//!    um, todos juntos.
//! 6. Pelo limiar: o resultado fica; ou a call fica com o resultado truncado; ou os dois saem.
//! 7. O transcript é remontado sem deixar resultado sem a sua call ([`apply_decisions`]).
//!
//! O crate não conhece o runtime: recebe as mensagens, um [`JevAsker`] e as opções, e devolve
//! o resultado ou um [`JevError`]. As strings seguem a lib, em unidades UTF-16, com uma
//! diferença: a metade de par substituto que um corte deixa vira U+FFFD.

mod client;
mod compact;
mod error;
mod js;
mod request;
mod state;
mod types;

pub use client::{
    HttpTransport, JevClient, JevClientOptions, Transport, TransportResponse, compact_messages,
};
pub use compact::{
    DEFAULT_OPTIONS, JevAsker, apply_decisions, batch_calls, compact, decide_call, message_chars,
    questions_for, reduction_ratio, resolve_options,
};
pub use error::JevError;
pub use request::{
    DEFAULT_MODEL, JevRequest, RequestParams, SYSTEM_ONE_URL, build_request, noul_answer,
    parse_response,
};
pub use state::{
    STATE_CONTEXT, collect_tool_calls, estimate_tokens, fit_state, goal_from_messages, is_pinned,
    truncate, truncate_units,
};
pub use types::{
    CallAction, CallAnswer, CallDecision, CompactOptions, CompactResult, CompactStats,
    CompactionState, DecisionReason, FittedState, HistoryCalls, HistoryEntry, HistoryToolCall,
    JevQuestion, JevQuestions, JevResponse, Message, ResolvedOptions, Role, StateStage, ToolCall,
    ToolResult, ToolUse, questions_value,
};
