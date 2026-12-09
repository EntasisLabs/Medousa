//! Renderer-agnostic Medousa application core.
//!
//! This crate owns chat timeline lifecycle, live/persisted reconciliation,
//! stable identities, and tool/agent causal relationships. Renderers consume
//! [`contract::ChatSnapshot`] updates; they do not reimplement reconciliation.
//!
//! Shell layout identity (desktops / tabs / panes) lives in [`shell`]. Vault
//! note buffers live in [`vault_buffer`]. Undertaking pane bindings live in
//! [`undertaking_binding`]. Daemon wire types and workshop authority stay in
//! `medousa-types` / the daemon.

pub mod agents;
pub mod contract;
pub mod display;
pub mod history;
pub mod merge;
pub mod parts;
pub mod session;
pub mod shell;
pub mod stream;
pub mod undertaking_binding;
pub mod vault_buffer;
pub mod wire_history;

pub use contract::{
    AgentPlacementEntry, AgentPlacementGroup, AskThreadBatch, BeginTurnRequest, ChatCommand,
    ChatItem, ChatItemRole, ChatLane, ChatRelationship, ChatRevision, ChatSnapshot, ChatUpdate,
    ProposalFact, TranscriptCoordinate, TurnFact, WorkerLinkFact, WorkerPlacementFact,
    WorkerReturnFact,
};
pub use agents::project_agent_placement;
pub use display::{is_empty_handoff_shell, present_chat_item_ids, present_chat_items};
pub use history::{project_history, ProjectHistoryOptions};
pub use merge::{dedupe_messages_by_id, merge_transcript};
pub use session::{guard_focused_session, ChatCore, ChatCoreError};
pub use shell::{
    ShellCommand, ShellCore, ShellCoreError, ShellRevision, ShellSnapshot, ShellTab, ShellUpdate,
};
pub use stream::{apply_v3_envelope_to_item, fold_v3_envelopes, v3_event_promotes_chat_message};
pub use undertaking_binding::{
    UndertakingBindingCommand, UndertakingBindingCore, UndertakingBindingCoreError,
    UndertakingBindingRevision, UndertakingBindingSnapshot, UndertakingBindingUpdate,
    UndertakingContextFact, UndertakingGroupBinding,
};
pub use vault_buffer::{
    NoteBufferFact, VaultBufferCommand, VaultBufferCore, VaultBufferCoreError, VaultBufferRevision,
    VaultBufferSnapshot, VaultBufferUpdate,
};

pub mod session_sidebar;
