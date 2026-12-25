//! Gives the Windows program its icon, version and manifest.

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=windows.manifest");
    println!("cargo::rerun-if-changed=icons/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "windows") {
        let mut resource = winresource::WindowsResource::new();
        resource
            .set("ProductName", "Selisik")
            .set("FileDescription", "Selisik")
            .set_icon("icons/icon.ico")
            .set_manifest_file("windows.manifest");
        if let Err(error) = resource.compile() {
            println!("cargo::error=The Windows resources could not be compiled: {error}");
        }
    }
}
