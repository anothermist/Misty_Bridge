"""Check a trusted Linux build without a display, device access or a real profile."""
import argparse
import fcntl
import json
from pathlib import Path
import subprocess
import tempfile


def check(binary, runner=()):
    binary = binary.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="Misty Bridge ") as temp:
        home = Path(temp)
        env = dict(HOME=temp, XDG_CONFIG_HOME=str(home / "config"),
                   XDG_DATA_HOME=str(home / "data"), XDG_CACHE_HOME=str(home / "cache"),
                   PATH="/usr/bin:/bin", LANG="C.UTF-8")
        profile = home / "config/Misty/Bridge"
        profile.mkdir(parents=True)
        settings = profile / "settings.json"
        settings.write_text(json.dumps(dict(autostart=False, connect_enabled=False,
                                            startup_delay=0, enable_sounds=False)))
        autostart = home / "config/autostart/misty-bridge.desktop"
        autostart.parent.mkdir()
        autostart.write_text("disabled entry")
        request = profile / ".show-request"

        def launch(*args):
            return subprocess.run([*runner, binary, *args], check=True, cwd=home, env=env,
                                  timeout=20, text=True, stderr=subprocess.PIPE)

        # Disabled autostart exits after synchronizing the launcher, before Slint starts.
        launch("--autostart")
        launcher = home / "data/applications/net.mistyhome.Bridge.desktop"
        lines = launcher.read_text().splitlines()
        if autostart.exists() or not any(line.startswith('Exec="') and line.endswith('" --show')
                                         for line in lines):
            raise RuntimeError("Unexpected launcher or autostart behavior")
        icon = next(line.removeprefix("Icon=") for line in lines if line.startswith("Icon="))
        if not Path(icon).is_file() or not Path(icon).is_relative_to(home):
            raise RuntimeError("Missing launcher icon")
        saved = settings.read_bytes()
        if json.loads(saved)["connect_enabled"] is not False:
            raise RuntimeError("Connection setting did not survive startup")

        # Emulate a running instance. Only --show should notify it.
        with (profile / ".instance.lock").open("r+b") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            for args in ((), ("--autostart",), ("--show",)):
                result = launch(*args)
                if "already running" not in result.stderr:
                    raise RuntimeError(f"Instance lock ignored for {args}")
                if request.exists() != (args == ("--show",)):
                    raise RuntimeError(f"Unexpected activation request for {args}")
            if request.read_bytes() != b"1" or saved != settings.read_bytes():
                raise RuntimeError("Duplicate instance changed settings or lost activation")
    print("Launcher, disabled autostart and duplicate instance checks passed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    check(parser.parse_args().binary)
