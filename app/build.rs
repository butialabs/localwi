//! Windows: embed localwi.exe's icon (assets/icons/localwi.ico) and name, using the SDK's rc.exe.

fn main() {
    println!("cargo:rerun-if-changed=assets/icons/localwi.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut res = winresource::WindowsResource::new();
    res.set_icon("assets/icons/localwi.ico").set("ProductName", "Localwi").set("FileDescription", "Localwi").set("LegalCopyright", "GNU AGPL v3");
    if let Err(e) = res.compile() {
        println!("cargo:warning=localwi.exe was built without its icon: {e}");
    }
}
