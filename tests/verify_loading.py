"""Check that the renderer resumes after successful and aborted map loads."""
import os
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
APP = ROOT / "build/Quake.app/Contents/MacOS/Quake"


def check(name, commands, markers, frames):
    with tempfile.TemporaryDirectory(prefix="mq-loading-") as folder:
        game = Path(folder) / "id1"
        game.mkdir()
        (game / "pak0.pak").symlink_to((ROOT / "id1/pak0.pak").resolve(strict=True))
        # The classic +exec parser treats a hyphen as the next launch flag.
        (game / "loadingtest.cfg").write_text(
            "developer 1\nshowfps 1\nmap start\n" + commands + "timedemo demo1\n"
        )
        output = Path(tempfile.mkdtemp(prefix=name + "-", dir=ROOT / "build"))
        print(f"{name} screenshots in {output}", flush=True)
        result = subprocess.run(
            [str(APP), "-basedir", ".", "-nocdaudio", "-timedemoexit", "+exec", "loadingtest.cfg"],
            cwd=folder, env=dict(os.environ, MQ_CAPTURE_DIR=str(output)),
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
            errors="replace", timeout=120,
        )
        log = result.stdout
        (output / "engine.log").write_text(log)
        result.check_returncode()
        pos = 0
        for marker in ["SpawnServer: start", "CL_SignonReply: 4", *markers,
                       "Playing demo from demo1.dem", "CL_SignonReply: 4", " fps"]:
            found = log.find(marker, pos)
            if found < 0:
                raise RuntimeError(f"{name} missing log entry {marker}")
            pos = found + len(marker)
        # A suppressed screen never reaches the Metal capture hook. Require a
        # regular frame after each plaque, before the next scripted operation.
        for frame in frames:
            path = output / (frame + ".png")
            if not path.is_file() or not path.stat().st_size:
                raise RuntimeError(f"Missing capture {path}")
        print(f"{name} passed", flush=True)


if __name__ == "__main__":
    check("transitions",
          "wait\n" * 510 + "changelevel e1m1\n" + "wait\n" * 520 +
          "changelevel e1m2\n" + "wait\n" * 480,
          ["SpawnServer: e1m1", "CL_SignonReply: 4", "SpawnServer: e1m2", "CL_SignonReply: 4"],
          ["00000510-loading", "00000960", "00001030-loading", "00001440"])
    check("recovery",
          "wait\n" * 260 + "reconnect\nplaydemo intentionally_missing\n" +
          "wait\n" * 260 + "map e1m1\n" + "wait\n" * 260,
          ["intentionally_missing.dem", "ERROR: couldn't open.", "SpawnServer: e1m1", "CL_SignonReply: 4"],
          ["00000260-loading", "00000480", "00000720"])
