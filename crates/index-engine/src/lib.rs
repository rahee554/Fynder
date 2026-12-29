//! Partitioned file-name index: one memory-mapped immutable base snapshot plus a small in-memory
//! delta per volume. See docs/ARCHITECTURE.md.
mod base;
mod builder;
mod engine;
mod persist;
pub mod provider;
mod rescan;
mod rules;
mod search;
pub mod smart;
mod state;
#[cfg(test)]
mod tests;

pub use engine::{
    index_dir, Engine, EngineEvent, Missing, ScanFn, ScopeStatus, SearchResults, VolumeState, VolumeStatus,
};
pub use provider::{
    Change, EngineConfig, EntrySink, Exclusions, Interrupter, OwnedEntry, PollOutcome, Provider, RawEntry,
    ScanOutcome, VolumeInfo,
};
pub use search::{Hidden, Ranked, SearchOptions, SortKey, NEAR_BONUS};
