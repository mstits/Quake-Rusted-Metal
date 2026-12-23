# DEVIATIONS.md — Hostile-Input Behavior Register

Every deviation from the frozen 1996 C reference (`src/core/`) on hostile or
malformed input is documented here. IDs are referenced from inline comments in
the Rust (`D-*-n`).

**Policy (fix pass, 2026-12):** fixes land in Rust only; the frozen C stays
pristine as the difftest oracle. On *valid* input every fix is
behavior-identical to vanilla — the clamps and guards only trigger where the C
was already undefined behavior (overflow, OOB, format-string smash, hang).
Deviations below are therefore *hostile-input-only* behavior changes, chosen
so that remote or local hostile data can no longer corrupt memory, panic the
process, or hang it.

**Classification note:** most of these bugs were inherited byte-identically
from the 1996 C (see AUDIT_REPORT.md); a few became *reachable* only because
of this port's capacity bumps (MAX_MSGLEN 8000→32000) — called out per ID.

Verification: `cargo test -p quakecore --features engine --lib` (24/24, incl.
3 new hostile-input tests) and full `cargo test --workspace` (31/31 suites)
green after every fix batch.

## Network (net_dgrm.rs)

- **D-NET-1** `Datagram_GetMessage` DATA path: a fragment whose
  attacker-declared length does not fit `receiveMessage[8192]` at the current
  offset now abandons the partial reassembly and drops the packet, instead of
  `Q_memcpy`-ing up to 64KB past the buffer (remote memory corruption) and
  reading past `packetBuffer` (info leak). C shape preserved for all
  legitimate traffic: zero-length fragments still advance the sequence, and
  the loop keeps draining the datagram queue otherwise.
- **D-NET-2** UNRELIABLE path: an attacker-declared length larger than
  `net_message.maxsize` drops the packet (counted in `shortPacketCount`)
  instead of `SZ_Write`-ing it (C then died in `SZ_GetSpace` — one-packet
  kill). Unsigned compare also catches a length underflow below 8.
- **D-NET-3** EOM path: reassembly that would push `receiveMessageLength`
  past `net_message.maxsize` abandons the partial reassembly and drops,
  instead of assembling past the buffer (C: `SZ_GetSpace` kill).
- **D-NET-4** `SearchForHosts` slist reply: name/map/cname copies clamped to
  `Q_strncpy(..., 15)`; the protocol-mismatch `"*"` prefix path writes
  `name[0]='*'` + clamped remainder instead of `strcpy`+`strcat` through the
  16-byte fields. In-bounds names behave exactly as vanilla.
- **D-NET-5** hostcache duplicate-name suffix bump: the C index arithmetic
  (`name[-1]` on empty names; `name[i]`, `name[i+1]` past `[16]` on 16+-char
  names) is replaced by the checked helper `hostcache_bump_suffix` (C char++
  wrapping preserved via `wrapping_add`). Empty names: no-op (C read
  `name[-1]`). Long names: no suffix growth past the field. C behavior for
  names ≤ 14 chars is identical.
- **D-NET-6** `Datagram_SendMessage` / `Datagram_SendUnreliableMessage`: the
  "message too big" guards are live in Rust. In C both sit inside
  `#ifdef DEBUG` (net_dgrm.c:143/:269), so release builds silently smashed
  `sendMessage[8192]` / `packetBuffer`. This port's MAX_MSGLEN bump
  (8000→32000) made the overflow *reachable*, which upgrades the C latent bug
  to a live one — hence a live guard rather than a parity restoration. A
  legitimate engine caller cannot produce an oversized message; if one
  appears it is an internal bug and dies loudly.
- **D-NET-7** `Test_Poll` / `Test2_Poll`: reply name/address/value strings
  clamped (`Q_strncpy`, count = field size − 1) instead of `strcpy`.
- **D-NET-8** CCREP_REJECT: the attacker-controlled `reason` string is passed
  to `Con_Printf` as an *argument* (`"%s"`), not as the format string
  (C: `vsprintf` stack overflow).
- Tests: `hostile_net_tests` (net_dgrm.rs) — channel-room rule, suffix-bump
  vanilla match + never-out-of-bounds, RED→GREEN verified.

## Client parse (cl_parse.rs, cl_tent.rs)

- **D-CL-1** `svc_lightstyle` with `style >= MAX_LIGHTSTYLES`: warn, consume
  the style string (stream stays aligned), skip the style — instead of
  `Sys_Error` (one-packet kill).
- **D-CL-2** `U_COLORMAP` index > `cl.maxclients`: fall back to the default
  colormap instead of `Sys_Error`.
- **D-CL-3** `svc_updatestat` out of range: warn, consume the long, skip —
  instead of `Sys_Error`.
- **D-CL-4** `cl_entity_num`: negative indices (reachable via U_LONGENTITY's
  `MSG_ReadShort` and `svc_spawnbaseline`) are rejected with `Host_Error`
  before any pointer use. This is *not* a graceful skip yet — the P1/P2 pass
  will convert it to skip-and-continue; today it closes the
  `offset(-k)` write path before `cl_entities`. C behavior was silent OOB.
- **D-CL-5** `svc_updatename` / `svc_updatefrags` / `svc_updatecolors` out of
  range: warn, consume the value, skip the slot — instead of `Host_Error`
  (one-packet kills).
- **D-CL-6** `cl_new_translation`: two-sided slot guard (C checked only the
  upper bound; a negative slot read `scores[-1]` and memcpy'd 16KB from OOB);
  bad slots are skipped with a warning instead of `Sys_Error`.
- **D-CL-7** `svc_setview`: values outside `[0, MAX_EDICTS)` are ignored
  instead of stored (C later dereferenced `cl_entities[viewentity]` wildly).
- **D-CL-8** lightstyle `map[64]` clamped copy (count 63). Also removes the
  root cause of the `R_AnimateLight` index panic (r_light.rs:51): `length`
  can no longer exceed 63.
- **D-CL-9** precache model/sound table entries clamped (`Q_strncpy`, 63) —
  a longer name can no longer smash the following 16KB stack-array slots
  (critical #2).
- **D-CL-10** scoreboard name clamped to `name[MAX_SCOREBOARDNAME=32]`.
- **D-CL-11** unknown temp-entity type: warn and return instead of
  `Sys_Error`. Honest limitation: after an unknown TE type the packet's
  payload length is unknown, so parsing degrades until the next message
  boundary — memory-safe (all parse paths are bounds-checked), but not
  resynchronizing. Vanilla's choice was to kill the process.
- **D-CL-12** `cl_entity_num` returns a scratch entity for out-of-range
  indices instead of `Host_Error`. A hostile server could kill the client
  with one negative/oversized entity number (U_LONGENTITY,
  svc_spawnbaseline); the update now parses into the dummy so the message
  stream stays in sync. In-range indices behave exactly as vanilla.
- **D-CL-13** `CL_ParseStartSoundPacket` skips a sound with an out-of-range
  `ent` (all fields consumed; stream stays in sync) instead of
  `Host_Error`.
- **D-CL-14** `CL_ParseModel` treats a bad modnum (badread or hostile) as a
  null model with a console message instead of `Host_Error`.
- **D-CL-15** `cl_parse_static` drops an overflowing static (baseline parsed
  into the scratch entity) instead of `Host_Error` on "Too many static
  entities".
- **D-CL-16** `SVC_VERSION` mismatch warns and continues (the long is
  consumed) instead of `Host_Error`.
- **D-CL-17** `SVC_SIGNONNUM` with a stale signon state is ignored with a
  console message instead of `Host_Error` — one hostile byte no longer
  kills the client.
- Kept kills (vanilla-correct, an unparseable stream cannot be skipped):
  "Bad server message" / "Illegible server message" (unknown opcode),
  SVC_DISCONNECT, keepalive sanity checks.

- **D-SV-1** the `sv_parallel >= 2` self-check uses usize math for
  `n * pr_edict_size` (c_int multiply could overflow for a hostile progs
  that bloats the edict size and produce a wrong-size snapshot compare).
- **D-SV-2** the parallel physics pass defers its water-splash sounds
  (SOUND_QUEUE) and replays them after the loops in entity-index order.
  `SV_StartSound` appends to the C `sv.datagram`, which is not thread-safe;
  QC thinks never run in the parallel pass (the island classifier keeps
  think-due entities serial), so the splash sites were the only parallel
  sound source. Serial-path behavior is unchanged (direct call); the
  parallel pass was already unordered.

## Concurrency & shell (workpool, net_apple, vid_metal, build)

- **D-WP-1** the sim-pool catches worker panics (catch_unwind), keeps
  draining the batch, and re-raises on the dispatcher thread; mutexes are
  poison-tolerant. Previously a panicking task killed the worker thread,
  which never decremented `remaining` — the dispatcher waited forever.
  Release builds use panic=abort (D-STR-1), so this path matters for the
  dev/test profiles; the semantics are documented either way.
- **D-NA-1** the UDP rx/pending rings' acquire barriers moved to the
  correct side: the consumer barriers between the `tail` load and the
  packet read (previously after the memcpy — torn packets possible on
  Apple Silicon's weak memory model), and producers acquire before the
  `head` full-check. Slot-reuse releases added after both head bumps.
- **D-VM-1** the RT instance-offsets buffer moved from a single reused
  shared buffer into a triple-buffered `MQUploadRing` slot. The old
  `contents()` rewrite raced in-flight RT dispatches (map change re-pairs
  an in-flight frame's IAS with new offsets → GPU OOB TriTexInfo read).
- **D-BLD-1** build.sh fails loud: a Metal shader or metallib failure is
  fatal (the game would ship without RT/Mesh shaders); Swift launcher
  failure stays non-fatal but is clearly reported, and STRICT_BUILD=1
  makes it fatal. Previously failures printed "Warning" and the script
  still ended in "Build complete!" with zero shader artifacts.
- **D-STR-1** release profile sets `panic = "abort"`: a Rust panic can no
  longer unwind across the extern "C" boundary into the frozen C core
  (undefined behavior there — the C side has no unwinder). No engine
  control flow depends on unwinding (Sys_Error/Host_Error are the C
  longjmp path); the workpool catch_unwind degrades to abort-on-panic in
  release, which is the honest outcome. Dev/test profiles still unwind.
- **D-SHIM-1** `src/macos/com_va.c` (not frozen C — a macOS shim):
  `vsprintf` into the 1024-byte static became `vsnprintf`. Identical
  output for every input that fits; truncates where vanilla corrupted
  adjacent statics (e.g. `va("map %s")` with a >1020-byte name).

## Demos (cl_demo.rs)

- **D-DEMO-1** demo message guard now caps at the *real* buffer
  (`net_message.maxsize`, 8192) instead of `MAX_MSGLEN` (32000). Vanilla's
  guard constant (8000) sat below its 8192-byte buffer; this port's MAX_MSGLEN
  bump broke that invariant and a demo claiming cursize 32000 poisoned the
  msg cursor ~8KB past the buffer. Capping at maxsize restores the vanilla
  invariant; oversized/negative demo messages still abort with
  `Sys_Error` (as vanilla), since playback is a local, user-initiated action.
- **D-DEMO-2** `playdemo <name>`: clamped copy into `name[256]` (argument was
  `strcpy`'d unbounded; reachable remotely via svc_stufftext because the
  command executes with `cmd_source == SRC_COMMAND`).
- **D-DEMO-3** forcetrack header parse: a demo truncated before the newline
  (EOF) now prints a warning and stops playback instead of spinning on `getc`
  EOF forever (vanilla hangs identically). Track arithmetic uses wrapping ops
  to preserve C's int-wrap semantics in debug builds.

## Console commands (host_cmd.rs)

- **D-CMD-1** `map` / `changelevel` / `connect`: argument clamped into
  `name[MAX_QPATH=64]` via `Q_strncpy(..., 63)`. The `connect` path is
  remotely triggerable (svc_stufftext → `cmd_source == SRC_COMMAND` →
  `Cmd_Argv` full token) and was a ~940B stack smash on long arguments.
  Valid-length arguments behave exactly as vanilla.

## QuakeC VM sandbox (pr_exec.rs, pr_edict.rs)

- **D-QC-1** `edict_eval`: every edict byte-offset deref is bounded by the
  edict arena (`MAX_EDICTS * pr_edict_size`) before the pointer math; a
  hostile progs that `OP_STORE`s an arbitrary i32 into a pointer global can
  no longer gain ±2GB read/write through `OP_STOREP_*` (critical #3).
  Offending programs abort via `PR_RunError`. The bound is active only once
  a progs is loaded (`pr_edict_size > 0`, guaranteed by D-QC-5); the difftest
  harness drives programs without `PR_LoadProgs` and keeps vanilla behavior.
- **D-QC-2** `prog_to_edict`: same bound for entity references.
- **D-QC-3** `OP_ADDRESS` / `OP_LOAD*`: the field index comes from a writable
  QC global, so it is bounded to the edict's field space
  (`(pr_edict_size - offsetof(v)) / 4` == entityfields) before the pointer
  math; out-of-range field indices abort via `PR_RunError`.
- **D-QC-4** statement and function indices are bounded at the loop top /
  `OP_CALL` before `pr_statements.offset()` / `pr_functions.offset()`
  (a hostile progs could jump past the statement table or call a negative
  function index). Residual closed: `validate_progs` bounds every statement
  operand against `numglobals` at load (all three slots for non-jump
  opcodes, `a` for IF/IFNOT, jump targets in-range), so `ev()` global-slot
  reads cannot go wild for any progs that reaches the VM through
  `PR_LoadProgs`.
- **D-QC-5** `pr_edict_size` derivation is validated at load: entityfields
  must be in `[0, 8192]` (id progs use ~180) and the resulting size positive;
  this caps the edict arena and makes the D-QC-1/3 bounds meaningful.
  Vanilla trusted the progs header unconditionally.

## Model loader (model.rs)

- **D-MDL-1** submodel `visleafs` is clamped to `[0, 8192]` (the same bound
  load_leafs already enforced for the main model). It previously overwrote
  the validated `numleafs` and `Mod_DecompressVis` sized its row from it —
  a hostile header value overflowed the 1024-byte static (critical #4).
- **D-MDL-2** `Mod_DecompressVis` write loop: every write is capped at the
  row end. C checked the bound only *after* each RLE run, so a hostile PVS
  stream with a long zero-run near the row end wrote up to ~255 bytes past
  the static buffer. Excess bytes are dropped; legit maps are unchanged.
- **D-MDL-3** all lump-derived `count * sizeof(T)` hunk allocations are
  computed with checked multiplication (`hunk_count_bytes`) — a ~1.9GB
  hostile BSP previously wrapped the i32 multiply, hunk'd a tiny buffer and
  the loader then wrote the full count into it.
- **D-MDL-4** sprite `numframes` must be in `[1, 65536]` (C trusted the
  header; huge/negative values wrapped the hunk size). Legit sprites are
  unaffected.
- **D-MDL-5** BSP cross-reference validation pass, run once after
  `make_hull0` and before `set_parent`: node planes must point into the
  planes array, node children into the nodes∪leafs arrays, the node tree is
  traversed with revisit detection (a hostile cyclic tree previously made
  `set_parent` recurse forever), surface texinfo and surfedge indices are
  bounded, clipnode children bounded (−1 contents tolerated), leaf
  marksurface ranges bounded, marksurfaces→faces bounded, and each submodel's
  face range (checked in i64) and hull headnodes are validated. Violations
  abort via `Sys_Error("Mod_LoadBSPModel: corrupt <what> reference %i")`.
  `set_parent` is deferred until after validation. Residual: leaf
  `compressed_vis` only sanity-checked (`>= visdata base`), not length-checked
  against the PVS row — a hostile short visdata lump can still over-read
  within the hunk.
- **D-MDL-6** per-face load-time index validation in `load_faces`, BEFORE any
  deref: planenum/texinfo bounded, the face's surfedge range bounded, every
  edge index bounded (i32::MIN negation done in i64), every edge's two vertex
  indices bounded, and `lightofs < -1` rejected (it wrapped to a huge usize
  offset). This closes the ordering gap D-MDL-5 left: `calc_surface_extents`
  and the plane/texinfo/samples pointer setups ran during load, before the
  end-of-load validator, so a hostile .bsp took a wild deref/SEGV inside
  load_faces. Violations abort via
  `Sys_Error("Mod_LoadBSPModel: bad face <what>")`.

## Sound loader (snd_mem.rs)

- **D-SND-1** `S_LoadSound` rejects unusable WAV formats before they reach
  the resampler: `rate <= 0` made `stepscale` 0/NaN → `outcount` +inf →
  i32::MAX and the loop walked far past the cache buffer (C corrupted
  adjacent heap); widths other than 8/16-bit and negative sample counts
  corrupted the cache allocation. The sound is skipped with a console
  message instead. A wrapped/negative `load_sound_len` is likewise rejected.
- **D-SND-2** `resample_into` clamps the declared sample count to the PCM
  bytes actually loaded (`min(info.samples, filesize - dataofs)/width`). A
  hostile (or sloppy) `data` chunk length walked the resampler past the file
  buffer — the C over-read adjacent heap. Well-formed files are unaffected:
  `samples <=` available bytes.
- **D-SND-3** `resample_sfx` kernel returns 0 samples for a non-positive
  `stepscale` (defensive; all callers now gate the rate — the difftest
  kernel only ever sees valid rates, so parity is unchanged).

## HUD (sbar.rs)

- **D-SBAR-1** `Sbar_UpdateScoreboard` formats the score row with `snprintf`
  capped at the 20-byte row. Vanilla `sprintf`'d `"%3i %s"` with a 31-char
  name at offset 1 — ~37 bytes into a 19-byte tail, corrupting the
  following scoreboard rows and running past the array for the last player.
  The display loop reads only 20 bytes per row, so truncation only affects
  long names, which vanilla rendered as garbage in the next row.

## View blend (view.rs)

- **D-VIEW-1** palette-blend cshift accumulation is clamped to `[0, 255]`
  before the `gammatable[]` lookup. The cshift percent is attacker-
  influenced (a hostile server can spam `bf` via stufftext; damage flashes
  stack), and `percent * (destcolor - r) >> 8` can leave range — the C read
  the 1024-byte gammatable out of bounds (UB), the port would panic. For
  percent in [0,255] the blend math already stays in range, so legit output
  is unchanged.

## WAD (wad.rs)

- **D-WAD-1** `W_GetLumpNum` bounds `num` with `>= WAD_NUMLUMPS`; the 1996
  C used `>` and allowed `num == wad_numlumps` to read one lumpinfo past
  the array. Inherited bug, no in-tree caller; fixed in Rust only.
- **D-WAD-2** `W_LoadWadFile` validates the WAD2 header and every directory
  entry before use: `numlumps >= 0`, `infotableofs` inside the file with
  room for the whole directory (a huge numlumps previously made the
  in-place name cleanup an OOB WRITE past the hunk), each lump's
  `filepos/size` inside the file, and every `TYP_QPIC` lump's
  `width*height+8` cross-checked against its lump size (Draw_PicFromWad
  previously trusted the pic header and could read past the hunk).
  Identical for well-formed WADs.

- **D-CB-1** `CircleBuffer` guards: `Init` rejects a zero frame count and a
  failed malloc (dead ring degrades to silence instead of `memset(NULL)`
  or a divide-by-zero); `Read`/`Write` no-op on a dead ring; `Write` caps
  the append to the free space (acquire on the reader's head) instead of
  lapping the consumer and overwriting samples it was concurrently
  reading. tests/test_ringbuffer.cpp (wraparound/underrun/concurrent
  SPSC) passes with the guards in.
- **D-NA-2** `net_apple.cpp` object lifecycle: every create-rule object is
  now released — per-send `dispatch_data_create` data, per-packet
  `dispatch_data_create_map` + `nw_connection_copy_endpoint`, parameters +
  endpoints after `nw_connection_create`/`nw_listener_create` (the
  connection/listener retains its own copy), cancel + `nw_release` on
  listener/connection teardown (`UDP_Shutdown`, `UDP_CloseSocket`,
  `UDP_Connect` replace path, peer-cache eviction). Inbound peers adopted
  by `UDP_OpenSocket`'s listener are now tracked in a per-socket
  `adopted[]` table so close releases them exactly once — previously they
  were started and orphaned, and their receive blocks kept a stale socket
  index that could feed a re-allocated slot (the handler now rejects
  peers for a closed/re-allocated listener via a `listener == l` check).
  `UDP_Connect` no longer runs its set_queue/start sequence on a failed
  create. Verified with the release build's exact clang++ flags.
- **D-CA-1** `snd_coreaudio.cpp`: the render callback rejects an
  AudioBufferList that is not stereo non-interleaved (previously
  dereferenced whatever arrived); after `AudioUnitInitialize` the accepted
  stream format is read back and `sn.speed` adopts the unit's actual rate
  (the mixer paints at `sn.speed`, so a silent rate mismatch would pitch
  the whole soundscape); every `SNDDMA_Init` failure path now disposes
  the half-built AudioUnit and frees `sn.buffer`/`shm` instead of
  returning with both leaked.

- **D-HARNESS-1** difftest PR_GetString un-stub: the C reference's
  `PR_GetString` now implements the frozen `src/core/pr_edict.c` resolution
  (NULL sentinel, `[0, pr_stringssize)` window, `pr_newstrings` overflow with
  the 16 MB limit) over a real string table instead of returning "" for
  everything — which had made EQ_S/NE_S vacuous (every string compared
  equal). New `interpreter_string_parity` test drives 20,000 random
  EQ_S/NE_S/NOT_S programs over a real table (including one-past-the-end
  offsets) and compares globals bit-for-bit — 6/6 in pr_exec_parity. The
  engine-only ENGINE_STRINGS extension (negative offsets) has no C
  counterpart to differential-test, so it carries a direct unit test in
  quakecore (lib gate 40/40).
- **D-HARNESS-2** model loader hostile tests: the D-MDL-6 per-face checks
  were extracted into `face_indices_error` so they could be tested without
  invoking `Sys_Error`'s C longjmp; six tests cover the valid face, bad
  plane/texinfo, bad edge range, bad edge index (including the i32::MIN
  negation), bad vertex index, and bad lightofs.

- **D-HARNESS-3** sv_user movement parity suite (closes the "no sv_user
  suite" harness gap): cref/sv_user_ref.c carries the SV_ClientThink path
  verbatim with the file-statics turned into an explicit `svuser_state_t`
  and the friction dropoff probe (SV_Move) preset via `trace_fraction`;
  quakecore::sv_user_pure mirrors it. client_think_parity fuzzes 40,000
  states across every branch (movetypes incl. NONE/no-clip, ONGROUND/
  WATERJUMP, waterlevel >= 2, dead, fixangle, teleport_time, edge friction,
  cvar ranges); client_think_walk_parity chains 200x200 moves so accumulated
  rounding has time to diverge. Both bit-exact vs vanilla. The suite
  initially failed only when its two tests ran concurrently — the C ref's
  file-scope statics are shared mutable state, so the tests serialize on
  the harness HUNK_LOCK like the other C-ref suites.
- **D-SU-1** sub-ULP promotion fixes in the engine sv_user.rs, found by
  writing the vanilla-exact pure port: vanilla rounds the float×float
  product BEFORE widening to double in SV_AirAccelerate and SV_WaterMove
  (`accelspeed = sv_accelerate.value*wishspeed * host_frametime`), and the
  punch-angle decay subtracts in double (`len -= 10*host_frametime`); the
  engine copy widened accelerate first and subtracted in f32, which can
  diverge by one ULP and then compound over a demo. All three sites now
  match the proven-bit-exact pure formulations.
- **D-PRINT-1** PR_PrintStatement column padding: the Rust loop started one
  space earlier than vanilla (`strlen(opname)+1` initial offset), printing
  one extra space before op operands in debug/trace output. Fixed to start
  at `len()` (= strlen+1); the rest of the print paths (PR_StackTrace,
  PR_Profile_f) re-read line-by-line against pr_exec.c and are vanilla-exact.
- **D-WAD-3** hostile WAD2 tests: W_LoadWadFile's validation core is factored
  into `w_process_wad` (returns a WadCheckError taxonomy; W_LoadWadFile maps
  each variant to its exact Sys_Error message byte-for-byte — same pattern
  as face_indices_error). Ten synthetic-WAD tests drive it directly: bad id,
  huge/negative numlumps (the original OOB-write case, rejected before any
  name cleanup), directory past file, lump past file, negative filepos,
  truncated qpic, negative qpic dimensions, wrong second-lump index
  reporting, and a well-formed roundtrip asserting the in-place name
  cleanup. The fixture loads into an 8-aligned buffer (the engine's hunk is
  aligned; a plain Vec<u8> is not, which misaligns lumpinfo_t derefs).
- Audit close-out (this session): pr_exec.rs print paths re-read line-by-line
  (D-PRINT-1 was the only deviation); world.rs RecursiveHullCheck re-read
  line-by-line vs world.c SV_RecursiveHullCheck — faithful port, zero
  deviations (arithmetic, DIST_EPSILON placement, backup loop, plane
  negation all match; clipnode cycles are rejected at load by D-MDL-5's
  validator, so the unbounded recursion is unreachable on validated input).
- **D-HARNESS-4** sv_main difftest suite (svmain_parity, 3 tests): the
  deterministic sv_main.c slice — SV_StartParticle, SV_StartSound,
  SV_ModelIndex — frozen into cref/sv_main_ref.c with the `sv` state as an
  explicit svmain_state_t (datagram sizebuf + both precache tables),
  NUM_FOR_EDICT replaced by an ent_num parameter (origin/mins/maxs passed
  directly), and Sys_Error captured into an exact-text errbuf the test
  bit-compares (including the original "not precacheed" typo). Byte layout
  comes from the shared MSG writers on both sides. start_particle_parity /
  start_sound_parity fuzz 20,000 cases each (datagram prefill levels
  spanning the MAX_DATAGRAM-16 room-check boundary, dir*16 clamp
  boundaries, volume/attenuation/channel validation edges incl. the
  Sys_Error paths, 0..=255-entry precache tables, coord-truncation
  boundaries); model_index_parity sweeps table occupancy 0/1/100/255/256
  with hit/miss/empty/NULL probes and asserts the exact Sys_Error text on
  the full-table miss. Fixture conventions: model_precache[0] is the empty
  string (vanilla `sv.model_precache[0] = pr_strings`), sound_precache[0]
  stays NULL (StartSound scans from 1); strings beyond slot 255 cannot fit
  (MAX_MODELS=256 total slots). No engine fix needed: the two suspected
  D-SU-1-class promotion sites in sv_main.rs (`attenuation * 64.0`, the
  entity-center coord) are power-of-two multiplies over the reachable
  coordinate domain, so f32 and double semantics agree exactly — the suite
  confirms bit-exactness for all 40,000+ fuzzed states.

- **D-HARNESS-5** CL_ParseServerMessage parity suite (clparse_parity, 1 test
  × ~20 cases): the full 1996 dispatch — signon/serverinfo, fast+slow entity
  updates (U_ bits incl. MOREBITS high-byte flags, LONGENTITY, per-axis
  origin/angle interleave, ST_RAND syncbase, null-model forcelink), clientdata,
  damage/particle, scoreboard arms (name/frags/colors + CL_NewTranslation's
  full-16KB-copy-then-remap), lightstyle, sound packets, spawnstatic(+sound),
  full signon sequence, misc small arms, intermission/finale/cutscene,
  cvars/setangle/stufftext, disconnect, illegible commands (35 and 90),
  truncated updatestat/clientdata, out-of-range entity numbers, stale signon,
  shownet 1 and 2 banners — parsed by `quakecore::clparse_pure` (Rust) and
  `cref/cl_parse_ref.c` (C) with IDENTICAL fixture shims, then byte-compared:
  capture streams (31 CAP tags, pinned encoding: u8 tag, LE i32/f32-bits/f64,
  i32-length-prefixed strings, MQ_OCC bare tag, HUNK_ALLOC = maxclients ×
  SCOREBOARD_SIZE 16428 + "scores") AND full state dumps (magic 0x5152_4D35,
  errbuf + capture + bitcounts + precache tables + scalars + stats + scores +
  entities + statics, fixed field order both sides). C-ref isolation: the
  engine `#[no_mangle]` MSG_* exports collide with msg_ref.c symbols in one
  binary, so cl_parse_ref.c carries its own CLP_* readers (96 call sites) and
  never links msg_ref.o. Hostile cases exercise the D-CL-1..17 deviation paths
  (badread fallbacks, truncation, out-of-range, stale signon) end-to-end for
  the first time — the suite found and pinned seven C-ref transcription bugs
  (missing cap-string length prefix, scoreboard_t missing `float entertime`
  16424→16428, spurious MQ_OCC payload, missing ents/statics model=-1 init,
  wrong loop-top badread flag, missing full-translation memcpy, shownet
  printing the stub-global cursor) and one pure-side omission
  (Host_EndGame errbuf missing the trailing \n). Six-of-ten fixture-encoding
  bugs were also fixed (vanilla fast-update bit packing, field order,
  precache name format). Gates at close: parity 1/1 (all cases), lib 50/50,
  workspace 133/0, clippy: 0 warnings in new files.

## Remaining open items (tracked; the deferred list above is all done)
- Hostile-server runtime replay: the P2 warn-and-skip conversions (D-CL-12..17)
  are compile+parity verified; a live desync exercise against a hostile server
  would close the last runtime-verification gap. (The sv_main difftest suite
  — the last P5 harness item — is done: D-HARNESS-4.)

## Performance cvars (optional paths, default OFF — no behavioral deviation)
These don't change game behavior on valid input; they are renderer performance
levers the compile+test machine can A/B. All default to the shipping path.
- `r_rt_gi_halfres` (default 0): moves the diffuse-GI bounce (rtQuality >= 2)
  out of `raytraceMain` into a separate half-resolution pass
  (`giHalfRes` + `applyGI`, own Metal library so a compile failure there cannot
  take down the main RT pipeline). Same estimator constants as the inline loop
  (keyDirCenter, albedo/BSP-light factors, sky bounce); hit position is
  reconstructed from the normalized depth buffer (depth = dist/100000), one
  bounce per 2x2 quad. 4x fewer GI bounce rays. The tone map is deferred to
  `applyGI` so GI sums pre-tonemap exactly like the inline path; SVGF and the
  denoiser still read the final color. Unverified runtime: shader compiles at
  runtime (no offline Metal compiler here); if the GI library fails to build
  the path disarms and inline GI keeps rendering.
- `r_rt_tg` (default 0 = auto): RT dispatch threadgroup shape override
  (8/16/32 square edge). Auto derives TEW x maxTotal/TEW. Occupancy A/B knob
  for the register-bound intersector pipeline.
- `metalfx_scale` (settings file, default 2.0, existing): RT internal
  resolution scale consumed by the MetalFX temporal path.
- `r_svgf` (default 0, existing): mode 2 adds variance-aware moment tracking.
