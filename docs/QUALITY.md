<p>
  <a href="../README.md"><picture><source media="(prefers-color-scheme: dark)" srcset="../assets/brand/logo-dark.svg"><img src="../assets/brand/logo.svg" alt="Fynder" height="28"></picture></a>
</p>

[Documentation](README.md) · [Project](../README.md)

# Quality and benchmarks
Targets, not measurements: warm activation p95 <=50ms; warm scoped query p95 <=20ms and global <=50ms at 1M records; first visible results <=75ms p95; idle CPU <=0.5% averaged 5 minutes; core private working set target <=50 MiB excluding active large index mappings (report total working set, private bytes and committed/mapped bytes separately); initial index throughput and disk footprint recorded, no fabricated promises. Test 100k/1M/5M synthetic records, realistic file names, cold/warm startup, hot/cold folders, global/scoped, burst typing, journal churn, removable/network disconnect. Record hardware, Windows build, Rust version, app versions, power mode, dataset, repetitions, p50/p95/p99, memory and CPU. Compare Listary/Everything on same Windows machine and equivalent indexed scopes only if installed by authorized owner; no claim faster until measured. Regression threshold 10% p95 on stable repeated baseline; investigate noisy runs. Gates: cargo fmt --check, cargo clippy --workspace --all-targets -- -D warnings, cargo test --workspace, cargo build --release, parser/ACL tests, Windows VM smoke, install/uninstall and restart recovery, UI keyboard/DPI, security review. Linux portable tests do not establish Windows behavior. Save raw results under benchmarks/results/ and summarize docs/STATUS.md.
