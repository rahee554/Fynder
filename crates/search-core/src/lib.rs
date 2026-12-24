//! Portable search contracts and pure logic: record types, query grammar, matching, ranking and
//! usage history. No I/O and no Windows dependency lives here.
pub mod cancel;
pub mod kinds;
pub mod matcher;
pub mod parser;
pub mod pinyin;
pub mod query;
pub mod text;
pub mod types;
pub mod usage;

pub use cancel::CancelToken;
pub use query::{Filters, Query, Scope, Term, TermKind};
pub use types::{flags, Hit, RecordRef, StableId};
