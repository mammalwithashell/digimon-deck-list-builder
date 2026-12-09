//! Compile every YAML under digimon-engine/cards/ (curated `_examples/`
//! plus per-set production subdirectories such as `bt21/`, `ex11/`, ...)
//! into $OUT_DIR/cards.pack at build time. The resulting blob is
//! `include_bytes!`-ed by `src/dsl_registry.rs` to give the desktop
//! binary instant access to compiled cards.
//!
//! Phase 1c: scans the entire `cards/` tree. Each subdirectory is
//! treated as a card source; specs across directories are merged into
//! a single `CardRegistry`. Duplicate `card:` IDs across directories
//! cause a build failure.

use std::path::PathBuf;

fn main() {
    // Windows defaults the main thread stack to 1 MiB, which is too small
    // for the recursive YAML deserializer that walks every card spec.
    // Hand the real build work to a worker thread with a larger stack.
    std::thread::Builder::new()
        .stack_size(16 * 1024 * 1024)
        .spawn(real_main)
        .expect("spawn build worker")
        .join()
        .expect("build worker panicked");
}

fn real_main() {
    println!("cargo:rerun-if-changed=cards");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../digimon-dsl/src");

    let manifest_path =
        PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR set by cargo")).join("windows-test-as-invoker.manifest");
    println!("cargo:rerun-if-changed={}", manifest_path.display());
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
    {
        // Windows UAC heuristically treats test binaries with names such as
        // `timing_dispatch` as installer/patcher executables unless they
        // carry an explicit execution level. Embed a neutral test manifest so
        // `cargo test` can run all integration binaries from a normal shell.
        println!("cargo:rustc-link-arg-tests=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-tests=/MANIFESTINPUT:{}",
            manifest_path.display()
        );
    }

    let cards_root = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR set by cargo")).join("cards");
    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR set by cargo"));
    let pack_path = out_dir.join("cards.pack");
    let index_path = out_dir.join("cards.idx");

    // Handle the case where cards/ doesn't exist yet (fresh clone): write an
    // empty pack so downstream `include_bytes!` doesn't fail.
    if !cards_root.exists() {
        let empty = digimon_dsl::CardPack::new("core", vec![]);
        let (bytes, index_bytes) = empty
            .to_bytes_with_index()
            .expect("serialize empty pack");
        std::fs::write(&pack_path, &bytes).expect("write empty cards.pack");
        std::fs::write(&index_path, &index_bytes).expect("write empty cards.idx");
        return;
    }

    let mut all_specs: Vec<digimon_dsl::CardSpec> = Vec::new();
    let mut all_parse_errors: Vec<digimon_dsl::DslError> = Vec::new();

    // Iterate every direct subdirectory of cards/ (e.g. _examples, bt21, ex11).
    let entries = std::fs::read_dir(&cards_root)
        .unwrap_or_else(|e| panic!("read_dir {}: {e}", cards_root.display()));
    let mut subdirs: Vec<PathBuf> = entries
        .filter_map(|res| res.ok())
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    // Stable iteration for reproducible builds.
    subdirs.sort();

    for dir in subdirs {
        let (specs, errors) = digimon_dsl::loader::load_dir_ok(&dir);
        all_specs.extend(specs);
        all_parse_errors.extend(errors);
    }

    if !all_parse_errors.is_empty() {
        for e in &all_parse_errors {
            match e {
                digimon_dsl::DslError::Validation(errs) => {
                    for ve in errs {
                        println!("cargo:warning=dsl validation error: {ve}");
                    }
                }
                other => println!("cargo:warning=dsl parse error: {other}"),
            }
        }
        panic!("dsl parse errors in cards/ — see warnings above");
    }

    // Authored runtime rules cite portable official observation bytes.
    let evidence_root = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR set by cargo"))
        .join("../../data/card_sources/observations/official");
    for spec in &all_specs {
        if let Some(rule) = &spec.deck_rule {
            let path = evidence_root.join(format!("{}.json", rule.evidence_observation_id));
            println!("cargo:rerun-if-changed={}", path.display());
            let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("deck rule evidence {}: {e}", path.display()));
            rule.validate_observation(&spec.card, &bytes)
                .unwrap_or_else(|e| panic!("{} deck rule evidence: {e}", spec.card));
        }
    }
    let registry = match digimon_dsl::CardRegistry::from_specs("core", &all_specs) {
        Ok(r) => r,
        Err(errs) => {
            for e in &errs {
                println!("cargo:warning=dsl compile error: {e}");
            }
            panic!("dsl compile errors in cards/ — see warnings above");
        }
    };

    let pack = digimon_dsl::CardPack {
        manifest: registry.manifest.clone(),
        cards: registry.iter().map(|(_, c)| c.clone()).collect(),
    };

    let (bytes, index_bytes) = pack
        .to_bytes_with_index()
        .expect("bincode serialize cards.pack");
    std::fs::write(&pack_path, &bytes).expect("write cards.pack");
    std::fs::write(&index_path, &index_bytes).expect("write cards.idx");
}
