use ml_style_vm::style::{Style, validate};
use std::hint::black_box;

fn main() {}

thread_local! {
    static DOC: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) };
}

#[unsafe(no_mangle)]
pub fn input(len: usize) -> *mut u8 {
    DOC.with_borrow_mut(|v| {
        v.resize(len, 0);
        v.as_mut_ptr()
    })
}

#[unsafe(no_mangle)]
pub fn bench(mode: u32) -> usize {
    DOC.with_borrow(|v| {
        let doc: serde_json::Value = serde_json::from_slice(v).unwrap();
        if mode == 0 {
            return black_box(validate(&doc)).len();
        }
        let (style, editor) = Style::parse_lenient_with_editor(doc);
        black_box(&editor);
        black_box(style).layers().len()
    })
}
