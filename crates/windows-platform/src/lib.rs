//! Everything that talks to Windows. Each submodule has one owner (docs/TASKS.md); `events` is the
//! shared contract with the app.
#![cfg(windows)]
pub mod events;
pub mod explorer;
pub mod fs;
pub mod input;
pub mod ntfs;
pub mod shell;
pub mod sys;
pub mod update;
