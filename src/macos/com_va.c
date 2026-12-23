// va() — varargs printf into a temp buffer. Everything else from the old
// qcommon.c is ported to Rust (rust/quakecore/src/qcommon_fs.rs + qcommon.rs +
// qcommon_pure.rs). va stays C because stable Rust can't forward a C va_list
// (that needs nightly's c_variadic feature); this is the lone holdout.

#include <stdarg.h>
#include <stdio.h>

char *va(char *format, ...) {
  va_list argptr;
  static char string[1024];

  // D-SHIM-1: vsprintf overflows this 1024-byte static for long formatted
  // input (e.g. va("map %s") with a >1020-byte name corrupts adjacent
  // statics). vsnprintf truncates instead — identical output for every
  // input that fits, which is all legitimate input.
  va_start(argptr, format);
  vsnprintf(string, sizeof(string), format, argptr);
  va_end(argptr);

  return string;
}
