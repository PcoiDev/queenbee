// Compiles the interface (ui/*.slint) with Slint's Fluent style (Windows 11),
// and puts the queen bee icon inside queenbee.exe (what the Explorer, the
// taskbar and shortcuts show).
fn main() {
    let config = slint_build::CompilerConfiguration::new().with_style("fluent".into());
    slint_build::compile_with_config("ui/app.slint", config).unwrap();

    // Only when building for Windows: the icon goes in the exe's resources.
    println!("cargo:rerun-if-changed=assets/queenbee.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut resources = winresource::WindowsResource::new();
        resources.set_icon("assets/queenbee.ico");
        resources.compile().expect("cannot put the icon in the exe");
    }
}
