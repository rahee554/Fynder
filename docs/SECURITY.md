<p>
  <a href="../README.md"><picture><source media="(prefers-color-scheme: dark)" srcset="../assets/brand/logo-dark.svg"><img src="../assets/brand/logo.svg" alt="Fynder" height="28"></picture></a>
</p>

[Documentation](README.md) · [Project](../README.md)

# Safety and privacy
Least privilege; per-user data and no telemetry. Do not expose protected filenames, cross-user index or inaccessible directories. ACL changes invalidate permission caches; recheck on display/action, fail closed. No general key logging, clipboard collection, injection, network listener or credential storage. Explicit opt-in indexing for network/removable roots. Treat filenames, shortcuts, query and network results as untrusted. Pass paths as typed arguments, no shell concatenation; custom command templates require user configuration and preview/confirmation for risky actions. Never execute search text automatically. Recycle-bin delete with confirmation; no permanent deletion by default. Signed installer/update artifacts if update feature added; no silent privileged installation. Check dependencies and licenses, unsafe Win32 calls narrowly audited, bounds checked, fuzz journal/parser/IPC. Test malicious filenames, UNC, reparse points, ACLs, symlinks, shell metacharacters, privilege boundaries and stale results. Separate reviewer from implementer; high/critical findings block release, fixes re-reviewed. No testing destructive actions against real user files; fixtures/VM only.
