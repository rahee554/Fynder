//! Parsed query. Produced by `parser::parse`, consumed by the engine. Every text field is folded
//! with `text::fold`.

#[derive(Clone, Debug, PartialEq, Default)]
pub enum Scope {
    /// Every enabled volume.
    #[default]
    Global,
    /// One drive letter, upper case. Never falls back to global when missing or offline.
    Drive(char),
    /// Directory subtree given by an absolute path without a trailing separator (`E:\Projects`,
    /// `\\server\share\x`). Original case is kept; matching is case-insensitive on whole components.
    Dir(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum TermKind {
    /// Substring, else fuzzy (subsequence) when nothing better exists.
    Plain,
    /// Quoted: contiguous substring only, never fuzzy.
    Phrase,
    /// `*`/`?` pattern that must match the whole name.
    Glob,
    /// `work\client\note`: `dirs` match ancestor folder names in order (substring, not necessarily
    /// adjacent), the term text matches the name. An empty text (`work\`) matches any name.
    Path { dirs: Vec<String> },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Term {
    pub text: String,
    pub kind: TermKind,
}

/// All present filters are ANDed.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Filters {
    /// `Some(true)`: folders only, `Some(false)`: files only.
    pub dirs: Option<bool>,
    /// Folded extensions without the dot; ORed. Compound ones (`tar.gz`) are allowed.
    pub exts: Vec<String>,
    /// The type came from `video:` or `*.pdf`, not `ext:`: the words may also be only in the names of
    /// the folders above.
    pub inside: bool,
    pub not_exts: Vec<String>,
    /// Inclusive byte range.
    pub size: Option<(u64, u64)>,
    /// Inclusive range in Unix seconds.
    pub modified: Option<(i64, i64)>,
    /// `recent:`: only items in the usage history.
    pub recent: bool,
    /// `fav:`: only favorites.
    pub favorite: bool,
    /// `tag:work`: only items with all these tags, folded. Empty: with any tag.
    pub tags: Option<Vec<String>>,
    /// `app:`: only launchable applications.
    pub app: bool,
    /// `hidden:`: only hidden items and what is inside hidden folders.
    pub hidden: bool,
}

impl Filters {
    pub fn is_empty(&self) -> bool {
        *self == Filters::default()
    }
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Query {
    pub scope: Scope,
    /// Extra folder restriction from custom filters, inside `scope`: only records below one of these
    /// absolute folders match. Empty means no restriction.
    pub within: Vec<String>,
    pub filters: Filters,
    /// ANDed, any order.
    pub terms: Vec<Term>,
    /// A record matching any of these is dropped. Only `Plain`, `Phrase` and `Glob`; never fuzzy.
    pub negatives: Vec<Term>,
    /// A problem worth telling the user (`size:abc`). The query still runs without the bad part
    /// unless that would silently broaden the scope, in which case the parser returns no scope
    /// fallback but an `Err`.
    pub warnings: Vec<String>,
}

impl Query {
    /// True when the query selects nothing by itself (empty input).
    pub fn is_blank(&self) -> bool {
        self.terms.is_empty()
            && self.negatives.is_empty()
            && self.filters.is_empty()
            && self.scope == Scope::Global
            && self.within.is_empty()
    }
}
