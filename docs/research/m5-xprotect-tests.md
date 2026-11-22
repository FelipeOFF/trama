# Testes do runtime, do CLI e do ACP: antes e depois do #102

No macOS, a primeira execução de um arquivo executável novo espera a varredura do XProtect: de 0,2 a 0,5 s por arquivo, e mais sob carga, contra uns 10 ms numa segunda execução, num symlink para um arquivo já varrido ou num `bash <arquivo>`. A varredura vale por arquivo, não por conteúdo: três arquivos novos com o mesmo texto pagaram cada um a sua. Os testes do `trama-runtime`, do `trama-cli` e do `trama-acp` gravavam e executavam scripts novos a cada teste. O ticket #102 tira essa espera dos testes sem mudar o que eles verificam.

## Método

- **Lugar.** Worktree `~/Projects/trama-wt/feat/secret_vault`, com o `~/Projects/trama-wt/.cargo/config.toml` de sempre (sem cache incremental, `debug = "line-tables-only"`, `sccache`). Rust 1.90.0, `cargo-nextest` 0.9.128. Nenhuma outra frente compilava, mas a máquina tinha outras sessões abertas: o load de 1 minuto ficou entre 5,6 e 12 em todas as medições.
- **Antes.** Commit `94d362e` da `main`.
- **Execução.** Um `cargo nextest run -p trama-runtime -p trama-cli -p trama-acp --no-run` compila tudo antes; depois cada crate roda sozinho, em sequência, com `cargo nextest run -p <crate> --no-fail-fast --status-level pass`. Os testes ignorados não rodam.
- **Tempo.** "Parede" é o tempo da linha `Summary` do nextest, só a execução dos testes, sem o build. "Soma" é a soma das durações de cada teste nas linhas `PASS`, o tempo de teste que o nextest distribui entre os núcleos.
- **Depois, frio e quente.** As cópias conhecidas dos scripts (abaixo) ficam em `target/debug/known-executables/`. O "depois frio" roda com essa pasta apagada, e cada script conhecido paga a varredura uma vez; o "depois quente" é a execução seguinte, o caso de todo dia.

## Resultado

| Crate | Testes | Parede antes | Parede depois, frio | Parede depois, quente | Soma antes | Soma depois, frio | Soma depois, quente |
|---|---:|---:|---:|---:|---:|---:|---:|
| `trama-runtime` | 778 | 63,3 s | 21,1 s | 20,5 s | 490,6 s | 128,1 s | 125,1 s |
| `trama-cli` | 199 (3 ignorados) | 12,3 s | 7,8 s | 8,1 s | 77,4 s | 38,9 s | 40,1 s |
| `trama-acp` | 180 (23 ignorados) | 6,6 s | 4,0 s | 2,9 s | 45,7 s | 31,6 s | 17,9 s |

Load de 1 minuto, início → fim:

| Crate | Antes | Depois, frio | Depois, quente |
|---|---|---|---|
| `trama-runtime` | 5,59 → 9,94 | 9,61 → 10,12 | 8,46 → 9,27 |
| `trama-cli` | 9,94 → 10,20 | 10,12 → 9,06 | 9,27 → 8,77 |
| `trama-acp` | 10,20 → 9,56 | 9,06 → 8,44 | 8,77 → 8,79 |

Os testes são os mesmos: o `cargo nextest list --workspace` dá as mesmas 2.202 linhas antes e depois, e com `--run-ignored all` as mesmas 2.247 (45 ignorados). As três execuções aprovaram todos os testes que rodaram.

## O que mudou

O módulo de apoio `crates/trama-acp/tests/common/xprotect.rs`, incluído pelo caminho nos testes do CLI e do runtime, tem as duas saídas:

- **O teste escolhe o comando** (o `command` de um hook nas settings): `xprotect::bash(path)` dá `bash '<script>'`, e o bash lê o script em vez de executá-lo, como no `Bench` do `trama-hooks` (#101). Os testes que conferem o comando que o Trama mostra ou grava (o aviso do hook, a linha do `trama run`, o transcript) conferem o mesmo comando configurado, agora `bash '<script>'`. Os scripts desses hooks deixam de ser executáveis: um hook que ainda executasse o arquivo falharia.
- **O Trama monta o comando e acha o executável pelo caminho** (o agente ACP do `TRAMA_CLAUDE_ACP_EXECUTABLE`, o `op` do `PATH`, o Node.js e o npm do instalador, o login shell, o programa de um hook na forma exec): `xprotect::known_executable(path, texto)` grava o texto uma vez num arquivo de `target/<perfil>/known-executables/`, com o nome tirado do conteúdo e só de leitura, e faz de `path` um symlink para ele. O Trama executa o mesmo caminho de antes; só a primeira execução da suíte varre o arquivo. O script se acha pelo `$0`, que é o caminho do symlink, e por isso os textos que gravavam o caminho do teste passaram a usar `$(dirname "$0")`:
  - o lançador do agente falso (`tests/common/agent.rs` do runtime e do CLI, `tests/common/mod.rs` do CLI e o `FakeAgent::known_launcher` do ACP) passa ao `trama-acp-fake-agent` a pasta do symlink, onde ficam os roteiros;
  - o npm falso grava `npm.args` e `npm.env` ao lado de si e copia o lançador de `npm.launcher`; o Node.js falso lê o script pelo `sh`, como o Node.js lê o JavaScript, em vez de executar o `index.js` que o npm acabou de criar;
  - o shell falso de `environment.rs` grava `args` ao lado de si;
  - o programa do teste da forma exec, em `hooks.rs`, grava `exec.txt` ao lado de si.

Nenhum código de produção mudou.

## O que ficou de fora

- **Pacotes de release.** Os testes de `install.rs` que instalam um `.zip` ou `.tar.gz` executam o `claude-agent-acp` que o próprio Trama extraiu, um arquivo novo por instalação. Como a varredura vale por arquivo, um pacote com o mesmo texto não ajuda, e um symlink no pacote mudaria o que o instalador recebe. Eles somam cerca de 10 s dos 17,9 s do ACP.
- **Testes lentos por outro motivo.** Os mais lentos que sobraram esperam prazos que eles mesmos verificam: o `settings_reload` (10 s), os retries de rede do `retry_tools` (6,6 s), o timeout de uma chamada MCP (6,7 s), o `ctrl-c` do `interrupt` (5,3 s). Os testes de `auth` do CLI levam cerca de 2 s cada também depois; eles não executam nenhum arquivo novo.
- **`mcp_servers.rs` do ACP e os spikes.** O `server` de `mcp_servers.rs` vai para o `PATH` do agente falso, que não o executa. Os spikes (`tests/spike/`) só rodam nos testes ignorados.
- **Binários compilados.** O `trama-acp-fake-agent`, o `trama-mcp-fake-server` e o `trama` também pagam a varredura na primeira execução depois de cada build, uma vez por binário.

## Os 20 testes mais lentos

Antes e depois quente, em segundos, pela duração do nextest.

### `trama-runtime`

| # | Teste | Antes | Depois |
|---:|---|---:|---:|
| 1 | `settings_reload::a_settings_file_that_turns_invalid_keeps_its_last_valid_version_and_warns_once` | 10,11 s | 10,12 s |
| 2 | `retry_tools::repeated_stream_failures_after_tools_exhaust_the_network_retry_budget` | 6,68 s | 6,65 s |
| 3 | `claude_agent_children::children_close_with_the_saved_parent_outcome_after_cancel_send_now_or_recovery` | 6,26 s | 0,19 s |
| 4 | `mcp::a_call_without_response_nor_progress_times_out_and_progress_keeps_it_alive` | 6,22 s | 6,68 s |
| 5 | `config_instruction_hooks::a_config_change_hook_that_blocks_keeps_the_last_valid_version_with_a_warning` | 5,71 s | 4,20 s |
| 6 | `hooks::ask_and_defer_deny_with_the_note_that_trama_does_not_ask` | 5,33 s | 0,13 s |
| 7 | `settings_reload::a_settings_file_that_can_no_longer_be_read_keeps_its_last_valid_version` | 5,15 s | 5,11 s |
| 8 | `config_instruction_hooks::a_change_barred_in_a_thread_stays_barred_in_the_next_process_until_a_hook_lets_it_pass` | 4,67 s | 0,50 s |
| 9 | `compact_model_hooks::after_a_native_compaction_pre_and_post_compact_fire_together_and_nothing_blocks_it` | 4,34 s | 0,14 s |
| 10 | `claude_agent_lifecycle::cancelling_a_pending_resume_finishes_without_sending_another_prompt` | 4,22 s | 0,27 s |
| 11 | `claude_agent_overlay::a_server_managed_cache_or_a_profile_also_drops_the_lock` | 4,20 s | 0,18 s |
| 12 | `claude_agent_requests::an_old_request_cannot_answer_or_dismiss_a_new_request_with_the_same_id` | 4,14 s | 0,16 s |
| 13 | `mcp_prompts::the_expansion_hook_sees_the_mcp_prompt_adds_context_and_can_refuse_it` | 4,12 s | 0,14 s |
| 14 | `claude_agent_lease::the_lease_is_held_and_renewed_during_session_opening_and_streaming` | 3,95 s | 0,21 s |
| 15 | `config_instruction_hooks::a_config_change_hook_bars_a_claude_code_change_and_the_rounds_keep_its_last_version` | 3,48 s | 0,30 s |
| 16 | `hooks::the_context_of_an_async_hook_reaches_the_model_in_the_next_request` | 3,45 s | 0,68 s |
| 17 | `prompt_hooks::a_prompt_to_an_idle_thread_runs_the_hook_and_a_refusal_records_nothing` | 3,41 s | 0,14 s |
| 18 | `hooks::the_strongest_refusal_wins_and_every_hook_runs_to_the_end` | 3,26 s | 0,40 s |
| 19 | `hooks::updated_input_of_write_comes_back_as_the_file_edit_file_creates` | 3,26 s | 0,08 s |
| 20 | `hooks::updated_input_of_read_comes_back_from_file_path_to_the_trama_path` | 3,25 s | 0,09 s |

Os 20 mais lentos depois:

| # | Teste | Depois |
|---:|---|---:|
| 1 | `settings_reload::a_settings_file_that_turns_invalid_keeps_its_last_valid_version_and_warns_once` | 10,12 s |
| 2 | `mcp::a_call_without_response_nor_progress_times_out_and_progress_keeps_it_alive` | 6,68 s |
| 3 | `retry_tools::repeated_stream_failures_after_tools_exhaust_the_network_retry_budget` | 6,65 s |
| 4 | `settings_reload::a_settings_file_that_can_no_longer_be_read_keeps_its_last_valid_version` | 5,11 s |
| 5 | `config_instruction_hooks::a_config_change_hook_that_blocks_keeps_the_last_valid_version_with_a_warning` | 4,20 s |
| 6 | `terminal::timeout_ms_kills_the_command_and_keeps_what_it_showed` | 3,07 s |
| 7 | `retry_tools::a_successful_tool_round_gives_the_next_round_its_own_retry_budget` | 2,99 s |
| 8 | `mcp::a_server_that_dies_reconnects_for_the_next_call` | 1,50 s |
| 9 | `terminal::the_maximum_timeout_setting_caps_every_command` | 1,27 s |
| 10 | `compaction::the_summary_request_fits_after_json_escaping_the_conversation` | 0,97 s |
| 11 | `compaction::a_request_over_4_mib_gets_a_summary_even_without_the_window_of_the_model` | 0,96 s |
| 12 | `compaction::a_request_over_4_mib_asks_the_native_compaction_at_the_lowest_trigger` | 0,74 s |
| 13 | `default_model::the_default_comes_from_the_first_provider_with_a_credential` | 0,70 s |
| 14 | `hooks::the_context_of_an_async_hook_reaches_the_model_in_the_next_request` | 0,68 s |
| 15 | `claude_agent::another_connection_sees_the_partial_reply_updated_in_place_before_the_turn_ends` | 0,63 s |
| 16 | `hooks::a_failing_or_slow_hook_lets_the_tool_run_and_leaves_a_notice` | 0,61 s |
| 17 | `acp_agents_overlay::a_gemini_turn_gets_the_session_end_hooks_of_the_trama_and_a_notice_for_the_others` | 0,59 s |
| 18 | `acp_agents_overlay::another_agent_gets_every_server_of_the_trama_with_the_plugin_ones_and_the_secrets` | 0,58 s |
| 19 | `acp_agents_overlay::the_antigravity_runs_per_session_and_gets_the_stdio_and_http_servers_it_does_not_load` | 0,58 s |
| 20 | `mcp::a_long_text_is_retained_in_pages_of_read_tool_output` | 0,58 s |

### `trama-cli`

| # | Teste | Antes | Depois |
|---:|---|---:|---:|
| 1 | `interrupt::the_second_ctrl_c_exits_at_once_and_leaves_the_turn_reserved` | 5,27 s | 5,32 s |
| 2 | `auth::a_claude_agent_login_that_fails_in_the_terminal_exits_with_one` | 2,40 s | 2,09 s |
| 3 | `claude_agent_requests::a_withdrawn_request_does_not_hide_a_new_request_with_the_same_id` | 2,21 s | 0,17 s |
| 4 | `claude_agent_requests::an_agent_failure_while_asking_restores_the_terminal` | 2,20 s | 0,16 s |
| 5 | `auth::a_key_typed_into_login_is_stored_and_used_by_the_next_run` | 2,19 s | 2,12 s |
| 6 | `auth::a_custom_login_appears_in_status_until_it_is_removed` | 2,19 s | 2,10 s |
| 7 | `claude_agent_requests::a_url_elicitation_shows_the_link_and_waits_for_the_confirmation` | 2,17 s | 0,13 s |
| 8 | `auth::logout_removes_the_stored_key_and_warns_about_the_variable_that_still_counts` | 2,17 s | 2,08 s |
| 9 | `claude_agent_requests::a_request_the_agent_withdraws_stops_being_asked_and_the_turn_ends` | 2,16 s | 0,19 s |
| 10 | `claude_agent_requests::in_a_terminal_the_permission_shows_the_options_and_sends_the_choice` | 2,13 s | 0,14 s |
| 11 | `claude_agent_requests::with_json_a_terminal_does_not_ask_and_the_requests_go_cancelled` | 2,13 s | 0,13 s |
| 12 | `claude_agent_requests::a_form_is_asked_field_by_field_and_sent_with_the_typed_values` | 2,11 s | 0,14 s |
| 13 | `claude_agent_requests::escape_and_ctrl_d_answer_the_requests_cancelled` | 2,11 s | 0,17 s |
| 14 | `auth::in_a_terminal_the_key_is_typed_without_echo` | 2,10 s | 2,05 s |
| 15 | `declared_agent::trama_run_answers_in_a_declared_agent_that_speaks_v1` | 2,10 s | 0,14 s |
| 16 | `claude_agent_requests::ctrl_c_while_asking_gives_up_the_request_and_restores_the_terminal` | 2,09 s | 0,11 s |
| 17 | `auth::a_key_stored_while_the_variable_is_set_warns_that_the_variable_comes_first` | 2,06 s | 2,02 s |
| 18 | `auth::an_unknown_provider_or_an_empty_key_is_a_usage_error` | 2,04 s | 2,00 s |
| 19 | `auth::an_issuer_that_refuses_the_client_leaves_the_login_unavailable_with_the_reason` | 2,01 s | 1,99 s |
| 20 | `claude_agent_children::the_text_of_two_subagents_and_of_the_agent_never_share_a_line` | 1,95 s | 0,20 s |

Os 20 mais lentos depois:

| # | Teste | Depois |
|---:|---|---:|
| 1 | `interrupt::the_second_ctrl_c_exits_at_once_and_leaves_the_turn_reserved` | 5,32 s |
| 2 | `auth::a_key_typed_into_login_is_stored_and_used_by_the_next_run` | 2,12 s |
| 3 | `auth::a_custom_login_appears_in_status_until_it_is_removed` | 2,10 s |
| 4 | `auth::a_claude_agent_login_that_fails_in_the_terminal_exits_with_one` | 2,09 s |
| 5 | `auth::logout_removes_the_stored_key_and_warns_about_the_variable_that_still_counts` | 2,08 s |
| 6 | `auth::in_a_terminal_the_key_is_typed_without_echo` | 2,05 s |
| 7 | `auth::a_key_stored_while_the_variable_is_set_warns_that_the_variable_comes_first` | 2,02 s |
| 8 | `auth::an_unknown_provider_or_an_empty_key_is_a_usage_error` | 2,00 s |
| 9 | `auth::an_issuer_that_refuses_the_client_leaves_the_login_unavailable_with_the_reason` | 1,99 s |
| 10 | `auth::the_copilot_login_shows_the_device_code_and_keeps_the_login` | 1,09 s |
| 11 | `auth::the_grok_login_shows_the_device_code_and_keeps_the_login` | 1,09 s |
| 12 | `thread_title::a_run_whose_prompt_goes_to_the_queue_waits_for_the_title_before_it_exits` | 0,62 s |
| 13 | `thread_title::the_run_waits_for_the_thread_title_before_it_exits` | 0,57 s |
| 14 | `queue::now_cancels_the_turn_of_the_other_run_keeping_its_partial_and_answers_in_a_new_turn` | 0,48 s |
| 15 | `run::thinking_and_new_attempts_go_to_stderr_in_short_lines` | 0,29 s |
| 16 | `hooks::the_status_message_shows_on_stderr_and_the_async_hooks_still_running_die_with_trama_run` | 0,22 s |
| 17 | `mcp_cli::test_connects_to_the_server_and_lists_its_tools` | 0,21 s |
| 18 | `claude_agent_children::the_progress_of_each_subagent_shows_indented_under_whoever_opened_it` | 0,20 s |
| 19 | `mcp::a_prompt_of_a_server_invoked_with_a_slash_goes_to_the_model_and_one_missing_an_argument_is_refused` | 0,20 s |
| 20 | `claude_agent_children::the_text_of_two_subagents_and_of_the_agent_never_share_a_line` | 0,20 s |

### `trama-acp`

| # | Teste | Antes | Depois |
|---:|---|---:|---:|
| 1 | `install::a_scoped_npm_package_without_a_version_uses_the_registry_version` | 5,25 s | 0,11 s |
| 2 | `install::an_update_that_does_not_start_goes_back_to_the_previous_installation` | 4,23 s | 2,21 s |
| 3 | `install::npm_failure_keeps_only_the_utf8_tail_and_does_not_publish_an_installation` | 4,08 s | 0,04 s |
| 4 | `install::an_override_must_report_at_least_the_minimum_version_when_it_starts` | 3,96 s | 0,05 s |
| 5 | `install::a_live_agent_keeps_its_installation_even_when_another_process_prunes` | 3,38 s | 2,09 s |
| 6 | `install::without_a_binary_npm_installs_the_exact_package_with_the_login_shell_node_and_its_own_cache` | 3,04 s | 0,09 s |
| 7 | `install::an_update_goes_to_a_new_directory_and_keeps_the_previous_one_while_it_is_held` | 2,22 s | 0,80 s |
| 8 | `install::concurrent_installers_share_one_installation` | 2,11 s | 1,18 s |
| 9 | `install::the_release_binary_for_the_platform_is_installed_checked_by_sha256_and_starts` | 1,98 s | 1,60 s |
| 10 | `install::the_native_platform_selects_the_binary_without_an_override` | 1,93 s | 1,37 s |
| 11 | `install::a_tar_gz_release_is_installed_once_and_then_remembered_without_the_network` | 1,81 s | 0,56 s |
| 12 | `install::a_node_older_than_22_is_refused_before_npm_runs` | 0,97 s | 0,07 s |
| 13 | `environment::the_environment_comes_from_a_login_interactive_shell_without_its_startup_noise` | 0,81 s | 0,03 s |
| 14 | `environment::shell_parte_do_ambiente_minimo_e_agente_recebe_so_o_resultado_e_extras` | 0,57 s | 0,04 s |
| 15 | `cancel::a_session_that_does_not_close_restarts_the_agent_and_ends_the_other_sessions_with_why` | 0,44 s | 0,45 s |
| 16 | `agent::override_confere_a_versao_em_todo_inicio_inclusive_reinicio` | 0,41 s | 0,26 s |
| 17 | `auth::after_the_terminal_login_the_agent_restarts_and_the_status_is_asked_again` | 0,36 s | 0,23 s |
| 18 | `agent::an_agent_that_only_speaks_a_newer_version_is_refused_with_it` | 0,36 s | 0,22 s |
| 19 | `agent::an_agent_that_selects_neither_v2_nor_v1_is_refused_with_the_reason` | 0,36 s | 0,22 s |
| 20 | `agent::initialize_presents_trama_asks_for_v2_and_announces_only_auth_and_elicitation` | 0,36 s | 0,22 s |

Os 20 mais lentos depois:

| # | Teste | Depois |
|---:|---|---:|
| 1 | `install::an_update_that_does_not_start_goes_back_to_the_previous_installation` | 2,21 s |
| 2 | `install::a_live_agent_keeps_its_installation_even_when_another_process_prunes` | 2,09 s |
| 3 | `install::the_release_binary_for_the_platform_is_installed_checked_by_sha256_and_starts` | 1,60 s |
| 4 | `install::the_native_platform_selects_the_binary_without_an_override` | 1,37 s |
| 5 | `install::concurrent_installers_share_one_installation` | 1,18 s |
| 6 | `install::an_update_goes_to_a_new_directory_and_keeps_the_previous_one_while_it_is_held` | 0,80 s |
| 7 | `install::a_tar_gz_release_is_installed_once_and_then_remembered_without_the_network` | 0,56 s |
| 8 | `cancel::a_session_that_does_not_close_restarts_the_agent_and_ends_the_other_sessions_with_why` | 0,45 s |
| 9 | `agent::override_confere_a_versao_em_todo_inicio_inclusive_reinicio` | 0,26 s |
| 10 | `cancel::an_error_while_closing_restarts_the_agent_and_preserves_the_partial` | 0,25 s |
| 11 | `v1::an_agent_that_now_speaks_v2_comes_back_in_v2_when_it_restarts` | 0,25 s |
| 12 | `v1::an_agent_that_rejects_v1_on_the_restart_comes_back_in_v2` | 0,25 s |
| 13 | `v1::a_v1_session_that_does_not_stop_restarts_the_agent_still_in_v1` | 0,24 s |
| 14 | `cancel::a_session_that_does_not_stop_is_closed_and_the_turn_ends_cancelled_with_the_partial` | 0,24 s |
| 15 | `cancel::closing_a_missing_session_keeps_the_agent_running_and_preserves_the_partial` | 0,24 s |
| 16 | `auth::after_the_terminal_login_the_agent_restarts_and_the_status_is_asked_again` | 0,23 s |
| 17 | `agent::an_agent_that_selects_neither_v2_nor_v1_is_refused_with_the_reason` | 0,22 s |
| 18 | `agent::an_agent_that_refuses_the_initialize_is_refused_with_its_reason` | 0,22 s |
| 19 | `agent::an_agent_that_only_speaks_a_newer_version_is_refused_with_it` | 0,22 s |
| 20 | `agent::initialize_presents_trama_asks_for_v2_and_announces_only_auth_and_elicitation` | 0,22 s |
