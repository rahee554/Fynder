# Development and release scripts
- `env.ps1`, `env.sh`: point cargo at the shared Rust root of this machine, if there is one. Load with `. scripts\env.ps1` or `. scripts/env.sh [lane]`.
- `package.ps1`: release build, portable zip and installer. See [docs/PACKAGING.md](../docs/PACKAGING.md).
- `debug.ps1`: builds Fynder and runs it in place of the installed one, with its index and settings. `-Release` for a fast build.
- `screenshots.ps1`: pictures for the README and the website, from sample files. See [CONTRIBUTING.md](../CONTRIBUTING.md).
- `licenses.py`: writes `THIRD-PARTY-LICENSES.txt`.
- `test-installer.ps1`: installs, upgrades and uninstalls Fynder. For a throwaway machine.
- `test-update.ps1`: lets Fynder update itself, installed and portable, from a small local server. For a throwaway machine; group `update` of the workflow Live.
- `latest-json.py`: writes `latest.json` for the website from the latest release (workflow Pages).
- `test-live.ps1`: uses Fynder with real keys and clicks. It takes over the desktop, so it is for a throwaway machine too. The workflow Live runs it on GitHub: Actions > Live > Run workflow.
