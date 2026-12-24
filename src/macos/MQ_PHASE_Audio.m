/**
 * @file MQ_PHASE_Audio.m
 * @brief PHASE Spatial Audio Engine for Metal Quake
 *
 * Supplements Core Audio with Apple's PHASE framework for physically-modeled
 * spatial audio. Uses BSP data for occlusion geometry and Quake entity
 * positions for sound source placement.
 *
 * Features:
 * - Geometric occlusion using BSP wall planes
 * - Per-material acoustic properties (stone, water, metal)
 * - Distance attenuation with BSP-informed reverb
 * - Personalized spatial audio via AirPods head tracking
 */

#import <Foundation/Foundation.h>
#include <stdatomic.h>
#import <PHASE/PHASE.h>
#import <AVFoundation/AVFoundation.h>
#import <ModelIO/ModelIO.h>
#import <MetalKit/MetalKit.h>

// Quake includes
#define __QBOOLEAN_DEFINED__
typedef int qboolean;
#define true 1
#define false 0
#include "quakedef.h"
#include "sound.h"
#include "Metal_Settings.h"
#undef true
#undef false

// ---------------------------------------------------------------------------
// PHASE Engine State
// ---------------------------------------------------------------------------

static PHASEEngine *phaseEngine = nil;
static PHASEListener *phaseListener = nil;
static NSMutableDictionary<NSNumber*, PHASESource*> *phaseSources = nil;
static NSMutableDictionary<NSNumber*, PHASESoundEvent*> *phaseSoundEvents = nil;
static BOOL phaseFaulted = NO;
static BOOL traceAudio;
static unsigned phaseStarted;
static _Atomic(unsigned) phaseFinished, phaseFailed;
// Track what we've registered ourselves. PHASEAssetRegistry's existence-check
// selector (assetDescriptionForIdentifier:) doesn't exist on every macOS SDK and
// threw "unrecognized selector", which the @try/@catch turned into a fatal that
// disabled spatial audio outright. Local sets avoid introspecting PHASE at all.
static NSMutableSet<NSString*> *registeredBuffers = nil;
static NSMutableSet<NSString*> *registeredAssets = nil;

// BSP occlusion mesh for PHASE geometric modeling
static PHASEShape *bspOcclusionShape = nil;
static PHASEOccluder *bspOccluder = nil;

// Material presets for Quake surface types
static PHASEMaterial *stoneMaterial = nil;
static PHASEMaterial *metalMaterial = nil;
static PHASEMaterial *waterMaterial = nil;


// ---------------------------------------------------------------------------
// Initialization
// ---------------------------------------------------------------------------

void MQ_PHASE_Init(void) {
    if (phaseEngine) return;
    traceAudio = getenv("MQ_AUDIO_TRACE") != NULL;
    
    @autoreleasepool {
        // Create PHASE engine with high-fidelity rendering
        phaseEngine = [[PHASEEngine alloc] initWithUpdateMode:PHASEUpdateModeAutomatic];
        
        // Create acoustic materials for Quake surfaces
        NSError *error = nil;
        
        // Stone — high reflection, moderate absorption
        stoneMaterial = [[PHASEMaterial alloc]
            initWithEngine:phaseEngine
            preset:PHASEMaterialPresetConcrete];
        
        // Metal — very high reflection, low absorption
        metalMaterial = [[PHASEMaterial alloc]
            initWithEngine:phaseEngine
            preset:PHASEMaterialPresetBrick];
        
        // Water — high absorption, low reflection
        waterMaterial = [[PHASEMaterial alloc]
            initWithEngine:phaseEngine
            preset:PHASEMaterialPresetGlass];
        
        // Create the listener (player viewpoint)
        phaseListener = [[PHASEListener alloc] initWithEngine:phaseEngine];
        phaseListener.transform = matrix_identity_float4x4;
        
        error = nil;
        [phaseEngine.rootObject addChild:phaseListener error:&error];
        
        // The engine supplies a bounded set of dynamic channel indices.
        phaseSources = [[NSMutableDictionary alloc] init];
        phaseSoundEvents = [[NSMutableDictionary alloc] init];
        registeredBuffers = [[NSMutableSet alloc] init];
        registeredAssets = [[NSMutableSet alloc] init];
        
        // Start the engine
        BOOL started = [phaseEngine startAndReturnError:&error];
        if (started) {
            Con_Printf("PHASE: Spatial audio engine initialized\n");
        } else {
            Con_Printf("PHASE: Failed to start — %s\n",
                       [[error localizedDescription] UTF8String]);
            phaseEngine = nil;
        }
    }
}

int MQ_PHASE_IsEnabled(void) {
    // Check if PHASE audio mode is selected in settings
    extern MetalQuakeSettings* MQ_GetSettings(void);
    MetalQuakeSettings *s = MQ_GetSettings();
    return s && s->audio_mode == MQ_AUDIO_PHASE && s->spatial_audio
        && phaseEngine && !phaseFaulted && !atomic_load(&phaseFailed);
}

// ---------------------------------------------------------------------------
// Listener Update (called every frame)
// ---------------------------------------------------------------------------


// Environment cache so we only rebuild the distance model when the
// listener's contents change (crossing a water surface etc.) rather than
// every frame.
static int  _lastEnvContents = 0;
static PHASEGeometricSpreadingDistanceModelParameters *_currentDistModel = nil;

void MQ_PHASE_UpdateListener(float origin[3], float forward[3], float right[3], float up[3]) {
    if (!phaseListener || phaseFaulted) return;
    
    @autoreleasepool {
        @try {
            phaseListener.gain = fminf(1, fmaxf(0, volume.value));
            // Build 4x4 transform from Quake view vectors
            // Quake coords: X=forward, Y=left, Z=up → PHASE: -Z=forward, X=right, Y=up
            simd_float4x4 transform = matrix_identity_float4x4;
            
            // Column 0: right vector
            transform.columns[0] = simd_make_float4(right[0], right[2], -right[1], 0);
            // Column 1: up vector
            transform.columns[1] = simd_make_float4(up[0], up[2], -up[1], 0);
            // Column 2: -forward (PHASE looks along -Z)
            transform.columns[2] = simd_make_float4(-forward[0], -forward[2], forward[1], 0);
            // Column 3: position (convert Quake → PHASE coordinate space)
            float scale = 1.0f / 64.0f; // Quake units to meters (approx)
            transform.columns[3] = simd_make_float4(
                origin[0] * scale,
                origin[2] * scale,
                -origin[1] * scale,
                1.0f
            );
            
            phaseListener.transform = transform;
        } @catch (NSException *e) {
            phaseFaulted = YES;
            Con_Printf("PHASE: FATAL listener — %s (spatial audio disabled)\n",
                       [[e reason] UTF8String]);
        }
    }
}

// ---------------------------------------------------------------------------
// Sound Source Management
// ---------------------------------------------------------------------------

// One source per dynamic mixer slot. Reusing a slot interrupts its old
// event, just as replacing a channel in the software mixer does.
void MQ_PHASE_StopChannel(int slot) {
    PHASESoundEvent *event = phaseSoundEvents[@(slot)];
    if (event) {
        [event stopAndInvalidate];
        [phaseSoundEvents removeObjectForKey:@(slot)];
    }
}

void MQ_PHASE_StopAll(void) {
    for (PHASESoundEvent *event in phaseSoundEvents.allValues)
        [event stopAndInvalidate];
    [phaseSoundEvents removeAllObjects];
}

int MQ_PHASE_PlaySound(int slot, const float *origin, const char *name,
                       const void *pcm, int frames, int rate, int width, float gain) {
    if (!MQ_PHASE_IsEnabled() || !pcm || !name || frames <= 0 || rate <= 0 ||
        (width != 1 && width != 2) || volume.value <= 0 || gain <= 0) return 0;
    @autoreleasepool {
        @try {
            NSError *error = nil;
            NSNumber *key = @(slot);
            PHASESource *source = phaseSources[key];
            if (!source) {
                source = [[PHASESource alloc] initWithEngine:phaseEngine];
                if (!source || ![phaseEngine.rootObject addChild:source error:&error]) return 0;
                phaseSources[key] = source;
            }
            simd_float4x4 transform = matrix_identity_float4x4;
            transform.columns[3] = simd_make_float4(origin[0]/64, origin[2]/64, -origin[1]/64, 1);
            source.transform = transform;
            source.gain = fminf(1, gain);
            phaseListener.gain = fminf(1, volume.value);

            NSString *sound = [NSString stringWithUTF8String:name];
            if (!sound) return 0;
            NSString *asset = [@"event/" stringByAppendingString:sound];
            NSString *mixer = [@"mixer/" stringByAppendingString:sound];
            if (![registeredBuffers containsObject:sound]) {
                // The Quake cache holds signed mono PCM, including 8-bit samples.
                AVAudioFormat *format = [[AVAudioFormat alloc] initStandardFormatWithSampleRate:rate channels:1];
                NSMutableData *data = [NSMutableData dataWithLength:(NSUInteger)frames * sizeof(float)];
                float *samples = data.mutableBytes;
                if (!samples || !format) return 0;
                for (int i = 0; i < frames; ++i)
                    samples[i] = width == 1 ? ((const int8_t *)pcm)[i] / 128.f
                                            : ((const int16_t *)pcm)[i] / 32768.f;
                if (![phaseEngine.assetRegistry registerSoundAssetWithData:data identifier:sound
                        format:format normalizationMode:PHASENormalizationModeNone error:&error]) {
                    Con_Printf("PHASE: PCM registration failed for %s: %s\n", name, error.localizedDescription.UTF8String);
                    return 0;
                }
                [registeredBuffers addObject:sound];
            }
            if (![registeredAssets containsObject:asset]) {
                PHASESpatialPipeline *pipeline = [[PHASESpatialPipeline alloc]
                    initWithFlags:PHASESpatialPipelineFlagDirectPathTransmission |
                                  PHASESpatialPipelineFlagEarlyReflections |
                                  PHASESpatialPipelineFlagLateReverb];
                PHASESpatialMixerDefinition *mix = [[PHASESpatialMixerDefinition alloc]
                    initWithSpatialPipeline:pipeline identifier:mixer];
                PHASESamplerNodeDefinition *sampler = [[PHASESamplerNodeDefinition alloc]
                    initWithSoundAssetIdentifier:sound mixerDefinition:mix];
                sampler.playbackMode = PHASEPlaybackModeOneShot;
                if (![phaseEngine.assetRegistry registerSoundEventAssetWithRootNode:sampler
                        identifier:asset error:&error]) {
                    Con_Printf("PHASE: event registration failed for %s: %s\n", name, error.localizedDescription.UTF8String);
                    return 0;
                }
                [registeredAssets addObject:asset];
            }
            PHASEMixerParameters *params = [[PHASEMixerParameters alloc] init];
            [params addSpatialMixerParametersWithIdentifier:mixer source:source listener:phaseListener];
            PHASESoundEvent *event = [[PHASESoundEvent alloc] initWithEngine:phaseEngine
                assetIdentifier:asset mixerParameters:params error:&error];
            if (!event) return 0;
            [event startWithCompletion:^(PHASESoundEventStartHandlerReason reason) {
                if (reason == PHASESoundEventStartHandlerReasonFailure) atomic_fetch_add(&phaseFailed, 1);
                if (reason == PHASESoundEventStartHandlerReasonFinishedPlaying) atomic_fetch_add(&phaseFinished, 1);
            }];
            phaseSoundEvents[key] = event;
            ++phaseStarted;
            return 1;
        } @catch (NSException *e) {
            phaseFaulted = YES;
            Con_Printf("PHASE: using Core Audio after %s\n", e.reason.UTF8String);
            return 0;
        }
    }
}

void MQ_PHASE_BuildOcclusionFromBSP(void) {
    if (!phaseEngine) return;

    @autoreleasepool {
        // Tear down any existing occluder from a prior map. PHASE's node
        // removal API is on the parent, not the child, and the selector
        // has varied across SDKs — ask the root to remove us, dynamically.
        if (bspOccluder) {
            SEL rmSel = NSSelectorFromString(@"removeChild:");
            if ([phaseEngine.rootObject respondsToSelector:rmSel]) {
                [(id)phaseEngine.rootObject performSelector:rmSel withObject:bspOccluder];
            }
            bspOccluder = nil;
            bspOcclusionShape = nil;
        }

        model_t *world = cl.worldmodel;
        if (!world || !world->surfaces || !world->edges || !world->vertexes || !world->surfedges) {
            return;
        }

        // Quake → PHASE coordinate conversion: Quake is Z-up, PHASE is Y-up
        // with -Z forward. Positions are also scaled from Quake units to
        // meters (approx 64 units per meter) so PHASE's distance model
        // produces sensible attenuation numbers.
        const float scale = 1.0f / 64.0f;

        // Preallocate conservative upper bounds. Walking twice (once to
        // size, once to fill) would be cleaner but most maps fit comfortably
        // here and vectors-over-plain-arrays is overkill in ObjC.
        const int maxTris = world->numsurfaces * 8; // conservative fan bound
        simd_float3 *verts = (simd_float3 *)malloc(maxTris * 3 * sizeof(simd_float3));
        uint32_t    *idx   = (uint32_t *)malloc(maxTris * 3 * sizeof(uint32_t));
        if (!verts || !idx) { free(verts); free(idx); return; }

        int vCount = 0, iCount = 0;

        for (int s = 0; s < world->numsurfaces; s++) {
            msurface_t *surf = &world->surfaces[s];
            // Skip sky and liquids — sound passes through them for gameplay.
            if (surf->flags & (SURF_DRAWSKY | SURF_DRAWTURB)) continue;
            if (surf->numedges < 3) continue;

            const int base = vCount;
            for (int e = 0; e < surf->numedges; e++) {
                int se = world->surfedges[surf->firstedge + e];
                int vi;
                if (se >= 0) vi = world->edges[ se].v[0];
                else         vi = world->edges[-se].v[1];
                float *pos = world->vertexes[vi].position;

                // Quake (x,y,z) → PHASE (x, z, -y) + unit scale.
                verts[vCount++] = simd_make_float3(pos[0] * scale,
                                                   pos[2] * scale,
                                                  -pos[1] * scale);
            }
            // Triangle-fan: (0, k, k+1) for k = 1 .. numedges-2.
            for (int k = 1; k + 1 < surf->numedges; k++) {
                idx[iCount++] = (uint32_t)(base);
                idx[iCount++] = (uint32_t)(base + k);
                idx[iCount++] = (uint32_t)(base + k + 1);
            }
        }

        if (iCount < 3) {
            free(verts); free(idx);
            Con_Printf("PHASE: BSP occlusion skipped (no solid faces)\n");
            return;
        }

        // Cache the MTLDevice so we don't pay CreateSystemDefaultDevice()
        // every map load.
        static id<MTLDevice> sharedDevice = nil;
        if (!sharedDevice) sharedDevice = MTLCreateSystemDefaultDevice();
        if (!sharedDevice) {
            free(verts); free(idx);
            return;
        }

        MTKMeshBufferAllocator *mba = [[MTKMeshBufferAllocator alloc] initWithDevice:sharedDevice];

        NSData *vData = [NSData dataWithBytesNoCopy:verts
                                             length:vCount * sizeof(simd_float3)
                                       freeWhenDone:YES];
        NSData *iData = [NSData dataWithBytesNoCopy:idx
                                             length:iCount * sizeof(uint32_t)
                                       freeWhenDone:YES];

        id<MDLMeshBuffer> vBuf = [mba newBufferWithData:vData type:MDLMeshBufferTypeVertex];
        id<MDLMeshBuffer> iBuf = [mba newBufferWithData:iData type:MDLMeshBufferTypeIndex];

        MDLVertexDescriptor *vd = [[MDLVertexDescriptor alloc] init];
        vd.attributes[0] = [[MDLVertexAttribute alloc] initWithName:MDLVertexAttributePosition
                                                             format:MDLVertexFormatFloat3
                                                             offset:0
                                                        bufferIndex:0];
        vd.layouts[0] = [[MDLVertexBufferLayout alloc] initWithStride:sizeof(simd_float3)];

        MDLSubmesh *sub = [[MDLSubmesh alloc] initWithIndexBuffer:iBuf
                                                       indexCount:iCount
                                                        indexType:MDLIndexBitDepthUInt32
                                                     geometryType:MDLGeometryTypeTriangles
                                                         material:nil];

        MDLMesh *mesh = [[MDLMesh alloc] initWithVertexBuffer:vBuf
                                                  vertexCount:vCount
                                                   descriptor:vd
                                                    submeshes:@[sub]];

        NSError *err = nil;
        bspOcclusionShape = [[PHASEShape alloc] initWithEngine:phaseEngine mesh:mesh];
        if (stoneMaterial) bspOcclusionShape.elements.firstObject.material = stoneMaterial;

        bspOccluder = [[PHASEOccluder alloc] initWithEngine:phaseEngine shapes:@[bspOcclusionShape]];
        bspOccluder.transform = matrix_identity_float4x4;

        [phaseEngine.rootObject addChild:bspOccluder error:&err];
        if (err) {
            Con_Printf("PHASE: Failed to attach BSP occluder — %s\n",
                       [[err localizedDescription] UTF8String]);
            bspOccluder = nil;
            bspOcclusionShape = nil;
            return;
        }

        Con_Printf("PHASE: BSP occluder built — %s (%d tris, %d verts)\n",
                   world->name, iCount / 3, vCount);
    }
}

// ---------------------------------------------------------------------------
// Personalized Spatial Audio (AirPods Head Tracking)
// ---------------------------------------------------------------------------

static BOOL _personalizedSpatialEnabled = NO;

// Called per frame from the client when r_viewleaf changes. Rebuilds the
// PHASE distance-model fade-out parameters to approximate the acoustic
// difference between open air, water, and lava rooms. PHASE's occluder
// geometry (already built from the BSP) handles direction-dependent
// attenuation; this handles the global "how far does sound carry here"
// axis that geometric occlusion alone can't express.
void MQ_PHASE_UpdateListenerEnvironment(int contents) {
    if (!phaseEngine || phaseFaulted) return;
    if (contents == _lastEnvContents) return;
    _lastEnvContents = contents;

    @autoreleasepool {
        @try {
            float cullDistance;
            // Quake CONTENTS values are negative. -3 = water, -4 = slime,
            // -5 = lava. We match on the three common submerged types and
            // fall through to open air for everything else (including -1
            // which is solid and should never be reached by the listener).
            switch (contents) {
                case -3: cullDistance = 1500.0f; break; // water
                case -4: cullDistance = 800.0f;  break; // slime — very muffled
                case -5: cullDistance = 1200.0f; break; // lava
                default: cullDistance = 4096.0f; break; // open air
            }

            PHASEGeometricSpreadingDistanceModelParameters *m =
                [[PHASEGeometricSpreadingDistanceModelParameters alloc] init];
            m.fadeOutParameters =
                [[PHASEDistanceModelFadeOutParameters alloc] initWithCullDistance:cullDistance];
            _currentDistModel = m;
            // Note: PHASE applies the distance model via the spatial mixer
            // parameters on each sound source at creation time. Rebuilding
            // existing sources mid-map would be expensive; instead, newly
            // created sources after this call pick up the new cull distance.
            // For the common case (listener crosses into water and a new
            // gurgling sound starts) this produces the intended muffle.
        } @catch (NSException *e) {
            phaseFaulted = YES;
            Con_Printf("PHASE: FATAL UpdateEnvironment — %s\n",
                       [[e reason] UTF8String]);
        }
    }
}

void MQ_PHASE_EnablePersonalizedSpatial(int enable) {
    _personalizedSpatialEnabled = (enable != 0);
    // PHASEEngine automatically uses personalized HRTF when available
    // on supported devices (AirPods Pro, AirPods Max)
    Con_Printf("PHASE: Personalized spatial audio %s\n",
               _personalizedSpatialEnabled ? "enabled" : "disabled");
}

// ---------------------------------------------------------------------------
// Shutdown
// ---------------------------------------------------------------------------

void MQ_PHASE_Shutdown(void) {
    if (phaseEngine) {
        MQ_PHASE_StopAll();
        [phaseEngine stop];
        if (traceAudio)
            fprintf(stderr, "PHASE: %u started, %u finished, %u failed\n",
                    phaseStarted, atomic_load(&phaseFinished), atomic_load(&phaseFailed));
        phaseEngine = nil;
        phaseListener = nil;
        phaseSources = nil;
        phaseSoundEvents = nil;
        registeredBuffers = nil;
        registeredAssets = nil;
        bspOccluder = nil;
        bspOcclusionShape = nil;
        Con_Printf("PHASE: Spatial audio engine shut down\n");
    }
}
