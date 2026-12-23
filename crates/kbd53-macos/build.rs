fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    cc::Build::new()
        .flag("-fobjc-arc")
        .flag("-fblocks")
        .file("src/desktop.m")
        .compile("desktop");
    println!("cargo:rerun-if-changed=src/desktop.m");
    println!("cargo:rustc-link-lib=objc");
    for lib in [
        "Foundation",
        "AppKit",
        "Carbon",
        "ApplicationServices",
        "CoreFoundation",
        "CoreGraphics",
    ] {
        println!("cargo:rustc-link-lib=framework={lib}");
    }
}
