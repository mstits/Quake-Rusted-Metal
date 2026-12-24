"""Exercise macOS audio on demo1 using temporary settings and local game data."""
import os
from pathlib import Path
import re
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
APP = ROOT / "build/Quake.app/Contents/MacOS/Quake"


def check(label, spatial, level, override=None):
    with tempfile.TemporaryDirectory(prefix="mq-audio-") as folder:
        game = Path(folder) / "id1"
        game.mkdir()
        (game / "pak0.pak").symlink_to(ROOT / "id1/pak0.pak")
        (game / "config.cfg").write_text('volume "0.8"\n')
        (game / "autoexec.cfg").write_text("")
        (game / "metal_quake.cfg").write_text(
            f"audio_mode {spatial}\nspatial_audio {spatial}\nmaster_volume {level}\n"
        )
        # NSArgumentDomain takes priority over any saved launcher preferences.
        args = [str(APP), "-basedir", ".", "-nocdaudio", "-timedemoexit",
                "-mq_audioMode", str(spatial), "-mq_spatialAudio", str(spatial),
                "-mq_masterVolume", str(level), "+vid_fullscreen", "0"]
        if override is not None:
            args.extend(["+volume", str(override)])
        args.extend(["+volume", "+timedemo", "demo1"])
        result = subprocess.run(args, cwd=folder, env=dict(os.environ, MQ_AUDIO_TRACE="1"),
                                stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                                text=True, errors="replace", timeout=60)
        log = result.stdout
        volume = re.search(r'"volume" is "([\d.]+)"', log)
        core = re.search(r"CoreAudio: (\d+) frames consumed, (\d+) nonzero", log)
        phase = re.search(r"PHASE: (\d+) started, (\d+) finished, (\d+) failed", log)
        if result.returncode or not volume or not core or not phase or "969 frames" not in log:
            raise RuntimeError(f"{label} did not complete demo1\n{log[-1600:]}")
        expected = level if override is None else override
        frames, active = map(int, core.groups())
        started, finished, failed = map(int, phase.groups())
        print(label, volume.group(), core.group(), phase.group(), flush=True)
        if abs(float(volume[1]) - expected) > 0.0001 or frames == 0 or (active > 0) != (expected > 0):
            raise RuntimeError(f"{label} mixer level or activity mismatch")
        if failed or ((not spatial or expected == 0) and started) or (spatial and expected and not finished):
            raise RuntimeError(f"{label} spatial playback mismatch")


if __name__ == "__main__":
    if not APP.is_file() or not (ROOT / "id1/pak0.pak").is_file():
        raise SystemExit("Build Quake.app and provide id1/pak0.pak first.")
    check("Spatial", 1, 0.375)
    check("Muted", 1, 0)
    check("Core Audio with console override", 0, 0, 0.25)
