# Quake Rusted Metal

Maintained by [mstits](https://github.com/mstits) · [Changelog](CHANGELOG.md) · [Project status](PROGRESS.md)

Quake Rusted Metal runs Quake on Apple Silicon with a Rust game engine and
a native Metal renderer. It grew out of [Metal-Quake](https://github.com/mstits/Metal-Quake).
The two projects share a starting point. Their renderers and game code have
since changed independently.

[Build](#build) · [Play](#play) · [Performance](#performance) · [Architecture](TECHNICAL.md) · [Tests](tests/README.md)

## Build

Use an Apple Silicon Mac with macOS 14 or later, full Xcode with its Metal
toolchain, and Rust with Cargo. The build targets the local CPU. Use your own
Quake game data for play and runtime tests. The repository does not include
`pak0.pak`.

```sh
git clone https://github.com/mstits/Quake-Rusted-Metal.git
cd Quake-Rusted-Metal
STRICT_BUILD=1 ./build.sh
mkdir -p id1
```

Copy your `pak0.pak` into `id1/`. If you own the registered game, place
`pak1.pak` beside it. Keep the filenames lowercase. Run the following
commands from the checkout root so game data, settings and caches resolve
consistently.

## Play

```sh
./build/Quake.app/Contents/MacOS/Quake -basedir . +map start
```

Omit `+map start` for normal startup. Use `+map e1m1` to enter the first
level directly. Press **Esc** for the game menu. **Tab** toggles the SwiftUI
overlay in builds with the launcher. Use the console key above Tab to enter
commands without the leading `+`.

| Goal | Console command |
| --- | --- |
| Show the live frame rate | `showfps 1` |
| Inspect hardware and current settings | `mq_info` |
| Remove the host cap and disable VSync | `host_maxfps 0` and `vid_vsync 0` |
| Set sound effects to 70% | `volume 0.7` |
| Load a known map | `map e1m1` |
| Play a recorded demo | `playdemo demo1` |

### Controls

Mouse and keyboard bindings follow the game configuration. The controller
bridge maps buttons to key events, so rebinding those keys changes the
actions. See [controller input](src/macos/in_gamecontroller.mm).

| Input | Engine input |
| --- | --- |
| Left and right sticks | Movement and view |
| D-pad | Arrow keys |
| Right trigger | Ctrl |
| Left trigger or A | Space |
| Y or right shoulder | Slash |
| Left shoulder | Period |
| B, X, Menu | C, Enter, Escape respectively |

Haptics, gyro input and adaptive trigger effects depend on the controller
and system support. A controller is optional.

<details>
<summary>Gameplay video</summary>

https://github.com/user-attachments/assets/02becaa7-26ac-405a-abb8-07c354343af2

</details>

## How a frame reaches the screen

```mermaid
flowchart TB
    I["macOS events and controllers"] --> H["Rust host and command queue"]
    H --> S["Local server and QuakeC"]
    S --> C["Client state"]
    D["Demo or network messages"] --> C
    C --> R["Visible world, lights and entities"]
    C --> U["Indexed HUD, menus and console"]
    C --> A["Rust mixer and optional PHASE"]
    R --> T["Metal ray tracing and filtering"]
    T --> B["Particles, sprites and optional temporal scaling"]
    B --> P["Composite and post-process"]
    U --> P
    P --> W["Window or benchmark texture"]
```

The world uses Metal ray tracing. The Rust screen code draws the HUD and
menus into an indexed image. The compositor combines both, letting the
world render at a different resolution from the interface. Disabling RT
does not restore a software world renderer.

Mesh shaders and Core ML texture enlargement are disabled for stability.
The experimental interpolator does not present extra frames. See the
[feature status](PROGRESS.md#options-and-limits) before comparing modes.

The default client has no host FPS cap. The display, GPU workload and
saved settings can still limit FPS. Start with the defaults, then change
one setting at a time. The [configuration guide](TECHNICAL.md#settings-and-startup)
explains which settings take effect after a restart.

## Troubleshooting

| Symptom | First check |
| --- | --- |
| Build cannot find `metal` | Select full Xcode and run `xcrun -f metal`. Install the Metal toolchain with `xcodebuild -downloadComponent MetalToolchain` if needed. |
| Missing `gfx.wad` | Check the working directory and `id1/pak0.pak`. |
| Loading plaque stays visible | Launch with `+map e1m1` and inspect the console for a failed map, demo or save. Run the [loading test](tests/README.md#loading-and-screenshots) to capture the transition. |
| Silent game | Check the output device, `volume`, launcher settings and `id1/autoexec.cfg`. Run `python3 tests/verify_audio.py` for mixer and PHASE diagnostics. |
| Slow or uneven frames | Check the printed internal RT resolution, `host_maxfps` and `vid_vsync`. Compare windowed and offscreen results before changing quality. |

## Performance

```sh
python3 tests/benchmark.py high-res
python3 tests/benchmark.py ultra --offscreen
python3 tests/benchmark.py low --offscreen
```

Apple M4 Max results in FPS, using the same game pack, Core Audio, a
2560×1920 output target and uncapped rendering. The comparison uses
[Metal-Quake c9af3c5](https://github.com/mstits/Metal-Quake/commit/c9af3c5)
and the [Rust build at 33da1b0](https://github.com/mstits/Quake-Rusted-Metal/commit/33da1b0). The resolutions below are the internal ray-tracing sizes.

| Mode | Metal-Quake median | Rust median | Metal-Quake peak | Rust peak |
| --- | ---: | ---: | ---: | ---: |
| Windowed, 1264×948, temporal MetalFX | 117.1 | 113.9 | 127 | 123 |
| Offscreen, 960×720, temporal MetalFX and SVGF 2 | 393.7 | 468.3 | 454 | 510 |
| Offscreen, 320×240, MetalFX off | 1,076.6 | 1,154.5 | 1,340 | 1,287 |

The [18 individual runs](docs/benchmarks/m4-max-33da1b0.csv) include GPU frame intervals and error counts.
The windowed results overlapped across trials. Rust had a larger advantage
in the 960×720 offscreen test. These builds also differ in their rendering
code, so the measurements cannot isolate the effect of the language port.

Each profile runs `demo1` three times. After sign-on and a one-second
warm-up, the benchmark counts completed Metal frames for eight seconds.
The peak is the highest count in a rolling one-second window. Offscreen
runs draw into private textures and skip presentation. Windowed results
include drawable waits and can vary with macOS display pacing.

For gameplay, enable `showfps 1`. Check `host_maxfps` and `vid_vsync` if
a saved configuration limits the frame rate. Both default to zero on
the client. Use `r_gpuprofile 1` for CPU and GPU timings. See the
[benchmark guide](tests/README.md#metal-frame-rates) for the settings
and the difference between real-time playback and `timedemo`.

---

## Development

```sh
(cd rust && cargo test --workspace --release)
(cd rust && cargo test -p quakecore --features engine --lib)
./tests/run.sh
```

Use the [runtime test guide](tests/README.md) for audio, loading, simulation
and Metal measurements. The [integration record](STAGE_TEST_PLAN.md)
lists the merged branches and the results for the tested build.

| Source | Responsibility |
| --- | --- |
| [rust/quakecore/src](rust/quakecore/src) | Server, physics, QuakeC, networking, client, rendering front end and mixer |
| [src/macos](src/macos) | Metal, AppKit, SwiftUI, controller, network and audio backends |
| [src/core](src/core) | Shared headers, reference C and the two compiled core shims |
| [rust/difftest](rust/difftest) | Rust and C comparisons over the same inputs |
| [rust/bench](rust/bench) | Simulation benchmarks |
| [build.sh](build.sh) | App build, bundle and signing |

See [technical architecture](TECHNICAL.md) for the frame pipeline, ownership
boundaries and console variables. [Project status](PROGRESS.md) links to
the migration decisions, audit and behavior changes.

## License

**GPLv2** — Fork of the Quake source code originally released by id Software.

*Quake is a registered trademark of id Software / ZeniMax Media / Microsoft.*
