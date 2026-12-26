fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    let mut build = cc::Build::new();
    build
        .flag("-fobjc-arc")
        .flag("-fblocks")
        .file("src/desktop.m");
    if std::env::var_os("CARGO_FEATURE_NATIVE_CHECK").is_some() {
        build
            .define("KBD53_NATIVE_CHECK", None)
            .file("tests/text.m");
        println!("cargo:rerun-if-changed=tests/text.m");
    }
    build.compile("desktop");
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
