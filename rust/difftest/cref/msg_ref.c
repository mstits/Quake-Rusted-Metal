/*
 * Frozen reference copy of the MSG/SZ layer extracted verbatim from
 * src/core/qcommon.c at the time of the Rust port. Used ONLY by the difftest
 * harness to prove the Rust port (rust/quakecore/src/msg.rs) is byte-exact.
 * The live definitions were removed from qcommon.c; this is the diff baseline,
 * analogous to keeping mathlib.c on disk after Phase 1.
 *
 * Copyright (C) 1996-1997 Id Software, Inc. GPLv2.
 */
#include "quakedef.h"

//
// writing functions
//

void MSG_WriteChar(sizebuf_t *sb, int c) {
  byte *buf;

#ifdef PARANOID
  if (c < -128 || c > 127)
    Sys_Error("MSG_WriteChar: range error");
#endif

  buf = SZ_GetSpace(sb, 1);
  buf[0] = c;
}

void MSG_WriteByte(sizebuf_t *sb, int c) {
  byte *buf;

#ifdef PARANOID
  if (c < 0 || c > 255)
    Sys_Error("MSG_WriteByte: range error");
#endif

  buf = SZ_GetSpace(sb, 1);
  buf[0] = c;
}

void MSG_WriteShort(sizebuf_t *sb, int c) {
  byte *buf;

#ifdef PARANOID
  if (c < ((short)0x8000) || c > (short)0x7fff)
    Sys_Error("MSG_WriteShort: range error");
#endif

  buf = SZ_GetSpace(sb, 2);
  buf[0] = c & 0xff;
  buf[1] = c >> 8;
}

void MSG_WriteLong(sizebuf_t *sb, int c) {
  byte *buf;

  buf = SZ_GetSpace(sb, 4);
  buf[0] = c & 0xff;
  buf[1] = (c >> 8) & 0xff;
  buf[2] = (c >> 16) & 0xff;
  buf[3] = c >> 24;
}

void MSG_WriteFloat(sizebuf_t *sb, float f) {
  union {
    float f;
    int l;
  } dat;

  dat.f = f;
  dat.l = LittleLong(dat.l);

  SZ_Write(sb, &dat.l, 4);
}

void MSG_WriteString(sizebuf_t *sb, char *s) {
  if (!s)
    SZ_Write(sb, "", 1);
  else
    SZ_Write(sb, s, Q_strlen(s) + 1);
}

void MSG_WriteCoord(sizebuf_t *sb, float f) {
  MSG_WriteShort(sb, (int)(f * 8));
}

void MSG_WriteAngle(sizebuf_t *sb, float f) {
  MSG_WriteByte(sb, ((int)f * 256 / 360) & 255);
}

//
// reading functions
//
int msg_readcount;
qboolean msg_badread;

void MSG_BeginReading(void) {
  msg_readcount = 0;
  msg_badread = false;
}

// returns -1 and sets msg_badread if no more characters are available
int MSG_ReadChar(void) {
  int c;

  if (msg_readcount + 1 > net_message.cursize) {
    msg_badread = true;
    return -1;
  }

  c = (signed char)net_message.data[msg_readcount];
  msg_readcount++;

  return c;
}

int MSG_ReadByte(void) {
  int c;

  if (msg_readcount + 1 > net_message.cursize) {
    msg_badread = true;
    return -1;
  }

  c = (unsigned char)net_message.data[msg_readcount];
  msg_readcount++;

  return c;
}

int MSG_ReadShort(void) {
  int c;

  if (msg_readcount + 2 > net_message.cursize) {
    msg_badread = true;
    return -1;
  }

  c = (short)(net_message.data[msg_readcount] +
              (net_message.data[msg_readcount + 1] << 8));

  msg_readcount += 2;

  return c;
}

int MSG_ReadLong(void) {
  int c;

  if (msg_readcount + 4 > net_message.cursize) {
    msg_badread = true;
    return -1;
  }

  c = net_message.data[msg_readcount] +
      (net_message.data[msg_readcount + 1] << 8) +
      (net_message.data[msg_readcount + 2] << 16) +
      (net_message.data[msg_readcount + 3] << 24);

  msg_readcount += 4;

  return c;
}

float MSG_ReadFloat(void) {
  union {
    byte b[4];
    float f;
    int l;
  } dat;

  dat.b[0] = net_message.data[msg_readcount];
  dat.b[1] = net_message.data[msg_readcount + 1];
  dat.b[2] = net_message.data[msg_readcount + 2];
  dat.b[3] = net_message.data[msg_readcount + 3];
  msg_readcount += 4;

  dat.l = LittleLong(dat.l);

  return dat.f;
}

char *MSG_ReadString(void) {
  static char string[2048];
  int l, c;

  l = 0;
  do {
    c = MSG_ReadChar();
    if (c == -1 || c == 0)
      break;
    string[l] = c;
    l++;
  } while (l < sizeof(string) - 1);

  string[l] = 0;

  return string;
}

float MSG_ReadCoord(void) { return MSG_ReadShort() * (1.0 / 8); }

float MSG_ReadAngle(void) { return MSG_ReadChar() * (360.0 / 256); }

//===========================================================================

void SZ_Alloc(sizebuf_t *buf, int startsize) {
  if (startsize < 256)
    startsize = 256;
  buf->data = Hunk_AllocName(startsize, "sizebuf");
  buf->maxsize = startsize;
  buf->cursize = 0;
}

void SZ_Free(sizebuf_t *buf) {
  //      Z_Free (buf->data);
  //      buf->data = NULL;
  //      buf->maxsize = 0;
  buf->cursize = 0;
}

void SZ_Clear(sizebuf_t *buf) { buf->cursize = 0; }

void *SZ_GetSpace(sizebuf_t *buf, int length) {
  void *data;

  if (buf->cursize + length > buf->maxsize) {
    if (!buf->allowoverflow)
      Sys_Error("SZ_GetSpace: overflow without allowoverflow set");

    if (length > buf->maxsize)
      Sys_Error("SZ_GetSpace: %i is > full buffer size", length);

    buf->overflowed = true;
    Con_Printf("SZ_GetSpace: overflow");
    SZ_Clear(buf);
  }

  data = buf->data + buf->cursize;
  buf->cursize += length;

  return data;
}

void SZ_Write(sizebuf_t *buf, void *data, int length) {
  Q_memcpy(SZ_GetSpace(buf, length), data, length);
}

void SZ_Print(sizebuf_t *buf, char *data) {
  int len;

  len = Q_strlen(data) + 1;

  // byte * cast to keep VC++ happy
  if (buf->data[buf->cursize - 1])
    Q_memcpy((byte *)SZ_GetSpace(buf, len), data, len); // no trailing 0
  else
    Q_memcpy((byte *)SZ_GetSpace(buf, len - 1) - 1, data,
             len); // write over trailing 0
}
