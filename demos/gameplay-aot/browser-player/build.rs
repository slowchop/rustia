fn main() -> Result<(), Box<dyn std::error::Error>> {
    rustia_build::from_manifest()?;
    #[cfg(feature = "corpus")]
    write_fixture_digests()?;
    Ok(())
}

#[cfg(feature = "corpus")]
fn write_fixture_digests() -> Result<(), Box<dyn std::error::Error>> {
    use rustia_compiler::source_bundle::ContentDigest;
    use std::{env, fmt::Write, fs, path::PathBuf};

    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../../..");
    let corpus = root.join("conformance").canonicalize()?;
    let manifest_path = corpus.join("MANIFEST.tsv");
    println!("cargo:rerun-if-changed={}", manifest_path.display());
    let manifest = fs::read_to_string(manifest_path)?;
    let mut digests = String::new();
    for row in manifest
        .lines()
        .filter(|row| !row.is_empty() && !row.starts_with('#'))
    {
        let fields: Vec<_> = row.split('\t').collect();
        if let [_, _, _, _, "luau-0.709", _, path] = fields.as_slice() {
            let source = root.join(path).canonicalize()?;
            if !source.starts_with(&corpus) {
                return Err(format!("fixture is outside the conformance corpus: {path}").into());
            }
            println!("cargo:rerun-if-changed={}", source.display());
            let digest = ContentDigest::of_bytes(&fs::read(source)?);
            writeln!(digests, "{path}\t{digest}")?;
        }
    }
    let destination = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("fixture-digests.tsv");
    fs::write(destination, digests)?;
    Ok(())
}
