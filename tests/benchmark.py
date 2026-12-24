"""Measure completed Metal frames on demo1 without modifying game settings."""
import argparse
from pathlib import Path
import re
import statistics
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
# RT quality, MetalFX mode, internal scale, SVGF mode
PROFILES = {
    "low": (1, 0, 1, 0),
    "medium": (2, 0, 2, 0),
    "ultra": (4, 2, 3, 2),
    "high-res": (4, 2, 3.949, 0),
}


def measure(binary, profile, offscreen):
    quality, fx, scale, svgf = PROFILES[profile]
    with tempfile.TemporaryDirectory(prefix="mq-bench-") as folder:
        game = Path(folder) / "id1"
        game.mkdir()
        (game / "pak0.pak").symlink_to((ROOT / "id1/pak0.pak").resolve(strict=True))
        (game / "config.cfg").write_text("")
        (game / "metal_quake.cfg").write_text(
            f"rt_enabled 1\nrt_quality {quality}\nmetalfx_mode {fx}\nmetalfx_scale {scale}\n"
            "neural_denoise 1\nssao_enabled 1\nedr_enabled 1\naudio_mode 0\n"
            "spatial_audio 0\nmaster_volume 0.522\n"
        )
        (game / "autoexec.cfg").write_text(
            f"vid_rtx 1\nr_svgf {svgf}\nr_rt_split_blas 1\nr_restir 0\n"
            "host_maxfps 0\nvid_vsync 0\nvid_fullscreen 0\nvolume 0.522\n"
        )
        args = [str(binary.resolve()), "-mqbench", "-nocdaudio"]
        if offscreen:
            args.append("-offscreen")
        result = subprocess.run(args, cwd=folder, stdout=subprocess.PIPE,
                                stderr=subprocess.STDOUT, text=True,
                                errors="replace", timeout=45)
    log = result.stdout
    for line in log.splitlines():
        if line.startswith(("Target:", "MetalFX: internal", "Pacing:", "Metal:", "Benchmark demo1:")):
            print(line, flush=True)
    average = re.search(r"Benchmark demo1: ([\d.]+) fps, RT 1, "
                        rf"quality {quality}, MetalFX {fx}, SVGF {svgf},", log)
    peak = re.search(r"Pacing: peak (\d+) fps over 1s", log)
    if (result.returncode or not average or not peak or
            not re.search(r"Metal: [1-9]\d* frames completed, [1-9]\d* RT passes, 0 GPU errors", log)):
        raise RuntimeError(f"Benchmark failed or settings differed\n{log[-1200:]}")
    return float(average[1]), int(peak[1])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("profile", choices=PROFILES)
    parser.add_argument("--offscreen", action="store_true")
    parser.add_argument("--runs", type=int, default=3)
    parser.add_argument("--binary", type=Path, default=ROOT / "build/Quake.app/Contents/MacOS/Quake")
    options = parser.parse_args()
    if options.runs < 1:
        parser.error("--runs must be positive")
    results = [measure(options.binary, options.profile, options.offscreen)
               for _ in range(options.runs)]
    averages, peaks = zip(*results)
    print(f"{options.profile} ({options.runs} runs)  median {statistics.median(averages):.1f} fps"
          f"  best second {max(peaks)} fps")
