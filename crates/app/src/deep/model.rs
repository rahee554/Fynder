//! The table model: only rows that are asked for are read from the index.
use index_engine::Ranked;
use search_core::query::Term;
use search_core::{matcher, Hit, RecordRef};
use slint::{Color, Image, Model, ModelNotify, ModelTracker};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::sync::Arc;
use windows_platform::shell::icons::IconKey;

use super::selection::Selection;
use crate::core::Core;
use crate::overlay::to_image;
use crate::{format, item, DeepRow, RowKind};

const CACHE_ROWS: usize = 256;

struct Cached {
    hit: Option<Hit>,
    row: Option<DeepRow>,
    icon: Option<(IconKey, Image)>,
}

pub struct Rows {
    core: Arc<Core>,
    hits: RefCell<Arc<Vec<Ranked>>>,
    terms: RefCell<Vec<Term>>,
    /// The first row of each group of duplicates: how many there are, and how many of them stay.
    firsts: RefCell<HashMap<usize, (usize, usize)>>,
    pub selection: RefCell<Selection>,
    cache: RefCell<HashMap<usize, Cached>>,
    accent: Cell<Color>,
    icon_size: Cell<u32>,
    notify: ModelNotify,
}

fn path_of(hit: &Hit) -> PathBuf {
    PathBuf::from(OsString::from_wide(&hit.path_wide))
}

fn type_of(hit: &Hit) -> String {
    if hit.is_dir() {
        return "Folder".into();
    }
    match hit.name().rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() => format!("{} file", ext.to_uppercase()),
        _ => "File".into(),
    }
}

fn row_of(hit: &Hit, terms: &[Term], accent: Color) -> DeepRow {
    let (head, tail) = format::split_path(hit.parent());
    let size = hit.size.filter(|_| !hit.is_dir()).map(format::size);
    DeepRow {
        kind: if hit.is_dir() { RowKind::Folder } else { RowKind::File },
        title: item::highlight(hit.name(), &matcher::highlight(hit.name(), terms), accent),
        name: hit.name().into(),
        folder_head: head.into(),
        folder_tail: tail.into(),
        size: size.unwrap_or_default().into(),
        modified: hit.modified.map(|t| format::time(t, format::now())).unwrap_or_default().into(),
        r#type: type_of(hit).into(),
        hidden: hit.hidden,
        ..Default::default()
    }
}

impl Rows {
    pub fn new(core: Arc<Core>) -> Rows {
        Rows {
            core,
            hits: RefCell::default(),
            terms: RefCell::default(),
            firsts: RefCell::default(),
            selection: RefCell::default(),
            cache: RefCell::default(),
            accent: Cell::default(),
            icon_size: Cell::new(16),
            notify: ModelNotify::default(),
        }
    }

    pub fn len(&self) -> usize {
        self.hits.borrow().len()
    }

    pub fn hits(&self) -> Arc<Vec<Ranked>> {
        self.hits.borrow().clone()
    }

    pub fn record(&self, row: usize) -> Option<RecordRef> {
        self.hits.borrow().get(row).map(|h| h.record)
    }

    /// A new result list, with nothing selected.
    pub fn set_results(
        &self,
        hits: Arc<Vec<Ranked>>,
        terms: Vec<Term>,
        firsts: HashMap<usize, (usize, usize)>,
    ) {
        *self.firsts.borrow_mut() = firsts;
        self.selection.borrow_mut().reset(hits.len());
        *self.hits.borrow_mut() = hits;
        *self.terms.borrow_mut() = terms;
        self.invalidate();
    }

    /// Ticks everything but the first rows of each group, which stay.
    pub fn tick_copies(&self) {
        let mut selection = self.selection.borrow_mut();
        selection.all();
        for (&row, &(_, stay)) in self.firsts.borrow().iter() {
            (row..row + stay).for_each(|row| selection.set(row, false));
        }
    }

    pub fn style(&self, accent: Color, icon_size: u32) {
        self.accent.set(accent);
        self.icon_size.set(icon_size);
        self.invalidate();
    }

    fn invalidate(&self) {
        self.cache.borrow_mut().clear();
        self.notify.reset();
    }

    /// Selection flags changed.
    pub fn redraw(&self) {
        self.notify.reset();
    }

    pub fn icon_ready(&self, key: &IconKey) {
        let mut changed = false;
        for c in self.cache.borrow_mut().values_mut() {
            if c.icon.as_ref().is_some_and(|i| i.0 == *key) {
                if let Some(pixels) = self.core.icons.request(key) {
                    c.icon = Some((key.clone(), to_image(&pixels)));
                    changed = true;
                }
            }
        }
        if changed {
            self.notify.reset();
        }
    }

    /// The file behind a row, `None` once it is gone.
    pub fn hit(&self, row: usize) -> Option<Hit> {
        self.record(row).and_then(|r| self.core.engine.resolve(r))
    }
}

impl Model for Rows {
    type Data = DeepRow;

    fn row_count(&self) -> usize {
        self.len()
    }

    fn row_data(&self, index: usize) -> Option<DeepRow> {
        let record = self.record(index)?;
        let mut cache = self.cache.borrow_mut();
        if cache.len() >= CACHE_ROWS && !cache.contains_key(&index) {
            cache.clear();
        }
        let cached = cache.entry(index).or_insert_with(|| Cached {
            hit: self.core.engine.resolve(record),
            row: None,
            icon: None,
        });
        // A file that is gone leaves an empty row until the list is made again.
        let mut row = DeepRow::default();
        if let Some(hit) = &cached.hit {
            row = cached
                .row
                .get_or_insert_with(|| row_of(hit, &self.terms.borrow(), self.accent.get()))
                .clone();
            let (_, image) = cached.icon.get_or_insert_with(|| {
                let key = IconKey::for_file(&path_of(hit), hit.is_dir(), self.icon_size.get());
                let image = self.core.icons.request(&key).map(|i| to_image(&i));
                (key, image.unwrap_or_default())
            });
            row.icon = image.clone();
        }
        if let Some((copies, _)) = self.firsts.borrow().get(&index) {
            row.note = format!("{copies} copies").into();
            row.group = index > 0;
        }
        row.selected = self.selection.borrow().contains(index);
        Some(row)
    }

    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }
}
