# Same as env.ps1 for Git Bash:   . scripts/env.sh [lane]
_root="${RUST_SHARED_ROOT:-Z:/RUST}"
if [ -z "${CI:-}" ] && [ -d "$_root" ]; then
    export CARGO_HOME="$_root/cargo"
    export CARGO_TARGET_DIR="$_root/builds/swiftfind${1:+-lanes/$1}"
    if [ -x "$_root/tools/bin/sccache.exe" ]; then
        export SCCACHE_DIR="$_root/cache/sccache" SCCACHE_CACHE_SIZE=20G
        export RUSTC_WRAPPER="$_root/tools/bin/sccache.exe"
    fi
fi
unset _root
