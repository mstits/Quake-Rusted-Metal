// va() — varargs printf into a temp buffer. Everything else from the old
// qcommon.c is ported to Rust (rust/quakecore/src/qcommon_fs.rs + qcommon.rs +
// qcommon_pure.rs). va stays C because stable Rust can't forward a C va_list
// (that needs nightly's c_variadic feature); this is the lone holdout.

#include <stdarg.h>
#include <stdio.h>

char *va(char *format, ...) {
  va_list argptr;
  static char string[1024];

  va_start(argptr, format);
  vsprintf(string, format, argptr);
  va_end(argptr);

  return string;
}
