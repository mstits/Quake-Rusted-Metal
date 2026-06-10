/* bindgen entry point. Including the engine god-header makes libclang see
 * exactly what the C compiler sees; a per-phase allowlist in build.rs selects
 * which declarations are actually emitted as #[repr(C)] Rust mirrors. */
#include "quakedef.h"
