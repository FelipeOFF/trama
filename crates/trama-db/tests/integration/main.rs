//! Os testes de integração do `trama-db` num binário só: um módulo por arquivo desta
//! pasta. Os módulos de apoio ficam em `tests/<nome>/` e entram uma vez, aqui.

// Os módulos de apoio falham na hora, como os testes que os usam.
#[allow(clippy::unwrap_used, clippy::expect_used)]
#[path = "../common/mod.rs"]
mod common;

mod archive_compact;
mod children;
mod comment_drafts;
mod compaction_modes;
mod diff_bases;
mod diff_seen;
mod edit_message;
mod environments;
mod evolution;
mod external_edits;
mod file_pane_states;
mod foreign_blobs;
mod fork;
mod git_revision;
mod imported_threads;
mod instances;
mod leases;
mod limits;
mod line_authors;
mod merge;
mod model_defaults;
mod model_effort;
mod mounts;
mod open;
mod open_turns;
mod packs;
mod queue;
mod repositories;
mod repository_adoption;
mod repository_search;
mod send_now;
mod sessions;
mod skill_invocations;
mod subagent_queue;
mod sync;
mod thread_compactions;
mod thread_metadata;
mod thread_reads;
mod thread_settings;
mod threads;
mod tool_outputs;
mod turn_checkout_threads;
mod turn_environments;
mod turn_versions;
mod turn_writes;
mod turns;
mod unknown_values;
mod usage;
mod virtual_workspaces;
mod workspace_action;
mod workspace_trees;
mod workspaces;
