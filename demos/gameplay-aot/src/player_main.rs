//! Standalone installed-game acceptance for native player edits.
#[cfg(any(
    all(
        any(target_arch = "aarch64", target_arch = "x86_64"),
        any(target_os = "linux", target_os = "macos")
    ),
    all(target_arch = "aarch64", target_os = "android"),
    all(
        any(target_arch = "aarch64", target_arch = "x86_64"),
        target_os = "windows"
    )
))]
#[path = "player.rs"]
mod player;

#[cfg(any(
    all(
        any(target_arch = "aarch64", target_arch = "x86_64"),
        any(target_os = "linux", target_os = "macos")
    ),
    all(target_arch = "aarch64", target_os = "android"),
    all(
        any(target_arch = "aarch64", target_arch = "x86_64"),
        target_os = "windows"
    )
))]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    player::run()
}

#[cfg(not(any(
    all(
        any(target_arch = "aarch64", target_arch = "x86_64"),
        any(target_os = "linux", target_os = "macos")
    ),
    all(target_arch = "aarch64", target_os = "android"),
    all(
        any(target_arch = "aarch64", target_arch = "x86_64"),
        target_os = "windows"
    )
)))]
fn main() -> std::process::ExitCode {
    eprintln!("This example requires the native player JIT backend");
    std::process::ExitCode::FAILURE
}
