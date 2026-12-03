//! Windows : icône Mycel et informations du programme (nom, éditeur) dans le .exe.
fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/mycel.ico")
            .set("ProductName", "Mycel Node")
            .set("FileDescription", "Mycel Node")
            .set("CompanyName", "Mycel")
            .set("LegalCopyright", "Mycel — AGPL-3.0-or-later")
            .set("OriginalFilename", "mycel-node.exe");
        if let Err(e) = res.compile() {
            // Sans les outils de ressources Windows, le programme reste utilisable (sans icône).
            println!("cargo:warning=icône Windows non intégrée : {e}");
        }
    }
    println!("cargo:rerun-if-changed=assets/mycel.ico");
}
