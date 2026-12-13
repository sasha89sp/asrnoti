fn main() {
    #[cfg(target_os = "windows")]
    {
        println!("cargo:rerun-if-changed=assets/voicenote.ico");
        println!("cargo:rerun-if-changed=assets/voicenote.manifest");
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/voicenote.ico");
        res.set_manifest_file("assets/voicenote.manifest");
        res.set("ProductName", "VoiceNote");
        res.set("FileDescription", "VoiceNote — голосовой блокнот и база заметок");
        if let Err(err) = res.compile() {
            println!("cargo:warning=Failed to embed Windows icon/DPI manifest: {err}");
        }
    }

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("android") {
        println!("cargo:rustc-link-lib=c++_shared");
    }
}

