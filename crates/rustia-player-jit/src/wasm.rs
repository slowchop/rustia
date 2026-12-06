//! Browser code generation for accepted live edits.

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

/// Emit Wasm control flow for a live exported function using the VM step import.
///
/// The module exports `call(pc: i32) -> i32` and imports
/// `vm.step(pc: i32, low: i32, high: i32) -> i32`. The import runs one
/// exact VM checkpoint and returns zero for fallthrough, one for a static
/// branch, or two to return control to the VM. The export reports zero after
/// a VM exit and one for an invalid continuation PC.
pub fn compile_continuation(source: &[u8]) -> Result<Vec<u8>, crate::CompileError> {
    use crate::{lowering, CompileError, CompileTarget};

    let (chunk, program) = lowering::compile_program(source)?;
    let function = lowering::select_body(&chunk, &program, CompileTarget::Export)?;
    let count = function.code.len();
    if count == 0 || count > 512 {
        return Err(CompileError::Unsupported);
    }

    // Two function types, a fixed VM import, one defined function, and one export.
    let mut module = b"\0asm\x01\0\0\0".to_vec();
    section(
        &mut module,
        1,
        &[
            2, 0x60, 3, 0x7f, 0x7f, 0x7f, 1, 0x7f, 0x60, 1, 0x7f, 1, 0x7f,
        ],
    );
    section(
        &mut module,
        2,
        &[1, 2, b'v', b'm', 4, b's', b't', b'e', b'p', 0, 0],
    );
    section(&mut module, 3, &[1, 1]);
    section(&mut module, 7, &[1, 4, b'c', b'a', b'l', b'l', 0, 1]);

    let mut body = vec![1, 1, 0x7f, 0x03, 0x40]; // One i32 scratch local; dispatch loop.
    for _ in 0..=count {
        body.extend_from_slice(&[0x02, 0x40]); // A block for each case and the invalid PC.
    }
    body.extend_from_slice(&[0x20, 0, 0x0e]); // local.get pc; br_table.
    unsigned(&mut body, count as u32);
    for depth in 0..=count {
        unsigned(&mut body, depth as u32);
    }

    for (pc, instruction) in function.code.iter().copied().enumerate() {
        let lowered = lowering::lower_instruction(instruction, pc, count)?;
        body.push(0x0b); // Enter this case by leaving its selection block.
        i32_const(&mut body, pc as i32);
        i32_const(&mut body, lowered.encoded as i32);
        i32_const(&mut body, (lowered.encoded >> 32) as i32);
        body.extend_from_slice(&[0x10, 0, 0x22, 1]); // Call step; tee its outcome.
        i32_const(&mut body, 2);
        body.extend_from_slice(&[0x46, 0x04, 0x40]); // If the step stopped, return 0.
        i32_const(&mut body, 0);
        body.extend_from_slice(&[0x0f, 0x0b]);
        i32_const(
            &mut body,
            lowered.branch_target.map_or(-1, |target| target as i32),
        );
        i32_const(&mut body, (pc + 1) as i32);
        body.extend_from_slice(&[0x20, 1, 0x1b, 0x21, 0, 0x0c]); // select successor; set PC; loop.
        unsigned(&mut body, (count - pc) as u32);
    }
    body.extend_from_slice(&[0x0b, 0x0b]); // Invalid PC block and dispatch loop.
    i32_const(&mut body, 1);
    body.push(0x0b);

    let mut code = vec![1];
    unsigned(&mut code, body.len() as u32);
    code.extend(body);
    section(&mut module, 10, &code);
    Ok(module)
}

fn section(module: &mut Vec<u8>, id: u8, body: &[u8]) {
    module.push(id);
    unsigned(module, body.len() as u32);
    module.extend_from_slice(body);
}

fn unsigned(bytes: &mut Vec<u8>, mut value: u32) {
    loop {
        let digit = value as u8 & 0x7f;
        value >>= 7;
        if value == 0 {
            bytes.push(digit);
            break;
        }
        bytes.push(digit | 0x80);
    }
}

fn i32_const(bytes: &mut Vec<u8>, mut value: i32) {
    bytes.push(0x41);
    loop {
        let digit = value as u8 & 0x7f;
        value >>= 7;
        if (value == 0 && digit & 0x40 == 0) || (value == -1 && digit & 0x40 != 0) {
            bytes.push(digit);
            break;
        }
        bytes.push(digit | 0x80);
    }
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
