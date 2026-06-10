// Frozen C reference for sbar.c's Sbar_itoa (verbatim, renamed to avoid clashing
// with the engine's symbol if ever co-linked), so quakecore::sbar::sbar_itoa can
// be diff-tested bit-for-bit. Self-contained — no globals.

int sbar_ref_itoa(int num, char *buf) {
    char *str;
    int pow10;
    int dig;

    str = buf;

    if (num < 0) {
        *str++ = '-';
        num = -num;
    }

    for (pow10 = 10; num >= pow10; pow10 *= 10)
        ;

    do {
        pow10 /= 10;
        dig = num / pow10;
        *str++ = '0' + dig;
        num -= dig * pow10;
    } while (pow10 != 1);

    *str = 0;

    return str - buf;
}
