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

const SEGMENT_INSTRUCTIONS: usize = 512;
const WASM_BYTE_LIMIT: usize = 8 * 1024 * 1024;
const STOP: i32 = -2;
const INVALID_PC: i32 = -1;

/// Emit Wasm control flow for a live exported function using the VM step import.
///
/// The module exports `call(pc: i32) -> i32` and imports
/// `vm.step(pc: i32, low: i32, high: i32) -> i32`. The import runs one
/// exact VM checkpoint and returns zero for fallthrough, one for a static
/// branch, or two to return control to the VM. The export reports zero after
/// a VM exit and one for an invalid continuation PC.
pub fn compile_continuation(source: &[u8]) -> Result<Vec<u8>, crate::CompileError> {
    compile_continuation_target(source, crate::CompileTarget::Export)
}

/// Emit a continuation module for a selected initializer or prototype.
pub fn compile_continuation_target(
    source: &[u8],
    target: crate::CompileTarget,
) -> Result<Vec<u8>, crate::CompileError> {
    use crate::lowering;

    let (chunk, program) = lowering::compile_program(source)?;
    let function = lowering::select_body(&chunk, &program, target)?;
    compile_body(function)
}

/// Emit a Wasm module for a trusted, already compiled guest body.
#[doc(hidden)]
pub fn compile_body(function: &rustia_vm::Function) -> Result<Vec<u8>, crate::CompileError> {
    use crate::CompileError;

    let count = function.code.len();
    if count == 0 || count >= i32::MAX as usize {
        return Err(CompileError::Unsupported);
    }

    let segments = count.div_ceil(SEGMENT_INSTRUCTIONS);
    // The dispatcher and its private segments share the (i32) -> i32 type.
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

    let mut functions = Vec::new();
    unsigned(&mut functions, (segments + 1) as u32);
    functions.extend(std::iter::repeat_n(1, segments + 1));
    section(&mut module, 3, &functions);

    let mut table = vec![1, 0x70, 0]; // One private funcref table.
    unsigned(&mut table, segments as u32);
    section(&mut module, 4, &table);
    section(&mut module, 7, &[1, 4, b'c', b'a', b'l', b'l', 0, 1]);
    let mut elements = vec![1, 0, 0x41, 0, 0x0b]; // Active segment at table offset zero.
    unsigned(&mut elements, segments as u32);
    for index in 0..segments {
        unsigned(&mut elements, (index + 2) as u32);
    }
    section(&mut module, 9, &elements);

    let mut code = Vec::new();
    unsigned(&mut code, (segments + 1) as u32);
    let dispatcher = dispatcher(count);
    unsigned(&mut code, dispatcher.len() as u32);
    code.extend(dispatcher);
    for (index, instructions) in function.code.chunks(SEGMENT_INSTRUCTIONS).enumerate() {
        let body = segment(instructions, index * SEGMENT_INSTRUCTIONS, count)?;
        unsigned(&mut code, body.len() as u32);
        code.extend(body);
        if module.len() + code.len() + 5 > WASM_BYTE_LIMIT {
            return Err(CompileError::Backend(
                "generated Wasm exceeds the body byte limit".into(),
            ));
        }
    }
    section(&mut module, 10, &code);
    Ok(module)
}

fn dispatcher(count: usize) -> Vec<u8> {
    let mut body = vec![0, 0x03, 0x40]; // No locals; an iterative segment dispatch loop.
    body.extend_from_slice(&[0x20, 0]);
    i32_const(&mut body, count as i32);
    body.extend_from_slice(&[0x4f, 0x04, 0x40]); // Reject an unsigned PC at or past the end.
    i32_const(&mut body, 1);
    body.extend_from_slice(&[0x0f, 0x0b]);

    body.extend_from_slice(&[0x20, 0, 0x20, 0]); // Argument PC and segment table index.
    i32_const(&mut body, SEGMENT_INSTRUCTIONS as i32);
    body.extend_from_slice(&[0x6e, 0x11, 1, 0, 0x22, 0]); // div_u; call_indirect; tee PC.
    i32_const(&mut body, STOP);
    body.extend_from_slice(&[0x46, 0x04, 0x40]);
    i32_const(&mut body, 0);
    body.extend_from_slice(&[0x0f, 0x0b, 0x0c, 0, 0x0b, 0, 0x0b]); // Return or loop.
    body
}

fn segment(
    instructions: &[rustia_vm::Instruction],
    start: usize,
    total: usize,
) -> Result<Vec<u8>, crate::CompileError> {
    let count = instructions.len();
    let mut body = vec![1, 1, 0x7f, 0x03, 0x40]; // One i32 scratch local; dispatch loop.
    for _ in 0..=count {
        body.extend_from_slice(&[0x02, 0x40]); // A block for each case and the invalid PC.
    }
    body.extend_from_slice(&[0x20, 0]);
    i32_const(&mut body, start as i32);
    body.extend_from_slice(&[0x6b, 0x0e]); // Convert the global PC to a local br_table index.
    unsigned(&mut body, count as u32);
    for depth in 0..=count {
        unsigned(&mut body, depth as u32);
    }

    for (local_pc, instruction) in instructions.iter().copied().enumerate() {
        let pc = start + local_pc;
        let lowered = crate::lowering::lower_instruction(instruction, pc, total)?;
        body.push(0x0b); // Enter this case by leaving its selection block.
        i32_const(&mut body, pc as i32);
        i32_const(&mut body, lowered.encoded as i32);
        i32_const(&mut body, (lowered.encoded >> 32) as i32);
        body.extend_from_slice(&[0x10, 0, 0x22, 1]); // Call step; tee its outcome.
        i32_const(&mut body, 2);
        body.extend_from_slice(&[0x46, 0x04, 0x40]); // Return the VM exit sentinel.
        i32_const(&mut body, STOP);
        body.extend_from_slice(&[0x0f, 0x0b]);
        i32_const(
            &mut body,
            lowered
                .branch_target
                .map_or(INVALID_PC, |target| target as i32),
        );
        i32_const(&mut body, (pc + 1) as i32);
        body.extend_from_slice(&[0x20, 1, 0x1b, 0x22, 0]); // Select successor; tee PC.
        i32_const(&mut body, start as i32);
        body.push(0x6b); // Subtract the segment's base PC.
        i32_const(&mut body, count as i32);
        body.extend_from_slice(&[0x4f, 0x04, 0x40, 0x20, 0, 0x0f, 0x0b]); // Return if outside.
        body.push(0x0c);
        unsigned(&mut body, (count - local_pc) as u32);
    }
    body.extend_from_slice(&[0x0b, 0x0b]); // Invalid PC block and dispatch loop.
    i32_const(&mut body, INVALID_PC);
    body.push(0x0b);
    Ok(body)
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
