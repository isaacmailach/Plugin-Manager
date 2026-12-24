fn main() {
    let config = slint_build::CompilerConfiguration::new().with_style("fluent".into());
    slint_build::compile_with_config("ui/app.slint", config).expect("the interface didn't compile");

    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=assets/icon.ico");
        println!("cargo:rerun-if-changed=windows.manifest");
        winresource::WindowsResource::new()
            .set_icon("assets/icon.ico")
            .set("ProductName", "Plugin Manager")
            .set("FileDescription", "Plugin Manager")
            .set_manifest_file("windows.manifest")
            .compile()
            .expect("couldn't add the icon and version details");
    }
}
