//! Tipos e regras do Trama, sem I/O.
//!
//! O `trama-core` não lê disco nem rede: quem persiste é o `trama-db`. O único contato com o
//! ambiente é o relógio do sistema, isolado atrás de [`Clock`] para os testes poderem trocá-lo.

pub mod cache;
pub mod comment;
mod comment_file;
pub mod compaction;
pub mod diff_base;
pub mod environment;
pub mod evolution;
pub mod external;
pub mod highlight;
pub mod hook_notice;
pub mod hooks;
pub mod ids;
pub mod land;
pub mod machine;
pub mod message;
pub mod model;
pub mod names;
pub mod queue;
pub mod redaction;
pub mod runner;
pub mod settings_change;
pub mod tag;
pub mod thread;
pub mod time;
pub mod tree;
pub mod turn;
pub mod usage;
pub mod workspace;

pub use cache::{
    CacheBaseline, CacheBaselineKind, CacheEvent, CacheEventKind, CacheHistory, CacheParameter,
    CacheParameters, CachePrint, CacheReason, CacheRelationship, CacheRequest, MessageChange,
    NamedHash, PromptStructure,
};
pub use comment::{
    AGENT_AUTHOR, CommentEntry, CommentGroup, CommentReply, CommentThread, Comments, ExcerptLine,
    FileExcerpt, TextPoint, comment_threads, with_live_replies,
};
pub use compaction::{
    Compaction, CompactionContent, CompactionMethod, NativeCompaction, RemovedCall, TruncatedCall,
};
pub use diff_base::DiffBase;
pub use environment::LOCAL_MACHINE;
pub use evolution::{Decoded, EvolutionError, Evolving, Step};
pub use highlight::{Highlight, highlight_note};
pub use hook_notice::{HookNotice, HookNoticeKind};
pub use hooks::{HookEvent, StopFailureError, TurnEndHook, UnknownHookEvent};
pub use ids::{
    CheckoutId, CommentId, CompactionId, DatabaseId, FileId, HighlightId, IdError, LeaseOwnerId,
    MessageId, QueuedId, RepositoryId, RunnerId, TagId, ThreadId, TimelineId, TreeId, TurnId,
    WorkspaceId,
};
pub use land::{LandOutcome, LandReport, LandResult};
pub use machine::{LoadLevel, MachineLoad, MachineResource, ResourceLoad};
pub use message::{
    ATTACHMENT_SCHEME, Attachment, ContentBlock, ImageBlock, Message, MessageContent, Reasoning,
    Role,
};
pub use model::Effort;
pub use names::UnknownName;
pub use queue::QueuedMessage;
pub use redaction::Redactions;
pub use runner::{Runner, RunnerKind};
pub use settings_change::{ChangedSetting, SettingsChange, SettingsChangeScope};
pub use tag::{Tag, TagColor, tag_name_key};
pub use thread::{
    ChildLink, MergeIndicator, MutationVersion, Thread, ThreadMetadata, ThreadStatus,
};
#[cfg(any(test, feature = "test-support"))]
pub use time::FixedClock;
pub use time::{Clock, SystemClock, Timestamp};
pub use tree::{FileKind, Timeline, Tree};
pub use turn::{
    FailureCategory, InvalidTransition, ModelRef, StopReason, Turn, TurnLease, TurnState,
};
pub use usage::{
    AgentUsage, CacheTtl, CacheWriteSplit, ModelTokenCount, PricingTier, Purpose, TokenUsage,
    bare_model,
};
pub use workspace::{
    Availability, Checkout, Folders, ISOLATED_BESIDE_DIR, Identity, MemberFolder, NotInCheckout,
    Repository, Vcs, Workspace, WorkspaceKind,
};
