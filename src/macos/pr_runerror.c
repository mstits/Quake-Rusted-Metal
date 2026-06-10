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
// pr_exec.c -- the variadic QuakeC runtime-error reporter.
//
// The interpreter itself -- PR_ExecuteProgram, the enter/leave frames, the
// PR_PrintStatement/PR_StackTrace/PR_Profile_f reporters, and all of the VM
// state -- now lives in the Rust core (quakecore::pr_exec, quakecore::pr_edict).
// Only PR_RunError remains here: it is variadic and formats with vsprintf,
// which stable Rust cannot express. It calls back into the Rust reporters and
// reads the Rust-owned VM state through their C symbol names.

#include "quakedef.h"

extern int pr_depth; // owned by quakecore::pr_exec
void PR_PrintStatement(dstatement_t *s);
void PR_StackTrace(void);

/*
============
PR_RunError

Aborts the currently executing function
============
*/
void PR_RunError(char *error, ...) {
  va_list argptr;
  char string[1024];

  va_start(argptr, error);
  vsprintf(string, error, argptr);
  va_end(argptr);

  PR_PrintStatement(pr_statements + pr_xstatement);
  PR_StackTrace();
  Con_Printf("%s\n", string);

  pr_depth = 0; // dump the stack so host_error can shutdown functions

  Host_Error("Program error");
}
