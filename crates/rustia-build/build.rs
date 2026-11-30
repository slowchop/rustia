fn main() {
    if std::env::var_os("CARGO_FEATURE_DEV_NATIVE").is_some() {
        println!(
            "cargo:rustc-env=RUSTIA_BUILD_TARGET={}",
            std::env::var("TARGET").expect("Cargo sets TARGET for build scripts")
        );
    }
}
