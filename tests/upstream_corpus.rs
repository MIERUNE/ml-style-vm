//! Run style parsing, validation, linting, migration, optimization, and archive round-trips
//! over an external corpus of MapLibre GL JS `style.json` documents.
//!
//! This test checks robustness and internal invariants (panic-freedom, archive round-trip,
//! migration/optimization idempotence, and layout-sharing preservation), not JS/Rust output
//! parity. Normal offline `cargo test` runs skip this test when `ML_GL_JS_STYLES` is unset.
//! Set `ML_GL_JS_STYLES_MIN` to fail if fewer than the expected number of valid JSON styles
//! are verified (for example to catch an incomplete cache).
use ml_style_vm::style::{CompiledLayers, Style, lint, migrate, optimize, validate};
use serde_json::Value as Json;
use std::path::{Path, PathBuf};

fn collect_styles(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", dir.display()))
        .map(|entry| entry.unwrap_or_else(|err| panic!("failed to read entry in {}: {err}", dir.display())).path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            collect_styles(&path, out);
        } else if path.file_name().and_then(|name| name.to_str()) == Some("style.json") {
            out.push(path);
        }
    }
}

#[test]
fn upstream_gl_js_style_corpus() {
    let Some(root) = std::env::var_os("ML_GL_JS_STYLES") else {
        return;
    };
    assert!(!root.is_empty(), "ML_GL_JS_STYLES must not be empty");
    let min_styles = match std::env::var("ML_GL_JS_STYLES_MIN") {
        Ok(raw) => {
            let n: usize = raw.parse().unwrap_or_else(|err| panic!("invalid ML_GL_JS_STYLES_MIN={raw:?}: {err}"));
            assert!(n > 0, "ML_GL_JS_STYLES_MIN must be greater than 0");
            n
        }
        Err(std::env::VarError::NotPresent) => 1,
        Err(err) => panic!("failed to read ML_GL_JS_STYLES_MIN: {err}"),
    };
    let root = PathBuf::from(root);
    let mut files = Vec::new();
    collect_styles(&root, &mut files);
    assert!(!files.is_empty(), "no style.json files found under {}", root.display());

    let mut parsed = 0usize;
    let mut skipped_invalid_json = 0usize;
    let mut migrated_styles = 0usize;
    let mut optimized_styles = 0usize;
    for path in &files {
        let raw =
            std::fs::read_to_string(path).unwrap_or_else(|err| panic!("failed to read {}: {err}", path.display()));
        let Ok(json) = serde_json::from_str::<Json>(&raw) else {
            skipped_invalid_json += 1;
            continue;
        };
        parsed += 1;

        let _ = validate(&json);
        let _ = lint(&json);

        let style = Style::parse_lenient(json.clone());
        let _ = style.layers().len();
        #[cfg(feature = "archive")]
        {
            use ml_style_vm::archive::Archive;
            let bytes = style
                .to_archive()
                .unwrap_or_else(|err| panic!("to_archive failed on {}: {err}", path.display()))
                .to_bytes()
                .unwrap_or_else(|err| panic!("to_bytes failed on {}: {err}", path.display()));
            let archive = Archive::from_bytes(&bytes)
                .unwrap_or_else(|err| panic!("from_bytes failed on {}: {err}", path.display()));
            let restored = Style::from_archive(archive)
                .unwrap_or_else(|err| panic!("from_archive failed on {}: {err}", path.display()));
            let original_ids: Vec<_> = style.layers().iter().map(|l| l.id()).collect();
            let restored_ids: Vec<_> = restored.layers().iter().map(|l| l.id()).collect();
            assert_eq!(original_ids, restored_ids, "archive layer mismatch on {}", path.display());
        }

        let mut migrated = json.clone();
        let first_migrate = migrate(&mut migrated);
        if first_migrate.converted_filters + first_migrate.converted_functions + first_migrate.converted_tokens > 0 {
            migrated_styles += 1;
        }
        let second = migrate(&mut migrated);
        assert_eq!(
            (second.converted_filters, second.converted_functions, second.converted_tokens),
            (0, 0, 0),
            "migrate not idempotent on {}",
            path.display(),
        );

        let mut optimized = json.clone();
        if optimize(&mut optimized) > 0 {
            optimized_styles += 1;
        }
        assert_eq!(optimize(&mut optimized), 0, "optimize not idempotent on {}", path.display());

        let sharing = |doc: &Json| {
            CompiledLayers::compile(doc)
                .0
                .into_iter()
                .map(|l| (l.id().to_owned(), l.layout_group_index(), l.layout_zoom_group_index()))
                .collect::<Vec<_>>()
        };
        assert_eq!(sharing(&json), sharing(&optimized), "optimize changed layout sharing on {}", path.display());
    }

    println!(
        "upstream_corpus: found={} parsed={} skipped_invalid_json={} migrated={} optimized={}",
        files.len(),
        parsed,
        skipped_invalid_json,
        migrated_styles,
        optimized_styles,
    );
    assert!(
        parsed >= min_styles,
        "verified {parsed} valid JSON styles under {} (found {}, skipped_invalid_json {}), expected at least {min_styles}",
        root.display(),
        files.len(),
        skipped_invalid_json,
    );
}
