//! Port of nonintel.c — the non-x86 surface-patch entry points. On Intel the
//! software renderer self-patches its inner loops; on every other target (this
//! one) these are no-ops. Pure C-ABI surface, no testable logic — they only
//! provide the R_Surf*Patch symbols the (still-compiled) software renderer
//! references. Engine-only.
#![cfg(feature = "engine")]

#[no_mangle]
pub extern "C" fn R_Surf8Patch() {}

#[no_mangle]
pub extern "C" fn R_Surf16Patch() {}

#[no_mangle]
pub extern "C" fn R_SurfacePatch() {}
