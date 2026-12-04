fn main() {
    println!("cargo:rerun-if-changed=ui/");
    println!("cargo:rerun-if-changed=../../CHANGELOG.md");

    let config = slint_build::CompilerConfiguration::new().with_style("fluent".into());
    slint_build::compile_with_config("ui/app_window.slint", config)
        .expect("Failed to compile VoiceNote Slint UI");
}
