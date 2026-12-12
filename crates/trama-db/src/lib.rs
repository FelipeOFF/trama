//! Persistência do Trama em `SQLite`.
//!
//! Usa o `rusqlite` com a `SQLite` embarcada (feature `bundled`) e API síncrona. Toda conexão liga
//! o journal WAL e as foreign keys, e toda mutação roda numa transação `BEGIN IMMEDIATE`.

mod adoption;
mod agent_options;
mod agent_usage;
mod attachments;
mod availability;
mod batch;
mod children;
mod comment_drafts;
mod compaction;
mod compaction_modes;
mod compactions;
mod content;
mod db;
mod diff_bases;
mod diff_seen;
mod edit_message;
mod environments;
mod error;
mod external_edits;
mod file_pane_states;
mod foreign_blobs;
mod fork;
mod git;
mod highlights;
mod import_links;
mod imports;
mod inbox;
mod isolation;
mod land_results;
mod leases;
mod limits;
mod line_authors;
mod marker;
mod members;
mod merge;
pub mod migrate;
mod model_defaults;
mod mounts;
mod native_subagents;
mod no_project;
mod open_turns;
mod packs;
mod project_thread;
mod queue;
mod repositories;
mod revision;
mod search;
mod send_now;
mod sessions;
mod settings_migrations;
mod skill_invocations;
mod stored;
mod subagent_queue;
mod sync;
mod tags;
mod thread_marks;
mod thread_metadata;
mod thread_settings;
mod threads;
mod tool_outputs;
mod trees;
mod turn_checkout_threads;
mod turn_environments;
mod turn_summaries;
mod turn_versions;
mod turns;
mod usage;
mod workspaces;

pub use agent_options::AgentOptionValue;
pub use agent_usage::{
    AgentCost, AgentTurnCost, AgentTurnUsage, ThreadUsage, UsageGapCounts, UsageSnapshot,
};
pub use attachments::alias_refusal;
pub use availability::ActionAvailability;
pub use children::{NativeChild, NativeSubagent, RunningSubagents, SubagentLimits};
pub use comment_drafts::PendingDelivery;
pub use compaction::{
    ArchiveAvailability, ArchiveUnavailable, CompactAvailability, CompactUnavailable,
};
pub use compaction_modes::{CompactionMode, CompactionModes};
pub use db::{ConnectionSettings, DatabaseInfo, Db};
pub use diff_seen::{SeenFile, SeenMark};
pub use edit_message::{EditLimits, Edited};
pub use environments::EnvironmentState;
pub use error::DbError;
pub use external_edits::{
    BaseChange, BaseFile, BaseWrite, EditWriter, ExternalEditBase, GitHead, SeenFiles,
};
pub use foreign_blobs::read_delta_blobs;
pub use fork::{ChildKind, ForkKind, remap_comment_targets};
pub use import_links::{ImportedLink, LinkOutcome, LinkRefusal};
pub use imports::{
    ACP_SESSION_NOTICE_KEY, ImportOutcome, Imported, ImportedAddition, ImportedSegment,
    ImportedThread, ImportedTurn,
};
pub use inbox::{
    InboxPage, NewNotification, NotificationId, NotificationSubject, StoredNotification,
};
pub use isolation::{
    FamilyIsolations, IsolatedPiece, Isolation, IsolationKind, NewPiece, TimelineMerge,
    UnmergedTimelines,
};
pub use leases::{INTERRUPTED, UNCLAIMED_LEASE};
pub use line_authors::{LineAuthor, LineWrite, LineWriter, carry_lines};
pub use members::{Member, MemberRefusal, MemberWarning};
pub use merge::{MergeAvailability, MergeUnavailable, MergeWarning, Merged};
pub use migrate::{MIGRATIONS, Migration, SCHEMA_VERSION};
pub use model_defaults::{ModelChoice, ModelPreferences};
pub use mounts::{MountAvailability, MountUnavailable};
pub use native_subagents::{NativePrompt, NativeResume, NativeTask};
pub use open_turns::{CheckoutThread, LiveTurn};
pub use repositories::{ListedRepository, ThreadScope};
pub use send_now::{SendNow, SendNowRequest};
pub use settings_migrations::{ENABLE_AGENTS_WITH_THREADS, ENABLE_GROK_BUILD_WITH_THREADS};
pub use skill_invocations::{InvokedSkill, SkillInvocation};
pub use subagent_queue::{QueuePriority, QueuedSubagent, QueuedTask};
pub use sync::{SyncWarning, Synced};
pub use tags::{TagNameRefusal, ThreadTags};
pub use thread_marks::{Marks as ThreadMarks, ThreadOrder};
pub use thread_settings::AcceptedSettings;
pub use threads::{ListedThread, Progress, ThreadState};
pub use tool_outputs::RetainedOutput;
pub use trama_sync::{Heads, PackError, PostponeReason};
pub use trees::{FileContent, TimelineFile};
pub use turn_checkout_threads::TurnCheckoutThreads;
pub use turn_environments::TurnEnvironments;
pub use turn_versions::{
    BeforeTurn, LastTurnBase, LastTurnMissing, TurnChange, TurnFile, TurnMoment, TurnVersion,
};
pub use turns::{
    MentionedConversation, Submitted, ThreadModelContext, Transcript, TurnRecord, TurnReply,
};
pub use usage::{
    CacheStamp, DailyUsage, MeasuredConversation, RequestRound, RequestUsage, UsageState,
};
pub use workspaces::{
    OpenWarning, Opened, RepositorySearch, WorkspaceAvailability, WorkspaceUnavailable,
};
