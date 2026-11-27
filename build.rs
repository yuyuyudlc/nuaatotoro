fn main() {
    slint_build::compile("ui/app.slint").expect("Failed to compile Slint UI");

    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("ui/icon.ico");
        res.compile().expect("Failed to embed Windows icon resource");
    }
}
