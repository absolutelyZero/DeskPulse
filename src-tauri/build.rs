fn compile_macos_native() {
    println!("cargo:rerun-if-changed=native/capture.m");
    println!("cargo:rerun-if-changed=native/telemetry.m");
    println!("cargo:rerun-if-changed=native/cleanup.m");
    cc::Build::new()
        .file("native/capture.m")
        .file("native/telemetry.m")
        .file("native/cleanup.m")
        .flag("-fobjc-arc")
        .compile("disklens_capture");
    for framework in [
        "AppKit",
        "Vision",
        "Carbon",
        "CoreGraphics",
        "ImageIO",
        "IOKit",
        "SystemConfiguration",
    ] {
        println!("cargo:rustc-link-lib=framework={framework}");
    }
}

fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        compile_macos_native();
    }
    tauri_build::build();
}
