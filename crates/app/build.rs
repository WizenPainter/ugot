//! The icon and the version that Windows shows for the program.
fn main() {
    println!("cargo:rerun-if-changed=../../packaging/windows/ugot.ico");
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut r = winresource::WindowsResource::new();
        r.set_icon("../../packaging/windows/ugot.ico").set("ProductName", "Ugot").set("FileDescription", "Ugot").set("LegalCopyright", "AGPL-3.0");
        if let Err(e) = r.compile() { panic!("the icon could not be added: {e}") }
    }
}
