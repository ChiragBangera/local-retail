fn main() {
    // Fluent is only the base for stock widgets inside product wrappers; the product's own
    // tokens and components define the look on every OS.
    let config = slint_build::CompilerConfiguration::new().with_style("fluent".into());
    slint_build::compile_with_config("ui/app.slint", config).expect("Slint UI must compile");

    // Give the Windows .exe its icon and file details, so Explorer, the taskbar, and
    // shortcuts show the app's own icon instead of a blank program icon. Checked by the
    // target, not the computer building it, so a Windows build made on a Mac (MinGW,
    // packaging/README.md) gets them too.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=../../packaging/icons/icon.ico");
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../../packaging/icons/icon.ico");
        res.set("ProductName", "Local Retail");
        res.set("FileDescription", "Local Retail");
        res.compile().expect("the Windows icon and file details must compile");
    }
}
