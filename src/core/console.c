#include "quakedef.h"

// console.c -> Rust (rust/quakecore/src/console.rs). The only residue is the
// variadic Con_Printf family: stable Rust cannot DEFINE a C-variadic function, so
// these stay as thin vsprintf shims that forward the formatted string to the Rust
// post-format helpers (con_*_msg) which do all the real work.

extern void con_printf_msg(const char *msg);
extern void con_dprintf_msg(const char *msg);
extern void con_safeprintf_msg(const char *msg);
extern void con_debuglog_write(const char *file);
extern char con_debuglog_data[];

#define MAXPRINTMSG 4096

void Con_Printf(char *fmt, ...) {
  va_list argptr; char msg[MAXPRINTMSG];
  va_start(argptr, fmt); vsprintf(msg, fmt, argptr); va_end(argptr);
  con_printf_msg(msg);
}
void Con_DPrintf(char *fmt, ...) {
  va_list argptr; char msg[MAXPRINTMSG];
  va_start(argptr, fmt); vsprintf(msg, fmt, argptr); va_end(argptr);
  con_dprintf_msg(msg);
}
void Con_SafePrintf(char *fmt, ...) {
  va_list argptr; char msg[1024];
  va_start(argptr, fmt); vsprintf(msg, fmt, argptr); va_end(argptr);
  con_safeprintf_msg(msg);
}
void Con_DebugLog(char *file, char *fmt, ...) {
  va_list argptr;
  va_start(argptr, fmt); vsprintf(con_debuglog_data, fmt, argptr); va_end(argptr);
  con_debuglog_write(file);
}
