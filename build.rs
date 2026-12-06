//! build.rs prepares two things Cargo can't produce from Rust code alone
//! before queenbee.exe is compiled. It turns the interface in ui/app.slint
//! (and the files it imports) into Rust code with Slint's Fluent style, the
//! look of Windows 11, which `slint::include_modules!` pulls into
//! src/app.rs. It also puts assets/queenbee.ico in the exe's Windows
//! resources, the icon the Explorer, the taskbar and shortcuts show.

/// main compiles the Slint interface and embeds the icon. Both steps stop
/// the build with a panic when they fail, so a broken .slint file or a
/// missing icon is reported at build time.
fn main() {
    let config = slint_build::CompilerConfiguration::new().with_style("fluent".into());
    slint_build::compile_with_config("ui/app.slint", config).unwrap();

    // Cargo runs this script again when the icon changes, so a new icon
    // reaches the exe without a clean build.
    println!("cargo:rerun-if-changed=assets/queenbee.ico");
    // Resources are a Windows exe format: other targets skip this step.
    // winresource also writes the version from Cargo.toml into the exe's
    // properties.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut resources = winresource::WindowsResource::new();
        resources.set_icon("assets/queenbee.ico");
        resources.compile().expect("cannot put the icon in the exe");
    }
}
