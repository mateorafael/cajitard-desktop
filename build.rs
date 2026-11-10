fn main() {
    let cfg = slint_build::CompilerConfiguration::new().with_style("material-light".into());
    slint_build::compile_with_config("ui/app.slint", cfg).expect("slint compile");
    #[cfg(windows)]
    {
        // Embed the app icon in the .exe (best effort).
        let mut res = winres::WindowsResource::new();
        res.set_icon("packaging/windows/cajitard.ico");
        let _ = res.compile();
    }
}
