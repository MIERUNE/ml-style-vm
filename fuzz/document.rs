#![no_main]
//! Decode arbitrary bytes into a style, an edited revision and a return to the original.
#[path = "../tests/document_properties.rs"]
mod document;

/// # Safety
/// libFuzzer provides a readable buffer of `size` bytes for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn LLVMFuzzerTestOneInput(data: *const u8, size: usize) -> i32 {
    let mut input = [0; 12];
    if size == 0 || size > input.len() {
        return -1;
    }
    input[..size].copy_from_slice(unsafe { std::slice::from_raw_parts(data, size) });
    document::exercise(input);
    0
}
