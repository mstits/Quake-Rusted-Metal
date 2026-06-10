// Build script for the quakecore staticlib.
//
//   1. bindgen  — generate #[repr(C)] Rust mirrors of selected C structs from
//                 the engine god-header (per-phase allowlist; Phase 1 needs
//                 only mplane_t for BoxOnPlaneSide).
//   2. cbindgen — emit rust/include/rust_core.h declaring the crate's
//                 `extern "C"` exports so the C side can call into Rust.
//
// Neither side hand-writes the other's layout.

use std::path::PathBuf;

fn main() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")); // rust/quakecore
    let repo_root = manifest_dir
        .join("../..")
        .canonicalize()
        .expect("resolve repo root");
    let core_dir = repo_root.join("src/core");
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());

    // ---- bindgen: C structs -> Rust -------------------------------------
    let bindings = bindgen::Builder::default()
        .header(manifest_dir.join("wrapper.h").to_str().unwrap())
        // Mirror the include paths build.sh uses so libclang sees the same tree.
        .clang_arg(format!("-I{}", repo_root.display()))
        .clang_arg(format!("-I{}", core_dir.display()))
        .clang_arg("-std=c11")
        // Per-phase allowlist (widen as needed rather than emitting the whole
        // god-header). Phase 1: mplane_t. Phase 2a: sizebuf_t (+ qboolean).
        .allowlist_type("mplane_t")
        .allowlist_type("sizebuf_t")
        .allowlist_type("qboolean")
        // Phase 2b (model.c): the model struct graph + on-disk formats. Pattern
        // matches over-pull harmlessly (unused mirrors); layout asserts verify
        // every one that is generated.
        .allowlist_type("model_t")
        .allowlist_type("m[a-z]+_t") // in-memory: mvertex/medge/mnode/mleaf/msurface/msprite*/malias*/mdl_t...
        .allowlist_type("d[a-z]+_t") // on-disk: dvertex/dedge/dface/dnode/dleaf/dplane/dclipnode/dmodel/dsprite*/dalias*...
        .allowlist_type("lump_t")
        .allowlist_type("texinfo_t")
        .allowlist_type("texture_t")
        .allowlist_type("hull_t")
        .allowlist_type("beam_t") // client temp-entity beams (cl_tent.rs)
        .allowlist_type("kbutton_t") // client key-button state (cl_input.rs)
        .allowlist_type("aliashdr_t")
        .allowlist_type("trivertx_t")
        .allowlist_type("stvert_t")
        .allowlist_type("cache_user_t")
        .allowlist_type("synctype_t")
        .allowlist_type("modtype_t")
        .allowlist_type("aliasframetype_t")
        .allowlist_type("aliasskintype_t")
        .allowlist_type("spriteframetype_t")
        // Phase 3 (QuakeC VM): bytecode + arena types
        .allowlist_type("eval_t")
        .allowlist_type("dstatement_t")
        .allowlist_type("dfunction_t")
        .allowlist_type("ddef_t")
        .allowlist_type("dprograms_t")
        .allowlist_type("globalvars_t")
        .allowlist_type("entvars_t")
        .allowlist_type("edict_t")
        .allowlist_type("server_t")
        .allowlist_type("server_state_t")
        // Phase 4 (simulation): collision/world-query types
        .allowlist_type("trace_t")
        .allowlist_type("plane_t")
        .allowlist_type("link_t")
        .allowlist_type("server_static_t")
        .allowlist_type("client_t")
        // Phase 2 (deferred): cl_parse.c client-state types
        .allowlist_type("client_state_t")
        .allowlist_type("client_static_t")
        .allowlist_type("entity_t")
        .allowlist_type("lightstyle_t")
        .allowlist_type("viddef_t")
        .allowlist_type("scoreboard_t")
        .allowlist_type("refdef_t")
        // Render front-end slice 2 (r_part.c): the particle pool
        .allowlist_type("particle_t")
        .allowlist_type("ptype_t")
        .derive_default(false)
        .layout_tests(true)
        .generate()
        .expect("bindgen failed to generate bindings");

    bindings
        .write_to_file(out_dir.join("bindings.rs"))
        .expect("write bindings.rs");

    // ---- cbindgen: Rust exports -> C ------------------------------------
    let header_out = repo_root.join("rust/include/rust_core.h");
    cbindgen::Builder::new()
        .with_crate(manifest_dir.to_str().unwrap())
        .with_config(cbindgen::Config::from_file(manifest_dir.join("cbindgen.toml")).unwrap())
        .generate()
        .expect("cbindgen failed to generate rust_core.h")
        .write_to_file(&header_out);

    // ---- rerun triggers --------------------------------------------------
    println!("cargo:rerun-if-changed=wrapper.h");
    println!("cargo:rerun-if-changed=cbindgen.toml");
    println!("cargo:rerun-if-changed=src/lib.rs");
    println!("cargo:rerun-if-changed={}", core_dir.join("model.h").display());
    println!("cargo:rerun-if-changed={}", core_dir.join("mathlib.h").display());
}
