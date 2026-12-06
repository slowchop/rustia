fn main() -> Result<(), Box<dyn std::error::Error>> {
    rustia_build::from_manifest()?;
    Ok(())
}
