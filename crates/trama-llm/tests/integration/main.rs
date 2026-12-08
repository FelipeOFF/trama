//! Os testes de integração do `trama-llm` num binário só: um módulo por arquivo desta
//! pasta. Os módulos de apoio ficam em `tests/<nome>/` e entram uma vez, aqui.

// Os módulos de apoio falham na hora, como os testes que os usam.
#[allow(clippy::unwrap_used, clippy::expect_used)]
#[path = "../common/mod.rs"]
mod common;

mod anthropic;
mod anthropic_catalog;
mod anthropic_compaction;
mod anthropic_credentials;
mod anthropic_failures;
mod anthropic_real;
mod anthropic_retry;
mod anthropic_tools;
mod chat_completions;
mod chat_failures;
mod chatgpt;
mod chatgpt_login;
mod copilot;
mod copilot_login;
mod copilot_thinking;
mod credentials;
mod custom;
mod custom_presets;
mod estimate;
mod gemini;
mod gemini_catalog;
mod gemini_credentials;
mod gemini_failures;
mod gemini_real;
mod grok;
mod grok_api_key;
mod grok_login;
mod images;
mod keychain_real;
mod openai;
mod openai_catalog;
mod openai_compaction;
mod openai_credentials;
mod openai_custom_tools;
mod openai_failures;
mod openai_real;
mod openai_reasoning;
mod openai_retry;
mod openai_stop;
mod openai_tools;
mod openai_websocket;
mod opencode;
mod opencode_real;
mod openrouter;
mod openrouter_cache;
mod openrouter_real;
mod pricing;
mod prompt_cache;
mod prompt_cache_key;
mod resumed_retry;
mod subscription_real;
mod usage_attempts;
