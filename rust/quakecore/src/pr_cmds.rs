//! Port of pr_cmds.c (Phase 3) — the QuakeC builtin functions (PF_*) and the
//! pr_builtin[] dispatch table the interpreter calls into. This completes the
//! VM: the QuakeC->engine bridge (setmodel/sound/traceline/spawn/precache/
//! message-writing/...) now runs in Rust.
//!
//! Engine-gated, entangled with sv/svs/the VM and ~30 engine services (FFI),
//! validated at runtime (+map exercises most builtins via QC spawn/think). The
//! QUAKE2-only builtins are not compiled — their table slots stay PF_Fixme.
#![allow(non_snake_case, non_upper_case_globals)]
#![cfg(feature = "engine")]

use crate::ffi::{client_t, dfunction_t, edict_t, globalvars_t, mleaf_t, model_s, server_static_t,
    server_t, sizebuf_t, string_t, trace_t};
use core::ffi::{c_char, c_int, c_uint, c_void};
// pure math builtins live in a non-engine-gated module so the diff harness can
// reach them; the dispatch table below refers to these names.
use crate::pr_cmds_pure::{
    PF_ceil, PF_fabs, PF_floor, PF_normalize, PF_rint, PF_vectoangles, PF_vectoyaw, PF_vlen,
};

const OFS_RETURN: usize = 1;
const OFS_PARM0: usize = 4;
const OFS_PARM1: usize = 7;
const OFS_PARM2: usize = 10;
const OFS_PARM3: usize = 13;
const OFS_PARM4: usize = 16;

const M_PI: f64 = 3.14159265358979323846;
const MAX_MODELS: usize = 256;
const MAX_SOUNDS: usize = 256;
const MAX_LIGHTSTYLES: usize = 64;
const MAX_MAP_LEAFS: usize = 8192;
const NUM_SPAWN_PARMS: usize = 16;

const SOLID_NOT: f32 = 0.0;
const FL_FLY: c_int = 1;
const FL_SWIM: c_int = 2;
const FL_NOTARGET: c_int = 128;
const FL_ONGROUND: c_int = 512;
const DAMAGE_AIM: f32 = 2.0;

const SS_LOADING: c_uint = 0;
const SS_ACTIVE: c_uint = 1;

const SVC_PRINT: c_int = 8;
const SVC_LIGHTSTYLE: c_int = 12;
const SVC_SPAWNSTATIC: c_int = 20;
const SVC_CENTERPRINT: c_int = 26;
const SVC_SPAWNSTATICSOUND: c_int = 29;

const MSG_BROADCAST: c_int = 0;
const MSG_ONE: c_int = 1;
const MSG_ALL: c_int = 2;
const MSG_INIT: c_int = 3;

#[repr(C)]
struct CvarT {
    name: *const c_char,
    string: *const c_char,
    archive: c_uint,
    server: c_uint,
    value: f32,
    next: *mut CvarT,
}
unsafe impl Sync for CvarT {}

#[no_mangle]
static mut sv_aim: CvarT = CvarT {
    name: c"sv_aim".as_ptr(),
    string: c"0.93".as_ptr(),
    archive: 0,
    server: 0,
    value: 0.0,
    next: core::ptr::null_mut(),
};

extern "C" {
    // VM state (owned by pr_edict.rs / pr_exec.rs)
    static pr_globals: *mut f32;
    static pr_argc: c_int;
    static mut pr_global_struct: *mut globalvars_t;
    static mut pr_xfunction: *mut dfunction_t;
    static mut pr_trace: c_int;
    static mut sv: server_t;
    static mut svs: server_static_t;
    static mut host_client: *mut client_t;
    static teamplay: CvarT;

    // Rust core (resolve to the other modules' #[no_mangle] exports)
    fn PR_GetString(num: c_int) -> *mut c_char;
    fn PR_SetEngineString(s: *const c_char) -> c_int;
    fn PR_RunError(error: *const c_char, ...);
    fn NUM_FOR_EDICT(e: *mut edict_t) -> c_int;
    fn EDICT_NUM(n: c_int) -> *mut edict_t;
    fn ED_Alloc() -> *mut edict_t;
    fn ED_Free(ed: *mut edict_t);
    fn ED_Print(ed: *mut edict_t);
    fn ED_PrintNum(n: c_int);
    fn ED_PrintEdicts();
    fn SV_LinkEdict(ent: *mut edict_t, touch: c_uint);
    fn SV_Move(start: *const f32, mins: *const f32, maxs: *const f32, end: *const f32,
        type_: c_int, passedict: *mut edict_t) -> trace_t;
    fn SV_PointContents(p: *const f32) -> c_int;
    fn SV_movestep(ent: *mut edict_t, move_: *mut f32, relink: c_uint) -> c_int;
    fn SV_CheckBottom(ent: *mut edict_t) -> c_int;
    fn SV_MoveToGoal();
    fn AngleVectors(angles: *const f32, forward: *mut f32, right: *mut f32, up: *mut f32);
    fn MSG_WriteByte(buf: *mut sizebuf_t, c: c_int);
    fn MSG_WriteChar(buf: *mut sizebuf_t, c: c_int);
    fn MSG_WriteShort(buf: *mut sizebuf_t, c: c_int);
    fn MSG_WriteLong(buf: *mut sizebuf_t, c: c_int);
    fn MSG_WriteCoord(buf: *mut sizebuf_t, f: f32);
    fn MSG_WriteAngle(buf: *mut sizebuf_t, f: f32);
    fn MSG_WriteString(buf: *mut sizebuf_t, s: *const c_char);
    fn Mod_ForName(name: *const c_char, crash: c_uint) -> *mut model_s;
    fn Mod_PointInLeaf(p: *const f32, model: *mut model_s) -> *mut mleaf_t;
    fn Mod_LeafPVS(leaf: *mut mleaf_t, model: *mut model_s) -> *mut u8;

    // engine services (stay C)
    fn SV_StartSound(ent: *mut edict_t, ch: c_int, sample: *const c_char, vol: c_int, atten: f32);
    fn SV_StartParticle(org: *const f32, dir: *const f32, color: c_int, count: c_int);
    fn SV_BroadcastPrintf(fmt: *const c_char, ...);
    fn SV_ModelIndex(name: *const c_char) -> c_int;
    fn Con_Printf(fmt: *const c_char, ...);
    fn Con_DPrintf(fmt: *const c_char, ...);
    fn Sys_Error(error: *const c_char, ...);
    fn Host_Error(error: *const c_char, ...);
    fn Host_ClientCommands(fmt: *const c_char, ...);
    fn Cbuf_AddText(text: *const c_char);
    fn Cvar_VariableValue(name: *const c_char) -> f32;
    fn Cvar_Set(name: *const c_char, value: *const c_char);
    fn va(fmt: *const c_char, ...) -> *mut c_char;
    // libc / libm  (sqrt/atan2/floor/ceil/fabs moved to pr_cmds_pure with the
    // math builtins that used them)
    fn rand() -> c_int;
    fn cos(x: f64) -> f64;
    fn sin(x: f64) -> f64;
    fn strcat(d: *mut c_char, s: *const c_char) -> *mut c_char;
    fn strcmp(a: *const c_char, b: *const c_char) -> c_int;
    fn memcpy(d: *mut c_void, s: *const c_void, n: usize) -> *mut c_void;
}

// ---- G_* operand accessors ----
#[inline]
unsafe fn gf(o: usize) -> f32 {
    *pr_globals.add(o)
}
#[inline]
unsafe fn set_gf(o: usize, v: f32) {
    *pr_globals.add(o) = v;
}
#[inline]
unsafe fn gi(o: usize) -> c_int {
    *(pr_globals.add(o) as *mut c_int)
}
#[inline]
unsafe fn set_gi(o: usize, v: c_int) {
    *(pr_globals.add(o) as *mut c_int) = v;
}
#[inline]
unsafe fn gv(o: usize) -> *mut f32 {
    pr_globals.add(o)
}
#[inline]
unsafe fn gstr(o: usize) -> *mut c_char {
    PR_GetString(gi(o))
}
#[inline]
unsafe fn gedict(o: usize) -> *mut edict_t {
    (sv.edicts as *mut u8).offset(gi(o) as isize) as *mut edict_t
}
#[inline]
unsafe fn gedictnum(o: usize) -> c_int {
    NUM_FOR_EDICT(gedict(o))
}
#[inline]
unsafe fn prog_to_edict(e: c_int) -> *mut edict_t {
    (sv.edicts as *mut u8).offset(e as isize) as *mut edict_t
}
#[inline]
unsafe fn edict_to_prog(e: *mut edict_t) -> c_int {
    (e as isize - sv.edicts as isize) as c_int
}
#[inline]
unsafe fn next_edict(e: *mut edict_t) -> *mut edict_t {
    (e as *mut u8).offset(pr_edict_size() as isize) as *mut edict_t
}
#[inline]
unsafe fn pr_edict_size() -> c_int {
    extern "C" {
        static pr_edict_size: c_int;
    }
    pr_edict_size
}
#[inline]
unsafe fn return_edict(e: *mut edict_t) {
    set_gi(OFS_RETURN, edict_to_prog(e));
}
#[inline]
fn dot(a: &[f32; 3], b: &[f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

static mut PR_STRING_TEMP: [c_char; 128] = [0; 128];
static mut CHECKPVS: [u8; MAX_MAP_LEAFS / 8] = [0; MAX_MAP_LEAFS / 8];
static mut C_INVIS: c_int = 0;
static mut C_NOTVIS: c_int = 0;

unsafe fn pf_varstring(first: c_int) -> *mut c_char {
    static mut OUT: [c_char; 256] = [0; 256];
    let out = core::ptr::addr_of_mut!(OUT) as *mut c_char;
    *out = 0;
    for i in first..pr_argc {
        strcat(out, gstr(OFS_PARM0 + i as usize * 3));
    }
    out
}

unsafe extern "C" fn PF_error() {
    let s = pf_varstring(0);
    Con_Printf(
        c"======SERVER ERROR in %s:\n%s\n".as_ptr(),
        PR_GetString((*pr_xfunction).s_name),
        s,
    );
    let ed = prog_to_edict((*pr_global_struct).self_);
    ED_Print(ed);
    Host_Error(c"Program error".as_ptr());
}

unsafe extern "C" fn PF_objerror() {
    let s = pf_varstring(0);
    Con_Printf(
        c"======OBJECT ERROR in %s:\n%s\n".as_ptr(),
        PR_GetString((*pr_xfunction).s_name),
        s,
    );
    let ed = prog_to_edict((*pr_global_struct).self_);
    ED_Print(ed);
    ED_Free(ed);
    Host_Error(c"Program error".as_ptr());
}

unsafe extern "C" fn PF_makevectors() {
    AngleVectors(
        gv(OFS_PARM0),
        (*pr_global_struct).v_forward.as_mut_ptr(),
        (*pr_global_struct).v_right.as_mut_ptr(),
        (*pr_global_struct).v_up.as_mut_ptr(),
    );
}

unsafe extern "C" fn PF_setorigin() {
    let e = gedict(OFS_PARM0);
    let org = gv(OFS_PARM1);
    for i in 0..3 {
        (*e).v.origin[i] = *org.add(i);
    }
    SV_LinkEdict(e, 0);
}

// rotate is shipped off (see C note); reduces to a straight mins/maxs copy
unsafe fn set_min_max_size(e: *mut edict_t, min: *const f32, max: *const f32, _rotate: bool) {
    for i in 0..3 {
        if *min.add(i) > *max.add(i) {
            PR_RunError(c"backwards mins/maxs".as_ptr());
        }
    }
    for i in 0..3 {
        (*e).v.mins[i] = *min.add(i);
        (*e).v.maxs[i] = *max.add(i);
        (*e).v.size[i] = *max.add(i) - *min.add(i);
    }
    SV_LinkEdict(e, 0);
}

unsafe extern "C" fn PF_setsize() {
    let e = gedict(OFS_PARM0);
    set_min_max_size(e, gv(OFS_PARM1), gv(OFS_PARM2), false);
}

unsafe extern "C" fn PF_setmodel() {
    let e = gedict(OFS_PARM0);
    let m = gstr(OFS_PARM1);

    // verify the model was precached
    let mut i = 0;
    loop {
        // A full 256-entry table has no null terminator; C's walk ran off the
        // end into adjacent server_t memory. Don't abort: exhaustion means the
        // model isn't precached, same as hitting a null slot.
        if i == MAX_MODELS {
            PR_RunError(c"no precache: %s\n".as_ptr(), m);
        }
        let check = sv.model_precache[i];
        if check.is_null() {
            PR_RunError(c"no precache: %s\n".as_ptr(), m);
        }
        if strcmp(check, m) == 0 {
            break;
        }
        i += 1;
    }

    // store the argument's already-encoded string_t directly. In original Quake
    // the string heap is contiguous so `m - pr_strings == G_INT(OFS_PARM1)`, but
    // this port keeps ED_NewString strings in a separate pr_newstrings buffer, so
    // a raw `m - pr_strings` subtraction yields a bogus offset for those (e.g. an
    // inline bmodel name like "*2"). gi(OFS_PARM1) preserves the correct encoding.
    (*e).v.model = gi(OFS_PARM1) as string_t;
    (*e).v.modelindex = i as f32;

    let modl = sv.models[(*e).v.modelindex as i32 as usize];
    if !modl.is_null() {
        set_min_max_size(e, (*modl).mins.as_ptr(), (*modl).maxs.as_ptr(), true);
    } else {
        let z = [0f32; 3];
        set_min_max_size(e, z.as_ptr(), z.as_ptr(), true);
    }
}

unsafe extern "C" fn PF_bprint() {
    let s = pf_varstring(0);
    SV_BroadcastPrintf(c"%s".as_ptr(), s);
}

unsafe extern "C" fn PF_sprint() {
    let entnum = gedictnum(OFS_PARM0);
    let s = pf_varstring(1);
    if entnum < 1 || entnum > svs.maxclients {
        Con_Printf(c"tried to sprint to a non-client\n".as_ptr());
        return;
    }
    let client = svs.clients.offset((entnum - 1) as isize);
    MSG_WriteChar(core::ptr::addr_of_mut!((*client).message), SVC_PRINT);
    MSG_WriteString(core::ptr::addr_of_mut!((*client).message), s);
}

unsafe extern "C" fn PF_centerprint() {
    let entnum = gedictnum(OFS_PARM0);
    let s = pf_varstring(1);
    if entnum < 1 || entnum > svs.maxclients {
        Con_Printf(c"tried to sprint to a non-client\n".as_ptr());
        return;
    }
    let client = svs.clients.offset((entnum - 1) as isize);
    MSG_WriteChar(core::ptr::addr_of_mut!((*client).message), SVC_CENTERPRINT);
    MSG_WriteString(core::ptr::addr_of_mut!((*client).message), s);
}

unsafe extern "C" fn PF_random() {
    set_gf(OFS_RETURN, (crate::sv_phys::sv_det_rand() & 0x7fff) as f32 / 0x7fff as f32);
}

unsafe extern "C" fn PF_particle() {
    let org = gv(OFS_PARM0);
    let dir = gv(OFS_PARM1);
    SV_StartParticle(org, dir, gf(OFS_PARM2) as c_int, gf(OFS_PARM3) as c_int);
}

unsafe extern "C" fn PF_ambientsound() {
    let pos = gv(OFS_PARM0);
    let samp = gstr(OFS_PARM1);
    let vol = gf(OFS_PARM2);
    let attenuation = gf(OFS_PARM3);

    let mut soundnum = 0;
    loop {
        // A full 256-entry table has no null terminator; C's walk ran off the
        // end into adjacent server_t memory. Don't abort: exhaustion means the
        // sound isn't precached, same as hitting a null slot.
        if soundnum == MAX_SOUNDS {
            Con_Printf(c"no precache: %s\n".as_ptr(), samp);
            return;
        }
        let check = sv.sound_precache[soundnum];
        if check.is_null() {
            Con_Printf(c"no precache: %s\n".as_ptr(), samp);
            return;
        }
        if strcmp(check, samp) == 0 {
            break;
        }
        soundnum += 1;
    }

    let sig = core::ptr::addr_of_mut!(sv.signon);
    MSG_WriteByte(sig, SVC_SPAWNSTATICSOUND);
    for i in 0..3 {
        MSG_WriteCoord(sig, *pos.add(i));
    }
    MSG_WriteByte(sig, soundnum as c_int);
    MSG_WriteByte(sig, (vol * 255.0) as c_int);
    MSG_WriteByte(sig, (attenuation * 64.0) as c_int);
}

unsafe extern "C" fn PF_sound() {
    let entity = gedict(OFS_PARM0);
    let channel = gf(OFS_PARM1) as c_int;
    let sample = gstr(OFS_PARM2);
    let volume = (gf(OFS_PARM3) * 255.0) as c_int;
    let attenuation = gf(OFS_PARM4);

    if volume < 0 || volume > 255 {
        Sys_Error(c"SV_StartSound: volume = %i".as_ptr(), volume);
    }
    if attenuation < 0.0 || attenuation > 4.0 {
        Sys_Error(c"SV_StartSound: attenuation = %f".as_ptr(), attenuation as f64);
    }
    if channel < 0 || channel > 7 {
        Sys_Error(c"SV_StartSound: channel = %i".as_ptr(), channel);
    }
    SV_StartSound(entity, channel, sample, volume, attenuation);
}

unsafe extern "C" fn PF_break() {
    Con_Printf(c"break statement\n".as_ptr());
    *((-4isize) as *mut c_int) = 0; // dump to debugger (deliberate)
}

unsafe extern "C" fn PF_traceline() {
    let v1 = gv(OFS_PARM0);
    let v2 = gv(OFS_PARM1);
    let nomonsters = gf(OFS_PARM2) as c_int;
    let ent = gedict(OFS_PARM3);
    let z = [0f32; 3];
    let trace = SV_Move(v1, z.as_ptr(), z.as_ptr(), v2, nomonsters, ent);

    let g = pr_global_struct;
    (*g).trace_allsolid = trace.allsolid as f32;
    (*g).trace_startsolid = trace.startsolid as f32;
    (*g).trace_fraction = trace.fraction;
    (*g).trace_inwater = trace.inwater as f32;
    (*g).trace_inopen = trace.inopen as f32;
    (*g).trace_endpos = trace.endpos;
    (*g).trace_plane_normal = trace.plane.normal;
    (*g).trace_plane_dist = trace.plane.dist;
    (*g).trace_ent = if !trace.ent.is_null() {
        edict_to_prog(trace.ent)
    } else {
        edict_to_prog(sv.edicts)
    };
}

unsafe fn pf_newcheckclient(check: c_int) -> c_int {
    let mut check = check;
    if check < 1 {
        check = 1;
    }
    if check > svs.maxclients {
        check = svs.maxclients;
    }
    let mut i = if check == svs.maxclients { 1 } else { check + 1 };

    loop {
        if i == svs.maxclients + 1 {
            i = 1;
        }
        let ent = EDICT_NUM(i);
        if i == check {
            break; // didn't find anything else
        }
        if (*ent).free != 0 {
            i += 1;
            continue;
        }
        if (*ent).v.health <= 0.0 {
            i += 1;
            continue;
        }
        if (*ent).v.flags as c_int & FL_NOTARGET != 0 {
            i += 1;
            continue;
        }
        break; // a client, or has a client enemy
    }

    let ent = EDICT_NUM(i);
    let mut org = [0f32; 3];
    for k in 0..3 {
        org[k] = (*ent).v.origin[k] + (*ent).v.view_ofs[k];
    }
    let leaf = Mod_PointInLeaf(org.as_ptr(), sv.worldmodel);
    let pvs = Mod_LeafPVS(leaf, sv.worldmodel);
    memcpy(
        core::ptr::addr_of_mut!(CHECKPVS) as *mut c_void,
        pvs as *const c_void,
        (((*sv.worldmodel).numleafs + 7) >> 3) as usize,
    );
    i
}

unsafe extern "C" fn PF_checkclient() {
    if sv.time - sv.lastchecktime >= 0.1 {
        sv.lastcheck = pf_newcheckclient(sv.lastcheck);
        sv.lastchecktime = sv.time;
    }

    let ent = EDICT_NUM(sv.lastcheck);
    if (*ent).free != 0 || (*ent).v.health <= 0.0 {
        return_edict(sv.edicts);
        return;
    }

    let selfp = prog_to_edict((*pr_global_struct).self_);
    let mut view = [0f32; 3];
    for k in 0..3 {
        view[k] = (*selfp).v.origin[k] + (*selfp).v.view_ofs[k];
    }
    let leaf = Mod_PointInLeaf(view.as_ptr(), sv.worldmodel);
    let l = (leaf as isize - (*sv.worldmodel).leafs as isize)
        / core::mem::size_of::<mleaf_t>() as isize
        - 1;
    if l < 0 || CHECKPVS[(l >> 3) as usize] & (1 << (l & 7)) == 0 {
        C_NOTVIS += 1;
        return_edict(sv.edicts);
        return;
    }

    C_INVIS += 1;
    return_edict(ent);
}

unsafe extern "C" fn PF_stuffcmd() {
    let entnum = gedictnum(OFS_PARM0);
    if entnum < 1 || entnum > svs.maxclients {
        PR_RunError(c"Parm 0 not a client".as_ptr());
    }
    let str_ = gstr(OFS_PARM1);
    let old = host_client;
    host_client = svs.clients.offset((entnum - 1) as isize);
    Host_ClientCommands(c"%s".as_ptr(), str_);
    host_client = old;
}

unsafe extern "C" fn PF_localcmd() {
    Cbuf_AddText(gstr(OFS_PARM0));
}

unsafe extern "C" fn PF_cvar() {
    set_gf(OFS_RETURN, Cvar_VariableValue(gstr(OFS_PARM0)));
}

unsafe extern "C" fn PF_cvar_set() {
    Cvar_Set(gstr(OFS_PARM0), gstr(OFS_PARM1));
}

unsafe extern "C" fn PF_findradius() {
    let mut chain = sv.edicts;
    let org = gv(OFS_PARM0);
    let rad = gf(OFS_PARM1);

    let mut ent = next_edict(sv.edicts);
    let mut i = 1;
    while i < sv.num_edicts {
        'cont: {
            if (*ent).free != 0 {
                break 'cont;
            }
            if (*ent).v.solid == SOLID_NOT {
                break 'cont;
            }
            let mut eorg = [0f32; 3];
            for j in 0..3 {
                eorg[j] =
                    *org.add(j) - ((*ent).v.origin[j] + ((*ent).v.mins[j] + (*ent).v.maxs[j]) * 0.5);
            }
            if crate::math::Length(&eorg) > rad {
                break 'cont;
            }
            (*ent).v.chain = edict_to_prog(chain);
            chain = ent;
        }
        i += 1;
        ent = next_edict(ent);
    }
    return_edict(chain);
}

unsafe extern "C" fn PF_dprint() {
    Con_DPrintf(c"%s".as_ptr(), pf_varstring(0));
}

unsafe extern "C" fn PF_ftos() {
    let v = gf(OFS_PARM0);
    let buf = core::ptr::addr_of_mut!(PR_STRING_TEMP);
    crate::pr_cmds_pure::ftos(v, &mut *(buf as *mut [u8; 128]));
    set_gi(OFS_RETURN, PR_SetEngineString(buf as *mut c_char));
}

unsafe extern "C" fn PF_vtos() {
    let v = gv(OFS_PARM0);
    let buf = core::ptr::addr_of_mut!(PR_STRING_TEMP);
    crate::pr_cmds_pure::vtos(&[*v, *v.add(1), *v.add(2)], &mut *(buf as *mut [u8; 128]));
    set_gi(OFS_RETURN, PR_SetEngineString(buf as *mut c_char));
}

unsafe extern "C" fn PF_Spawn() {
    return_edict(ED_Alloc());
}

unsafe extern "C" fn PF_Remove() {
    ED_Free(gedict(OFS_PARM0));
}

unsafe extern "C" fn PF_Find() {
    let mut e = gedictnum(OFS_PARM0);
    let f = gi(OFS_PARM1);
    let s = gstr(OFS_PARM2);
    if s.is_null() {
        PR_RunError(c"PF_Find: bad search string".as_ptr());
    }
    e += 1;
    while e < sv.num_edicts {
        let ed = EDICT_NUM(e);
        if (*ed).free == 0 {
            // E_STRING(ed, f) = PR_GetString(*(string_t*)&((float*)&ed->v)[f])
            let t = PR_GetString(*((core::ptr::addr_of_mut!((*ed).v) as *mut f32).offset(f as isize)
                as *mut string_t));
            if !t.is_null() && strcmp(t, s) == 0 {
                return_edict(ed);
                return;
            }
        }
        e += 1;
    }
    return_edict(sv.edicts);
}

unsafe fn pr_check_empty_string(s: *const c_char) {
    if *s <= b' ' as c_char {
        PR_RunError(c"Bad string".as_ptr());
    }
}

unsafe extern "C" fn PF_precache_file() {
    set_gi(OFS_RETURN, gi(OFS_PARM0));
}

unsafe extern "C" fn PF_precache_sound() {
    if sv.state != SS_LOADING {
        PR_RunError(c"PF_Precache_*: Precache can only be done in spawn functions".as_ptr());
    }
    let s = gstr(OFS_PARM0);
    set_gi(OFS_RETURN, gi(OFS_PARM0));
    pr_check_empty_string(s);
    for i in 0..MAX_SOUNDS {
        if sv.sound_precache[i].is_null() {
            sv.sound_precache[i] = s;
            return;
        }
        if strcmp(sv.sound_precache[i], s) == 0 {
            return;
        }
    }
    PR_RunError(c"PF_precache_sound: overflow".as_ptr());
}

unsafe extern "C" fn PF_precache_model() {
    if sv.state != SS_LOADING {
        PR_RunError(c"PF_Precache_*: Precache can only be done in spawn functions".as_ptr());
    }
    let s = gstr(OFS_PARM0);
    set_gi(OFS_RETURN, gi(OFS_PARM0));
    pr_check_empty_string(s);
    for i in 0..MAX_MODELS {
        if sv.model_precache[i].is_null() {
            sv.model_precache[i] = s;
            sv.models[i] = Mod_ForName(s, 1);
            return;
        }
        if strcmp(sv.model_precache[i], s) == 0 {
            return;
        }
    }
    PR_RunError(c"PF_precache_model: overflow".as_ptr());
}

unsafe extern "C" fn PF_coredump() {
    ED_PrintEdicts();
}
unsafe extern "C" fn PF_traceon() {
    pr_trace = 1;
}
unsafe extern "C" fn PF_traceoff() {
    pr_trace = 0;
}
unsafe extern "C" fn PF_eprint() {
    ED_PrintNum(gedictnum(OFS_PARM0));
}

unsafe extern "C" fn PF_walkmove() {
    let ent = prog_to_edict((*pr_global_struct).self_);
    let yaw = gf(OFS_PARM0);
    let dist = gf(OFS_PARM1);

    if (*ent).v.flags as c_int & (FL_ONGROUND | FL_FLY | FL_SWIM) == 0 {
        set_gf(OFS_RETURN, 0.0);
        return;
    }

    let yawr = (yaw as f64 * M_PI * 2.0 / 360.0) as f32;
    let mut move_ = [0f32; 3];
    move_[0] = (cos(yawr as f64) * dist as f64) as f32;
    move_[1] = (sin(yawr as f64) * dist as f64) as f32;
    move_[2] = 0.0;

    let oldf = pr_xfunction;
    let oldself = (*pr_global_struct).self_;

    set_gf(OFS_RETURN, SV_movestep(ent, move_.as_mut_ptr(), 1) as f32);

    pr_xfunction = oldf;
    (*pr_global_struct).self_ = oldself;
}

unsafe extern "C" fn PF_droptofloor() {
    let ent = prog_to_edict((*pr_global_struct).self_);
    let mut end = (*ent).v.origin;
    end[2] -= 256.0;
    let trace = SV_Move(
        (*ent).v.origin.as_ptr(),
        (*ent).v.mins.as_ptr(),
        (*ent).v.maxs.as_ptr(),
        end.as_ptr(),
        0,
        ent,
    );
    if trace.fraction == 1.0 || trace.allsolid != 0 {
        set_gf(OFS_RETURN, 0.0);
    } else {
        (*ent).v.origin = trace.endpos;
        SV_LinkEdict(ent, 0);
        (*ent).v.flags = ((*ent).v.flags as c_int | FL_ONGROUND) as f32;
        (*ent).v.groundentity = edict_to_prog(trace.ent);
        set_gf(OFS_RETURN, 1.0);
    }
}

unsafe extern "C" fn PF_lightstyle() {
    let style = gf(OFS_PARM0) as c_int;
    let val = gstr(OFS_PARM1);
    // C does an unchecked `sv.lightstyles[style] = val` (raw pointer store); a
    // hostile/buggy mod passing an out-of-range style would corrupt memory in C
    // and panic in Rust. Bound the write — valid styles (0..64) are unaffected,
    // and the client broadcast below still runs with `style` as C does.
    if (style as usize) < MAX_LIGHTSTYLES {
        sv.lightstyles[style as usize] = val;
    }
    if sv.state != SS_ACTIVE {
        return;
    }
    for j in 0..svs.maxclients {
        let client = svs.clients.offset(j as isize);
        if (*client).active != 0 || (*client).spawned != 0 {
            let msg = core::ptr::addr_of_mut!((*client).message);
            MSG_WriteChar(msg, SVC_LIGHTSTYLE);
            MSG_WriteChar(msg, style);
            MSG_WriteString(msg, val);
        }
    }
}


unsafe extern "C" fn PF_checkbottom() {
    set_gf(OFS_RETURN, SV_CheckBottom(gedict(OFS_PARM0)) as f32);
}
unsafe extern "C" fn PF_pointcontents() {
    set_gf(OFS_RETURN, SV_PointContents(gv(OFS_PARM0)) as f32);
}

unsafe extern "C" fn PF_nextent() {
    let mut i = gedictnum(OFS_PARM0);
    loop {
        i += 1;
        if i == sv.num_edicts {
            return_edict(sv.edicts);
            return;
        }
        let ent = EDICT_NUM(i);
        if (*ent).free == 0 {
            return_edict(ent);
            return;
        }
    }
}

unsafe extern "C" fn PF_aim() {
    let ent = gedict(OFS_PARM0);
    let _speed = gf(OFS_PARM1);

    let mut start = (*ent).v.origin;
    start[2] += 20.0;

    let g = pr_global_struct;
    let mut dir = (*g).v_forward;
    let mut end = [0f32; 3];
    for i in 0..3 {
        end[i] = start[i] + 2048.0 * dir[i];
    }
    let z = [0f32; 3];
    let mut tr = SV_Move(start.as_ptr(), z.as_ptr(), z.as_ptr(), end.as_ptr(), 0, ent);
    if !tr.ent.is_null()
        && (*tr.ent).v.takedamage == DAMAGE_AIM
        && (teamplay.value == 0.0 || (*ent).v.team <= 0.0 || (*ent).v.team != (*tr.ent).v.team)
    {
        let r = gv(OFS_RETURN);
        for i in 0..3 {
            *r.add(i) = (*g).v_forward[i];
        }
        return;
    }

    let bestdir = dir;
    let mut bestdist = sv_aim.value;
    let mut bestent: *mut edict_t = core::ptr::null_mut();

    let mut check = next_edict(sv.edicts);
    let mut i = 1;
    while i < sv.num_edicts {
        'cont: {
            if (*check).v.takedamage != DAMAGE_AIM {
                break 'cont;
            }
            if check == ent {
                break 'cont;
            }
            if teamplay.value != 0.0 && (*ent).v.team > 0.0 && (*ent).v.team == (*check).v.team {
                break 'cont;
            }
            for j in 0..3 {
                end[j] = (*check).v.origin[j] + 0.5 * ((*check).v.mins[j] + (*check).v.maxs[j]);
            }
            for j in 0..3 {
                dir[j] = end[j] - start[j];
            }
            crate::math::VectorNormalize(&mut dir);
            let dist = dot(&dir, &(*g).v_forward);
            if dist < bestdist {
                break 'cont; // too far to turn
            }
            tr = SV_Move(start.as_ptr(), z.as_ptr(), z.as_ptr(), end.as_ptr(), 0, ent);
            if tr.ent == check {
                bestdist = dist;
                bestent = check;
            }
        }
        i += 1;
        check = next_edict(check);
    }

    let r = gv(OFS_RETURN);
    if !bestent.is_null() {
        for j in 0..3 {
            dir[j] = (*bestent).v.origin[j] - (*ent).v.origin[j];
        }
        let dist = dot(&dir, &(*g).v_forward);
        let mut e2 = [0f32; 3];
        for j in 0..3 {
            e2[j] = (*g).v_forward[j] * dist;
        }
        e2[2] = dir[2];
        crate::math::VectorNormalize(&mut e2);
        for j in 0..3 {
            *r.add(j) = e2[j];
        }
    } else {
        for j in 0..3 {
            *r.add(j) = bestdir[j];
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn PF_changeyaw() {
    let ent = prog_to_edict((*pr_global_struct).self_);
    (*ent).v.angles[1] = crate::pr_cmds_pure::change_yaw_step(
        (*ent).v.angles[1],
        (*ent).v.ideal_yaw,
        (*ent).v.yaw_speed,
    );
}

// ---- message writing ----
unsafe fn write_dest() -> *mut sizebuf_t {
    let dest = gf(OFS_PARM0) as c_int;
    match dest {
        MSG_BROADCAST => core::ptr::addr_of_mut!(sv.datagram),
        MSG_ONE => {
            let ent = prog_to_edict((*pr_global_struct).msg_entity);
            let entnum = NUM_FOR_EDICT(ent);
            if entnum < 1 || entnum > svs.maxclients {
                PR_RunError(c"WriteDest: not a client".as_ptr());
            }
            core::ptr::addr_of_mut!((*svs.clients.offset((entnum - 1) as isize)).message)
        }
        MSG_ALL => core::ptr::addr_of_mut!(sv.reliable_datagram),
        MSG_INIT => core::ptr::addr_of_mut!(sv.signon),
        _ => {
            PR_RunError(c"WriteDest: bad destination".as_ptr());
            core::ptr::null_mut()
        }
    }
}

unsafe extern "C" fn PF_WriteByte() {
    MSG_WriteByte(write_dest(), gf(OFS_PARM1) as c_int);
}
unsafe extern "C" fn PF_WriteChar() {
    MSG_WriteChar(write_dest(), gf(OFS_PARM1) as c_int);
}
unsafe extern "C" fn PF_WriteShort() {
    MSG_WriteShort(write_dest(), gf(OFS_PARM1) as c_int);
}
unsafe extern "C" fn PF_WriteLong() {
    MSG_WriteLong(write_dest(), gf(OFS_PARM1) as c_int);
}
unsafe extern "C" fn PF_WriteAngle() {
    MSG_WriteAngle(write_dest(), gf(OFS_PARM1));
}
unsafe extern "C" fn PF_WriteCoord() {
    MSG_WriteCoord(write_dest(), gf(OFS_PARM1));
}
unsafe extern "C" fn PF_WriteString() {
    MSG_WriteString(write_dest(), gstr(OFS_PARM1));
}
unsafe extern "C" fn PF_WriteEntity() {
    MSG_WriteShort(write_dest(), gedictnum(OFS_PARM1));
}

unsafe extern "C" fn PF_makestatic() {
    let ent = gedict(OFS_PARM0);
    let sig = core::ptr::addr_of_mut!(sv.signon);
    MSG_WriteByte(sig, SVC_SPAWNSTATIC);
    MSG_WriteByte(sig, SV_ModelIndex(PR_GetString((*ent).v.model)));
    MSG_WriteByte(sig, (*ent).v.frame as c_int);
    MSG_WriteByte(sig, (*ent).v.colormap as c_int);
    MSG_WriteByte(sig, (*ent).v.skin as c_int);
    for i in 0..3 {
        MSG_WriteCoord(sig, (*ent).v.origin[i]);
        MSG_WriteAngle(sig, (*ent).v.angles[i]);
    }
    ED_Free(ent);
}

unsafe extern "C" fn PF_setspawnparms() {
    let ent = gedict(OFS_PARM0);
    let i = NUM_FOR_EDICT(ent);
    if i < 1 || i > svs.maxclients {
        PR_RunError(c"Entity is not a client".as_ptr());
    }
    let client = svs.clients.offset((i - 1) as isize);
    let parm1 = core::ptr::addr_of_mut!((*pr_global_struct).parm1);
    for k in 0..NUM_SPAWN_PARMS {
        *parm1.add(k) = (*client).spawn_parms[k];
    }
}

unsafe extern "C" fn PF_changelevel() {
    if svs.changelevel_issued != 0 {
        return;
    }
    svs.changelevel_issued = 1;
    let s = gstr(OFS_PARM0);
    Cbuf_AddText(va(c"changelevel %s\n".as_ptr(), s));
}

unsafe extern "C" fn PF_Fixme() {
    PR_RunError(c"unimplemented bulitin".as_ptr());
}

// ---- the builtin dispatch table (79 entries; QUAKE2 slots are PF_Fixme) ----
static PR_BUILTIN: [Option<unsafe extern "C" fn()>; 79] = [
    Some(PF_Fixme),
    Some(PF_makevectors),
    Some(PF_setorigin),
    Some(PF_setmodel),
    Some(PF_setsize),
    Some(PF_Fixme),
    Some(PF_break),
    Some(PF_random),
    Some(PF_sound),
    Some(PF_normalize),
    Some(PF_error),
    Some(PF_objerror),
    Some(PF_vlen),
    Some(PF_vectoyaw),
    Some(PF_Spawn),
    Some(PF_Remove),
    Some(PF_traceline),
    Some(PF_checkclient),
    Some(PF_Find),
    Some(PF_precache_sound),
    Some(PF_precache_model),
    Some(PF_stuffcmd),
    Some(PF_findradius),
    Some(PF_bprint),
    Some(PF_sprint),
    Some(PF_dprint),
    Some(PF_ftos),
    Some(PF_vtos),
    Some(PF_coredump),
    Some(PF_traceon),
    Some(PF_traceoff),
    Some(PF_eprint),
    Some(PF_walkmove),
    Some(PF_Fixme),
    Some(PF_droptofloor),
    Some(PF_lightstyle),
    Some(PF_rint),
    Some(PF_floor),
    Some(PF_ceil),
    Some(PF_Fixme),
    Some(PF_checkbottom),
    Some(PF_pointcontents),
    Some(PF_Fixme),
    Some(PF_fabs),
    Some(PF_aim),
    Some(PF_cvar),
    Some(PF_localcmd),
    Some(PF_nextent),
    Some(PF_particle),
    Some(PF_changeyaw),
    Some(PF_Fixme),
    Some(PF_vectoangles),
    Some(PF_WriteByte),
    Some(PF_WriteChar),
    Some(PF_WriteShort),
    Some(PF_WriteLong),
    Some(PF_WriteCoord),
    Some(PF_WriteAngle),
    Some(PF_WriteString),
    Some(PF_WriteEntity),
    Some(PF_Fixme),
    Some(PF_Fixme),
    Some(PF_Fixme),
    Some(PF_Fixme),
    Some(PF_Fixme),
    Some(PF_Fixme),
    Some(PF_Fixme),
    Some(SV_MoveToGoal),
    Some(PF_precache_file),
    Some(PF_makestatic),
    Some(PF_changelevel),
    Some(PF_Fixme),
    Some(PF_cvar_set),
    Some(PF_centerprint),
    Some(PF_ambientsound),
    Some(PF_precache_model),
    Some(PF_precache_sound),
    Some(PF_precache_file),
    Some(PF_setspawnparms),
];

#[no_mangle]
pub static mut pr_builtins: *const Option<unsafe extern "C" fn()> =
    core::ptr::addr_of!(PR_BUILTIN) as *const Option<unsafe extern "C" fn()>;
#[no_mangle]
pub static mut pr_numbuiltins: c_int = 79;
