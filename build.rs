fn main() {
    slint_build::compile("ui/main.slint").expect("Slint UI compilation failed");
    #[cfg(windows)]
    if std::path::Path::new("assets/app.ico").exists() {
        let mut res = winres::WindowsResource::new();
        res.set_icon("assets/app.ico");
        let _ = res.compile();
    }
}
