/*
Copyright (C) 1996-1997 Id Software, Inc.

This program is free software; you can redistribute it and/or
modify it under the terms of the GNU General Public License
as published by the Free Software Foundation; either version 2
of the License, or (at your option) any later version.

This program is distributed in the hope that it will be useful,
but WITHOUT ANY WARRANTY; without even the implied warranty of
MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.

See the GNU General Public License for more details.

You should have received a copy of the GNU General Public License
along with this program; if not, write to the Free Software
Foundation, Inc., 59 Temple Place - Suite 330, Boston, MA  02111-1307, USA.

*/
// d_stubs.c: no-op replacements for the deleted software-rasterization device
// layer (the old d_init/d_modech/d_surf/d_vars modules). With the path tracer
// driving the world and the Metal particle/sprite passes handling the rest, the
// software D_* device functions never do any work — they only need to exist so
// the kept front-end (r_main/r_misc/screen) and the Rust core still link.

#include "quakedef.h"
#include "r_local.h"

// Software z-buffer / surface-cache globals. Nothing reads or writes these now
// that the software raster is gone; they remain only to satisfy the leftover
// extern in vid_metal.cpp (which still assigns them once at VID_Init).
short        *d_pzbuffer;
unsigned int  d_zrowbytes;
unsigned int  d_zwidth;

// Surface-cache thrash flag. The software cache that used to set this is gone,
// so it stays 0 forever; SCR_DrawRam (screen.c / screen.rs) reads it and the
// RAM-thrash icon is simply never shown.
qboolean      r_cache_thrash;

// View clip planes. The software clipper that consumed these is deleted, but
// the kept frustum setup (R_TransformFrustum / R_SetUpFrustumIndexes in
// r_misc.c, and R_Init in r_main.c) still writes/reads them, so the storage
// must live somewhere — it used to be in the deleted r_draw.c.
clipplane_t   view_clipplanes[4];

void D_Init (void) {}
void D_InitCaches (void *buffer, int size) { (void)buffer; (void)size; }
void D_FlushCaches (void) {}
void D_ViewChanged (void) {}
void D_DisableBackBufferAccess (void) {}
void D_EnableBackBufferAccess (void) {}
void D_UpdateRects (vrect_t *prect) { (void)prect; }
