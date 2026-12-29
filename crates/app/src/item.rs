//! One result in the launcher or the Explorer bar.
use launcher_core::commands::CommandId;
use launcher_core::settings::UserCommand;
use search_core::query::Term;
use search_core::{flags, matcher, Hit, StableId};
use slint::{Color, Image, StyledText};
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::sync::Arc;
use windows_platform::shell::actions::Target;
use windows_platform::shell::apps::AppEntry;
use windows_platform::shell::icons::IconKey;

use crate::{format, places, IconName, ResultRow, RowKind};

/// `StableId::volume` of installed apps in the usage history.
pub const APP_VOLUME: u64 = u64::MAX;

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Path {
        path: PathBuf,
        /// Not set for items that are known only from the history.
        id: Option<StableId>,
        is_dir: bool,
    },
    App(Arc<AppEntry>),
    Builtin {
        id: CommandId,
        argument: Option<String>,
    },
    User {
        command: UserCommand,
        argument: Option<String>,
    },
    Web {
        url: String,
    },
    Calc {
        copy: String,
    },
    /// Adds this folder to the favorites.
    Add(Box<Item>),
    /// Does something with this folder: an entry of `exec::choices`, see `here.rs`.
    Act {
        folder: Box<Item>,
        id: String,
        icon: IconName,
    },
    /// The row that carries out a prompt such as "Rename to".
    Prompt,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub name: String,
    /// The folder of a file, otherwise an explanation.
    pub detail: String,
    /// Matched byte ranges of `name`.
    pub hits: Vec<(usize, usize)>,
    pub section: &'static str,
    pub badge: &'static str,
    /// It, or a folder it is in, is hidden.
    pub hidden: bool,
    /// Shows a star.
    pub favorite: bool,
    pub kind: Kind,
}

impl Item {
    pub fn new(kind: Kind, name: impl Into<String>, detail: impl Into<String>) -> Item {
        Item {
            name: name.into(),
            detail: detail.into(),
            hits: Vec::new(),
            section: "",
            badge: "",
            hidden: false,
            favorite: false,
            kind,
        }
    }

    /// `offline`: slots of volumes that can not be reached now.
    pub fn found(hit: &Hit, terms: &[Term], offline: &[u16]) -> Item {
        let mut item = Item::from_hit(hit, terms);
        if offline.contains(&hit.record.slot) {
            item.badge = "Offline";
        }
        item
    }

    pub fn from_hit(hit: &Hit, terms: &[Term]) -> Item {
        let is_dir = hit.is_dir();
        let path = PathBuf::from(OsString::from_wide(&hit.path_wide));
        let mut item = Item::new(Kind::Path { path, id: Some(hit.id), is_dir }, hit.name(), hit.parent());
        item.hits = matcher::highlight(hit.name(), terms);
        if hit.flags & flags::OFFLINE != 0 {
            item.badge = "Online only";
        }
        item.hidden = hit.hidden;
        item
    }

    pub fn from_app(app: &Arc<AppEntry>, terms: &[Term]) -> Item {
        let mut item = Item::new(Kind::App(app.clone()), app.name.clone(), "App");
        item.hits = matcher::highlight(&app.name, terms);
        item
    }

    pub fn path(&self) -> Option<&PathBuf> {
        match &self.kind {
            Kind::Path { path, .. } => Some(path),
            _ => None,
        }
    }

    pub fn is_dir(&self) -> bool {
        matches!(self.kind, Kind::Path { is_dir: true, .. })
    }

    /// `D:\`, which can not be renamed, moved or shown in a folder.
    pub fn is_drive(&self) -> bool {
        let root = self.path().and_then(|p| p.to_str()).map(str::as_bytes);
        matches!(root, Some([l, b':'] | [l, b':', b'\\']) if l.is_ascii_alphabetic())
    }

    pub fn target(&self) -> Option<Target> {
        match &self.kind {
            Kind::Path { path, is_dir, .. } => Some(Target::new(path.clone(), *is_dir)),
            _ => None,
        }
    }

    pub fn id(&self) -> Option<StableId> {
        match &self.kind {
            Kind::Path { id, .. } => *id,
            Kind::App(app) => Some(app_id(app)),
            _ => None,
        }
    }

    /// The same item in two result lists has the same key.
    pub fn key(&self) -> String {
        match &self.kind {
            Kind::Path { path, .. } => path.to_string_lossy().to_lowercase(),
            Kind::App(app) => format!("app:{}", app.id),
            Kind::Builtin { id, .. } => format!("cmd:{}", id.as_str()),
            Kind::User { command, .. } => format!("user:{}", command.keyword),
            Kind::Web { url } => format!("web:{url}"),
            Kind::Calc { .. } => "calc".into(),
            Kind::Add(folder) => format!("add:{}", folder.key()),
            Kind::Act { id, .. } => format!("act:{id}"),
            Kind::Prompt => "prompt".into(),
        }
    }

    /// In menus and for the keys of actions, a row that does something with a folder is that folder.
    pub fn meant(self) -> Item {
        match self.kind {
            Kind::Act { folder, .. } => *folder,
            _ => self,
        }
    }

    pub fn icon_key(&self, size: u32) -> Option<IconKey> {
        match &self.kind {
            // Windows would give a folder; our own glyph stays.
            Kind::Path { .. } if self.is_drive() => None,
            Kind::Path { path, is_dir, .. } => Some(IconKey::for_file(path, *is_dir, size)),
            Kind::App(app) => Some(IconKey::for_app(app, size)),
            _ => None,
        }
    }

    pub fn row_kind(&self) -> RowKind {
        match &self.kind {
            Kind::Path { .. } if self.is_drive() => RowKind::Drive,
            Kind::Path { is_dir: true, .. } => RowKind::Folder,
            Kind::Path { .. } => RowKind::File,
            Kind::App(_) => RowKind::App,
            Kind::Builtin { .. } | Kind::User { .. } | Kind::Act { .. } | Kind::Prompt => RowKind::Command,
            Kind::Web { .. } => RowKind::Web,
            Kind::Calc { .. } => RowKind::Calculator,
            Kind::Add(_) => RowKind::Add,
        }
    }

    pub fn row(&self, accent: Color, icon: Image) -> ResultRow {
        let (head, tail) = match &self.kind {
            Kind::Path { .. } | Kind::Add(_) | Kind::Act { .. } => format::split_path(&self.detail),
            _ => (self.detail.as_str(), ""),
        };
        let glyph = if let Kind::Act { icon, .. } = self.kind { icon } else { IconName::None };
        ResultRow {
            kind: self.row_kind(),
            title: highlight(&self.name, &self.hits, accent),
            name: self.name.as_str().into(),
            path_head: head.into(),
            path_tail: tail.into(),
            icon,
            glyph,
            badge: self.badge.into(),
            hidden: self.hidden,
            favorite: self.favorite,
            group: self.section.into(),
            section: Default::default(),
            sections_above: 0,
            tickable: false,
            ticked: false,
        }
    }
}

/// The favorite one row above or below this one.
pub fn neighbor<'a>(items: &'a [Item], item: &Item, delta: i32) -> Option<&'a Item> {
    let key = item.key();
    let favorites: Vec<&Item> =
        items.iter().filter(|i| i.section == places::FAVORITES && i.id().is_some()).collect();
    let at = favorites.iter().position(|i| i.key() == key)?;
    favorites.get(at.checked_add_signed(delta as isize)?).copied()
}

pub fn app_id(app: &AppEntry) -> StableId {
    // FNV-1a: must stay the same between versions, it is stored in the history.
    let hash = app
        .id
        .bytes()
        .fold(0xCBF2_9CE4_8422_2325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01B3));
    StableId { volume: APP_VOLUME, file: hash }
}

/// Rows with their section headings filled in.
pub fn rows(items: &[Item], accent: Color, mut icon: impl FnMut(&Item) -> Image) -> Vec<ResultRow> {
    let mut sections = 0;
    let mut current = "";
    items
        .iter()
        .map(|item| {
            let mut row = item.row(accent, icon(item));
            if item.section != current {
                current = item.section;
                sections += 1;
                row.section = current.into();
            }
            row.sections_above = sections;
            row
        })
        .collect()
}

/// Marks the matched byte ranges of a file name in colour and bold. `hits` must be sorted, disjoint
/// and on character boundaries. Everything Markdown could interpret is escaped.
pub fn highlight(name: &str, hits: &[(usize, usize)], color: Color) -> StyledText {
    if hits.is_empty() {
        return StyledText::from_plain_text(name);
    }
    fn escape(out: &mut String, text: &str) {
        for c in text.chars() {
            match c {
                // Leading or repeated spaces would be dropped or start a code block.
                ' ' => out.push('\u{a0}'),
                c if c.is_ascii_punctuation() => {
                    out.push('\\');
                    out.push(c);
                }
                c if c.is_control() => out.push('\u{fffd}'),
                c => out.push(c),
            }
        }
    }
    let mut md = String::with_capacity(name.len() * 2 + hits.len() * 40);
    let open = format!("<font color=\"#{:02x}{:02x}{:02x}\">", color.red(), color.green(), color.blue());
    let mut at = 0;
    for &(from, to) in hits {
        let (Some(before), Some(text)) = (name.get(at..from), name.get(from..to)) else {
            return StyledText::from_plain_text(name);
        };
        escape(&mut md, before);
        // `**` only counts next to a letter or digit, so punctuation at the edges stays regular.
        let bold = text.trim_matches(|c: char| !c.is_alphanumeric());
        md.push_str(&open);
        if bold.is_empty() {
            escape(&mut md, text);
        } else {
            let start = text.find(bold).unwrap_or(0);
            escape(&mut md, &text[..start]);
            md.push_str("**");
            escape(&mut md, bold);
            md.push_str("**");
            escape(&mut md, &text[start + bold.len()..]);
        }
        md.push_str("</font>");
        at = to;
    }
    escape(&mut md, &name[at..]);
    StyledText::from_markdown(&md).unwrap_or_else(|_| StyledText::from_plain_text(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str, file: u64, section: &'static str) -> Item {
        let id = Some(StableId { volume: 1, file });
        let path = PathBuf::from(format!("C:\\{name}"));
        Item { section, ..Item::new(Kind::Path { path, id, is_dir: true }, name, "C:") }
    }

    #[test]
    fn favorites_move_among_themselves() {
        let add = Item::new(Kind::Add(Box::new(folder("new", 9, ""))), "Add", "");
        let items = [
            folder("a", 1, places::FAVORITES),
            folder("b", 2, places::FAVORITES),
            Item { section: places::FAVORITES, ..add },
            folder("c", 3, "Recent folders"),
        ];
        let near = |i: usize, delta| neighbor(&items, &items[i], delta).map(|n| n.name.as_str());
        assert_eq!((near(0, 1), near(1, -1)), (Some("b"), Some("a")));
        assert_eq!((near(0, -1), near(1, 1)), (None, None), "not beyond the section");
        assert_eq!((near(2, -1), near(3, -1)), (None, None), "only favorites move");
    }

    #[test]
    fn rows_of_places() {
        let drive = Item::new(Kind::Path { path: "D:\\".into(), id: None, is_dir: true }, "Data (D:)", "");
        assert_eq!(drive.row_kind(), RowKind::Drive);
        assert!(drive.icon_key(32).is_none(), "keeps the drawn glyph");
        assert!(folder("a", 1, "").icon_key(32).is_some());
        assert_eq!(folder("a", 1, "").row_kind(), RowKind::Folder);
        let add = Item::new(Kind::Add(Box::new(folder("a", 1, ""))), "Add “a”", "C:\\a");
        assert_eq!(add.row_kind(), RowKind::Add);
        assert!(add.id().is_none() && add.path().is_none() && !add.is_dir());
        assert_ne!(add.key(), folder("a", 1, "").key());
        let row = Item { favorite: true, ..folder("a", 1, "") }.row(Color::default(), Image::default());
        assert!(row.favorite);
        let act =
            Kind::Act { folder: Box::new(folder("a", 1, "")), id: "copy-path".into(), icon: IconName::Copy };
        let act = Item::new(act, "Copy path", "C:\\a");
        let row = act.row(Color::default(), Image::default());
        assert_eq!((row.kind, row.glyph), (RowKind::Command, IconName::Copy));
        assert!(act.path().is_none() && !act.is_dir(), "it is no folder to drag or to tick");
        assert_eq!(act.meant(), folder("a", 1, ""));
        let listed = [folder("a", 1, places::FAVORITES), folder("b", 2, places::FAVORITES)];
        let rows = rows(&listed, Color::default(), |_| Image::default());
        assert_eq!((rows[1].section.as_str(), rows[1].group.as_str()), ("", places::FAVORITES));
    }
}
