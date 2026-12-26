//! "On this PC" of the About page. Measured when the page opens, on a worker thread; nothing is kept
//! and nothing leaves the PC.
use search_core::cancel::CancelSource;
use search_core::parser::parse;
use std::time::{Duration, Instant};
use windows_platform::sys;

use crate::core::Core;
use crate::format;
use crate::search::{options, parse_context};

/// Everyday words. The median of their times stands for "a search", whether they are found or not.
const WORDS: [&str; 5] = ["report", "setup", "photo", "invoice", "readme"];
/// Rows the launcher asks for at most.
const ROWS: usize = 12;
const UNKNOWN: &str = "not measured";

pub struct Facts {
    pub items: String,
    pub index: String,
    pub memory: String,
    pub search: String,
}

pub fn measure(core: &Core) -> Facts {
    // Before the searches, which load more of the index into memory.
    let memory = sys::private_working_set();
    let volumes = core.engine.status();
    let items: usize = volumes.iter().map(|v| v.records).sum();
    let bytes: u64 = volumes.iter().map(|v| v.file_bytes).sum();
    Facts {
        items: if items == 0 { UNKNOWN.into() } else { format::count(items) },
        index: if bytes == 0 { UNKNOWN.into() } else { format::size(bytes) },
        memory: memory.map_or_else(|| UNKNOWN.into(), format::size),
        search: typical(core, items).map_or_else(|| UNKNOWN.into(), milliseconds),
    }
}

/// `None` with nothing to search.
fn typical(core: &Core, items: usize) -> Option<Duration> {
    if items == 0 {
        return None;
    }
    let settings = core.settings();
    let context = parse_context(&settings);
    let source = CancelSource::default();
    let cancel = source.next();
    let mut times = Vec::with_capacity(WORDS.len());
    for word in WORDS {
        let query = parse(word, &context).ok()?;
        let started = Instant::now();
        let opts = options(core, &settings, &query, word, ROWS);
        std::hint::black_box(core.engine.search(&query, &opts, &cancel));
        times.push(started.elapsed());
    }
    median(times)
}

fn median(mut times: Vec<Duration>) -> Option<Duration> {
    times.sort_unstable();
    times.get(times.len() / 2).copied()
}

fn milliseconds(time: Duration) -> String {
    match time.as_micros() {
        0..1_000 => "under 1 ms".into(),
        micros => format!("{} ms", format::count(((micros + 500) / 1_000) as usize)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_middle_time_is_shown_in_milliseconds() {
        let ms = Duration::from_millis;
        assert_eq!(median(vec![ms(90), ms(2), ms(3), ms(1), ms(2)]), Some(ms(2)));
        assert_eq!(median(Vec::new()), None);
        assert_eq!(milliseconds(Duration::from_micros(999)), "under 1 ms");
        assert_eq!(milliseconds(Duration::from_micros(2_500)), "3 ms");
        assert_eq!(milliseconds(ms(1_200)), "1,200 ms");
    }
}
