#[cfg(target_os = "windows")]
const WINDOWS_DPI_MANIFEST: &str = r#"<assembly xmlns="urn:schemas.microsoft.com/SMI/2005/WindowsSettings" manifestVersion="1.0">
  <application xmlns="urn:schemas.microsoft.com/SMI/2005/WindowsSettings">
    <windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2, PerMonitor</dpiAwareness>
    </windowsSettings>
  </application>
</assembly>
"#;

fn main() {
    #[cfg(target_os = "windows")]
    {
        println!("cargo:rerun-if-changed=assets/voicenote.ico");
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/voicenote.ico");
        res.set_manifest(WINDOWS_DPI_MANIFEST);
        res.set("ProductName", "VoiceNote");
        res.set("FileDescription", "VoiceNote — голосовой блокнот и база заметок");
        if let Err(err) = res.compile() {
            println!("cargo:warning=Failed to embed Windows icon/DPI manifest: {err}");
        }
    }
}

