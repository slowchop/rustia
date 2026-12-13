fn main() {
    #[cfg(feature = "macos-hardened-jit")]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos")
        && std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("aarch64")
    {
        println!("cargo:rerun-if-changed=src/macos_jit.c");
        cc::Build::new()
            .file("src/macos_jit.c")
            .flag_if_supported("-Wunguarded-availability")
            .compile("rustia_macos_jit");
        println!("cargo:rustc-link-lib=framework=Security");
        println!("cargo:rustc-link-lib=framework=CoreFoundation");
    }
}
