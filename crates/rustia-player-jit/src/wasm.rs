//! Browser code generation for a stateless scalar edit.

/// Emit an import-free Wasm function named `call` with type `(f64) -> f64`.
///
/// The source must be the exact accepted bytes of a module returning a scalar
/// multiplication leaf. Unsupported edits return `None` and stay interpreted.
pub fn compile_scalar(source: &[u8]) -> Option<Vec<u8>> {
    let multiplier = crate::scalar_shape::multiplier(source)?;
    let mut module = vec![
        0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00, // magic and version
        0x01, 0x06, 0x01, 0x60, 0x01, 0x7c, 0x01, 0x7c, // one (f64) -> f64 type
        0x03, 0x02, 0x01, 0x00, // one function of type zero
        0x07, 0x08, 0x01, 0x04, b'c', b'a', b'l', b'l', 0x00, 0x00, // export
        0x0a, 0x10, 0x01, 0x0e, 0x00, 0x20, 0x00, 0x44, // no locals; local.get 0; f64.const
    ];
    module.extend_from_slice(&multiplier.to_le_bytes());
    module.extend_from_slice(&[0xa2, 0x0b]); // f64.mul; end
    Some(module)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wasm_uses_the_native_scalar_admission_and_preserves_constant_bits() {
        let bytes = compile_scalar(b"return function(value) return value * 2.5 end").unwrap();
        assert_eq!(
            &bytes[bytes.len() - 10..bytes.len() - 2],
            &2.5_f64.to_le_bytes()
        );
        assert!(compile_scalar(b"return function(x) return x * y end").is_none());
        assert!(compile_scalar(b"return function(x) return x + 1 end").is_none());
    }
}
