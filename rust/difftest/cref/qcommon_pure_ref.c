// Frozen C reference for qcommon.c's Q_atoi / Q_atof (verbatim, self-contained),
// so quakecore::qcommon_pure can be diff-tested bit-for-bit.

int qcref_atoi(char *str) {
    int val, sign, c;
    if (*str == '-') { sign = -1; str++; } else sign = 1;
    val = 0;
    if (str[0] == '0' && (str[1] == 'x' || str[1] == 'X')) {
        str += 2;
        while (1) {
            c = *str++;
            if (c >= '0' && c <= '9') val = (val << 4) + c - '0';
            else if (c >= 'a' && c <= 'f') val = (val << 4) + c - 'a' + 10;
            else if (c >= 'A' && c <= 'F') val = (val << 4) + c - 'A' + 10;
            else return val * sign;
        }
    }
    if (str[0] == '\'') return sign * str[1];
    while (1) {
        c = *str++;
        if (c < '0' || c > '9') return val * sign;
        val = val * 10 + c - '0';
    }
    return 0;
}

float qcref_atof(char *str) {
    double val; int sign, c, decimal, total;
    if (*str == '-') { sign = -1; str++; } else sign = 1;
    val = 0;
    if (str[0] == '0' && (str[1] == 'x' || str[1] == 'X')) {
        str += 2;
        while (1) {
            c = *str++;
            if (c >= '0' && c <= '9') val = (val * 16) + c - '0';
            else if (c >= 'a' && c <= 'f') val = (val * 16) + c - 'a' + 10;
            else if (c >= 'A' && c <= 'F') val = (val * 16) + c - 'A' + 10;
            else return val * sign;
        }
    }
    if (str[0] == '\'') return sign * str[1];
    decimal = -1; total = 0;
    while (1) {
        c = *str++;
        if (c == '.') { decimal = total; continue; }
        if (c < '0' || c > '9') break;
        val = val * 10 + c - '0';
        total++;
    }
    if (decimal == -1) return val * sign;
    while (total > decimal) { val /= 10; total--; }
    return val * sign;
}

// COM_SkipPath / COM_StripExtension / COM_FileExtension, frozen from qcommon.c.
int qcref_skip_path(char *pathname) {
    char *last = pathname, *p = pathname;
    while (*p) { if (*p == '/') last = p + 1; p++; }
    return (int)(last - pathname);
}
void qcref_strip_extension(char *in, char *out) {
    while (*in && *in != '.') *out++ = *in++;
    *out = 0;
}
void qcref_file_extension(char *in, char *out) {
    int i;
    while (*in && *in != '.') in++;
    if (!*in) { out[0] = 0; return; }
    in++;
    for (i = 0; i < 7 && *in; i++, in++) out[i] = *in;
    out[i] = 0;
}

#include <string.h>
// COM_DefaultExtension, frozen from qcommon.c, wrapped to write into `out`.
static void COM_DefaultExtension(char *path, char *extension) {
    char *src = path + strlen(path) - 1;
    while (*src != '/' && src != path) {
        if (*src == '.') return;
        src--;
    }
    strcat(path, extension);
}
void qcref_default_extension(const char *path, const char *extension, char *out) {
    strcpy(out, path);
    COM_DefaultExtension(out, (char *)extension);
}

// COM_FileBase, frozen from qcommon.c.
void qcref_file_base(char *in, char *out) {
    char *s, *s2;
    s = in + strlen(in) - 1;
    while (s != in && *s != '.') s--;
    for (s2 = s; *s2 && *s2 != '/'; s2--) ;
    if (s - s2 < 2) strcpy(out, "?model?");
    else { s--; strncpy(out, s2 + 1, s - s2); out[s - s2] = 0; }
}

// COM_Parse, frozen from qcommon.c — com_token replaced by the caller's `out`,
// the char* return replaced by the offset from the start (or -1 for the C NULL).
int comparse_ref(const char *data, char *out) {
    int c, len = 0;
    const char *start = data;
    out[0] = 0;
    if (!data) return -1;
skipwhite:
    while ((c = *data) <= ' ') {
        if (c == 0) return -1;
        data++;
    }
    if (c == '/' && data[1] == '/') {
        while (*data && *data != '\n') data++;
        goto skipwhite;
    }
    if (c == '\"') {
        data++;
        while (1) {
            c = *data++;
            if (c == '\"' || !c) { out[len] = 0; return (int)(data - start); }
            out[len] = c; len++;
        }
    }
    if (c=='{'||c=='}'||c==')'||c=='('||c=='\''||c==':') {
        out[len]=c; len++; out[len]=0; return (int)((data+1) - start);
    }
    do {
        out[len]=c; data++; len++; c = *data;
        if (c=='{'||c=='}'||c==')'||c=='('||c=='\''||c==':') break;
    } while (c > 32);
    out[len]=0;
    return (int)(data - start);
}

int qcref_strcmp(const char *s1, const char *s2) {
    while (1) { if (*s1 != *s2) return -1; if (!*s1) return 0; s1++; s2++; }
}
int qcref_strncmp(const char *s1, const char *s2, int count) {
    while (1) { if (!count--) return 0; if (*s1 != *s2) return -1; if (!*s1) return 0; s1++; s2++; }
}
int qcref_strncasecmp(const char *s1, const char *s2, int n) {
    int c1, c2;
    while (1) {
        c1 = *s1++; c2 = *s2++;
        if (!n--) return 0;
        if (c1 != c2) {
            if (c1 >= 'a' && c1 <= 'z') c1 -= ('a' - 'A');
            if (c2 >= 'a' && c2 <= 'z') c2 -= ('a' - 'A');
            if (c1 != c2) return -1;
        }
        if (!c1) return 0;
    }
}

#include <string.h>
void packref_parse(const unsigned char *info, int n, unsigned char *out) {
    int i;
    for (i = 0; i < n; i++) {
        const char *src = (const char *)(info + i*64);
        char *dst = (char *)(out + i*72);
        strcpy(dst, src);          // the real C; test names are NUL-terminated within 56
        memcpy(dst+64, src+56, 4); // filepos — LittleLong is identity on LE
        memcpy(dst+68, src+60, 4); // filelen
    }
}
