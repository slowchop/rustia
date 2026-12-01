//! Build a game's declared Luau bundles on the developer's machine.
//! Call [`from_manifest`] from Cargo's build script and include the result
//! with `rustia::bundles!(game_scripts)`.
#[cfg(all(feature = "dev-native", not(target_family = "wasm")))]
pub mod dev;
mod editable;
mod generate;
mod inventory;
mod manifest;

use std::{
    env,
    error::Error,
    path::{Path, PathBuf},
};

/// Read this package's `[package.metadata.rustia.bundles.NAME]` tables and write
/// typed bundle definitions in `OUT_DIR`. Each declaration has `root`, `entry`
/// and an optional `mode`. The default `gameplay` mode accepts returned callbacks
/// and an optional array of `moddable` helper paths relative to the root.
/// Choose `chunk` to generate Rust for supported bodies and retain bytecode
/// for the rest. Choose `strict-chunk` to reject any unsupported body anywhere
/// in the static module graph, including uncalled nested functions.
/// An optional `modules` array lists canonical keys for computed `require`.
/// Cargo freezes their sources and static dependencies with the entry. Module
/// execution and cache ownership stay with the requesting VM.
/// The build also writes `rustia-aot-inventory.json` alongside generated code.
/// Its module, prototype and PC entries describe build-time eligibility.
pub fn from_manifest() -> Result<(), Box<dyn Error>> {
    let project = PathBuf::from(
        env::var_os("CARGO_MANIFEST_DIR").ok_or("Cargo did not set CARGO_MANIFEST_DIR")?,
    );
    let output = PathBuf::from(env::var_os("OUT_DIR").ok_or("Cargo did not set OUT_DIR")?);
    generate_all(&project, &output, |path| {
        println!("cargo:rerun-if-changed={}", path.display())
    })
}

fn generate_all(
    project: &Path,
    output: &Path,
    mut track: impl FnMut(&Path),
) -> Result<(), Box<dyn Error>> {
    let manifest = project.join("Cargo.toml");
    track(&manifest);
    let bundles = manifest::read(&std::fs::read_to_string(&manifest)?)?;
    let mut code = String::new();
    let mut inventory = Vec::with_capacity(bundles.len());
    for (index, bundle) in bundles.iter().enumerate() {
        inventory.push(
            generate::bundle(project, output, bundle, index, &mut code, &mut track)
                .map_err(|e| format!("bundle {:?}: {e}", bundle.name))?,
        );
    }
    inventory::write(output, &inventory)?;
    std::fs::write(output.join("rustia_bundles.rs"), code)?;
    Ok(())
}

#[cfg(test)]
mod tests;
