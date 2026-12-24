extern "C" {
    #define __QBOOLEAN_DEFINED__
    typedef int qboolean;
    #define true 1
    #define false 0
    #include "quakedef.h"
    #include "sound.h"
    #undef true
    #undef false
}

#include <AudioUnit/AudioUnit.h>
#include <AudioToolbox/AudioToolbox.h>
#include <Accelerate/Accelerate.h>
#include <atomic>
#include <algorithm>
#include "snd_coreaudio.hpp"
#include "circlebuffer.hpp"

static AudioUnit outputUnit;
static bool traceAudio;
static std::atomic<uint64_t> audibleFrames{0};

// ---------------------------------------------------------------------------
// Thread-safe Circular Buffer Bridge
//
// CircleBuffer now lives in circlebuffer.hpp so tests/test_ringbuffer.cpp can
// exercise the lock-free hand-off without linking Core Audio.
// ---------------------------------------------------------------------------
static CircleBuffer g_audioBuffer;

// ---------------------------------------------------------------------------
// Core Audio Pull Callback
// ---------------------------------------------------------------------------
static OSStatus CoreAudio_Callback(void *inRefCon,
                                   AudioUnitRenderActionFlags *ioActionFlags,
                                   const AudioTimeStamp *inTimeStamp,
                                   uint32_t inBusNumber,
                                   uint32_t inNumberFrames,
                                   AudioBufferList *ioData) {

    // D-CA-1: the callback assumed a stereo non-interleaved float32 ABL
    // without checking — a misconfigured unit hands us a different shape
    // and the old code dereferenced whatever it got
    if (!ioData || ioData->mNumberBuffers < 2) return noErr;
    if (!ioData->mBuffers[0].mData || !ioData->mBuffers[1].mData) return noErr;

    float *left  = (float *)ioData->mBuffers[0].mData;
    float *right = (float *)ioData->mBuffers[1].mData;

    uint32_t read = g_audioBuffer.Read(left, right, inNumberFrames);
    
    if (traceAudio) {
        uint32_t active = 0;
        for (uint32_t i = 0; i < read; ++i)
            active += left[i] != 0 || right[i] != 0;
        audibleFrames.fetch_add(active, std::memory_order_relaxed);
    }
    if (read < inNumberFrames) {
        for (uint32_t i = read; i < inNumberFrames; i++) {
            left[i] = 0.0f;
            right[i] = 0.0f;
        }
    }

    return noErr;
}

// ---------------------------------------------------------------------------
// Quake Driver Implementation
// ---------------------------------------------------------------------------
extern "C" qboolean SNDDMA_Init(void) {
    Con_Printf("SNDDMA_Init: Initializing Core Audio (Fixed Frame Logic)...\n");

    traceAudio = getenv("MQ_AUDIO_TRACE") != nullptr;
    audibleFrames.store(0);
    shm = &sn;

    // Prefer the default output device's native sample rate so the
    // OS doesn't have to resample on every callback. Falls back to
    // 44100 if the query fails (unlikely on modern macOS but cheap).
    Float64 nativeRate = 44100.0;
    {
        AudioObjectPropertyAddress defOutAddr = {
            kAudioHardwarePropertyDefaultOutputDevice,
            kAudioObjectPropertyScopeGlobal,
            kAudioObjectPropertyElementMain
        };
        AudioDeviceID devId = 0;
        UInt32 size = sizeof(devId);
        if (AudioObjectGetPropertyData(kAudioObjectSystemObject, &defOutAddr, 0, nullptr, &size, &devId) == noErr && devId != 0) {
            AudioObjectPropertyAddress rateAddr = {
                kAudioDevicePropertyNominalSampleRate,
                kAudioObjectPropertyScopeOutput,
                kAudioObjectPropertyElementMain
            };
            Float64 rate = 0.0;
            size = sizeof(rate);
            if (AudioObjectGetPropertyData(devId, &rateAddr, 0, nullptr, &size, &rate) == noErr && rate > 0.0) {
                nativeRate = rate;
            }
        }
    }
    sn.speed      = (int)nativeRate;
    sn.channels   = 2;
    sn.samplebits = 16;
    
    // DMA buffer size (mono samples)
    sn.samples    = 16384; 
    sn.submission_chunk = 1;
    sn.buffer     = (unsigned char *)malloc(sn.samples * (sn.samplebits / 8));
    if (!sn.buffer) { shm = nullptr; return 0; }
    memset(sn.buffer, 0, sn.samples * (sn.samplebits / 8));
    
    // Internal buffer size (frames)
    g_audioBuffer.Init(16384);
    if (!g_audioBuffer.GetSizeFrames()) {
        free(sn.buffer);
        sn.buffer = nullptr;
        shm = nullptr;
        return 0;
    }

    AudioComponentDescription desc;
    desc.componentType         = kAudioUnitType_Output;
    desc.componentSubType      = kAudioUnitSubType_DefaultOutput;
    desc.componentManufacturer = kAudioUnitManufacturer_Apple;
    desc.componentFlags        = 0;
    desc.componentFlagsMask    = 0;

    AudioComponent comp = AudioComponentFindNext(NULL, &desc);
    if (!comp || AudioComponentInstanceNew(comp, &outputUnit) != noErr) {
        Con_Printf("SNDDMA_Init: Failed to create AudioUnit.\n");
        // D-CA-1: failure paths used to return with sn.buffer allocated and
        // a half-built unit alive — every retry leaked both
        free(sn.buffer); sn.buffer = NULL;
        shm = NULL;
        return 0;
    }

    AudioStreamBasicDescription format;
    memset(&format, 0, sizeof(format));
    format.mSampleRate       = (Float64)sn.speed;
    format.mFormatID         = kAudioFormatLinearPCM;
    format.mFormatFlags      = kAudioFormatFlagIsFloat | kAudioFormatFlagIsNonInterleaved | kAudioFormatFlagIsPacked;
    format.mFramesPerPacket  = 1;
    format.mChannelsPerFrame = 2;
    format.mBitsPerChannel   = 32;
    format.mBytesPerPacket   = 4;
    format.mBytesPerFrame    = 4;

    OSStatus status = AudioUnitSetProperty(outputUnit, kAudioUnitProperty_StreamFormat,
                         kAudioUnitScope_Input, 0, &format, sizeof(format));

    AURenderCallbackStruct callback;
    callback.inputProc       = CoreAudio_Callback;
    callback.inputProcRefCon = NULL;
    if (status == noErr) status = AudioUnitSetProperty(outputUnit, kAudioUnitProperty_SetRenderCallback,
                         kAudioUnitScope_Input, 0, &callback, sizeof(callback));

    if (status == noErr) status = AudioUnitInitialize(outputUnit);
    if (status != noErr) {
        Con_Printf("SNDDMA_Init: AudioUnit setup failed (%d).\n", (int)status);
        AudioComponentInstanceDispose(outputUnit);
        outputUnit = NULL;
        free(sn.buffer); sn.buffer = NULL;
        shm = NULL;
        return 0;
    }

    // D-CA-1: read back the stream format the unit actually accepted. A
    // rate the unit rejected would silently resample — the mixer paints at
    // sn.speed, so sn.speed must equal the hardware rate, not the query.
    {
        AudioStreamBasicDescription actual;
        UInt32 asize = sizeof(actual);
        if (AudioUnitGetProperty(outputUnit, kAudioUnitProperty_StreamFormat,
                                 kAudioUnitScope_Input, 0, &actual, &asize) == noErr
            && actual.mSampleRate > 0.0)
        {
            if ((int)actual.mSampleRate != sn.speed) {
                Con_Printf("SNDDMA_Init: unit runs at %.0f Hz (requested %d) — adopting\n",
                           actual.mSampleRate, sn.speed);
                sn.speed = (int)actual.mSampleRate;
            }
        }
    }

    if (AudioOutputUnitStart(outputUnit) != noErr) {
        Con_Printf("SNDDMA_Init: Failed to start AudioUnit.\n");
        AudioUnitUninitialize(outputUnit);
        AudioComponentInstanceDispose(outputUnit);
        outputUnit = NULL;
        free(sn.buffer); sn.buffer = NULL;
        shm = NULL;
        return 0;
    }

    return 1;
}

extern "C" int SNDDMA_GetDMAPos(void) {
    // Quake's mixer expects GetDMAPos() to return the play cursor inside
    // *its own* DMA buffer (sn.buffer, sn.samples mono samples). The proxy
    // ring buffer we own is a separate allocation of a different size, so
    // head/tail inside that ring are not a valid position in sn.buffer.
    //
    // Instead, track monotonic frames consumed by Core Audio and project
    // back into sn.samples as mono samples: played_frames * channels mod
    // sn.samples. That matches what the original DMA driver reported.
    uint64_t consumed = g_audioBuffer.GetFramesConsumed();
    return (int)((consumed * 2) % (uint64_t)sn.samples);
}

extern "C" void SNDDMA_Shutdown(void) {
    if (outputUnit) {
        AudioOutputUnitStop(outputUnit);
        if (traceAudio)
            fprintf(stderr, "CoreAudio: %llu frames consumed, %llu nonzero stereo frames\n",
                    (unsigned long long)g_audioBuffer.GetFramesConsumed(),
                    (unsigned long long)audibleFrames.load());
        AudioUnitUninitialize(outputUnit);
        AudioComponentInstanceDispose(outputUnit);
        outputUnit = NULL;
    }
    if (sn.buffer) {
        free(sn.buffer);
        sn.buffer = NULL;
    }
}

extern "C" void SNDDMA_Submit(void) {
    extern int paintedtime;
    if (!sn.buffer) return;
    g_audioBuffer.WritePainted(reinterpret_cast<const int16_t *>(sn.buffer),
                               sn.samples / 2, paintedtime);
}
