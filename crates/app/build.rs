/// Windows manifest. winit asks for the same per-monitor-v2 awareness at run time; that call then
/// changes nothing.
const MANIFEST: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="asInvoker" uiAccess="false"/>
      </requestedPrivileges>
    </security>
  </trustInfo>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
      <longPathAware xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">true</longPathAware>
      <activeCodePage xmlns="http://schemas.microsoft.com/SMI/2019/WindowsSettings">UTF-8</activeCodePage>
    </windowsSettings>
  </application>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <!-- Windows 10 and 11 -->
      <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>
    </application>
  </compatibility>
</assembly>"#;

fn main() {
    slint_build::compile("ui/main.slint").expect("compile Slint UI");

    // slint_build names its own inputs, which turns off cargo's "any file changed" default.
    let icon = concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/brand/fynder.ico");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={icon}");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        // DLLs that the program names itself come from System32 only, never from its own folder.
        if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
            println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
            // Only the process that looks for a new version loads the network code (docs/UPDATE.md).
            println!("cargo:rustc-link-arg-bins=/DELAYLOAD:winhttp.dll");
            println!("cargo:rustc-link-arg-bins=delayimp.lib");
        }
        // The version numbers come from the package. The icon gets resource id 1.
        winresource::WindowsResource::new()
            .set_icon(icon)
            .set("ProductName", "Fynder")
            .set("FileDescription", "Fynder")
            .set("CompanyName", "Raheel Ahmad")
            .set("OriginalFilename", "fynder.exe")
            .set("LegalCopyright", "Copyright (c) 2026 Raheel Ahmad and Fynder contributors")
            .set_manifest(MANIFEST)
            .compile()
            .expect("embed Windows resources");
    }
}
