# Render front-end decision

Option A was implemented. Rust gathers the scene, and Metal renders the
world, particles and sprites. The indexed image now carries the HUD,
console and menus. See the [active frame pipeline](TECHNICAL.md#metal-frame-pipeline)
and [current feature status](PROGRESS.md#options-and-limits).
The estimates below describe the choices at decision time.

## Historical record

> **DECIDED: Option A, parity-first (2026-06-10).** The premise that made A risky —
> "no byte-exact safety net (visual-capture verification only)" — turned out to be
> false for most of the front-end surface. `r_light.c` was the proof: its cores
> (lightstyle animation, dynamic-light marking, lightmap point sampling) were frozen
> as `cref/r_light_ref.c` with globals lifted to parameters and fuzzed over
> synthetic lightmapped BSP trees (`r_light_parity`), bit-exact before the C was
> retired. The same recipe carried `r_part` (libc-rand-coupled trajectory
> diff), `r_sprite` (5-type orientation math), `r_sky` (live pieces only; the
> software compositors were vestigial residue, deleted), `r_efrag`
> (synthetic-tree chain parity), and finally `r_misc`+`r_main` (frame setup,
> PVS marking, R_RenderView orchestration, and the shared render globals,
> now Rust-owned statics vid_metal.cpp links against). **Option A is
> COMPLETE: 2 compiled core C files remain — console.c and host.c, the
> irreducible variadic/setjmp shims.** Only the view-dependent frame glue
> rests on `r_capframe` eyes-on verification.

_Original proposal below, kept for the record._

---

## TL;DR

The software rasterizer is **deleted** — the renderer is 100% path-tracer + Metal
particle/sprite passes, path-traced-only, verified equivalent. The ~19 dead `r_*`/`d_*` files
(all `d_*` device rasterizers plus `r_bsp`/`r_surf`/`r_edge`/`r_alias`/`r_draw`/…)
are gone. What remains is a **7-file live render front-end** (~2,800 lines:
`r_efrag`/`r_light`/`r_main`/`r_misc`/`r_part`/`r_sky`/`r_sprite` — view setup,
visibility/PVS, lighting, sky, particle/sprite staging) that feeds the path tracer.
The `D_*` device layer that the front-end still links against is a no-op stub
(`src/macos/d_stubs.c`).

So the **functional and the hygiene goals are both met** — no software 3D raster
runs, and the dead C is gone. The migration stands at **10 compiled core `.c` files**.
The only remaining decision is whether to port that last 7-file front-end:

- **A — Full port to zero-C.** Port the ~2,800-line front-end to Rust, delete all 7
  files. Closes the migration narrative. Multi-turn, renderer-critical, **no byte-exact
  safety net** (visual-capture verification only).
- **B — Bank it.** Leave the 7-file front-end in C, documented. Zero risk, zero
  effort. Not literal zero-C, but a thin, well-understood surface.

My recommendation: **decide A vs B on appetite.** The risky/large deletion is already
behind us; what's left is a small, well-scoped port versus a clean stopping point.
Details below.

---

## Where we are

Committed (the renderer phase):
- Particles → Metal (GPU billboards, depth-correct vs `_pRTDepthTexture`).
- Sprites → Metal (textured alpha-keyed billboards).
- `R_EdgeDrawing` removed; renderer made path-traced-only.
- ~19 dead software-raster files deleted; the `D_*` device layer reduced to a no-op
  stub (`src/macos/d_stubs.c`); live globals relocated off the deleted files.
- Verified equivalent via the `r_capframe` capture harness — the camera is identical
  at spawn and the render matches; the earlier apparent diff was path-tracer per-run
  stochasticity, not a regression.

So **both the functional goal and the dead-code cleanup are done**: no software 3D
raster runs, the engine draws via the path tracer + Metal, and the dead C is removed.
What's left is the optional port of the surviving front-end.

---

## The remaining surface (precise)

7 files, **~2,800 lines** — the live render front-end that feeds the path tracer.
The ~19 pure-dead `r_*`/`d_*` raster files are already deleted; this is what's left.

| Bucket | Files | ~Lines | Notes |
|---|---|---|---|
| **Live front-end** | r_main, r_misc, r_part, r_sprite, r_efrag | ~2,265 | view setup, PVS, particle sim, sprite/particle gather, entity-leaf visibility |
| **Live lighting / sky** | r_light (R_AnimateLight, R_PushDlights), r_sky (R_InitSky, R_SetSkyFrame) | ~540 | feed the path tracer's lighting / sky |

### The live symbols that a port must own

**Globals the path tracer / Rust / front-end read** (must move into Rust ownership):
`vpn` `vright` `vup` `r_origin` `r_refdef` `r_viewleaf` `r_framecount`
`r_visframecount` `colormap` (r_main) · the frustum/view clip state in r_misc. The
old software-raster globals (`surfaces`/`edge_p`/`view_clipplanes`/`r_amodels_drawn`/
`d_pzbuffer`/…) are no longer live — they died with the deleted files, and the `D_*`
back-buffer/surface-cache globals now live only in the `d_stubs.c` no-op shim.

**Functions that are genuinely live** (must port): `R_SetupFrame`, `R_MarkLeaves`,
`R_RenderView`, `R_Init`/`R_NewMap`/`R_SetVrect`/`R_ViewChanged`/`R_InitTurb`,
`R_AnimateLight`, `R_PushDlights`, `R_InitSky`/`R_SetSkyFrame`, the particle sim
(`R_RocketTrail`/`R_ParticleExplosion`/`R_RunParticleEffect`/…), the sprite gather
(`R_DrawSprite`/`R_GetSpriteframe`), `r_efrag` (`R_AddEfrags`/`R_StoreEfrags`/…),
and the frustum helpers (`R_TransformFrustum`/`TransformVector`/`R_CheckVariables`).

### Already done: the `D_*` device layer

`D_Init`, `D_InitCaches`, `D_FlushCaches`, `D_ViewChanged`,
`D_DisableBackBufferAccess`/`D_EnableBackBufferAccess`/`D_UpdateRects` — the software
surface cache / back-buffer the path tracer never used — are now no-op stubs in
`src/macos/d_stubs.c`, kept only so the surviving front-end and the Rust core link.

---

## The two options, with pros & cons

### Option A — Full port to Rust → literal zero-C

Port the ~2,800-line front-end to Rust (the spine pattern: own the globals as
`#[no_mangle]`, port the functions, build-check, capture-verify), then delete all 7
files.

**Pros**
- Achieves the stated goal: zero `.c` in `src/core/` beyond the variadic/setjmp shims.
- The render front-end becomes Rust, consistent with the rest of the engine (safety,
  maintainability, future evolution in one language).
- Closes the migration narrative cleanly.

**Cons**
- The most renderer-critical port of the project. It touches the path tracer's
  inputs: camera basis, PVS, entity list (`cl_visedicts`), light styles, dynamic
  lights, sky.
- **No byte-exact safety net.** The sim port had `sv_statehash` differential tests;
  the renderer has only visual captures. Regressions (wrong lighting, missing
  entities, subtle culling) are catchable but require careful eyes-on comparison.
- Effort: realistically several focused sessions (port + capture verification per
  piece). The lighting (`R_PushDlights` walks the BSP) and the efrag/PVS visibility
  are the fiddly bits.
- Payoff is hygiene, not function — the renderer already works without it.

### Option B — Bank it

Leave the 7 front-end files in C; document them as the deliberate residue; move on.

**Pros**
- Zero risk to a working, verified renderer.
- Zero effort; frees time for higher-value work.
- The big win (rasterizer dead, dead C removed, engine on Rust+Metal) is already
  secured and committed. The surviving surface is thin (~2,800 lines) and understood.

**Cons**
- Not literal zero-C — ~2,800 lines of (live) C remain in `src/core/`.
- The render front-end stays in a different language than the rest of the engine.

---

## Risk & effort summary

| | Effort | Risk | Result |
|---|---|---|---|
| A | Medium-high (several sessions) | Medium-high (renderer-critical, visual-only verify) | zero-C |
| B | None | None | thin live front-end remains (~2,800 lines) |

**Key risk factor for porting:** unlike the sim/parser ports (which had byte-exact
differential tests), the renderer has **no automated parity test** — verification is
visual captures via the `r_capframe` harness (which works well, but is eyes-on). The
camera/view-setup and entity-visibility ports are the highest-leverage to get exactly
right; lighting is the subtlest to eyeball.

---

## Recommendation

**Decide A vs B on appetite — the risky part is already done.** The dead-code deletion
and the `D_*` stub-out are committed and verified; the renderer is path-traced-only and works.
The residual front-end is a small, well-scoped ~2,800-line surface.

If closing the migration to literal zero-C is the goal, **A** is now a tractable,
capture-verified job. If the renderer-critical, parity-test-less nature of the port
isn't worth the risk against an already-working renderer, **B** (bank it, document the
residue) is a perfectly defensible stopping point — the functional and architectural
win is already secured.

_When you're ready: say "do A" to port the front-end to zero-C, or "bank it (B)" to
stop here and document the residue._
