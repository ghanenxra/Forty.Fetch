fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default() == "windows" {
        let mut res = winres::WindowsResource::new();
        res.set_icon("../../assets/icon.ico");
        res.set("ProductName", "FortyFetch");
        res.set("FileDescription", "FortyFetch - Fast Media Downloader for Windows");
        res.set("CompanyName", "FortyFetch");
        res.set("LegalCopyright", "Copyright (C) 2026 FortyFetch. MIT License.");
        res.set("FileVersion", "5.0.0.0");
        res.set("ProductVersion", "5.0.0.0");
        res.set("OriginalFilename", "FortyFetch.exe");
        res.compile().expect("failed to compile Windows resources");
    }
}
