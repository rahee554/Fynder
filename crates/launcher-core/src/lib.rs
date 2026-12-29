//! Portable application logic around the search engine: settings, history, web keywords, built-in
//! commands, calculator and result composition. Owner: SF-12. No Windows API and no UI here.
//!
//! Persistence never overwrites a file it can not read: unusable files are moved aside as
//! `<name>.corrupt-<n>.json`, and saves are atomic (temporary file in the same folder, then rename).

pub mod baskets;
pub mod calc;
pub mod commands;
pub mod compose;
pub mod history;
pub mod settings;
pub mod update;
pub mod visited;
pub mod web;

mod clean;
mod persist;

pub use persist::{write_atomic, LoadNote};
