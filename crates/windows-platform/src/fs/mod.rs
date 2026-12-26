//! Volume discovery, directory walk and watchers for any file system. Owner: SF-06.
mod disk;
mod filter;
mod nt;
pub mod provider;
pub mod volumes;
pub(crate) mod wake;
pub mod walk;
pub mod watch;

#[cfg(test)]
mod tests;

pub use provider::{ChangeStream, Composite, WalkProvider};
pub use volumes::{folder_key, folder_root, list_volumes};
pub use walk::{walk, walk_folder, WalkOptions};
pub use watch::Watcher;
