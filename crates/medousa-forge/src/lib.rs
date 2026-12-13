//! medousa-forge — Medousa's version-controlled work lifecycle engine.
//!
//! Forge owns the durable lifecycle of a user-owned piece of work: governed
//! git environments, lease-fenced executor attempts, sealed evidence, human
//! review, and recoverable dispositions. Executors (script adapters now, ACP
//! adapters later) are replaceable callers of the lease API — Forge never runs
//! them and never resumes providers itself.
//!
//! Governance is audit, not sandbox. Forge metadata lives outside the user's
//! worktree, always.

pub mod adapter;
pub mod automation;
pub mod catalog;
pub mod compaction;
pub mod error;
pub mod events;
pub mod execution;
pub mod fold;
pub mod forge;
pub mod git;
pub mod lifecycle;
pub mod log_v2;
pub mod model;
pub mod observation;
pub mod owner;
pub mod policy;
pub mod provenance;
pub mod reconcile;
pub mod slug;
pub mod store;

pub use error::{ForgeError, Result};
pub use fold::{apply_payload, fold};

#[cfg(test)]
mod h06_verify;
