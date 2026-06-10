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

#include "quakedef.h"
#include "Metal_Settings.h"

/*
host_cmd.c was ported to Rust (rust/quakecore/src/host_cmd.rs): all the console
command handlers, the load/save game text I/O, the signon protocol, the viewthing
debug tools, the demo-loop controls, Host_InitCommands, and the current_skill /
noclip_anglehack globals now come from libquakecore.a.

Two handlers stay here because they use C-only facilities the Rust port can't
reach: Host_Version_f uses the __TIME__/__DATE__ compile-time macros, and
Host_MetalQuakeInfo_f reads the Apple-layer MetalQuakeSettings struct. The Rust
Host_InitCommands registers both of these by extern.
*/

void Host_Version_f(void) {
  Con_Printf("Version %4.2f\n", VERSION);
  Con_Printf("Exe: "__TIME__
             " "__DATE__
             "\n");
}

// `mq_info` — dump the Metal Quake feature state. Resolves settings,
// detected GPU family, enabled renderer paths, and net driver info.
// Useful for bug reports and when diagnosing config drift.
extern const char* MQBridge_GetCurrentMap(void);
extern float       MQBridge_GetFPS(void);
extern int         MQ_HighFreqMouse_GetRate(void);

void Host_MetalQuakeInfo_f(void) {
  extern MetalQuakeSettings* MQ_GetSettings(void);
  MetalQuakeSettings *s = MQ_GetSettings();
  extern cvar_t vid_rtx;

  // r_svgf, r_frameinterp, joy_gyro_enabled are module-static cvars —
  // fetched by name through the cvar subsystem instead of by symbol.
  cvar_t *svgf   = Cvar_FindVar("r_svgf");
  cvar_t *finterp = Cvar_FindVar("r_frameinterp");
  cvar_t *gyro   = Cvar_FindVar("joy_gyro_enabled");

  Con_Printf("-- Metal Quake --\n");
  Con_Printf("  map        : %s\n", MQBridge_GetCurrentMap());
  Con_Printf("  fps        : %.0f\n", MQBridge_GetFPS());
  Con_Printf("  mouse poll : %d Hz (hardware-dependent)\n", MQ_HighFreqMouse_GetRate());
  Con_Printf("  vid_rtx    : %s\n", vid_rtx.value ? "on" : "off");
  Con_Printf("  rt_quality : %d\n", s->rt_quality);
  Con_Printf("  metalfx    : mode=%d scale=%.2f\n", s->metalfx_mode, s->metalfx_scale);
  if (svgf) {
    Con_Printf("  r_svgf     : %s\n", svgf->value >= 2.0f ? "variance-guided" :
                                      svgf->value >= 1.0f ? "reprojection"    : "off");
  }
  if (finterp) Con_Printf("  frame interp: %s\n", finterp->value ? "on" : "off");
  if (gyro)    Con_Printf("  gyro aim   : %s\n", gyro->value ? "on" : "off");
  Con_Printf("  denoise    : %s\n", s->neural_denoise ? "bilateral atrous" : "off");
  Con_Printf("  fov        : %.1f\n", s->fov);
  Con_Printf("  gamma      : %.2f\n", s->gamma);
  Con_Printf("  sensitivity: %.2f\n", s->mouse_sensitivity);
  Con_Printf("  subtitles  : %s\n", s->subtitles ? "on" : "off");
  Con_Printf("  hud_scale  : %.2f (viewsize=%.0f)\n", s->hud_scale, 120.0f - (s->hud_scale - 1.0f) * 20.0f);
  Con_Printf("  config     : id1/metal_quake.cfg\n");
}
