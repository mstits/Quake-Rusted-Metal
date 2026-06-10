// Frozen C reference for host.c's Host_FilterTime, adapted to take the
// realtime/oldrealtime/host_frametime globals + cvars as parameters so
// quakecore::host::host_filter_time can be diff-tested bit-for-bit. Body verbatim.

int hostref_filter_time(double *realtime, double *oldrealtime, double *host_frametime,
                        float time, float host_maxfps, float host_framerate, int timedemo) {
    *realtime += time;

    double minframetime = (host_maxfps > 0) ? 1.0 / host_maxfps : 0.0;
    if (!timedemo && *realtime - *oldrealtime < minframetime)
        return 0; // framerate is too high

    *host_frametime = *realtime - *oldrealtime;
    *oldrealtime = *realtime;

    if (host_framerate > 0)
        *host_frametime = host_framerate;
    else {
        if (*host_frametime > 0.1)
            *host_frametime = 0.1;
        if (*host_frametime < 0.001)
            *host_frametime = 0.001;
    }
    return 1;
}
