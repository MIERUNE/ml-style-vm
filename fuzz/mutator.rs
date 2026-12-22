//! Mutate a JSON subtree without changing the corpus or crash file format.
use serde_json::{Value as Json, json};

// Move owned subtrees into the new array. json! would serialize each one
// into another Value, copying every nested string and array.
macro_rules! array {
    ($($item:expr),+ $(,)?) => {
        Json::Array(vec![$(Json::from($item)),+])
    };
}

#[path = "typed.rs"]
mod typed;

struct Rng(u32);

impl Rng {
    fn index(&mut self, len: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 as usize % len
    }

    fn pick<T: Copy, const N: usize>(&mut self, values: [T; N]) -> T {
        values[self.index(N)]
    }
}

fn edit(node: &mut Json, rng: &mut Rng) {
    // Usually descend, keeping the enclosing operators and their arity intact.
    if rng.index(4) != 0 {
        match node {
            Json::Array(args) if args.len() > 1 => {
                let i = 1 + rng.index(args.len() - 1);
                return edit(&mut args[i], rng);
            }
            Json::Object(map) if !map.is_empty() => {
                let i = rng.index(map.len());
                return edit(map.values_mut().nth(i).unwrap(), rng);
            }
            _ => {}
        }
    }
    let key = rng.pick(["x", "y", "class", "name", "absent"]);
    let number = rng.pick([-1., -0., 0., 1., 2., 7.999999999999999, 8., 14.5]);
    // Exercise feature lookups, zoom boundaries and repeated subexpressions.
    *node = match rng.index(12) {
        0 => json!(["get", key]),
        1 => json!(["has", key]),
        2 => json!(["zoom"]),
        3 => json!(["==", ["get", "class"], "road"]),
        4 => array!("step", json!(["zoom"]), node.take(), number, 1),
        5 => array!("case", json!(["has", key]), node.clone(), node.take()),
        6 => array!(rng.pick(["+", "-", "*", "/", "<", ">="]), node.take(), number),
        7 => array!(rng.pick(["to-number", "to-string", "to-boolean", "typeof"]), node.take()),
        8 => array!("match", json!(["get", "class"]), "road", node.take(), "rail", 2, 0),
        _ => match node {
            Json::String(_) => json!(rng.pick([key, "road", "", "red", "#00ff0080"])),
            Json::Bool(b) => json!(!*b),
            Json::Array(args) if args.len() > 1 => args.swap_remove(1 + rng.index(args.len() - 1)),
            _ => json!(number),
        },
    };
}

fn mutate(input: &[u8], max_size: usize, seed: u32) -> Option<Vec<u8>> {
    // Leave half the steps to libFuzzer, including dictionary and comparison mutations.
    if seed % 2 == 0 {
        return None;
    }
    let mut tree: Json = serde_json::from_slice(input).ok()?;
    // Keep legacy stop objects and a share of other inputs on unrestricted edits.
    if cfg!(fuzz_typed) && !tree.is_object() && seed % 8 != 7 {
        typed::edit(&mut tree, &mut Rng(seed));
    } else {
        edit(&mut tree, &mut Rng(seed));
    }
    let bytes = serde_json::to_vec(&tree).ok()?;
    (bytes.len() <= max_size && bytes != input).then_some(bytes)
}

#[cfg(not(test))]
unsafe extern "C" {
    fn LLVMFuzzerMutate(data: *mut u8, size: usize, max_size: usize) -> usize;
}

/// # Safety
/// libFuzzer owns a writable buffer of `max_size` bytes with `size` initialized bytes.
#[cfg(not(test))]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn LLVMFuzzerCustomMutator(data: *mut u8, size: usize, max_size: usize, seed: u32) -> usize {
    if max_size == 0 {
        return 0;
    }
    let input = unsafe { std::slice::from_raw_parts(data, size) };
    if let Some(bytes) = mutate(input, max_size, seed) {
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), data, bytes.len()) };
        bytes.len()
    } else {
        unsafe { LLVMFuzzerMutate(data, size, max_size) }
    }
}

#[test]
fn edits_are_repeatable_bounded_json() {
    let input = br#"{"stops":[[0,["get","x"]],[8,"blue"]]}"#;
    let original: Json = serde_json::from_slice(input).unwrap();
    let mut edited_child = false;
    let mut repeated = false;
    for seed in 0..256 {
        let Some(bytes) = mutate(input, 4096, seed) else { continue };
        assert_ne!(bytes, input);
        assert_eq!(mutate(input, bytes.len(), seed).unwrap(), bytes);
        assert_eq!(mutate(input, bytes.len() - 1, seed), None);
        let tree = serde_json::from_slice::<Json>(&bytes).unwrap();
        edited_child |= tree["stops"].is_array() && tree["stops"][0][1] != json!(["get", "x"]);
        if tree[0] == "case" {
            assert_eq!(tree[2], original);
            assert_eq!(tree[3], original);
            repeated = true;
        }
    }
    assert!(edited_child && repeated);
}

#[test]
fn delegates_raw_steps_and_invalid_json() {
    assert_eq!(mutate(b"true", 4096, 2), None);
    assert_eq!(mutate(b"[", 4096, 1), None);
    assert_eq!(mutate(b"", 4096, 1), None);
}

#[cfg(fuzz_typed)]
#[test]
fn typed_steps_keep_curve_stops_and_respect_the_buffer_limit() {
    let input = br#"["step",["zoom"],0,8,1]"#;
    let mut edits = 0;
    for seed in (1..256).step_by(2).filter(|s| s % 8 != 7) {
        let Some(bytes) = mutate(input, 4096, seed) else { continue };
        assert_eq!(mutate(input, bytes.len(), seed).unwrap(), bytes);
        assert_eq!(mutate(input, bytes.len() - 1, seed), None);
        let tree = serde_json::from_slice::<Json>(&bytes).unwrap();
        assert_eq!(tree[0], "step");
        assert_eq!(tree[1], json!(["zoom"]));
        assert_eq!(tree[3], 8);
        edits += 1;
    }
    assert!(edits > 0);
}
