fn main() {
    #[cfg(target_os = "windows")]
    {
        println!("cargo:rerun-if-changed=assets/voicenote.ico");
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/voicenote.ico");
        res.set("ProductName", "VoiceNote");
        res.set("FileDescription", "VoiceNote — голосовой блокнот и база заметок");
        if let Err(err) = res.compile() {
            println!("cargo:warning=Failed to embed Windows icon resource: {err}");
        }
    }
}
