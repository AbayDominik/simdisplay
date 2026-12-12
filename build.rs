fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=assets/app.manifest");
    #[cfg(windows)]
    {
        let mut res = winres::WindowsResource::new();
        res.set_icon("assets/icon.ico");
        res.set_manifest_file("assets/app.manifest");
        res.set("ProductName", "Sim Display");
        res.set(
            "FileDescription",
            "Automatic Windows Monitor Layout Manager",
        );
        res.set("CompanyName", "AbayDominik");
        res.set(
            "LegalCopyright",
            "Copyright (C) 2026 AbayDominik (GPL-3.0-only)",
        );
        res.compile().expect("failed to compile Windows resources");
    }
}
