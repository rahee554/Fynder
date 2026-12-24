# Build environment. Dot-source it before running cargo:   . .\scripts\env.ps1 [-Lane sf-05]
#
# On a machine with a shared Rust root (RUST_SHARED_ROOT, else Z:\RUST) it points cargo at the shared
# registry, an sccache compile cache and a build folder outside the repository, so that finished
# dependencies are reused by every worktree and project. Without such a root (CI, other machines) it
# changes nothing and cargo uses its defaults. Affects the current process only.
#
# -Lane gives a parallel build (one per worktree) its own target folder; sccache fills it quickly.
param([ValidatePattern('^[A-Za-z0-9_-]*$')][string]$Lane = '')
$root = if ($env:RUST_SHARED_ROOT) { $env:RUST_SHARED_ROOT } else { 'Z:\RUST' }
if ($env:CI -or -not (Test-Path -LiteralPath $root -PathType Container)) { return }
$env:CARGO_HOME = "$root\cargo"
$env:CARGO_TARGET_DIR = if ($Lane) { "$root\builds\swiftfind-lanes\$Lane" } else { "$root\builds\swiftfind" }
$sccache = "$root\tools\bin\sccache.exe"
if (Test-Path -LiteralPath $sccache) {
    $env:SCCACHE_DIR = "$root\cache\sccache"
    $env:SCCACHE_CACHE_SIZE = '20G'
    $env:RUSTC_WRAPPER = $sccache
}
