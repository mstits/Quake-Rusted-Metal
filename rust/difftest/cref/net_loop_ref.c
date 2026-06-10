// Frozen C reference for net_loop.c's framing core (Loop_SendMessage /
// Loop_GetMessage bodies, qsocket/net_message -> plain buffers), so
// quakecore::net_loop can be diff-tested bit-for-bit. IntAlign verbatim.
#include <string.h>

static int IntAlign(int value) {
    return (value + (sizeof(int) - 1)) & (~(sizeof(int) - 1));
}

int loopref_int_align(int value) { return IntAlign(value); }

int loopref_frame_message(unsigned char *buffer, int buffer_len, unsigned char msg_type,
                          const unsigned char *data, int cursize) {
    unsigned char *b = buffer + buffer_len;
    *b++ = msg_type;
    *b++ = cursize & 0xff;
    *b++ = cursize >> 8;
    b++; // align
    memcpy(b, data, cursize);
    return IntAlign(buffer_len + cursize + 4);
}

int loopref_unframe_message(unsigned char *receive_message, int receive_len,
                            unsigned char *out, int *ret_out) {
    int ret = receive_message[0];
    int length = receive_message[1] + (receive_message[2] << 8);
    memcpy(out, &receive_message[4], length); // SZ_Write into net_message
    length = IntAlign(length + 4);
    receive_len -= length;
    if (receive_len)
        memmove(receive_message, &receive_message[length], receive_len); // Q_memcpy (dst<src)
    *ret_out = ret;
    return receive_len;
}

// The overflow guards from Loop_SendMessage / Loop_SendUnreliableMessage, frozen:
// reliable reserves +4, unreliable reserves sizeof(byte)+sizeof(short)=+3.
int loopref_send_overflows(int buffer_len, int cursize, int unreliable) {
    if (unreliable)
        return (buffer_len + cursize + sizeof(unsigned char) + sizeof(short)) > 8192;
    return (buffer_len + cursize + 4) > 8192;
}
