//! Partitioned file-name index: one memory-mapped immutable base snapshot plus a small in-memory
//! delta per volume. See docs/ARCHITECTURE.md.
pub mod provider;

pub use provider::{Change, EntrySink, OwnedEntry, PollOutcome, Provider, RawEntry, ScanOutcome, VolumeInfo};
