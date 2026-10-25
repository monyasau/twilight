//! Embeds the application icon and version information into the executable.
//!
//! Resource compilation needs the Windows SDK's `rc.exe`, which ships with the
//! MSVC build tools Rust uses on Windows. If it cannot be found the build
//! continues without the icon rather than failing, so a minimal toolchain can
//! still produce a working binary.

fn main() {
    println!("cargo:rerun-if-changed=assets/twilight.ico");
    println!("cargo:rerun-if-changed=build.rs");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let mut resource = winresource::WindowsResource::new();
    resource.set_icon("assets/twilight.ico");
    resource.set("ProductName", "Twilight");
    resource.set("FileDescription", "Twilight light and dark theme switcher");
    resource.set("LegalCopyright", "MIT licensed");

    if let Err(error) = resource.compile() {
        println!("cargo:warning=could not embed the application icon: {error}");
    }
}
