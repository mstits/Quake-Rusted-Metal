#!/bin/bash

# Comprehensive build script for modern Quake on Apple Silicon
# Fail fast on any command error including inside pipelines so a silent
# compile failure in one stage can't propagate a stale binary forward.
set -eo pipefail

# Compile options
# -Wno-everything is used here to suppress warnings from the 1996 codebase
# in a real development environment, we would fix these or use specific flags.
CXX="clang++"
CC="clang"
# -mcpu=native: schedule for the build machine's core (apple-m1 is the arm64
# floor; this picks up the real one). Matches the Rust side's target-cpu=native
# in rust/.cargo/config.toml.
CFLAGS="-O3 -g -mcpu=native -std=c11 -I. -I./src/core -I./src/macos -I./metal-cpp -I./rust/include -Wno-everything"
CXXFLAGS="-O3 -g -mcpu=native -std=c++17 -fobjc-arc -I. -I./src/core -I./src/macos -I./metal-cpp -I./rust/include -Wno-everything"
OBJCFLAGS="-O3 -g -mcpu=native -std=c11 -fobjc-arc -I. -I./src/core -I./src/macos -I./metal-cpp -I./rust/include -Wno-everything"
LDFLAGS="-framework Foundation -framework Metal -framework QuartzCore -framework GameController -framework CoreHaptics -framework Network -framework CoreAudio -framework AudioUnit -framework AudioToolbox -framework AppKit -framework MetalKit"

# Weak-link frameworks not on all macOS versions
LDFLAGS="$LDFLAGS -Wl,-weak_framework,MetalFX"
LDFLAGS="$LDFLAGS -Wl,-weak_framework,PHASE"
LDFLAGS="$LDFLAGS -framework CoreML -framework GameKit -framework MetricKit"
# Apple-native frameworks for improvements
LDFLAGS="$LDFLAGS -framework Accelerate -framework MetalPerformanceShaders -framework MetalPerformanceShadersGraph -framework AVFoundation -framework CoreMedia -framework CoreVideo -framework NaturalLanguage"

# Common source files
COMMON_SOURCES=(
    # chase.c -> Rust (rust/quakecore/src/chase.rs): chase camera.
    # cl_demo.c -> Rust (rust/quakecore/src/cl_demo.rs): demo record/playback + .dem file parse
    # cl_input.c -> Rust (rust/quakecore/src/cl_input.rs): client input -> usercmd
    # cl_main.c -> Rust (rust/quakecore/src/cl_main.rs): client main loop, owns cl/cls
    # cl_parse.c -> Rust (rust/quakecore/src/cl_parse.rs): client network parser (svc_* dispatch).
    # cl_tent.c -> Rust (rust/quakecore/src/cl_tent.rs): client temp-entity network parser
    # cmd.c -> Rust (rust/quakecore/src/cmd.rs): command buffer + registry.
    # qcommon.c -> Rust (qcommon_fs.rs + qcommon.rs + qcommon_pure.rs); only va()
    # remains, in com_va.c, since stable Rust can't forward a C va_list.
    src/core/console.c
    # crc.c — ported to Rust (rust/quakecore/src/crc.rs); symbols now come from
    # libquakecore.a. Parity proven bit-exact by rust/difftest.
    # cvar.c -> Rust (rust/quakecore/src/cvar.rs): cvar registry.
    # draw.c -> Rust (rust/quakecore/src/draw.rs)
    src/core/host.c
    # host_cmd.c: handlers ported to Rust (host_cmd.rs); the 2 platform-glue
    # functions (__DATE__ version, Apple MetalQuakeSettings dump) -> src/macos/host_native.c
    # keys.c -> Rust (rust/quakecore/src/keys.rs)
    # mathlib.c — ported to Rust (rust/quakecore/src/math.rs); symbols now come
    # from libquakecore.a. Parity proven bit-exact by rust/difftest. Kept on disk
    # as the diff harness reference.
    # menu.c -> Rust (rust/quakecore/src/menu.rs)
    # model.c — ported to Rust (rust/quakecore/src/model.rs): the .spr/.mdl/.bsp
    # loaders (bit-exact on all pak0 assets) + the pool/dispatch orchestration.
    # Symbols come from libquakecore.a (built --features engine).
    # net_dgrm.c -> Rust (rust/quakecore/src/net_dgrm.rs)
    # net_loop.c -> Rust (rust/quakecore/src/net_loop.rs): single-player loopback
    # net driver. The message framing is diff-tested; the qsocket_t offsets are
    # asserted; Loop_* come from libquakecore.a (--features engine). Kept on disk.
    # net_main.c -> Rust (rust/quakecore/src/net_main.rs)
    # net_vcr.c -> Rust (rust/quakecore/src/net_vcr.rs): VCR debug record/playback
    # net driver (dead in normal play). VCR_* from libquakecore.a. Kept on disk.
    # nonintel.c -> Rust (rust/quakecore/src/nonintel.rs): non-x86 surface-patch
    # no-ops. Symbols come from libquakecore.a (--features engine). Kept on disk.
    # pr_cmds.c -> Rust (rust/quakecore/src/pr_cmds.rs): QuakeC builtins + dispatch table.
    # pr_edict.c — ported to Rust (rust/quakecore/src/pr_edict.rs): progs.dat
    # loader (+ load-time sandbox validation), the edict dictionary, the entity
    # parser, and the savegame/debug serializers. Symbols come from
    # libquakecore.a (--features engine). Kept on disk as the diff reference.
    # pr_exec.c — the interpreter (PR_ExecuteProgram + reporters) is ported to
    # rust/quakecore/src/pr_exec.rs; this file is reduced to the lone variadic
    # PR_RunError (vsprintf), which stable Rust cannot express.
    # r_efrag.c -> Rust (rust/quakecore/src/r_efrag.rs): static-entity fragment
    # linker (R_AddEfrags/R_RemoveEfrags; R_SplitEntityOnNode2/R_StoreEfrags were
    # dead in the compiled set and deleted, not ported). Second front-end slice;
    # parity proven on full final linkage by rust/difftest (r_efrag_parity).
    # r_light.c -> Rust (rust/quakecore/src/r_light.rs): lightstyle animation,
    # dynamic-light BSP marking, lightmap point sampling. First front-end slice;
    # parity proven bit-exact by rust/difftest (r_light_parity).
    # r_main.c + r_misc.c -> Rust (rust/quakecore/src/r_main.rs): the last
    # front-end slice — frame setup, PVS leaf marking, R_RenderView orchestration,
    # and the shared render globals (r_refdef, vpn/vright/vup, r_framecount,
    # d_lightstylevalue, ...) every other slice and vid_metal.cpp extern. The
    # pure cores (R_SetVrect, R_ViewChanged, R_InitTextures) are parity-proven
    # by rust/difftest (r_main_parity); the dead software-raster residue
    # (R_InitTurb, the frustum-index machinery, base_* saves) was deleted.
    # r_sky.c -> Rust (rust/quakecore/src/r_sky.rs): only the live pair ported —
    # R_InitSky (sky-texture layer split, called from model.rs) + R_SetSkyFrame
    # (scroll phase, called from r_misc.c); parity proven bit-exact by
    # rust/difftest (r_sky_parity). The dead software compositors (R_MakeSky/
    # R_GenSkyTile/R_GenSkyTile16 — the RT shader does sky procedurally) were
    # deleted with the file, not ported.
    # r_sprite.c -> Rust (rust/quakecore/src/r_sprite.rs): sprite frame/group
    # selection + the 5-type billboard orientation math; R_DrawSprite stages the
    # worldspace quad to the Metal sprite pass (mq_sprites.c) as before. Parity
    # proven bit-exact by rust/difftest (r_sprite_parity).
    # r_part.c -> Rust (rust/quakecore/src/r_part.rs): the particle system —
    # pool/free/active lists, effect spawners, per-frame physics + MQ staging.
    # rand()-stream and list-order exact; parity proven bit-exact by
    # rust/difftest (r_part_parity).
    # sbar.c -> Rust (rust/quakecore/src/sbar.rs)
    # screen.c -> Rust (rust/quakecore/src/screen.rs)
    # snd_dma.c -> Rust (rust/quakecore/src/snd_dma.rs): the sound driver. Rust now
    # OWNS the sound globals (channels/shm/sn/listener/painted/known_sfx + 11 cvars);
    # the spatialize/pick/soundtime/ambient cores are diff-tested; S_* from
    # libquakecore.a (--features engine). Kept on disk.
    # snd_mem.c -> Rust (rust/quakecore/src/snd_mem.rs): WAV load + resample.
    # resample_sfx / get_wavinfo / load_sound_len are diff-tested (the WAV parser
    # hardened against malformed input); S_LoadSound (the file/cache glue) comes
    # from libquakecore.a (--features engine). Kept on disk as the diff reference.
    # snd_mix.c -> Rust (rust/quakecore/src/snd_mix.rs): the sound mixer. Every
    # core (the DSP kernels, both channel paint loops, the DMA transfer) is
    # diff-tested bit-exact; S_PaintChannels/SND_InitScaletable come from
    # libquakecore.a (--features engine). Kept on disk as the diff reference.
    # sv_main.c -> Rust (rust/quakecore/src/sv_main.rs): server main (spawn/clients/frame send).
    # sv_move.c -> Rust (rust/quakecore/src/sv_move.rs): monster movement.
    # sv_phys.c -> Rust (rust/quakecore/src/sv_phys.rs): server physics (only QUAKE2 paths omitted).
    # sv_user.c -> Rust (rust/quakecore/src/sv_user.rs): player move + client input.
    # view.c -> Rust (rust/quakecore/src/view.rs)
    # wad.c -> Rust (rust/quakecore/src/wad.rs): WAD2 lump reader.
    # world.c — ported to Rust (rust/quakecore/src/world.rs): the BSP hull trace
    # core (diff-tested bit-exact) + SV_Move / SV_LinkEdict / the entity area
    # tree. Symbols come from libquakecore.a (--features engine). Kept on disk as
    # the diff reference.
    # zone.c -> Rust (rust/quakecore/src/zone.rs): Zone/Hunk/Cache allocator.
)

# Apple-native implementations
MACOS_SOURCES=(
    src/macos/sys_macos.m
    # net_macos.c -> Rust: the net_drivers[]/net_landrivers[] dispatch tables
    # are #[no_mangle] statics in net_main.rs / net_dgrm.rs (pure data; every
    # pointer already resolved to Rust or to net_apple.cpp's UDP_*).
    src/macos/mq_particles.c   # CPU->GPU bridge for the Metal/RTX particle pass
    src/macos/mq_sprites.c     # CPU->GPU bridge for the Metal/RTX sprite pass
    src/macos/d_stubs.c        # no-op D_* device layer (software raster deleted)
    # cd_null.c -> Rust (rust/quakecore/src/cd_null.rs): null CD-audio backend.
    # Symbols come from libquakecore.a (--features engine). Kept on disk as the
    # diff reference.
    src/macos/vid_metal.cpp
    src/macos/Metal_Renderer_Main.cpp
    src/macos/Sys_Tahoe_Input.mm
    src/macos/snd_coreaudio.cpp
    src/macos/in_gamecontroller.mm
    src/macos/net_apple.cpp
    src/macos/GCD_Tasks.m
    src/macos/MetalQuakeBridge.m
    src/macos/host_native.c
    src/macos/com_va.c        # va() — variadic vsprintf, not stable-Rust expressible
    src/macos/pr_runerror.c   # PR_RunError — variadic vsprintf, same
    src/macos/MQ_PHASE_Audio.m
    src/macos/MQ_CoreML.m
    src/macos/MQ_Ecosystem.m
    src/macos/MQ_FrameInterp.m
    src/macos/MQ_Residency.m
)

# Metal shader sources
METAL_SOURCES=(
    src/macos/rt_shader.metal
    src/macos/MQ_MeshShaders.metal
    src/macos/MQ_LiquidGlass.metal
)
# Swift sources (compiled separately with swiftc)
SWIFT_SOURCES=(
    src/macos/MetalQuakeLauncher.swift
)

echo "Building Quake for Apple Silicon..."

# The Metal shader compiler (`metal`) ships in the full Xcode toolchain, not in
# the standalone CommandLineTools. If `xcrun metal` can't be resolved, point
# DEVELOPER_DIR at an installed Xcode.app so the shaders and metallib build.
# Scoped to this build only — the diff harness keeps using whatever clang
# `cargo`/`cc` pick up.
if ! xcrun -f metal >/dev/null 2>&1; then
    for xc in /Applications/Xcode.app "$HOME/Applications/Xcode.app" \
              /Applications/Xcode-beta.app; do
        if [ -x "$xc/Contents/Developer/Toolchains/XcodeDefault.xctoolchain/usr/bin/metal" ]; then
            export DEVELOPER_DIR="$xc/Contents/Developer"
            echo "Using Xcode Metal toolchain: $DEVELOPER_DIR"
            break
        fi
    done
fi

# Create build directory (INCREMENTAL — do NOT rm -rf)
mkdir -p build_obj

# Build the Rust core staticlib (libquakecore.a). cargo is itself incremental,
# so this is a near-no-op when nothing changed; under `set -e` a Rust error
# aborts the build before a stale binary can be linked. In Phase 0 the archive
# only carries a probe symbol and replaces no C function, so the linked game is
# byte-unchanged. cargo also regenerates rust/include/rust_core.h (cbindgen).
echo "Building Rust core (cargo)..."
# --features engine compiles the #[no_mangle] C-ABI exports that replace the
# retired C functions (the diff harness builds without it, using the plain fns).
( cd rust && cargo build --release -p quakecore --features engine )
RUST_LIB="rust/target/release/libquakecore.a"

# Link the toolchain's compiler-rt builtins BEFORE the Rust archive. The C/ObjC
# engine references builtins like ___isPlatformVersionAtLeast (from @available /
# weak-framework checks) and ___udivti3; Rust's std bundles its own copies, so
# without compiler-rt resolving them first the linker satisfies those builtins
# from libquakecore.a and drags the entire Rust std into the binary (~1.4 MB of
# dead code). With this ordering the Phase 0 archive — which nothing references —
# is not pulled at all and the baseline binary stays byte-for-byte unchanged.
CLANG_RT="$(clang --print-resource-dir)/lib/darwin/libclang_rt.osx.a"
RUST_LINK=()
[ -f "$CLANG_RT" ] && RUST_LINK+=("$CLANG_RT")
RUST_LINK+=("$RUST_LIB")

# Compile Metal shaders to .metallib
echo "Compiling Metal shaders..."
METAL_AIR_FILES=()
for f in "${METAL_SOURCES[@]}"; do
    air="build_obj/$(basename ${f%.metal}.air)"
    xcrun metal -c -target air64-apple-macos14.0 "$f" -o "$air" 2>&1 || {
        echo "ERROR: Metal shader $f failed to compile — the game would ship without RT/Mesh shaders"
        exit 1
    }
    METAL_AIR_FILES+=("$air")
done

if [ ${#METAL_AIR_FILES[@]} -gt 0 ]; then
    xcrun metallib "${METAL_AIR_FILES[@]}" -o quake_rt.metallib 2>&1 || {
        echo "ERROR: metallib link failed — the game would ship without RT/Mesh shaders"
        exit 1
    }
    echo "Metal shaders compiled: quake_rt.metallib"
fi

OBJ_FILES=()
COMPILED=0
SKIPPED=0

# Decide whether an object needs rebuilding.
#
# The old check was `[ "$src" -nt "$obj" ]`, which only looked at the
# translation unit's own mtime. Editing a shared header (quakedef.h,
# Metal_Settings.h, …) left every dependent object untouched, so the
# build linked a stale binary that compiled cleanly. We now consume the
# clang-generated `-MMD` depfile (`build_obj/x.d`) and rebuild if the
# source OR any header prerequisite is newer than the object.
needs_rebuild() {
    local src="$1" obj="$2" dep="$3"
    [ -f "$obj" ] || return 0           # never built
    [ "$src" -nt "$obj" ] && return 0   # source changed
    [ -f "$dep" ] || return 0           # no depfile yet (first run after this change)
    # Strip the "target:" prefix and line-continuation backslashes, then
    # split the remaining header list on whitespace. A prereq newer than
    # the object (or one a stale depfile no longer matches) forces a rebuild.
    local prereqs p
    prereqs=$(sed -e 's/^[^:]*://' -e 's/\\$//' "$dep" | tr -s ' \t\n' '\n')
    for p in $prereqs; do
        [ -z "$p" ] && continue
        [ "$p" -nt "$obj" ] && return 0
    done
    return 1
}

# Compile C files (INCREMENTAL: rebuild on source OR header change)
for f in "${COMMON_SOURCES[@]}"; do
    obj="build_obj/$(basename ${f%.c}.o)"
    dep="${obj%.o}.d"
    if needs_rebuild "$f" "$obj" "$dep"; then
        echo "Compiling $f..."
        $CC $CFLAGS -MMD -MF "$dep" -c "$f" -o "$obj"
        COMPILED=$((COMPILED + 1))
    else
        SKIPPED=$((SKIPPED + 1))
    fi
    OBJ_FILES+=("$obj")
done

# Compile macOS Specific files (INCREMENTAL: rebuild on source OR header change)
for f in "${MACOS_SOURCES[@]}"; do
    ext="${f##*.}"
    obj="build_obj/$(basename ${f%.$ext}.o)"
    dep="${obj%.o}.d"
    if needs_rebuild "$f" "$obj" "$dep"; then
        echo "Compiling $f..."
        if [ "$ext" == "cpp" ] || [ "$ext" == "mm" ]; then
            $CXX $CXXFLAGS -MMD -MF "$dep" -c "$f" -o "$obj"
        elif [ "$ext" == "m" ]; then
            $CC $OBJCFLAGS -MMD -MF "$dep" -c "$f" -o "$obj"
        else
            $CC $CFLAGS -MMD -MF "$dep" -c "$f" -o "$obj"
        fi
        COMPILED=$((COMPILED + 1))
    else
        SKIPPED=$((SKIPPED + 1))
    fi
    OBJ_FILES+=("$obj")
done

# Compile Swift sources (SwiftUI launcher)
if [ ${#SWIFT_SOURCES[@]} -gt 0 ]; then
    SWIFT_OBJ="build_obj/MetalQuakeLauncher.o"
    SWIFT_NEEDS_REBUILD=0
    # The launcher imports MetalQuakeBridge.h via -import-objc-header, so a
    # change to the bridging header must also retrigger the Swift compile.
    for sf in "${SWIFT_SOURCES[@]}" src/macos/MetalQuakeBridge.h; do
        if [ "$sf" -nt "$SWIFT_OBJ" ] || [ ! -f "$SWIFT_OBJ" ]; then
            SWIFT_NEEDS_REBUILD=1
            break
        fi
    done
    if [ $SWIFT_NEEDS_REBUILD -eq 1 ]; then
        echo "Compiling Swift sources..."
        swiftc -parse-as-library -emit-object -O \
            -import-objc-header src/macos/MetalQuakeBridge.h \
            -target arm64-apple-macos14.0 \
            -Xcc -I -Xcc ./src/core -Xcc -I -Xcc ./src/macos \
            "${SWIFT_SOURCES[@]}" \
            -o "$SWIFT_OBJ" 2>&1 || {
            echo "Warning: Swift compilation failed — launcher will not be available"
            if [ -n "$STRICT_BUILD" ]; then
                echo "ERROR: STRICT_BUILD is set — Swift failure is fatal"
                exit 1
            fi
            SWIFT_OBJ=""
        }
        COMPILED=$((COMPILED + 1))
    else
        SKIPPED=$((SKIPPED + 1))
    fi
    if [ -n "$SWIFT_OBJ" ]; then
        OBJ_FILES+=("$SWIFT_OBJ")
    fi
fi

echo "Compiled: $COMPILED files, Skipped: $SKIPPED (up to date)"
echo "Linking..."
$CXX "${OBJ_FILES[@]}" "${RUST_LINK[@]}" -o quake_metal $LDFLAGS -framework SwiftUI -L$(xcrun --toolchain default --show-sdk-platform-path)/../../lib/swift/macosx -lswiftCore 2>/dev/null || \
$CXX "${OBJ_FILES[@]}" "${RUST_LINK[@]}" -o quake_metal $LDFLAGS 2>&1

echo "Creating App Bundle for Game Mode..."
rm -rf build/Quake.app
mkdir -p build/Quake.app/Contents/MacOS
mkdir -p build/Quake.app/Contents/Resources
cp quake_metal build/Quake.app/Contents/MacOS/Quake
if [ -f "quake_rt.metallib" ]; then
    cp quake_rt.metallib build/Quake.app/Contents/Resources/
fi

cat << 'EOF' > build/Quake.app/Contents/Info.plist
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDevelopmentRegion</key>
    <string>en</string>
    <key>CFBundleExecutable</key>
    <string>Quake</string>
    <key>CFBundleIdentifier</key>
    <string>com.metalquake.engine</string>
    <key>CFBundleInfoDictionaryVersion</key>
    <string>6.0</string>
    <key>CFBundleName</key>
    <string>Metal Quake</string>
    <key>CFBundleDisplayName</key>
    <string>Metal Quake</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>1.2.0</string>
    <key>CFBundleVersion</key>
    <string>1200</string>
    <key>CFBundleSignature</key>
    <string>????</string>
    <key>LSApplicationCategoryType</key>
    <string>public.app-category.action-games</string>
    <key>LSMinimumSystemVersion</key>
    <string>14.0</string>
    <key>NSHighResolutionCapable</key>
    <true/>
    <key>NSSupportsAutomaticGraphicsSwitching</key>
    <true/>
    <key>NSHumanReadableCopyright</key>
    <string>Quake engine © 1996 id Software. Distributed under GPLv2.</string>
    <key>MetalCaptureEnabled</key>
    <true/>
    <key>GCSupportsControllerUserInteraction</key>
    <true/>
    <key>GCSupportsGameControllerFramework</key>
    <true/>
    <key>NSGameControllers</key>
    <array>
        <string>Extended</string>
        <string>DualSense</string>
        <string>Xbox</string>
    </array>
    <key>NSGameMode</key>
    <dict>
        <key>OnLaunch</key>
        <string>Active</string>
    </dict>
</dict>
</plist>
EOF

# Codesign the bundle.
#
# Local development: MQ_SIGN_IDENTITY unset → ad-hoc signing ("-"), which
#                    Gatekeeper accepts on the same machine.
# Distribution:      export MQ_SIGN_IDENTITY="Developer ID Application: You (TEAMID)"
#                    before running this script. The output bundle is then
#                    ready for notarization:
#
#   ditto -c -k --keepParent build/Quake.app build/Quake.zip
#   xcrun notarytool submit build/Quake.zip \
#         --apple-id you@example.com --team-id TEAMID \
#         --password @keychain:AC_PASSWORD --wait
#   xcrun stapler staple build/Quake.app
#
# --options runtime is required by the notary service.
SIGN_IDENTITY="${MQ_SIGN_IDENTITY:--}"
if command -v codesign >/dev/null 2>&1; then
    codesign --force --deep --sign "$SIGN_IDENTITY" \
             --options runtime \
             build/Quake.app 2>/dev/null || \
        echo "Warning: codesign with identity '$SIGN_IDENTITY' failed (continuing anyway)"
fi

echo "Build complete! Binary: build/Quake.app"
echo "Note: Ensure id1/pak0.pak is available for testing. Run with: open build/Quake.app"
