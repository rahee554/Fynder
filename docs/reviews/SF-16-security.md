# SF-16: security review, round 1

Reviewed: `a5ae8e7` (sf-13-integration). Reviewer did not write any of the code; no product code was changed.
Method: reading, plus five small tests (appendix) in temp folders. Nothing was elevated, launched, hooked or
sent, and no network host was contacted by the tests.

"Proved" means a test ran and showed it. "By reading" means it was not executed.

**Result: 1 high, 5 medium, 11 low.** By docs/SECURITY.md the high finding blocks a release.

## High

### H1. A search result can make Windows log on to a stranger's server
`crates/windows-platform/src/shell/icons.rs:180-217` (`shortcut_is_remote`, `icon_for_path`), `:253`, `:400-420`

- **Attack:** a downloaded or unzipped `.lnk`, `.url` or customised folder names an icon on
  `\\attacker\share\x.ico`. As soon as it appears as a row in the launcher or bar, the icon loader asks the
  shell for its icon, and the shell opens that path. Windows then offers the user's NTLM credentials to the
  server. No click is needed; the file can be anywhere in the index, not only in a folder the user opened.
- **Why nothing stops it:** only the *target* of a `.lnk` is checked. Its icon location is not. `.url` files
  are not checked at all, and folders with the read-only or system attribute go straight to the shell, which
  honours `desktop.ini`.
- **Proved:** `shortcut_is_remote` returns `false` for a `.lnk` with a local target and the icon
  `\\host.invalid\s\x.ico`. With a local marker icon, `icon_for_path` returned the marker for the `.lnk`
  (`IconLocation`), the `.url` (`IconFile`) and the folder (`desktop.ini` `IconResource`).
- **Not run:** the last step, an actual connection to a UNC host, because it would contact the network.
- **Fix:** use the type icon for `.url` files and for customised folders, unless the icon path is read first
  and is local. For `.lnk` also call `GetIconLocation`, expand environment variables, and use the type icon
  when it is UNC, on a remote drive or unreadable. Apply the same check in `icon_for_app`, which already goes
  through `icon_for_path` for paths.

## Medium

### M1. The mark "this index holds protected names" is kept apart from the index and fails open
`crates/app/src/core.rs:105`, `:123`, `:168`, `:601-603`; `crates/index-engine/src/base.rs:83-91`;
`crates/index-engine/src/engine.rs:530-564`; `crates/launcher-core/src/settings.rs:388-400`

- **Failure:** after a turbo scan, the only thing that turns on access checks is `elevated_scan` in
  `settings.json`. The snapshot has no such mark. If settings are missing, damaged, reset, or merely locked
  by a backup or virus scanner at start, defaults are used. The elevated snapshot is then loaded and names in
  folders the user may not open are shown in results, suggestions and counts. `Core::start` drops the
  `LoadNote`, so nobody is told, and the next settings change overwrites the file.
- The flag is also written late: `change_settings` saves on another thread (`core.rs:175`) and a failed save
  only shows a notice, while the elevated scan goes ahead.
- **Proved:** `Settings::load` on a file opened without sharing returns `Unreadable` and defaults: no
  volumes, so not strict. The engine test shows elevated names served again after a restart with nothing in
  the snapshot to tell them apart. The two were not run together through `Core`.
- **Fix:** store an "elevated" bit in the snapshot header, keep it through compaction, expose it in
  `VolumeStatus` and derive strictness from it. The settings entry is then not needed.

### M2. "Rebuild" right after a turbo scan can turn the access checks off for good
`crates/index-engine/src/engine.rs:604-612`; `crates/app/src/core.rs:397-421`

- **Failure:** `scan()` empties the inbox before it starts and ignores a `Rebuild` found there
  (`Next::Scan(None)` falls into `_ => {}`). With `ScanWith` then `Rebuild` queued behind a busy worker, only
  the elevated scan runs. The watcher in `rebuild` sees `Ready` with a new `last_scan` and concludes that its
  own scan finished, so it sets `elevated_scan = false` on an index full of protected names.
- **Proved (engine half):** with both commands queued, the volume's own scan did not run and the elevated
  name was in the index with state `Ready`. The watcher half is by reading.
- The window is short (the worker must be busy), but the result is permanent.
- **Fix:** M1 closes it. Also let the later command win in `scan()`: on `Next::Scan(None)` drop `source`.

### M3. Protected names are readable in the index files
`crates/index-engine/src/engine.rs:674-692`; `crates/app/src/core.rs:443-466`

- **Failure:** the elevated scan writes every name on the drive to `%LOCALAPPDATA%\Fynder\index\*.idx`, which
  the user owns. Any program of that user can read the names in other people's profiles and system folders
  without a prompt; the check happens only when Fynder shows a row. docs/SECURITY.md says "Do not expose
  protected filenames, cross-user index or inaccessible directories".
- **By reading.** Names, sizes and dates only; no file content.
- **Fix:** before writing, drop what lies below folders that the unelevated process can not list. If that
  costs too much, it needs an owner decision and a sentence next to the turbo button.

### M4. The turbo scan elevates a program that any of the user's programs can replace
`crates/windows-platform/src/ntfs/elevated.rs` (`launch`); docs/PACKAGING.md "What the installer changes"

- **Attack:** the installer puts `fynder.exe` in `%LOCALAPPDATA%\Programs\Fynder`, which the user can write
  to. Malware without rights swaps the exe or puts a DLL beside it, then waits for the user to press "Turbo
  scan". The prompt is expected, so it is confirmed, and the malware runs as administrator.
- **Evidence:** in a release build (lane sf-18) the exe imports `uxtheme`, `dwmapi`, `uiautomationcore`,
  `dwrite`, `comctl32` and `VCRUNTIME140`, none of which is in this PC's KnownDLLs list, and
  `DependentLoadFlags` is 0, so the program folder is searched first. The exe is unsigned, so the prompt can
  not tell a swapped one apart. No planting was attempted.
- **Fix:** offer the turbo scan only when the exe and its folder are writable by administrators alone (a per
  machine install in Program Files). Signing helps with the swap, not with the DLLs. Link with
  `/DEPENDENTLOADFLAG:0x800` in any case.

### M5. Settings that can not be read switch history back on
`crates/launcher-core/src/settings.rs:388-400`; `crates/app/src/core.rs:105-107`

- **Failure:** the same defaults as in M1 have `history_enabled = true`, so a user who turned history off is
  recorded again, silently. Drives the user had excluded are indexed again too.
- **Proved:** the locked-file test printed `history true` for a file that says `false`.
- **Fix:** act on the `LoadNote`. For `Unreadable`, retry briefly, then run with history off and do not save
  over the file. For `Corrupt`, start with history off and tell the user.

## Low

| # | Where | Finding | Fix |
| --- | --- | --- | --- |
| L1 | `shell/cmdline.rs:142-144`, `:177-190` | The batch check looks at the extension as typed. `C:\x\run` is accepted while `C:\x\run.bat` is refused, and `a&calc.txt` is passed unquoted (proved for `prepare`). If only `run.bat` exists, ShellExecute may add the extension and `cmd` would see the `&`; that launch was not run. Needs a custom action configured this way. | Require an existing file and check its real extension |
| L2 | `shell/cmdline.rs:33-57` | `,` `;` `=` separate batch arguments but are not quoted, so one file name can become several arguments | Always quote for batch and `cmd` |
| L3 | `shell/actions.rs:62`, `app/src/overlay.rs:427-432` | `execute` relies on the caller having shown `preview_command_line`; nothing in the app calls it. The administrator question shows only the title. Windows still prompts. | Show the command line in that question |
| L4 | `app/src/search.rs:220-224` | A folder the user can not list gives "No matches" if it exists and "is not in the index" if not: one can test for names | Check access to the scope first and answer "not in the index" |
| L5 | `app/src/access.rs:9` | Answers are kept for 300 s, so removed access shows for up to 5 minutes. SECURITY.md asks for a recheck. | Shorter life, clear when the window opens |
| L6 | `fs/volumes.rs:87-124`, `app/src/core.rs:283` | Every mapped network drive is opened and queried at start and on each drive change, also with network indexing off. A dead server delays this first step, and apps and local drives wait behind it (`core.rs:221-225`). By reading. | Skip `DRIVE_REMOTE` unless the user enabled it; build its entry from the letter alone |
| L7 | `app/src/preview.rs:32` | `symlink_metadata` runs for remote paths, which `preview()` avoids on purpose | Ask only when `preview()` read the file |
| L8 | `shell/preview.rs` (`image`) | Thumbnails come from `IShellItemImageFactory` in our process, so image codecs parse untrusted files. The pane must be open. | Accept and document, or isolate |
| L9 | `shell/actions.rs:683`, `shell/commands.rs:39` | The system folder for programs started as administrator comes from `%SystemRoot%`, which the parent process controls | `GetSystemDirectoryW` |
| L10 | `launcher-core/src/persist.rs:64-74`, `history.rs:95-128` | "Clear history" and the privacy switch leave `history.corrupt-<n>.json` in place. With the switch off at load, the old file also stays until the next save. | Delete these files when clearing; mark history dirty after load |
| L11 | `ntfs/elevated.rs:177`, `shell/actions.rs:184-189`, `commands.rs:242-246` | One name with `/` on a volume makes the whole turbo scan fail. The reserved names `COM¹ ² ³` and `LPT¹ ² ³` are accepted. | Skip the entry; add the names |

## Not reviewable yet
- `app/src/deep.rs` and `app/src/settings_ui.rs` are stubs. Deep search must filter through
  `search::visible`, which is private today, for rows, counts, export and icons.
- Settings import has no user interface yet. The library side is sound: size limit, validation, custom actions
  and commands arrive disabled. The caller must not take `elevated_scan` from an imported file (see M1).

## Checked and found sound (by reading unless noted)
- **Helper pipe:** random 128-bit name, first-instance flag, one instance, no remote clients, access for the
  user and Administrators only, client process id compared, server image checked by the helper,
  identification-level impersonation, strict helper arguments, idle limit, and the helper ends with the pipe.
- **Parsers:** MFT, USN, helper stream, delta file and directory records are bounds checked and entry counts
  capped. No unchecked index in an `unsafe` block was found.
- **Snapshot mapping:** opened without write sharing. memmap2 0.9.12 duplicates the handle, so the lock lasts
  as long as the mapping. Header and sections are validated and accessors are bounds checked.
- **Overlapped I/O:** pending reads are cancelled and waited for before buffers are freed.
- **Quoting:** `quote_arg` follows the C runtime rules. Placeholders are expanded once, and are refused in the
  program and in PowerShell commands.
- **Search text** is never run by itself. Fast typing plus Enter opens only the selected result. Shutdown,
  restart and sign-out ask first with Cancel selected.
- **Deleting** goes to the Recycle Bin or is refused, never permanent.
- **Web keywords:** http and https only, and the query is percent-encoded.
- **UNC in a query** only selects among indexed roots; no host is contacted by typing.
- **Keyboard hook:** keeps no text and logs nothing. It takes keys only while an Explorer, desktop or file
  dialog list has the focus, so not in password or rename fields. Injected keys pass. It gives the keyboard
  back after 1.5 s if the UI hangs. A window with copied class names only gets its own typing redirected.
- **Second instance message:** bounded, same session, well formed. It can open windows or quit, nothing more.
  Windows blocks it from lower integrity levels.
- **Explorer COM:** an answer that lies about its folder changes only the search scope. Navigation accepts
  existing absolute folders, not `shell:` names or URLs, and never presses Open or Save.
- **Names from a strict volume** are checked in the launcher, bar, suggestions and folder listing, and a
  failed check hides the row.
- **Cloud files:** the walk and watcher open with "no recall"; previews and icons skip offline files.
- **History:** while the switch is off, neither opened items nor queries are recorded (see M5 and L10).

## Dependencies
- `cargo audit` 0.23.0, 563 packages in Cargo.lock, 1659 advisories (local database of 17 December 2026, not
  refreshed): **no known vulnerabilities**, 7 "unmaintained" notices: `bincode`, `chrono`, `pin-utils`,
  `ttf-parser`, `zbus_names`, `zvariant`, `zvariant_derive`.
- In the Windows build of the app: `chrono`, `pin-utils`. The others are not.
- Licences in the Windows build (`cargo tree -p fynder`, normal dependencies): permissive (MIT, Apache-2.0,
  BSD, Zlib, BSL-1.0, Unicode-3.0 and similar), except Slint, which offers GPL-3.0, royalty-free or commercial
  terms. The royalty-free choice needs attribution; `AboutSlint` is in `settings.slint:587`, but that page is
  not wired up yet (the settings UI is a stub), so check it before release.
- `cargo deny` was not run: the repository has no `deny.toml`.

## Appendix: proof tests
Run with `. scripts/env.sh sf-16` and `cargo test -p <crate> --lib sf16 -- --nocapture --test-threads=1`:
windows-platform 3 passed, index-engine 1 passed, launcher-core 1 passed. They pass while the fault exists, so
a fix should invert them. They were removed from the source after the run.

```diff
diff --git a/crates/index-engine/src/tests.rs b/crates/index-engine/src/tests.rs
index ce2f682..6bbd6e5 100644
--- a/crates/index-engine/src/tests.rs
+++ b/crates/index-engine/src/tests.rs
@@ -737,3 +737,46 @@ fn volumes_without_a_journal_rescan_after_restart() {
     wait("old data first, then a rescan", || hits(&e, "beta").len() == 1);
     assert_eq!(s.lock().scans, 2);
 }
+
+#[test]
+fn sf16_rebuild_behind_a_turbo_scan_is_dropped() {
+    let dir = TempDir::new();
+    let s = script([entry(11, ROOT, "alpha.txt", false)]);
+    let e = engine(&dir);
+    let slot = add(&e, "E:", 1, &s, true);
+    wait("ready", || ready(&e, slot));
+    let (started, is_started) = std::sync::mpsc::channel();
+    let (release, released) = std::sync::mpsc::channel::<()>();
+    let done = |next| Ok(ScanOutcome { cursor: Some(Cursor { journal_id: 1, next }), complete: true, skipped: 0 });
+    // Keeps the worker busy, as any scan or journal catch-up does.
+    e.scan_with(
+        slot,
+        Box::new(move |sink, _, _| {
+            push(sink, &entry(12, ROOT, "beta.txt", false));
+            started.send(()).unwrap();
+            released.recv().unwrap();
+            done(0)
+        }),
+    );
+    is_started.recv().unwrap();
+    e.scan_with(
+        slot,
+        Box::new(move |sink, _, _| {
+            push(sink, &entry(99, ROOT, "protected-name.txt", false));
+            done(0)
+        }),
+    );
+    e.rebuild(slot);
+    release.send(()).unwrap();
+    wait("elevated", || hits(&e, "protected-name").len() == 1);
+    std::thread::sleep(Duration::from_millis(500));
+    println!("own scans {} state {:?} hits {:?}", s.lock().scans, e.status()[0].state, hits(&e, "protected-name"));
+    assert_eq!(s.lock().scans, 1, "the rebuild ran");
+    e.shutdown();
+    drop(e);
+    // The next start serves the same names; nothing in the snapshot says how they were read.
+    let e = engine(&dir);
+    let slot = add(&e, "E:", 1, &s, true);
+    wait("reloaded", || ready(&e, slot));
+    assert_eq!(hits(&e, "protected-name").len(), 1);
+}
diff --git a/crates/launcher-core/src/settings.rs b/crates/launcher-core/src/settings.rs
index e17b760..c91e547 100644
--- a/crates/launcher-core/src/settings.rs
+++ b/crates/launcher-core/src/settings.rs
@@ -1124,3 +1124,24 @@ mod tests {
         assert_eq!(s.explorer.excluded_apps, vec!["ok.exe"]);
     }
 }
+
+#[cfg(test)]
+mod sf16_proof {
+    use super::*;
+    use crate::persist::testutil::TempDir;
+    use std::os::windows::fs::OpenOptionsExt;
+    #[test]
+    fn sf16_locked_settings_forget_strict_and_privacy() {
+        let dir = TempDir::new("sf16");
+        let path = dir.file("settings.json");
+        let mut s = Settings::default();
+        s.index.volumes.push(VolumeSetting { key: 7, enabled: true, elevated_scan: true, ..Default::default() });
+        s.privacy.history_enabled = false;
+        s.save(&path).unwrap();
+        assert!(Settings::load(&path).0.index.volumes[0].elevated_scan);
+        let _lock = std::fs::OpenOptions::new().read(true).share_mode(0).open(&path).unwrap();
+        let (loaded, note) = Settings::load(&path);
+        println!("{note:?} volumes {} history {}", loaded.index.volumes.len(), loaded.privacy.history_enabled);
+        assert!(loaded.index.volumes.is_empty() && loaded.privacy.history_enabled);
+    }
+}
diff --git a/crates/windows-platform/src/shell/cmdline.rs b/crates/windows-platform/src/shell/cmdline.rs
index a7cefee..8a94ac5 100644
--- a/crates/windows-platform/src/shell/cmdline.rs
+++ b/crates/windows-platform/src/shell/cmdline.rs
@@ -382,3 +382,17 @@ mod tests {
         assert!(line.ends_with(r#" "C:\t\a b.txt""#), "{line}");
     }
 }
+
+#[cfg(test)]
+mod sf16_proof {
+    use super::*;
+    #[test]
+    fn sf16_batch_without_extension_is_accepted() {
+        let t = [PathBuf::from(r"C:\t\a&calc.txt")];
+        let a = |p: &str| CustomAction { program: p.into(), args_template: "{path}".into(), ..Default::default() };
+        let ctx = CustomContext::default();
+        assert!(prepare(&a(r"C:\x\run.bat"), &t, &ctx).is_err());
+        let p = prepare(&a(r"C:\x\run"), &t, &ctx).ok().expect("accepted");
+        println!("program {:?} params {}", p.program, String::from_utf16_lossy(&p.params));
+    }
+}
diff --git a/crates/windows-platform/src/shell/icons.rs b/crates/windows-platform/src/shell/icons.rs
index ebb15cf..1d4a740 100644
--- a/crates/windows-platform/src/shell/icons.rs
+++ b/crates/windows-platform/src/shell/icons.rs
@@ -556,3 +556,81 @@ mod tests {
         assert!(cache.bytes() > 0 && cache.bytes() <= CACHE_BYTES);
     }
 }
+
+#[cfg(test)]
+mod sf16_proof {
+    use super::super::testutil::TempDir;
+    use super::*;
+    use windows::core::HSTRING;
+
+    /// A solid magenta 32x32 icon file.
+    fn magenta(at: &Path) {
+        let mut v: Vec<u8> = vec![0, 0, 1, 0, 1, 0, 32, 32, 0, 0, 1, 0, 32, 0];
+        let len = 40 + 32 * 32 * 4 + 32 * 4;
+        v.extend((len as u32).to_le_bytes());
+        v.extend(22u32.to_le_bytes());
+        for n in [40u32, 32, 64] {
+            v.extend(n.to_le_bytes());
+        }
+        v.extend([1, 0, 32, 0]);
+        v.extend([0u8; 24]);
+        for _ in 0..32 * 32 {
+            v.extend([255, 0, 255, 255]);
+        }
+        v.extend([0u8; 128]);
+        std::fs::write(at, v).unwrap();
+    }
+
+    fn is_magenta(i: &IconPixels) -> bool {
+        let n = i.rgba.as_chunks::<4>().0.iter().filter(|p| **p == [255, 0, 255, 255]).count();
+        n * 2 > (i.width * i.height) as usize
+    }
+
+    fn shortcut(at: &Path, icon: &str) {
+        let _com = ComGuard::new();
+        // SAFETY: COM calls on a local object.
+        unsafe {
+            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
+            link.SetPath(&HSTRING::from(r"C:\Windows\System32\notepad.exe")).unwrap();
+            link.SetIconLocation(&HSTRING::from(icon), 0).unwrap();
+            link.cast::<IPersistFile>().unwrap().Save(&HSTRING::from(at.as_os_str()), true).unwrap();
+        }
+    }
+
+    #[test]
+    fn sf16_lnk_with_unc_icon_is_called_local() {
+        let dir = TempDir::new("sf16a");
+        let lnk = dir.path().join("a.lnk");
+        shortcut(&lnk, r"\\host.invalid\s\x.ico");
+        let _com = ComGuard::new();
+        // Only the check; the icon is NOT loaded, so no host is contacted.
+        println!("remote? {}", shortcut_is_remote(&lnk));
+        assert!(!shortcut_is_remote(&lnk));
+    }
+
+    #[test]
+    fn sf16_icon_locations_are_followed() {
+        let dir = TempDir::new("sf16b");
+        let ico = dir.path().join("m.ico");
+        magenta(&ico);
+        println!("ico itself {}", is_magenta(&icon_for_path(&ico, 32).unwrap()));
+        let lnk = dir.path().join("b.lnk");
+        shortcut(&lnk, &ico.to_string_lossy());
+        println!("lnk {}", is_magenta(&icon_for_path(&lnk, 32).unwrap()));
+        let url = dir.path().join("c.url");
+        let body = format!("[InternetShortcut]\r\nURL=https://example.invalid/\r\nIconFile={}\r\nIconIndex=0\r\n", ico.display());
+        std::fs::write(&url, body).unwrap();
+        println!("url {}", is_magenta(&icon_for_path(&url, 32).unwrap()));
+        let sub = dir.path().join("folder");
+        std::fs::create_dir(&sub).unwrap();
+        std::fs::write(sub.join("desktop.ini"), format!("[.ShellClassInfo]\r\nIconResource={},0\r\n", ico.display())).unwrap();
+        // Read-only on the folder, as Explorer sets it for customised folders.
+        let mut p = std::fs::metadata(&sub).unwrap().permissions();
+        p.set_readonly(true);
+        std::fs::set_permissions(&sub, p.clone()).unwrap();
+        println!("custom {} folder {}", has_custom_icon(&sub), is_magenta(&icon_for_path(&sub, 32).unwrap()));
+        #[allow(clippy::permissions_set_readonly_false)]
+        p.set_readonly(false);
+        std::fs::set_permissions(&sub, p).unwrap();
+    }
+}
```
