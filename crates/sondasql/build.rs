//! Embeds the application icon and version information into the Windows
//! executable.

const ICON: &str = "../../assets/icon/sondasql.ico";

fn main() {
    println!("cargo:rerun-if-changed={ICON}");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let version = env!("CARGO_PKG_VERSION");
    let mut resource = winresource::WindowsResource::new();
    resource
        .set_icon(ICON)
        .set("ProductName", "SondaSQL")
        .set("FileDescription", "SondaSQL - database client")
        .set("CompanyName", "SondaSQL")
        .set("ProductVersion", version)
        .set("FileVersion", version)
        .set("InternalName", "sondasql")
        .set("OriginalFilename", "sondasql.exe")
        .set(
            "LegalCopyright",
            "© 2026 Pascal Walski (Pascold). MIT OR Apache-2.0",
        );
    if let Err(e) = resource.compile() {
        // A missing resource compiler must not go unnoticed in release builds.
        panic!("cannot embed the Windows icon: {e}");
    }
}
