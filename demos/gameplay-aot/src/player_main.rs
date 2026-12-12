//! Standalone installed-game acceptance for native player edits.
#[cfg(all(
    any(target_arch = "aarch64", target_arch = "x86_64"),
    any(
        target_os = "linux",
        target_os = "macos",
        all(target_os = "android", target_arch = "aarch64")
    )
))]
#[path = "player.rs"]
mod player;

#[cfg(all(
    any(target_arch = "aarch64", target_arch = "x86_64"),
    any(
        target_os = "linux",
        target_os = "macos",
        all(target_os = "android", target_arch = "aarch64")
    )
))]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    player::run()
}

#[cfg(not(all(
    any(target_arch = "aarch64", target_arch = "x86_64"),
    any(
        target_os = "linux",
        target_os = "macos",
        all(target_os = "android", target_arch = "aarch64")
    )
)))]
fn main() -> std::process::ExitCode {
    eprintln!("This example requires the native player JIT backend");
    std::process::ExitCode::FAILURE
}
