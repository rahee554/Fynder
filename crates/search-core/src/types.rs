//! Record level contracts shared by the engine, the Windows layer and the UI.
use serde::{Deserialize, Serialize};

/// Bits of a record's flag byte.
pub mod flags {
    pub const DIR: u8 = 1;
    pub const HIDDEN: u8 = 2;
    pub const SYSTEM: u8 = 4;
    /// Junction, symlink or other reparse point: never descended into.
    pub const REPARSE: u8 = 8;
    /// Cloud placeholder whose content is not local. Opening it may download; indexing never does.
    pub const OFFLINE: u8 = 16;
    /// Only on entries that a scan hands to the engine: a folder that the user can not list. The
    /// engine keeps its name, drops everything below it and never stores or reports this bit.
    pub const UNLISTED: u8 = 32;
    /// Set by the engine on a folder: it is found, what is in it is not indexed.
    pub const CLOSED: u8 = 64;
    /// Set by the engine on a folder of a program package: run-time files in it are not indexed.
    pub const PACKAGE: u8 = 128;
    /// The bits that only the engine sets. A scan or change can not bring them.
    pub const ENGINE: u8 = CLOSED | PACKAGE;
}

/// Points at one record of one index generation. Cheap, `Copy`, and **not** stable: compaction or a
/// rebuild bumps `generation`, after which the engine refuses to resolve it.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct RecordRef {
    pub generation: u32,
    pub slot: u16,
    pub index: u32,
}

/// Survives restarts and renames. `volume` identifies the volume or root (see
/// `index_engine::provider::VolumeInfo::key`), `file` is the NTFS file reference, or a path hash
/// with the top bit set on file systems without stable ids.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize, PartialOrd, Ord)]
pub struct StableId {
    pub volume: u64,
    pub file: u64,
}

/// A record resolved for display.
#[derive(Clone, PartialEq, Debug)]
pub struct Hit {
    pub record: RecordRef,
    pub id: StableId,
    /// Full display path, e.g. `E:\Projects\readme.md`. Unpaired surrogates are shown as U+FFFD, so
    /// use `path_wide` for file operations.
    pub path: String,
    pub path_wide: Vec<u16>,
    /// Byte offset of the file name within `path`.
    pub name_start: usize,
    pub flags: u8,
    /// Hidden or a system item, or in a hidden folder.
    pub hidden: bool,
    /// `None` when the index does not know it yet.
    pub size: Option<u64>,
    /// Unix seconds.
    pub modified: Option<i64>,
    pub score: i32,
}

impl Hit {
    pub fn name(&self) -> &str {
        &self.path[self.name_start..]
    }
    pub fn is_dir(&self) -> bool {
        self.flags & flags::DIR != 0
    }
    /// Parent folder including the trailing separator for a drive root.
    pub fn parent(&self) -> &str {
        let p = &self.path[..self.name_start];
        if p.len() > 3 {
            p.trim_end_matches('\\')
        } else {
            p
        }
    }
}
