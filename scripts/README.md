# Development and release scripts
- `env.ps1`, `env.sh`: point cargo at the shared Rust root of this machine, if there is one. Load with `. scripts\env.ps1` or `. scripts/env.sh [lane]`.
- `package.ps1`: release build, portable zip and installer. See [docs/PACKAGING.md](../docs/PACKAGING.md).
- `screenshots.ps1`: pictures for the README and the website, from sample files. See [CONTRIBUTING.md](../CONTRIBUTING.md).
- `licenses.py`: writes `THIRD-PARTY-LICENSES.txt`.
- `test-installer.ps1`: installs, upgrades and uninstalls Fynder. For a throwaway machine.
- `test-live.ps1`: uses Fynder with real keys and clicks. It takes over the desktop, so it is for a throwaway machine too. The workflow Live runs it on GitHub: Actions > Live > Run workflow.
