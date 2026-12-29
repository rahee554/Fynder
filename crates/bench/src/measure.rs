//! The two phases of a synthetic run: index a new drive, then serve a restarted engine.
use crate::synth::{self, Entry, Journal, Rng, Synth, CHURN_DIR};
use crate::{sys, Options};
use index_engine::{
    Change, Engine, EngineConfig, Exclusions, OwnedEntry, ScopeStatus, SearchOptions, SortKey, VolumeState,
};
use search_core::cancel::CancelSource;
use search_core::parser::{parse, ParseContext};
use search_core::{CancelToken, Query};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

/// Hits that are turned into paths, as for a first page of results.
const SHOWN: usize = 50;
const TIMEOUT: Duration = Duration::from_secs(900);
/// The word that the typing test enters.
const TYPED: &str = "quarterly";

/// Nearest-rank percentile of a sorted list; 0 for an empty one.
fn percentile(sorted: &[u64], p: f64) -> u64 {
    let rank = (p / 100.0 * sorted.len() as f64).ceil() as usize;
    sorted.get(rank.clamp(1, sorted.len().max(1)) - 1).copied().unwrap_or(0)
}

fn spread(mut us: Vec<u64>) -> Value {
    us.sort_unstable();
    let at = |p| percentile(&us, p);
    json!({ "n": us.len(), "p50_us": at(50.0), "p95_us": at(95.0), "p99_us": at(99.0), "max_us": at(100.0) })
}

fn line(name: &str, s: &Value, note: &str) {
    let n = |k: &str| s[k].as_u64().unwrap_or(0);
    println!(
        "{name:<28} {:>9} {:>9} {:>9} {:>9}  {note}",
        n("p50_us"),
        n("p95_us"),
        n("p99_us"),
        n("max_us")
    );
}

fn header(title: &str) {
    println!("{title:<28} {:>9} {:>9} {:>9} {:>9}", "p50 us", "p95 us", "p99 us", "max us");
}

fn micros(t: Instant) -> u64 {
    t.elapsed().as_micros() as u64
}

fn memory() -> Value {
    sys::memory().map_or(Value::Null, |m| {
        json!({
            "working_set_bytes": m.working_set,
            "private_bytes": m.private_bytes,
            "private_working_set_bytes": m.private_working_set,
        })
    })
}

fn print_memory(when: &str, m: &Value, mapped: u64) {
    let mib = |v: &Value| v.as_u64().map_or("n/a".to_string(), |b| format!("{:.1}", b as f64 / 1048576.0));
    println!(
        "memory {when}: working set {} MiB, private bytes {} MiB, private working set {} MiB, \
         mapped index {:.1} MiB",
        mib(&m["working_set_bytes"]),
        mib(&m["private_bytes"]),
        mib(&m["private_working_set_bytes"]),
        mapped as f64 / 1048576.0
    );
}

/// The records of a size, split over two drives.
fn drives(records: u64, o: &Options, journals: [Arc<Journal>; 2]) -> [Synth; 2] {
    let second = records / 4;
    let [c, d] = journals;
    [synth_drive("C:", 1, o.seed, records - second, c), synth_drive("D:", 2, o.seed ^ 0x5EED, second, d)]
}

fn synth_drive(root: &str, key: u64, seed: u64, records: u64, journal: Arc<Journal>) -> Synth {
    let info = synth::volume(root, key);
    Synth { info, seed, records, journal, journaled: true, changed: 0 }
}

/// Indexes one drive without a change journal, or reads it again over the saved index, and reports
/// the time and the private memory that this took.
pub fn scan(records: u64, changed: u64, dir: &Path, o: &Options) -> Result<Value, String> {
    let mut provider = synth_drive("C:", 1, o.seed, records, Default::default());
    (provider.journaled, provider.changed) = (false, changed);
    let e = engine(dir)?;
    let snapshots = snapshot_number(dir);
    let before = sys::memory().ok_or("memory counters")?;
    let slot = e.add_volume(Box::new(provider)).map_err(|e| e.to_string())?;
    // A saved index is Ready before the scan has even started, so wait for the scan itself.
    let until = Instant::now() + TIMEOUT;
    let seconds = loop {
        let status = e.status().into_iter().find(|s| s.slot == slot).ok_or("volume gone")?;
        match (status.last_scan, status.state) {
            (Some(t), VolumeState::Ready) => break t.as_secs_f64(),
            (_, VolumeState::Failed(why)) => return Err(format!("indexing failed: {why}")),
            _ if Instant::now() > until => return Err("indexing timed out".into()),
            _ => std::thread::sleep(Duration::from_millis(1)),
        }
    };
    let indexed: u64 = e.status().iter().map(|s| s.records as u64).sum();
    let ready = sys::memory().ok_or("memory counters")?;
    e.shutdown();
    let after = sys::memory().ok_or("memory counters")?;
    let written = snapshot_number(dir) != snapshots;
    let extra = after.peak_private_bytes.saturating_sub(before.private_bytes);
    let mib = |b: u64| b as f64 / 1048576.0;
    println!(
        "{records} records, {changed} permille changed: {seconds:.3} s, peak extra private {:.1} MiB \
         ({:.1} bytes/record), private after {:.1} MiB, new snapshot: {written}",
        mib(extra),
        extra as f64 / indexed.max(1) as f64,
        mib(ready.private_bytes)
    );
    Ok(json!({
        "records": indexed,
        "changed_permille": changed,
        "seconds": seconds,
        "private_before_bytes": before.private_bytes,
        "peak_private_bytes": after.peak_private_bytes,
        "peak_extra_private_bytes": extra,
        "private_ready_bytes": ready.private_bytes,
        "snapshot_written": written,
    }))
}

fn engine(dir: &Path) -> Result<Engine, String> {
    let config = EngineConfig {
        data_dir: dir.to_path_buf(),
        // Every generated record is wanted: results stay comparable with earlier ones.
        exclusions: Exclusions { smart: false, ..Default::default() },
        high_priority: Vec::new(),
        low_priority: Vec::new(),
        search_threads: 0,
    };
    Engine::new(config, |_| {}).map_err(|e| format!("engine: {e}"))
}

fn wait_ready(e: &Engine, slot: u16) -> Result<(), String> {
    let until = Instant::now() + TIMEOUT;
    loop {
        match e.status().into_iter().find(|s| s.slot == slot).map(|s| s.state) {
            Some(VolumeState::Ready) => return Ok(()),
            Some(VolumeState::Failed(why)) => return Err(format!("indexing failed: {why}")),
            _ if Instant::now() > until => return Err("indexing timed out".into()),
            _ => std::thread::sleep(Duration::from_millis(1)),
        }
    }
}

fn mapped_bytes(e: &Engine) -> u64 {
    e.status().iter().map(|s| s.file_bytes).sum()
}

/// First scan of both drives, one after the other.
pub fn index(records: u64, dir: &Path, o: &Options) -> Result<Value, String> {
    let providers = drives(records, o, Default::default());
    // How much of the index time is spent making up the data.
    let started = Instant::now();
    for p in &providers {
        let mut bytes = 0usize;
        synth::generate(p.seed, p.records, &mut |e: Entry| bytes += e.name.len());
        std::hint::black_box(bytes);
    }
    let generator = started.elapsed().as_secs_f64();

    let e = engine(dir)?;
    let mut seconds = 0.0;
    for p in providers {
        let started = Instant::now();
        let slot = e.add_volume(Box::new(p)).map_err(|e| e.to_string())?;
        wait_ready(&e, slot)?;
        seconds += started.elapsed().as_secs_f64();
    }
    let indexed: u64 = e.status().iter().map(|s| s.records as u64).sum();
    let bytes = mapped_bytes(&e);
    let memory = memory();
    e.shutdown();
    let rate = indexed as f64 / seconds;
    let per_record = bytes as f64 / indexed.max(1) as f64;
    println!(
        "first index: {indexed} records in {seconds:.3} s ({rate:.0} records/s; the generator alone \
         takes {generator:.3} s), {bytes} index bytes, {per_record:.1} bytes/record"
    );
    print_memory("after first index", &memory, bytes);
    Ok(json!({
        "records": indexed,
        "seconds": seconds,
        "records_per_second": rate,
        "generator_only_seconds": generator,
        "index_file_bytes": bytes,
        "bytes_per_record": per_record,
        "memory": memory,
    }))
}

fn query(text: &str) -> Result<Query, String> {
    parse(text, &ParseContext::default()).map_err(|e| format!("{text}: {}", e.0))
}

/// One search as the launcher does it. Returns the number of matches.
fn search(e: &Engine, q: &Query, opts: &SearchOptions, cancel: &CancelToken) -> usize {
    let found = e.search(q, opts, cancel);
    std::hint::black_box(e.resolve_all(&found.hits[..found.hits.len().min(SHOWN)]));
    found.total
}

fn cases(e: &Engine, o: &Options) -> Result<Value, String> {
    let newest = || SearchOptions { sort: SortKey::Modified, descending: true, ..Default::default() };
    let rows: [(&str, &str, SearchOptions); 14] = [
        ("one letter", "e", Default::default()),
        ("two letters", "re", Default::default()),
        ("common word", "report", Default::default()),
        ("rare word", "zephyr", Default::default()),
        ("two terms", "report budget", Default::default()),
        ("extension filter", "ext:pdf", Default::default()),
        // Also finds the files in folders with that name.
        ("word and extension", "report *.pdf", Default::default()),
        ("folder scope", r"C:\Projects\ parser", Default::default()),
        ("drive scope (2 volumes)", "D: report", Default::default()),
        ("no match, rare letters", "qzxvkj", Default::default()),
        // Every name passes the character mask of these, so the fuzzy pass does its work.
        ("no match, common letters", "tsrenaio", Default::default()),
        ("abbreviation", "qsum", Default::default()),
        ("size and date filters", "size:>1mb modified:2025..", Default::default()),
        ("sort by date", "report", newest()),
    ];
    header("query");
    let mut out = Vec::new();
    for (name, text, opts) in rows {
        let q = query(text)?;
        let first = e.search(&q, &opts, &CancelToken::never());
        if first.scope != ScopeStatus::Ok {
            return Err(format!("{name}: scope {:?}", first.scope));
        }
        let (total, volumes) = (first.total, first.touched.len());
        for _ in 0..o.warmup {
            search(e, &q, &opts, &CancelToken::never());
        }
        let times = (0..o.runs).map(|_| {
            let t = Instant::now();
            search(e, &q, &opts, &CancelToken::never());
            micros(t)
        });
        let mut row = spread(times.collect());
        line(name, &row, &format!("{total} matches, {volumes} volume(s)"));
        (row["case"], row["query"]) = (json!(name), json!(text));
        (row["matches"], row["volumes"]) = (json!(total), json!(volumes));
        out.push(row);
    }
    Ok(Value::Array(out))
}

/// Types a word key by key; every key cancels the search before it.
fn bursts(e: &Engine, o: &Options) -> Result<Value, String> {
    let keys = (1..=TYPED.len()).map(|n| query(&TYPED[..n])).collect::<Result<Vec<_>, _>>()?;
    let source = CancelSource::default();
    let (send, inbox) = mpsc::channel::<(usize, CancelToken)>();
    let (done, results) = mpsc::channel::<Instant>();
    let mut times = Vec::new();
    let mut cancelled = 0u64;
    std::thread::scope(|s| -> Result<(), String> {
        let (keys, cancelled) = (&keys, &mut cancelled);
        s.spawn(move || {
            for (at, token) in inbox {
                search(e, &keys[at], &SearchOptions::default(), &token);
                if token.is_cancelled() {
                    *cancelled += 1;
                } else if at + 1 == keys.len() && done.send(Instant::now()).is_err() {
                    break;
                }
            }
        });
        let result = (0..o.warmup.min(5) + o.bursts).try_for_each(|burst| {
            let mut last = Instant::now();
            for at in 0..keys.len() {
                if at > 0 {
                    std::thread::sleep(Duration::from_millis(o.key_ms));
                }
                last = Instant::now();
                send.send((at, source.next())).map_err(|e| e.to_string())?;
            }
            let answered = results.recv_timeout(TIMEOUT).map_err(|e| e.to_string())?;
            if burst >= o.warmup.min(5) {
                times.push(answered.duration_since(last).as_micros() as u64);
            }
            Ok(())
        });
        drop(send);
        result
    })?;
    let mut row = spread(times);
    line("typing, last key to result", &row, &format!("{cancelled} searches cancelled"));
    (row["word"], row["key_interval_ms"]) = (json!(TYPED), json!(o.key_ms));
    row["cancelled_searches"] = json!(cancelled);
    Ok(row)
}

fn idle(o: &Options) -> Value {
    let (before, started) = (sys::cpu_time(), Instant::now());
    std::thread::sleep(Duration::from_secs(o.idle_secs));
    let (after, wall) = (sys::cpu_time(), started.elapsed());
    let used = before.zip(after).map(|(b, a)| a.saturating_sub(b));
    let percent = used.map(|u| u.as_secs_f64() / wall.as_secs_f64() * 100.0);
    match percent {
        Some(p) => println!("idle CPU: {p:.3} % of one core over {} s", wall.as_secs()),
        None => println!("idle CPU: not available"),
    }
    json!({
        "window_s": wall.as_secs_f64(),
        "cpu_time_us": used.map(|u| u.as_micros() as u64),
        "percent_of_one_core": percent,
    })
}

struct Live {
    id: u64,
    parent: u64,
    name: String,
}

fn upsert(f: &Live) -> Change {
    Change::Upsert(OwnedEntry {
        id: f.id,
        parent: f.parent,
        name: f.name.encode_utf16().collect(),
        size: Some(1_000),
        modified: Some(1_790_000_000),
        flags: 0,
    })
}

/// Every batch: 40 creates, 30 renames, 30 deletes, half of the latter two on files that were in the
/// snapshot (`base`), plus one marker whose arrival is timed.
fn churn(
    e: &Engine,
    journal: &Journal,
    mut base: Vec<Live>,
    first_id: u64,
    o: &Options,
) -> Result<Value, String> {
    let mut rng = Rng::new(o.seed ^ 0xC0FFEE);
    let mut made: Vec<Live> = Vec::new();
    let mut id = first_id;
    let mut new_file = |name: String| {
        id += 1;
        Live { id, parent: CHURN_DIR, name }
    };
    let stop = AtomicBool::new(false);
    let report = query("report")?;
    let (mut delays, mut missing, mut applied) = (Vec::new(), 0u64, 0u64);
    let during = std::thread::scope(|s| -> Result<Vec<u64>, String> {
        let queries = s.spawn(|| {
            let mut times = Vec::new();
            while !stop.load(Relaxed) {
                let t = Instant::now();
                search(e, &report, &SearchOptions::default(), &CancelToken::never());
                times.push(micros(t));
            }
            times
        });
        let result = (0..o.batches).try_for_each(|batch| {
            let mut changes = Vec::new();
            for i in 0..40 {
                let f = new_file(format!("report draft {batch}-{i}.docx"));
                changes.push(upsert(&f));
                made.push(f);
            }
            for i in 0..30 {
                let from = if i % 2 == 0 && !base.is_empty() { &mut base } else { &mut made };
                let at = rng.below(from.len() as u64) as usize;
                if let Some(f) = from.get_mut(at) {
                    f.name = format!("renamed {batch}-{i} {}", f.name);
                    changes.push(upsert(f));
                }
            }
            for i in 0..30 {
                let from = if i % 2 == 0 && !base.is_empty() { &mut base } else { &mut made };
                if !from.is_empty() {
                    let f = from.swap_remove(rng.below(from.len() as u64) as usize);
                    changes.push(Change::Delete(f.id));
                }
            }
            let marker = format!("marker-{batch}-end.txt");
            changes.push(upsert(&new_file(marker.clone())));
            applied += changes.len() as u64;
            let path = format!(r"C:\Churn\{marker}");
            let t = Instant::now();
            journal.push(changes);
            while e.lookup(&path).is_none() {
                if t.elapsed() > Duration::from_secs(60) {
                    return Err(format!("{path} never became searchable"));
                }
                std::thread::sleep(Duration::from_micros(200));
            }
            delays.push(micros(t));
            // The lookup is cheap; a real search has to agree.
            let found =
                e.search(&query(&format!("\"{marker}\""))?, &SearchOptions::default(), &CancelToken::never());
            missing += u64::from(found.total != 1);
            std::thread::sleep(Duration::from_millis(20));
            Ok(())
        });
        stop.store(true, Relaxed);
        let times = queries.join().map_err(|_| "query thread failed".to_string())?;
        result.map(|()| times)
    })?;
    let during = spread(during);
    let delay = spread(delays);
    line("\"report\" during churn", &during, &format!("{} queries", during["n"]));
    line("change to searchable", &delay, &format!("{applied} changes, {missing} markers not found"));
    Ok(json!({
        "batches": o.batches,
        "changes": applied,
        "query_during_churn": during,
        "change_to_searchable": delay,
        "markers_not_found_by_search": missing,
    }))
}

/// Highest snapshot number in the folder: it grows when the engine compacts or rescans.
fn snapshot_number(dir: &Path) -> Option<u32> {
    let entries = std::fs::read_dir(dir).ok()?;
    let number = |name: String| name.strip_suffix(".idx")?.rsplit('-').next()?.parse().ok();
    entries.flatten().filter_map(|f| number(f.file_name().into_string().ok()?)).max()
}

/// A restarted engine on the saved snapshots: reopen, queries, typing, memory, idle, churn.
pub fn serve(records: u64, dir: &Path, o: &Options) -> Result<Value, String> {
    let journal = Arc::new(Journal::default());
    let providers = drives(records, o, [journal.clone(), Default::default()]);
    // Some files of C: for the churn to rename and delete, and the first id that is free there.
    let (mut base, mut last_id) = (Vec::new(), 0);
    let every = (providers[0].records / 4_000).max(1);
    synth::generate(providers[0].seed, providers[0].records, &mut |f: Entry| {
        last_id = f.id;
        if !f.dir && f.id.is_multiple_of(every) {
            base.push(Live { id: f.id, parent: f.parent, name: f.name.to_string() });
        }
    });
    let first = query("report")?;
    let snapshots = snapshot_number(dir);

    let started = Instant::now();
    let e = engine(dir)?;
    for p in providers {
        e.add_volume(Box::new(p)).map_err(|e| e.to_string())?;
    }
    loop {
        let found = e.search(&first, &SearchOptions::default(), &CancelToken::never());
        // Both drives must answer, not just the faster one.
        if found.scope == ScopeStatus::Ok && found.touched.len() == 2 && found.total > 0 {
            std::hint::black_box(e.resolve_all(&found.hits[..found.hits.len().min(SHOWN)]));
            break;
        }
        if started.elapsed() > TIMEOUT {
            return Err("the saved index never answered".into());
        }
        std::thread::yield_now();
    }
    let reopen = micros(started);
    println!("reopen to first answer (new process, warm file cache): {:.3} ms", reopen as f64 / 1000.0);

    let queries = cases(&e, o)?;
    let typing = bursts(&e, o)?;
    if e.status().iter().any(|s| s.scanned != 0) || snapshot_number(dir) != snapshots {
        return Err("the saved index was rebuilt instead of reopened".into());
    }
    let mapped = mapped_bytes(&e);
    let memory = memory();
    print_memory("after reopen and queries", &memory, mapped);
    let idle = idle(o);
    header("journal churn");
    let mut churn = churn(&e, &journal, base, last_id, o)?;
    let compactions = snapshot_number(dir).zip(snapshots).map(|(a, b)| a.saturating_sub(b));
    println!("snapshots written during churn: {compactions:?}");
    churn["snapshots_written"] = json!(compactions);
    e.shutdown();
    Ok(json!({
        "reopen_to_first_answer_us": reopen,
        "queries": queries,
        "typing": typing,
        "memory": memory,
        "mapped_index_bytes": mapped,
        "idle": idle,
        "churn": churn,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nearest_rank() {
        let list: Vec<u64> = (1..=200).collect();
        assert_eq!(percentile(&list, 50.0), 100);
        assert_eq!(percentile(&list, 95.0), 190);
        assert_eq!(percentile(&list, 99.0), 198);
        assert_eq!(percentile(&list, 100.0), 200);
        assert_eq!(percentile(&list, 0.0), 1);
        assert_eq!(percentile(&[7], 95.0), 7);
        assert_eq!(percentile(&[], 95.0), 0);
    }
}
