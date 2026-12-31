"""The one way to start a Blender window for a probe: a private Xvfb and software Vulkan, with no GPU (WOR-4565).

    aqua-slot run blender -- python3 blender_addon/tests/window_probe.py [--screen 1600x1200] [--timeout 540] -- \\
        --factory-startup --enable-event-simulate --python <probe> -- <arguments of the probe>

What comes after the first ``--`` goes to Blender (``BLENDER_BIN``, else the one on PATH). The exit code is Blender's, 124 after a timeout.

A window in Xvfb draws on the real GPU, the one of the user's desktop: two such probes at once ended the desktop (WOR-4563).
Here Blender runs in ``bwrap`` with a ``/dev`` that holds no graphics card, so Vulkan, OpenGL, CUDA and OptiX cannot reach one,
whatever a probe or a saved view asks for. Mesa's llvmpipe draws on the CPU: times are not those of a GPU,
and the floor grid and axis lines of a slanted 3D view come out as blocks (hide them: ``overlay.show_floor``, ``show_axis_x``, ``show_axis_y``).
A Cycles render also runs on the CPU. When Blender ends, or on a timeout, everything that it started ends too.

``require_no_gpu()``, called by each window probe inside Blender, stops a run that was not started this way. No bpy.
"""

from __future__ import annotations

import argparse
from contextlib import contextmanager
import glob
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile

TIMED_OUT = 124
SOFTWARE_GL = {"LIBGL_ALWAYS_SOFTWARE": "1", "__EGL_VENDOR_LIBRARY_FILENAMES": "/usr/share/glvnd/egl_vendor.d/50_mesa.json"}
SOFTWARE_VULKAN = "/usr/share/vulkan/icd.d/lvp_icd.json"
# ``--unshare-pid`` and ``--die-with-parent``: the end of bwrap or of this launcher ends every process in the box.
BOX = ["bwrap", "--bind", "/", "/", "--dev", "/dev", "--unshare-pid", "--proc", "/proc", "--die-with-parent", "--"]


def gpu_devices() -> list[str]:
    """The graphics card devices that this process can see."""
    return sorted(glob.glob("/dev/nvidia*") + glob.glob("/dev/dri/*") + glob.glob("/dev/kfd"))


def require_no_gpu() -> None:
    """Stop a window probe that can reach a graphics card."""
    if gpu_devices():
        raise SystemExit("This probe opens a window, and that would draw on the GPU of the user's desktop. "
                         "Start it with blender_addon/tests/window_probe.py (WOR-4565).")


def blender_program() -> str:
    program = os.environ.get("BLENDER_BIN") or shutil.which("blender") or "/snap/bin/blender"
    # The snap command is setuid, which does not work in the box: take the program in the snap.
    return "/snap/blender/current/blender" if Path(program).parent == Path("/snap/bin") else program


@contextmanager
def private_display(screen: str):
    """The environment of a client of a new Xvfb. The server picks a free number itself."""
    import pwd  # Unix only, as this launcher is; Windows imports this file for ``require_no_gpu``

    # ``~`` can be the folder of an agent run, so ask for the home of the account.
    extracted = Path(pwd.getpwuid(os.getuid()).pw_dir) / ".cache/xvfb/root/usr"
    env = dict(os.environ, **SOFTWARE_GL)
    program = shutil.which("Xvfb")
    if program is None:
        program = str(extracted / "bin/Xvfb")
        env["LD_LIBRARY_PATH"] = str(extracted / "lib/x86_64-linux-gnu")
    read, write = os.pipe()
    server = subprocess.Popen([program, "-displayfd", str(write), "-screen", "0", f"{screen}x24", "-nolisten", "tcp",
                               "-xkbdir", "/usr/share/X11/xkb"], env=env, pass_fds=(write,), stderr=subprocess.DEVNULL)
    os.close(write)
    try:
        with os.fdopen(read) as pipe:
            number = pipe.readline().strip()  # empty when the server ended
        if not number:
            raise RuntimeError(f"Xvfb did not start: {program}")
        # An empty WAYLAND_DISPLAY and XDG_RUNTIME_DIR, or Blender takes the user's Wayland desktop.
        yield dict(os.environ, **SOFTWARE_GL, VK_DRIVER_FILES=SOFTWARE_VULKAN,
                   DISPLAY=f":{number}", WAYLAND_DISPLAY="", XDG_RUNTIME_DIR="")
    finally:
        server.terminate()
        server.wait()


def run(blender_args: list[str], screen: str = "1600x1200", timeout: float = 540) -> int:
    with private_display(screen) as env, tempfile.TemporaryDirectory(prefix="window_probe_") as config:
        env.setdefault("BLENDER_USER_CONFIG", config)
        try:
            return subprocess.run([*BOX, blender_program(), *blender_args], env=env, timeout=timeout).returncode
        except subprocess.TimeoutExpired:
            print(f"window_probe: stopped after {timeout:g} s", file=sys.stderr)
            return TIMED_OUT


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--screen", default="1600x1200", help="width x height")
    parser.add_argument("--timeout", type=float, default=540, help="seconds")
    own, blender_args = sys.argv[1:], []
    if "--" in own:
        cut = own.index("--")
        own, blender_args = own[:cut], own[cut + 1:]
    args = parser.parse_args(own)
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(143))  # so that Xvfb ends too
    return run(blender_args, args.screen, args.timeout)


if __name__ == "__main__":
    sys.exit(main())
