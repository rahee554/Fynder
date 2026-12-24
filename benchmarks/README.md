# Benchmarks

`crates/bench` measures `crates/index-engine`. Targets are in `docs/QUALITY.md`.

```
. scripts/env.sh <lane>
cargo build --release -p bench
"$CARGO_TARGET_DIR/release/bench" synth --records 100000,1000000,5000000 --out benchmarks/results/<name>.json
"$CARGO_TARGET_DIR/release/bench" real     # exit code 2 until the provider of SF-06 exists
```

Options (defaults): `--seed 1 --runs 200 --warmup 20 --bursts 200 --key-ms 20 --batches 100
--idle-secs 20`. A debug build writes a file only with `--allow-debug`, and marks it.

Index files go to `%TEMP%\fynder-bench-*`, removed at the end, also after an error (not after
Ctrl+C or a killed process).

## What the numbers mean

- The data is made up (`crates/bench/src/synth.rs`), deterministic per seed, split 3:1 over the
  drives `C:` and `D:`. Nothing is read from a real drive: the numbers say nothing about NTFS
  enumeration, the USN journal or disk speed.
- Each size runs in two fresh processes: `index` (first scan, one drive after the other) and `serve`
  (reopen the snapshots, then queries, typing, memory, idle CPU, journal churn).
- First index time includes making up the entries; the generator's own time is listed beside it.
- Reopen is a new process with the snapshot files still in the Windows file cache: not a cold boot.
- A query time is `Engine::search` plus `resolve_all` of the first 50 hits, with the engine's default
  options (limit 100, fuzzy on, default thread count). No parsing, IPC or drawing.
- Typing: the time from sending the last key's query to its result, while earlier keys' searches
  are cancelled.
- Change to searchable: from handing a batch to `poll` until `Engine::lookup` finds its last entry.
- Memory is of the `index` process right after the first scan and of the `serve` process after all
  queries. "Mapped index" is the size of the snapshot files, not the resident part of the mapping.
- Idle CPU is process time over the window, in percent of one core. Windows counts it in steps of
  about 15.6 ms, and the scripted provider is not the journal reader.
- `noisy: true`: compilers or linkers were running before or after a size. Such numbers are not
  final. Regressions (10 % on p95) can only be judged on repeated quiet runs.
