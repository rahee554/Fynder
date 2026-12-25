<p>
  <a href="README.md"><picture><source media="(prefers-color-scheme: dark)" srcset="assets/brand/logo-dark.svg"><img src="assets/brand/logo.svg" alt="Fynder" height="34"></picture></a>
</p>

[Project](README.md) · [Documentation](docs/README.md)

# Security policy

Fynder is at version 0.2, a public preview.

## Reporting a vulnerability

Please do not open a public issue for a security problem. Report it privately:

1. Open the repository's **Security** tab on GitHub.
2. Choose **Report a vulnerability**. This uses GitHub private vulnerability reporting.
3. Describe the problem, the Windows build, the Fynder version or commit, and the steps to reproduce it. A small test file or script is ideal. Use fixtures or a virtual machine, not files you care about.

We will acknowledge the report and discuss it with you in the private advisory, and credit you there if you wish.

## Scope

In scope:

- The keyboard hook and any code that reads keyboard or focus state.
- The elevated helper of the turbo scan and its named pipes.
- Automatic updates: how a new version is found, downloaded, checked and installed.
- The index files: how they are read, validated and stored.
- Custom commands and action templates, including argument handling and confirmation.
- Handling of file names, shortcuts, queries and network results, which are all treated as untrusted.
- Access checks: showing or acting on an item the user cannot access.
- Anything that sends data off the machine or collects telemetry.

Out of scope:

- Problems that need an attacker who already runs code as the same user, unless Fynder widens that access.
- Reports from automated scanners without a working reproduction.
- Issues in third-party software that Fynder does not ship or configure.

## Supported versions

Only the latest release is supported. Fixes are made on the default branch and released as a new version.
