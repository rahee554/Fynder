//! Query grammar (docs/SEARCH.md). Owner: SF-02.
use crate::query::Query;

/// A user defined filter keyword, e.g. `src:` -> `rs;toml;c`.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CustomFilter {
    /// Without the colon, folded.
    pub keyword: String,
    pub exts: Vec<String>,
    /// `Some(true)`: folders only, `Some(false)`: files only.
    pub dirs: Option<bool>,
    /// Restrict to these folders (absolute paths); empty means anywhere.
    pub folders: Vec<String>,
}

/// Everything the parser needs from outside, so that it stays pure and testable.
#[derive(Clone, Debug, Default)]
pub struct ParseContext {
    pub custom_filters: Vec<CustomFilter>,
    /// Current time in Unix seconds and the local offset from UTC in seconds, for `date:today`.
    pub now: i64,
    pub utc_offset: i32,
}

/// Input that must not run because running it would search somewhere else than the user asked.
#[derive(Clone, Debug, PartialEq)]
pub struct ParseError(pub String);

pub fn parse(_input: &str, _ctx: &ParseContext) -> Result<Query, ParseError> {
    Err(ParseError("SF-02 pending".into()))
}
