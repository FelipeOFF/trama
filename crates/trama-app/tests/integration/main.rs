//! The integration tests of `trama-app`, in one binary.

// The support modules fail right away, as the tests that use them.
#[allow(clippy::unwrap_used, clippy::expect_used)]
#[path = "../common/mod.rs"]
mod common;

mod account;
mod agent_background_terminals;
mod attached_projects;
mod attention;
mod command_palette;
mod comments;
mod composer_bar;
mod composer_draft;
mod drawing;
mod edit_message;
mod file_editor;
mod file_pane;
mod file_revisions;
mod file_splits;
mod file_vim;
mod filter_menu;
mod fork;
mod highlight;
mod highlights;
mod images;
mod inbox;
mod land;
mod login_environment;
mod markdown;
mod native_subagents;
mod new_thread_in;
mod pending_comments;
mod prefixes;
mod project_menu;
mod project_panel;
mod project_panel_actions;
mod rail_card;
mod right_drawer;
mod search_menu;
mod sidebar;
mod sidebar_groupings;
mod sidebar_settings;
mod sidebar_subthreads;
mod socket;
mod subagents;
mod tags;
mod terminal;
mod thread_divider;
mod thread_menu;
mod thread_view;
mod transcript;
mod transcript_details;
mod user_menu;
mod vim;
mod window;
mod work_in;
