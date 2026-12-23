// Compile the C reference sources the harness compares against. Flags mirror
// build.sh (-O3, C11) so the reference is the same codegen the game ships —
// EXCEPT mathlib.c is built with -ffp-contract=off: clang otherwise contracts
// ~148 a*b+c into FMAs, and the Rust port matches the plain (non-fused) form.
// mathlib bit-exactness doesn't affect demo/network determinism, so the
// sub-ULP difference is intentional and accepted (see PLAN.md / port notes).

use std::path::Path;

fn main() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("resolve repo root");

    cc::Build::new()
        .file("cref/stubs.c")
        .file("cref/msg_ref.c")
        .file("cref/model_ref.c")
        .file("cref/pr_exec_ref.c")
        .file("cref/pr_cmds_ref.c")
        .file("cref/pr_edict_arena_ref.c")
        .file("cref/world_ref.c")
        .file("cref/sv_phys_ref.c")
        .file("cref/sv_user_ref.c")
        .file("cref/sv_main_ref.c")
        .file("cref/cl_parse_ref.c")
        .file("cref/view_ref.c")
        .file("cref/snd_mem_ref.c")
        .file("cref/snd_mix_ref.c")
        .file("cref/snd_dma_ref.c")
        .file("cref/sbar_ref.c")
        .file("cref/host_ref.c")
        .file("cref/screen_ref.c")
        .file("cref/qcommon_pure_ref.c")
        .file("cref/net_loop_ref.c")
        .file("cref/r_efrag_ref.c")
        .file("cref/r_light_ref.c")
        .file("cref/r_sprite_ref.c")
        .file("cref/r_sky_ref.c")
        .file("cref/r_part_ref.c")
        .file("cref/r_main_ref.c")
        .file(repo.join("src/core/mathlib.c"))
        .file(repo.join("src/core/crc.c"))
        .include(&repo)
        .include(repo.join("src/core"))
        .opt_level(3)
        // gnu11, not c11: with strict -std=c11 glibc hides M_PI/M_E (POSIX
        // extensions, not ISO), and six cref files use them — macOS math.h
        // exposes them unconditionally, so this only ever failed on Linux.
        // gnu11 leaves __STRICT_ANSI__ unset, which restores the default
        // feature set with zero semantic change to the compiled C.
        .flag_if_supported("-std=gnu11")
        .flag_if_supported("-ffp-contract=off")
        .warnings(false)
        .compile("mqcref");

    println!("cargo:rerun-if-changed=cref/stubs.c");
    println!("cargo:rerun-if-changed=cref/msg_ref.c");
    println!("cargo:rerun-if-changed=cref/model_ref.c");
    println!("cargo:rerun-if-changed=cref/pr_exec_ref.c");
    println!("cargo:rerun-if-changed=cref/pr_cmds_ref.c");
    println!("cargo:rerun-if-changed=cref/pr_edict_arena_ref.c");
    println!("cargo:rerun-if-changed=cref/world_ref.c");
    println!("cargo:rerun-if-changed=cref/sv_phys_ref.c");
    println!("cargo:rerun-if-changed=cref/sv_user_ref.c");
    println!("cargo:rerun-if-changed=cref/sv_main_ref.c");
    println!("cargo:rerun-if-changed=cref/cl_parse_ref.c");
    println!("cargo:rerun-if-changed=cref/view_ref.c");
    println!("cargo:rerun-if-changed=cref/snd_mem_ref.c");
    println!("cargo:rerun-if-changed=cref/snd_mix_ref.c");
    println!("cargo:rerun-if-changed=cref/snd_dma_ref.c");
    println!("cargo:rerun-if-changed=cref/sbar_ref.c");
    println!("cargo:rerun-if-changed=cref/host_ref.c");
    println!("cargo:rerun-if-changed=cref/screen_ref.c");
    println!("cargo:rerun-if-changed=cref/qcommon_pure_ref.c");
    println!("cargo:rerun-if-changed=cref/net_loop_ref.c");
    println!("cargo:rerun-if-changed=cref/r_efrag_ref.c");
    println!("cargo:rerun-if-changed=cref/r_light_ref.c");
    println!("cargo:rerun-if-changed=cref/r_sprite_ref.c");
    println!("cargo:rerun-if-changed=cref/r_sky_ref.c");
    println!("cargo:rerun-if-changed=cref/r_part_ref.c");
    println!("cargo:rerun-if-changed=cref/r_main_ref.c");
    println!(
        "cargo:rerun-if-changed={}",
        repo.join("src/core/mathlib.c").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        repo.join("src/core/crc.c").display()
    );
}
