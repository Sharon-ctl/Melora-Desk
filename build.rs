fn main() {
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/melora.ico");
        res.set_manifest_file("assets/melora.manifest");
        res.set("ProductName", "Melora");
        res.set("FileDescription", "Melora");
        res.set("InternalName", "Melora");
        res.set("OriginalFilename", "Melora.exe");
        res.set("CompanyName", "Melora");
        res.set("LegalCopyright", "MIT License");
        if let Err(e) = res.compile() {
            panic!("resource compile failed: {e}");
        }
    }
}
