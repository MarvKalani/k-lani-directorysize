#!/usr/bin/env python3
"""Exercise the real GUI with 2,536 photo groups on a private Linux X server.

Run from the checkout with Python, Pillow, xdotool, xvfb-run, dbus-run-session
and tesseract. No confirmation button is clicked. No existing pictures are used.
"""
import ctypes
import os
from pathlib import Path
import struct
import subprocess as sp
import sys
import tempfile
import time

from PIL import ImageGrab

ROOT = Path(__file__).resolve().parents[2]


def test(root):
    data = root / "Photos"
    logo = (ROOT / "packaging/msix/Assets/Square44x44Logo.scale-100.png").read_bytes()
    folders = [data / "Archive", data / "Import"]
    for folder in folders:
        folder.mkdir(parents=True)
        for i in range(2536):
            (folder / f"IMG_{i:04d}.png").write_bytes(logo + i.to_bytes(4, "little"))
    conf = root / "k-dirsize/settings.conf"
    conf.parent.mkdir()
    conf.write_text("lang=de\nupdate_check=false\nresult_layout=tree\nexpert_start=true\n")
    proc = sp.Popen([ROOT / 'target/release/k-dirsize-gui', data])

    def x(*args):
        sp.run(["xdotool", *map(str, args)], check=True)

    def click(x0, y):
        x("mousemove", x0, y, "sleep", .04, "click", 1)
        time.sleep(.10)

    def verify():
        time.sleep(.3)
        frame = ImageGrab.grab(xdisplay=os.environ["DISPLAY"])
        frame.save(root / 'frame.png')
        text = sp.check_output(['tesseract', root / 'frame.png', 'stdout'], stderr=sp.DEVNULL, text=True)
        if '2536' not in text.replace('.', '').replace(',', ''):
            raise RuntimeError(text[:500])

    def rss():
        lines = (Path('/proc') / str(proc.pid) / 'status').read_text().splitlines()
        return int(next(l for l in lines if l.startswith('VmRSS:')).split()[1])

    try:
        time.sleep(1)
        win = sp.check_output(['xdotool', 'search', '--onlyvisible', '--pid', str(proc.pid)], text=True)
        x('windowfocus', win.splitlines()[0])
        click(758, 59)
        time.sleep(1)
        verify()
        # Count image opens during scrolling, after the duplicate scan.
        libc = ctypes.CDLL(None)
        fd = libc.inotify_init1(os.O_NONBLOCK | os.O_CLOEXEC)
        for folder in folders:
            if libc.inotify_add_watch(fd, os.fsencode(folder), 32) < 0:
                raise RuntimeError("inotify unavailable")
        samples = [rss()]
        for _ in range(4):
            click(340, 186)
            click(340, 186)
            for y in (246, 297, 183):
                click(52, y)
            x("mousemove", 620, 512, "click", "--repeat", 20, "--delay", 18, 5)
            x("click", "--repeat", 20, "--delay", 18, 4)
            click(145, 123)
            click(55, 187)
            x("type", 'IMG_20')
            x("key", "ctrl+a", "BackSpace", "Escape")
            for _ in range(10):
                x("key", "Right")
            click(45, 122)
            time.sleep(.3)
            samples.append(rss())
        verify()
        opens = 0
        while True:
            try:
                events = os.read(fd, 65536)
            except BlockingIOError:
                break
            pos = 0
            while pos < len(events):
                _, mask, _, size = struct.unpack_from('iIII', events, pos)
                pos += 16 + size
                if mask & 0x4000:
                    raise RuntimeError('inotify overflow')
                opens += int(bool(mask & 32))
        os.close(fd)
        assert len(list(data.rglob('*.png'))) == 5072 and opens > 0
        print("2536 groups, 5072 files intact, image open events:", opens, "RSS KiB:", samples)
    finally:
        proc.terminate()
        proc.wait(timeout=10)


if __name__ == '__main__':
    with tempfile.TemporaryDirectory() as name:
        env = dict(os.environ, HOME=name, XDG_CONFIG_HOME=name, XDG_DATA_HOME=name,
                   XDG_CACHE_HOME=name, XDG_RUNTIME_DIR=name, LANG="de_DE.UTF-8",
                   XDG_SESSION_TYPE="x11", MESA_SHADER_CACHE_DISABLE="true")
        for key in ["DISPLAY", "WAYLAND_DISPLAY", "DBUS_SESSION_BUS_ADDRESS"]:
            env.pop(key, None)
        sp.run(['xvfb-run', '-a', '-s', '-screen 0 1280x900x24', 'dbus-run-session', '--',
                sys.executable, '-c', "from pathlib import Path; import runpy,sys; runpy.run_path(sys.argv[1])['test'](Path(sys.argv[2]))",
                __file__, name], env=env, check=True)
