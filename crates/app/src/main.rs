slint::include_modules!();

fn main() -> Result<(), slint::PlatformError> {
    LauncherWindow::new()?.run()
}
