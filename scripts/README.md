# Development and release scripts
- `env.ps1`, `env.sh`: point cargo at the shared Rust root of this machine, if there is one. Load with `. scripts\env.ps1` or `. scripts/env.sh [lane]`.
- `package.ps1`: release build, portable zip and installer. See [docs/PACKAGING.md](../docs/PACKAGING.md).
