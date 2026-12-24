//! Builds the Pinyin table of `src/pinyin.rs` from the `pinyin` crate (MIT), so that only the table
//! ends up in the program: one `u16` per Unified Ideograph naming its set of toneless readings.
use pinyin::ToPinyinMulti;
use std::collections::{BTreeSet, HashMap};
use std::fmt::Write;

/// Readings kept per character, most common first.
const MAX_READINGS: usize = 4;

/// The toneless spellings somebody may type for one reading.
fn spellings(plain: &str) -> Vec<String> {
    let s = plain.replace('ü', "v");
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_lowercase()) {
        return Vec::new();
    }
    // `lüe` is typed `lve` or `lue`.
    match s.strip_suffix("ve") {
        Some(start) => vec![format!("{start}ue"), s],
        None => vec![s],
    }
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let chars: Vec<Vec<String>> = (0x4E00u32..=0x9FFF)
        .map(|code| {
            let mut out: Vec<String> = Vec::new();
            let readings = char::from_u32(code).and_then(|c| c.to_pinyin_multi());
            for reading in readings.into_iter().flatten() {
                for s in spellings(reading.plain()) {
                    if out.len() < MAX_READINGS && !out.contains(&s) {
                        out.push(s);
                    }
                }
            }
            out
        })
        .collect();

    let syllables: Vec<&String> = chars.iter().flatten().collect::<BTreeSet<_>>().into_iter().collect();
    let ids: HashMap<&String, u16> = syllables.iter().copied().zip(0..).collect();
    // Set 0: no reading.
    let mut sets = vec![[u16::MAX; MAX_READINGS]];
    let mut seen = HashMap::from([(sets[0], 0u16)]);
    let table: Vec<u16> = chars
        .iter()
        .map(|readings| {
            let mut set = [u16::MAX; MAX_READINGS];
            for (slot, s) in set.iter_mut().zip(readings) {
                *slot = ids[s];
            }
            *seen.entry(set).or_insert_with(|| {
                sets.push(set);
                (sets.len() - 1) as u16
            })
        })
        .collect();

    let mut out = String::new();
    writeln!(out, "static SYLLABLES: [&str; {}] = {syllables:?};", syllables.len()).unwrap();
    writeln!(out, "static SETS: [[u16; {MAX_READINGS}]; {}] = {sets:?};", sets.len()).unwrap();
    writeln!(out, "static CHARS: [u16; {}] = {table:?};", table.len()).unwrap();
    let path = std::path::Path::new(&std::env::var_os("OUT_DIR").unwrap()).join("pinyin_table.rs");
    std::fs::write(path, out).unwrap();
}
