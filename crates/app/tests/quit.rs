//! `--quit` with nothing running ends at once. The uninstaller calls it as administrator, so it must not
//! become the program and touch the data folder of the user.
use std::process::Command;

#[test]
fn quit_without_a_running_copy_touches_nothing() {
    let data = std::env::temp_dir().join(format!("fynder-quit-{}", std::process::id()));
    // The folder also names the instance, so a Fynder that is really running is not asked.
    let status =
        Command::new(env!("CARGO_BIN_EXE_fynder")).arg("--quit").env("FYNDER_DATA", &data).status().unwrap();
    assert!(status.success());
    assert!(!data.exists());
}
