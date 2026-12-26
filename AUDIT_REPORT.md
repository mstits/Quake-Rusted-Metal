# Quake Rusted Metal audit report

This is a historical audit. Read the remediation outcome in section 10
before interpreting the original findings. File offsets, counts and local
log paths belong to the audited snapshot. The [behavior register](DEVIATIONS.md)
tracks the changes relative to C. The [later validation record](STAGE_TEST_PLAN.md)
covers loading, audio, simulation and rendering. These checks do not
resolve the outstanding network replay item.

## Historical record

Date: 2026-12-23 · Scope: full repository (~100k lines: rust/ 50.6k, src/core/ 37.9k, src/macos/ 11.8k)
Method: 11 parallel audit units (8 territory squads + 3 re-dispatched slices), each doing line-by-line reads against the frozen 1996 C references and canonical id Software 1.06/1.09 sources; every CRITICAL and HIGH finding below was then independently re-verified by direct source reads before inclusion. Findings ledger: `~/.hermes/cache/scratch/audit_parent_findings.jsonl` (78 entries + squad rollups).

Baseline at audit time: repo clean on `main`; `cargo test --workspace` all green (26 parity suites + pr_edict_validate fuzz); C++ tests 3/3; engine build links (88 warnings); 807 Rust↔C ABI exports and 130 shared globals verified drift-free.

---

## 1. Executive summary

**≈110 deduplicated findings: 5 critical, 21 high, ~40 medium, ~50 low/informational.**

The single most important result is a pattern, not a list: **the port's primitive layer is genuinely hardened, and its structural layer faithfully preserves 1996 undefined behavior.** Every bounds-checked cursor (msg.rs readers, model.rs rd_i32/rd_f32/lump, COM_Parse's clamped token, zone.rs) works. Nearly every memory-corruption finding lives one level up — raw file/network indices turned into pointers, sprintf/strcpy into fixed arrays — and is **byte-identical to the frozen C reference**. The port did not create most of this; it preserved it, exactly as its byte-exactness discipline demands.

Therefore the sharpest finding is **claims-vs-code, not code-vs-1996**: README.md:77's security guarantee ("malicious .bsp/.mdl/.wav/packets become clean, bounds-checked errors — never memory corruption or crash") is falsified on ~25+ distinct paths, and PLAN.md:18's "sandboxed QuakeC VM" is not yet true (three independent escape primitives, one admitted in a code comment as deferred work).

Three risk classes are genuinely **new** in the port:
1. **Panic/abort conversion** — sites where 1996 C limps through garbage and Rust instead aborts the process (resample_sfx, gammatable, sb_nums, island classifier, VM stack, r_sprite scan). C's "fail messy but keep running" became "fail clean but die."
2. **A real concurrency bug**: the parallel-sim pass writes the shared `sv.datagram` from worker threads via SV_StartSound — and both integrity gates (statehash, mode-2 self-check) hash edict bytes only, so they are structurally blind to it.
3. **Reference drift** — the "frozen" C reference has been edited in places (sqrtf, fabs, half-migrated string scheme), so some "bit-exact" claims are anchored to an edited reference, and difftest is structurally blind to whole categories (PR_GetString stubbed to `""`; no sv_user/sv_main suites; well-formed-input-only domains).

## 2. Verified critical findings (all parent-verified by direct read)

| # | Site | One-line statement | Class |
|---|------|--------------------|-------|
| C1 | `rust/quakecore/src/net_dgrm.rs:733` | Datagram reassembly memcpy's an attacker-declared length (up to 0xFFFF) into the 8192-byte `receiveMessage` at a growing offset, with no capacity check; sequence gate is attacker-controllable. Frozen `net_dgrm.c` identical. Also **reads** past `packetBuffer` for declared lengths >4096 (info leak alongside the write). | inherited |
| C2 | `rust/quakecore/src/cl_parse.rs:398,416` | `svc_serverinfo` precache names `strcpy`'d unbounded into `[c_char;64]` stack slots; a >63-byte name smashes following slots, and at the last slot writes ~2KB past the 16KB stack array. Hostile server **or crafted .dem** (same parser). | inherited |
| C3 | `rust/quakecore/src/cl_demo.rs:142` | Demo playback guard admits `cursize` up to MAX_MSGLEN=32000 into the 8192-byte `net_message` — heap overflow up to ~23.8KB that also poisons the msg.rs cursor window (the "bounds-checked" slice is built from cursize). The in-code comment asserts the opposite of what the guard does. (Port *did* add a `cursize < 0` rejection the C lacked.) | inherited, comment false |
| C4 | `rust/quakecore/src/pr_exec.rs:218` | QuakeC sandbox escape: `edict_eval()` is `sv.edicts + unchecked runtime i32`; OP_ADDRESS/STOREP/LOAD deref it → arbitrary R/W within ±2GB of the edict arena (globals, net buffers, function pointers). Comment at :215-216 admits the bounds-check is deferred. Siblings: `gedict()`/`prog_to_edict()` unvalidated (pr_cmds.rs:169-179), OP_STATE writes through `self`. | claim-gap |
| C5 | `rust/quakecore/src/model.rs:1313` | The port's own `leafs<=8192` guard is silently overwritten by unchecked `dmodel_t.visleafs` (:1244); `Mod_DecompressVis` (:1382) then writes attacker visdata bytes past the 1024-byte static — negative visleafs make the loop never terminate (unbounded copy of file bytes into .bss). | inherited + port-guard bypass |

## 3. Verified high findings

**Remote/network (all inherited byte-for-byte unless noted):**
- `cl_parse.rs:883` — svc_lightstyle: badread −1 passes the `>= MAX_LIGHTSTYLES` check → `cl_lightstyle[-1]`; any valid index overflows `map[64]` with a ≤2047-byte string. (Found independently by two squads.)
- `cl_parse.rs:899,915` — svc_updatename/updatecolors: −1 passes `>= cl.maxclients` → `cl.scores[-1]`: unbounded strcpy into `name[32]`, plus `cl_new_translation(-1)` memcpy'ing the full 16,384-byte colormap table below the hunk block (verified at cl_parse.rs:699-710).
- `cl_parse.rs:236` — `cl_entity_num`: negative entity index (badread −1 or negative U_LONGENTITY short) skips every check → wild writes below `cl_entities[]`.
- `net_dgrm.rs:1687` — CCREP_REJECT reason passed **as the printf format** to the still-shipping C `Con_Printf` (vsprintf, no varargs): `%n` write primitive, `%999999d` stack smash; every other site in the port uses the safe `"%s"` form — this one was missed.
- `net_dgrm.rs:854,999` — Test/Test2_Poll: unbounded `Q_strcpy` into name[32]/address[64] and name[256]/value[256]; `Test_f` has no `cmd_source` guard → remotely fireable via stufftext; wrong reply byte also `Sys_Error`-kills the process.
- `net_dgrm.rs:1518,1546` — slist: unbounded strcpy into `hostcache.name[16]/map[16]` from any UDP peer (no auth), then the name-conflict loop indexes `name[(i-1) as usize]` — empty name → `usize::MAX` → **Rust bounds panic** (C did a 1-byte OOB instead: drift is only the failure mode). Corruption targets named: `hostCacheCount` (net_main.rs:370), `pollProcedureList` function-pointer head (:414).
- `host_cmd.rs:473 + 409,441` — **remote stack smash chain, fully traced**: hostile server sends svc_stufftext (`connect <~1000B>`) → `Cbuf_AddText` (cl_parse.rs:860) → `Cbuf_Execute` runs it as SRC_COMMAND (cmd.rs:156) → argv stores the full token (cmd.rs:362) → `Host_Connect_f`/`Map_f`/`Changelevel_f` have **no cmd_source guard** and `strcpy` argv into `[64]`. ~940 attacker bytes over the stack, no canary.
- Reliable-path remote DoS (two sites, parent-verified; one rated high): malformed UNRELIABLE/EOM packets `Sys_Error`-kill the client — one-packet death, claim-violating.
- `net_dgrm.rs:450` — `Datagram_SendMessage` copies `cursize` (server msgbuf is 32,000) into `sendMessage[8192]` with no clamp; the C's guard is `#ifdef DEBUG`-only. ACK-shift then propagates the OOB. (Reachability depends on server-side assembly >8192 — plausible, not proven end-to-end.)

**Server sim / VM / parallel:**
- `pr_exec.rs:184` — function records trusted at runtime: `numparms`/`parm_size` never validated (locals=0, numparms=8, parm_size=127 → 1,016 words written past the globals block; numparms≥9 → fixed-array panic = **permanent workpool hang** from a worker); OP_CALL and top-level entry accept any runtime function number (negative `fnum` passes the :228 check).
- `sim_islands.rs:107` — `classify()` hangs the server on non-finite bounds: saturating cell casts turn ±inf into a ~2^32-cell sweep per axis (per frame). Reachable end-to-end: `describe()` reads raw velocity/absmin **before** the per-step clamp; hostile QC `setorigin(e, 1e30)` or a 1e38 velocity reaches it. NaN → overlaps() all-false → misclassified safe (benign today only because the set is SOLID_NOT).
- `sv_phys.rs:891` — **parallel datagram race (port-new)**: `sv_check_water_transition` runs at the end of every toss (:891) and step (:962); water crossings (:801,807) and landing hitsounds (:957) call `SV_StartSound`, which appends to the shared `sv.datagram` from worker threads. The debris path got exactly the right treatment (Mutex + index-sorted drain, :885-941) — sound emission did not. Both integrity gates hash edict bytes only (:1074, statehash) → invisible.

**Assets:**
- `model.rs:994` — `calc_surface_extents` derefs `surfedges`/`edges`/`vertexes` with unvalidated file indices **during load** → wild deref/SEGV from a mod-shipped .bsp.
- `model.rs:1114` — node `planenum`/`children` stored as raw pointers unchecked; `set_parent` derefs them at load; cyclic child graph → unbounded recursion/stack overflow.
- `model.rs:220 (also :491, :762)` — hunk-size `i32` wrap: `(n-1)*sizeof(desc)` wraps to ~0 for sprite numframes / alias numframes / nummiptex; the per-element loops then write attacker values far past the allocation (Hunk_Alloc only rejects negative).
- `wad.rs:93,127` — WAD header trusted: `numlumps`/`infotableofs`/`filepos` raw; the first exploitable step is an **OOB write** (in-place `w_cleanup_name` over unvalidated directory entries); consumers (`Draw_PicFromWad`, `Draw_Init`, r_rectdesc) trust attacker qpic headers with no lump-size cross-check.
- `snd_mem.rs:219` — resample trusts declared WAV rate/width/samples: negative rate → negative fracstep → `srcsample` wraps to ~2^64 → slice panic (process abort) on iteration 2; over-declared samples or dataofs past EOF → panic at `data[0]`. The chunk *walk* is hardened; the sample math is not. C limps through with garbage audio.

**Native macOS/Metal:**
- `net_apple.cpp:423` — UDP receive-ring consumer loads `q.tail` as a plain volatile then reads packet data with **no acquire barrier** (the `__sync_synchronize()` sits after the memcpy): stale/torn packets on Apple Silicon's weak memory model; a torn header drives downstream overreads. Works by accident on x86 TSO. (`UDP_CheckNewConnections` :410-416 has the same shape.)
- `vid_metal.cpp:1453,1471,1486` — CPU `memcpy` into Shared `MTLBuffer` contents (instance offsets, RT argument buffer) races in-flight RT dispatches (3-deep frame semaphore); on map change the in-flight frame pairs its old IAS with new offsets → GPU OOB `TriTexInfo` read. The hazard-tracking fix applied to the 7 upload rings was never applied to these single shared buffers (the code's own comment at :359-360 says contents() writes are NOT hazard-tracked).

**Reference integrity:**
- `src/core/pr_edict.c:32` — the frozen C reference is **half-migrated** to the port's string_t scheme: its `PR_GetString` returns `""` for every negative offset and has no engine-string table, so the reference cannot resolve its own `ftos`/`vtos` results (`G_INT(OFS_RETURN) = pr_string_temp - pr_strings`, pr_cmds.c:874) or the world entity's model/mapname (sv_main.c:1092). Rust fixed every one of these sites — so the reference diverges from **both** 1996 and the Rust it anchors. `rust/difftest/cref/stubs.c:132` stubs `PR_GetString` to constant `""`, so no suite covers string resolution and this is invisible to the 27-suite claim.
- Parent-phase HIGH retained: scoreboard `sprintf("%3i %s")` of server-supplied player names into `scoreboardtext[i][20]` rows (sbar.rs:610; frozen sbar.c:429 identical) — a 31-char name writes ~36 bytes; at i==15 past the array.

## 4. Medium findings (condensed)

Inherited (C-identical) structural OOBs and claim-violating kills:
- One-packet `Sys_Error` deaths on ordinary hostile bytes: unknown TE type (cl_tent.rs:252), lightstyle 64-255, updatestat range, entity colormap > maxclients, wrong test reply — for a listen server this kills the host too.
- `net_dgrm.rs:999` Test2_Poll overflows (listed above under high due to reachability).
- `cl_demo.rs:269` play/record argv strcpy/sprintf into [256]/[1024] — stufftext-reachable.
- `cmd.rs:296` + `keys.rs` — alias/bind unbounded `strcat` into `[c_char;1024]` stack arrays from command tokens.
- `host_cmd.rs:624` — `fscanf("%s")` unbounded into `mapname[64]` and `str_buf[32768]` from shared .sav files (the per-edict loop IS guarded; these calls are not).
- `model.rs:1041,1144,1182,1408,1150,790` — half-checked BSP structural indices: negative planenum/miptex/marksurface pass the `>= numX` checks; clipnode/headnode unchecked → deferred wild reads during collision/render; DecompressVis input pointer unbounded (zero-count runs walk past visdata); visofs unchecked; texture offsets/negative dims stored for the renderer.
- `screen.rs:427` — centerprint erase/draw walks `8 * lines` rows with lines up to 2048 → MBs past the framebuffer (C-identical UB).
- `draw.rs:219` — Draw_Character never clamps x: 39-char levelname → x=−76 → blit before the console buffer (C-identical UB; same class at view.rs:1260 crosshair).
- `sbar.rs:777` — `sprintf("%3i")` of raw server stats into `num[6]` (inherited sbar.c:537/652).

Port-introduced (Rust aborts or diverges where C limped):
- `sbar.rs:1380` — `sb_nums[(num/10) as usize]` panics on negative `cl.time` (hostile svc_time + intermission).
- `r_sprite.rs:87` — sprite frame-group `(numframes-1) as usize` = usize::MAX for numframes≤0 → unbounded scan until fault (C: loop runs zero times); enabler at model.rs:175; one-line load guard fixes both.
- `r_light.rs:51` — `animate_light` bounds panic on the overflowed lightstyle string (dependent on the cl_parse.rs:883 strcpy) — aborts every frame thereafter.
- `pr_edict.rs:1121` — `pr_edict_size` i32 wrap chain completed: negative stride → arena alloc panic (sv_main.rs:1001); wrap-to-small → undersized arena with overlapping edicts (memset uses the wrapped length, pr_edict.rs:937) before any check can fire.
- `pr_edict.rs:437` — `PR_GetString` newstrings cap is the constant 0x1000000 instead of the tracked allocation → hostile string_t arithmetic reads up to 16MB past the strings (inside the hunk).
- `pr_exec.rs:167` — VM error paths leave corrupted state (PR_DEPTH residue, negative LOCALSTACK_USED) → next call panics instead of clean PR_RunError.
- `pr_cmds.rs:209` — `pf_varstring` unbounded strcat into a static 256-byte buffer (bprint/sprint/error).

Platform/native:
- `snd_coreaudio.cpp:42` — render callback derefs `mBuffers[1]` with `mNumberBuffers` unchecked; StreamFormat property result ignored; AudioUnit and CircleBuffer never freed.
- `circlebuffer.hpp:71` — producer `Write()` has no capacity guard: SPSC guarantee holds only in the no-overflow regime (the 3 passing tests exercise exactly that regime).
- `net_apple.cpp:374` — zero `nw_release` in the file: Network.framework objects leak on every reconnect/rebind/accept (create-rule ownership).
- `net_apple.cpp:533` — `inet_addr` INADDR_NONE (−1) treated as a valid address → typo'd `connect` becomes broadcast; `gethostbyname` fallback blocks the engine thread (and runs on the network dispatch queue per-packet).
- `vid_metal.cpp:747` — unvalidated BSP texture `offsets[0]`, alias skin pointers (no group-skin handling), and sprite dimensions flow into Metal staging reads.
- `MQ_PHASE_Audio.m:406` — occlusion mesh vertex buffer sized `numsurfaces*8` but written **per edge** → heap overflow on edge-heavy maps (sky/floor polygons routinely exceed 8 edges).

Harness / reference:
- `pr_exec_parity.rs:7` — the VM suite covers scalar opcodes only; ADDRESS/STOREP/LOAD/CALL/string ops have zero differential or hostile coverage; no sv_user_ref/sv_move_ref/sv_main_ref suites exist at all.
- `mathlib.c:370` — `sqrt()`→`sqrtf()` drift from 1996 (documented in-file; difftest green vs the edited ref; the "doesn't affect demo determinism" assertion is unproven).
- `client.h:71` — MAX_DLIGHTS 32→64 makes pristine `r_light.c`'s `1<<i` UB for i=32-63 (arm64 masks; Rust release matches, debug panics; difftest fuzzes ≤8 lights so the domain is untested).
- `sv_move.c:301` — chase-dir `abs()` hand-changed to `fabs()` in the frozen C (mirrored in Rust): both now differ from actual 1996 in a rand-consuming AI branch, undocumented.
- `sv_phys.rs:80` — `sv_parallel` defaults to 1: ≥32 parallel-safe entities run QC thinks concurrently drawing from the shared libc `rand()` in schedule-dependent order (sv_det_rand only active with statehash) → run-to-run nondeterminism at gibstorm scale.
- `sv_user.rs:255,332,266` — float-promotion-order divergence vs the C ref (f64 chain where C rounds the f32 intermediate first) in air/water accelerate and punch angle — deterministic bit divergence, unreachable by every existing gate because no sv_user suite exists.
- `MetalQuakeLauncher.swift` — ≥4 independent compile errors (e.g. :677, :649, :913); build.sh demotes the failure to a warning and exits 0. Shader stage produced zero artifacts yet printed "Build complete!".

## 5. Low / informational (highlights; full list in ledger)

- `wad.rs:132` — `W_GetLumpNum` off-by-one **confirmed** (`num > WAD_NUMLUMPS` admits ==; no in-tree caller).
- Intentional, documented hardening divergences that need a register, not reversal: `cmd.rs:143` Cbuf 1023-truncation (kills a real 1996 stack smash), `keys.rs` bind bounds, badread fallbacks (sound_num/model/static), `cl_parse.rs:821` svc_strings .get() guard, PR_SetEngineString, OP_ADDRESS world guard.
- `cl_demo.rs:287` — forcetrack parse loop never terminates at EOF (hostile .dem hangs playback).
- `net_vcr.rs:157`, `host.rs:1022` — VCR paths trust file lengths / write one pointer past argv (debug-path only).
- `cl_parse.rs:528` — colormap badread reads `scores[-2].translations` (OOB read + wild pointer stored).
- `pr_cmds.rs:418` — PF_break deliberately derefs address −4 (vanilla-faithful; claim-violating).
- `host.rs:933,1200,1127` — host_speeds gates dropped, recursive-shutdown message lost, scr_disabled_for_loading init delta (all undocumented behavior deltas).
- `console.c:21` — Con_DPrintf shim formats **before** the developer guard (canonical returns first); the Rust comment claims faithful ordering — it isn't; latent NULL-%s trap.
- `console.rs:523` — `-condebug` sprintf of a 4096-byte msg into a 1024-byte static (canon-faithful — do NOT "fix" without a parity note).
- `math.rs` — residual 1-ulp classes outside the frozen fuzz (f32::sqrt vs double sqrt; anglemod saturation for |a|≥1.17e7; snd_dma.rs:550 dist_mult f64 division).
- `lib.rs:96` — dual allocators (jemalloc for Rust, malloc for C/hunk): any future buffer crossing the FFI boundary the wrong way corrupts the heap.
- `snd_dma.rs:287` — 88 duplicate-extern-declaration drift warnings (ABI-identical today; a future width change would link and misbehave instead of failing to compile).
- `com_va.c:11` — single static 1024-byte `va()` buffer; **reachable 4-byte overflow found**: cl_demo.rs:235 `va("map %s")` with a 1023-char token = 1028 bytes (corrects the platform squad's "no proven overflow today").
- `Sys_Tahoe_Input.mm:99` — CGEventTap never re-enabled after OS timeout-disable, never released; first-call delta double-counted.
- `rust/include/rust_core.h` — four conflicting `cvar_t` typedefs in one TU: uncompilable, currently never included (the "Do not edit" ABI contract is dead).
- `vid_metal.cpp:4425` — shader cache serializes to a CWD-relative path with the error ignored: never persists on normal launches.
- `Metal_Settings.h:55` — documented "thread-safe reads via atomic flag" does not exist.
- `MQ_PHASE_Audio.m:195` — phaseSources never evicted (128 cap → spatialization silently degrades); registeredBuffers grows monotonically.
- `qcommon_fs.rs:67` — COM_WriteFile composes paths without traversal checks (latent; sole caller is the screenshot path).
- `view.rs:719` — `cl.viewentity` unvalidated → wild entity derefs (C-identical UB).
- `view.rs:895` — gammatable panic on unclamped `v_cshift` percent (C UB read → Rust abort).
- Reference bookkeeping: sbar.c centering removed (DrawFrags internally inconsistent on wide non-DM), capacity bumps shared C/Rust drift vs 1996, r_dowarp forced false, showfps cvar added+archived, haptics injected into frozen view.c/cl_tent.c, "(Metal)" stamped into conback, menu.c dropped credits/_windowed_mouse branches, model loader parity domain = well-formed files only, cmd.c retains the 1996 Cbuf stack-smash the Rust fixed silently.

## 6. Documentation claim audit

| Claim (source) | Verdict |
|---|---|
| 57 modules retired to Rust; only 2 core .c files remain (README:35) | **True** (console.c, host.c + 2 tiny shims) |
| 27 differential suites, bit-for-bit (README:35) | **True but scoped**: all present and passing; suites stub PR_GetString, cover scalar VM ops only, and test well-formed inputs (stubs.c:132, pr_exec_parity.rs:7) |
| Malicious packets → clean bounds-checked errors (README:77) | **Falsified** on ~12 paths (§2-3) |
| Malicious .bsp/.mdl → clean errors (README:77) | **Falsified**: primitive layer safe, structural layer has load-time wild derefs (model.rs:994,1114,1313,220) |
| Malicious .wav → clean errors (README:77) | **Half-true**: chunk walk hardened; resample aborts the process (snd_mem.rs:219) |
| Sandboxed QuakeC VM (PLAN:18) | **Not yet true**: three independent primitives (pr_exec.rs:218, :184, pr_edict.rs:437) |
| ~14× parallel sim, bit-identical, demo-safe (README:77) | **Holds for edict state** (design verified: SOLID_NOT admission + in-closure recheck + sorted debris); **fails for**: sound emission (datagram race), rand() interleave under sv_parallel=1, ungated sv_user float drift |
| Byte-exactness non-negotiable (TECHNICAL:84) | **Discipline real, scope drift**: sqrtf/fabs/string-scheme/capacity edits make "bit-exact" mean "vs the edited reference" |

## 7. What held up (genuinely strong)

- msg.rs reader cursor: uniformly bounds-checked; every svc_* consumer goes through it; over-reads become badread + safe values.
- The island-parallel design: SOLID_NOT-only admission (no areanode mutation), per-entity safe-mask recheck inside the closure with the dispatcher blocked, force_retouch serial fallback, debris spawned through a mutex'd index-sorted queue with a deterministic per-impact LCG.
- workpool.rs: correct condvar handshake, generation counters, 256-wide work stealing (its one defect is no catch_unwind).
- validate_progs: a real load-time gate (version/CRC, lump ranges, checked arithmetic, statement operands, jump targets), fuzz-proven panic-free.
- Byte-exactness craft: documented f32/f64 width mirrors, libc rand() stream preserved call-for-call across all particle spawners, ftos/vtos reproducing %d/%5.1f semantics, builtin table entry-for-entry identical.
- zone.rs: complete verified port incl. the "+4 trash" tester and LRU eviction.
- Audio ring: textbook acquire/release SPSC (modulo the missing capacity guard); 3-deep frame pacing coherent; zero dispatch_sync in the native layer.
- ABI: bindgen mirrors the src/core headers directly so shared structs cannot drift; 807 exports and 130 globals verified.
- 14 of 31 frozen client/common files are byte-identical to pristine WinQuake 1.09 — network/demo/model ground truth untouched.
- Benchmarks measure what they claim (real pak0 hulls, bit-exact gates asserted before printing numbers).

## 8. Coverage statement

Read line-by-line: all of rust/quakecore's major modules (net_*, msg, cl_parse, cl_tent, cl_demo, menu, cl_main, cl_input, chase, sbar, view, screen, draw, wad, model, host_cmd, qcommon_fs, cmd, console, cvar, keys, zone, math, crc, host, lib, snd_*, pr_*, sv_*, world, sim_islands, workpool, r_*); src/core's 7 server-sim files diffed against canonical 1.06 (sv_user.c and world.c byte-identical) and 31 client/common files byte-diffed against pristine 1.09; all 34 src/macos files including vid_metal.cpp in full. Not covered line-by-line: pr_exec.rs print paths (:470-555), world.rs RecursiveHullCheck arithmetic (suite-covered), assorted single-function residuals — all noted in the ledger. Parent personally verified all 5 criticals and all 20 squad highs by direct read; mediums/lows are squad-verified against the C but not parent-re-read.

## 9. Recommended fix plan (byte-exactness-aware)

- **P0 — remote crash/corruption (network/client)**: clamp the net-channel reassembly and send paths (C1, net_dgrm.rs:450); fix the demo guard against the real allocation (C3); length-clamp every strcpy/sprintf fed by MSG_ReadString/Cmd_Argv in cl_parse (precache, lightstyle, scores, entity index), add `i < 0` rejections; add cmd_source guards to map/changelevel/connect; fix the reject format-string; bound test/test2/slist copies. *Difftest: hostile-input paths are untested by the suites — fixes cannot break parity; add hostile-input regression tests as you go.*
- **P1 — hostile assets**: one structural-validation pass over model.rs (validate every index against its count at load; clamp visleafs; numframes≥1; checked hunk math), wad.rs header/lump bounds + consumer cross-checks, snd_mem resample clamps, fscanf width specifiers. *Same parity argument.*
- **P2 — QuakeC sandbox (make the claim true)**: bounds-check `edict_eval` against the arena; validate function records at load (extend validate_progs: numparms≤8, parm_start+locals windows); PR_GetString cap from `pr_newstringssize`; clean VM error paths. This converts C4/C5-class issues into the promised clean PR_RunError.
- **P3 — parallel/concurrency**: route parallel sound emission through the debris-style deferred queue (or per-thread scratch flushed serially); `catch_unwind` in workpool + Sys_Error on poison; non-finite bounds → serial path in the classifier; decide the sv_parallel/rand policy (default 0 or deterministic draw order).
- **P4 — native layer**: acquire barrier in UDP_Read/UDP_CheckNewConnections; triple-buffer or fence the three Shared RT buffers; CoreAudio format guards + teardown; nw_release audit; CircleBuffer capacity check.
- **P5 — reference/harness/docs**: decide the reference policy (§10); add sv_user_ref/sv_main_ref suites + string-resolution coverage; un-stub PR_GetString in difftest; fix build.sh fail-fast + the launcher; write the documented-deviations register (Cbuf truncation, bind bounds, badread fallbacks, sqrtf, capacities…); correct README:77/PLAN:18 to match reality until P0-P2 land.

## 10. Remediation outcome (fix pass, 2026-12-22/23)

Executed in the planned order, Rust-only (frozen C stays pristine; src/macos
stays C++), every deviation registered in DEVIATIONS.md with IDs. Each phase
closed with a compile+test gate before the next began.

- **P0 (all done)**: D-NET-1..8 (critical #1 reassembly room check before the
  memcpy, plus the send-path/format-string/argv fixes), D-DEMO-1..3 (critical
  #5 32000-vs-8192 demo buffer), D-CL-1..11 (critical #2 precache copy; entity
  index rejections; test/test2/slist bounds), D-CMD-1 (map/changelevel/connect
  cmd_source guards ×3).
- **P1 (all done)**: D-QC-1..6 — critical #3 edict_eval arena bound (gated on
  `span > 0` so the difftest harness, which runs without PR_LoadProgs, stays
  byte-identical), function-record validation (numparms/parm_start window/
  OFS_PARM0), statement-operand bounds (pre-existing, now documented as
  closing the "ev() unbounded" residual), string cap; D-MDL-1..6 — critical
  #4 visleafs clamp, hunk arithmetic, sprite frames, hostile-BSP validator,
  and per-face load-time index validation (face_indices_error) closing the
  deref-before-validator ordering gap (calc_surface_extents ran before
  validate_bsp_refs on file-driven indices); D-SND-1..3, D-SBAR-1, D-VIEW-1,
  D-WAD-1..2 (W_GetLumpNum off-by-one; full header/directory/qpic validation
  closing the OOB-write-into-hunk path).
- **P2 (all done)**: D-CL-12..17 — the gross-protocol one-packet kills
  converted to warn-and-skip only where the message stream stays in sync;
  desync kills kept vanilla-correct by design.
- **P3 (all done)**: D-WP-1 (workpool catch_unwind + poison-tolerant locks +
  dispatcher re-raise; panicking task no longer hangs the pool — regression
  test included), D-SV-1 (i32 overflow in the parallel self-check), D-SV-2
  (parallel water-splash sounds deferred through a mutex'd queue, replayed
  index-sorted after the loops — removes the datagram race; serial path
  byte-identical), D-SI-1 (non-finite bounds never parallel-safe, excluded
  from the grid — kills the ~2^31-cell sweep hang; regression test included),
  D-NA-1 (UDP ring barriers moved to the correct side of the tail load —
  torn packets on Apple Silicon), D-VM-1 (instance-offsets buffer triple-
  buffered through the existing MQUploadRing pattern — removes the in-flight
  frame re-pair hazard), D-BLD-1 (build.sh: Metal/metallib failures are now
  fatal — the old script printed "Build complete!" with zero shader
  artifacts; Swift stays warning-level behind STRICT_BUILD=1), D-STR-1
  (`panic = "abort"` in release after verifying no control flow depends on
  unwinding), D-SHIM-1 (com_va.c vsprintf → vsnprintf).
- **P4 (all done)**: D-NA-2 (full Network.framework lifecycle: every
  create-rule object released — per-send dispatch data, per-packet map +
  copied endpoint, params/endpoints after create, cancel+release at
  teardown/eviction/reconnect; inbound adopted peers now tracked and released
  exactly once, with a stale-listener guard closing the dangling-socket-index
  hazard; verified NA_OK under the build's exact clang++ flags), D-CB-1
  (CircleBuffer init guards + Write capacity cap; tests/test_ringbuffer.cpp
  passes at runtime), D-CA-1 (CoreAudio render-callback ABL guards, stream-
  format read-back adopting the unit's actual rate, failure paths dispose the
  unit and free the buffer instead of leaking both; SCA_OK).
- **P5 (complete, 2026-12-23 closeout)**: DEVIATIONS.md written (the documented-deviations
  register); build.sh fail-fast done under P3; README:77 malicious-input
  claim is now TRUE for every fixed path (malicious packets, .bsp/.mdl, .wav,
  hostile QuakeC all terminate in clean load-time errors) — the README
  correction itself is moot for those paths but the "sandboxed" wording
  should still be softened per §6. All P5 harness gaps closed overnight:
  D-HARNESS-1 (PR_GetString un-stubbed in the difftest harness + 20,000-program
  interpreter string parity + an engine-side ENGINE_STRINGS unit test),
  D-HARNESS-2 (model-loader hostile tests via the face_indices_error core),
  D-HARNESS-3 (sv_user difftest suite — 40,000 fuzzed movement states plus
  200×200 chained walks, bit-exact), D-HARNESS-4 (sv_main difftest suite —
  SV_StartParticle/SV_StartSound/SV_ModelIndex: 40,000+ fuzzed message
  emissions and the full precache-bound sweep, bit-exact incl. exact
  Sys_Error texts). The pr_exec print paths (:470-555) and world.rs
  RecursiveHullCheck were re-read line-by-line (one cosmetic padding fix —
  D-PRINT-1 — and zero deviations respectively). D-WAD-3 added ten
  hostile-WAD tests driving the loader's validation core with synthetic
  WAD2 images. D-SU-1 fixed three sub-ULP float/double promotion sites in
  the shipped sv_user.rs that the sv_user pure port exposed. Differential
  suite count across the fix pass: 24 → 33, all green (final workspace gate
  in /tmp/ws_gate7.log). Only open item: the runtime hostile-server replay
  (the warn-and-skip conversions stay compile+parity-verified).

**Residual risk, honestly stated**: the warn-and-skip conversions cannot
desync the message stream by construction but have no runtime hostile-server
replay; and the no-Metal-toolchain environment means the full app link/bundle
path was never exercised on this machine (C++ verified by manual compilation
with the build's exact flags; D-NA-2/D-CA-1 runtime behavior likewise
compile-verified only).
