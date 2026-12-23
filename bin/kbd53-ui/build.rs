fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rerun-if-changed=src/menu.m");
        cc::Build::new()
            .flag("-fobjc-arc")
            .flag("-fblocks")
            .file("src/menu.m")
            .compile("menu");
        println!("cargo:rustc-link-lib=objc");
        for framework in [
            "AppKit",
            "Foundation",
            "ApplicationServices",
            "CoreGraphics",
        ] {
            println!("cargo:rustc-link-lib=framework={framework}");
        }
    }
}
