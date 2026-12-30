fn main() {
    println!("cargo:rerun-if-changed=assets/mintube.ico");
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        if std::path::Path::new("assets/mintube.ico").exists() {
            res.set_icon("assets/mintube.ico");
        }
        res.set("ProductName", "MinTube Music");
        res.set("FileDescription", "MinTube Music minimal dark terminal runner");
        res.set("OriginalFilename", "mintube-music.exe");
        if let Err(err) = res.compile() {
            println!("cargo:warning=failed to embed Windows resource metadata: {err}");
        }
    }
}
