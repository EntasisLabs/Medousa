//! Temporary bridge for the bundled-only 0.37 dependencies in Stasis and Locus.
//! Re-export the workspace implementation so all callers share one SQLite ABI.
pub use patched::*;
