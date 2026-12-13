#!/usr/bin/env python3
"""Measure first painted /usr result on a private 1280x900 Xvfb desktop."""
import argparse
import csv
import os
from pathlib import Path
import random
import subprocess as sp
import sys
import tempfile
import time

from PIL import ImageGrab

# Pixel regions and thresholds for the tested releases / default layouts only.
# Capture each triggering frame so a changed theme/layout cannot go unnoticed.
REGIONS = {
    'k-dirsize-gui': ((9, 797, 95, 814), 200),       # green scan-complete text
    'filelight': ((365, 114, 651, 470), 18000),      # chart
    'baobab': ((560, 85, 875, 490), 30000),         # chart
    'qdirstat': ((30, 470, 940, 615), 30000),       # treemap
}


def measure(tool, output, ring):
    box, threshold = REGIONS[tool]
    start = time.monotonic()
    proc = sp.Popen([tool, '/usr'], stdout=sp.DEVNULL)
    try:
        last = start
        while proc.poll() is None and time.monotonic() - start < 20:
            frame = ImageGrab.grab(xdisplay=os.environ['DISPLAY'])
            now = time.monotonic()
            pixels = frame.crop(box).convert('HSV').getchannel(1).histogram()
            if sum(pixels[90:]) > threshold:
                if ring:
                    # Include the click and the transition from the default size tree.
                    sp.run(['xdotool', 'mousemove', '146', '60', 'mousedown', '1',
                            'sleep', '0.02', 'mouseup', '1'], check=True)
                    box, threshold = (115, 190, 570, 680), 40000
                    ring = False
                    last = now
                    continue
                path = Path('/proc') / str(proc.pid)
                ticks = (path / 'stat').read_text().rsplit(')', 1)[1].split()
                cpu = (int(ticks[11]) + int(ticks[12])) / os.sysconf('SC_CLK_TCK')
                status = (path / 'status').read_text().splitlines()
                peak = next(int(s.split()[1]) for s in status if s.startswith('VmHWM:'))
                frame.save(output)
                return (round((now-start)*1000, 2), round(cpu*1000), peak,
                        round((now-last)*1000, 2))
            last = now
            time.sleep(max(0, .030 - (time.monotonic() - now)))
        raise RuntimeError(f'{tool}: no verified result frame')
    finally:
        if proc.poll() is None:
            proc.terminate()
            try:
                proc.wait(timeout=3)
            except sp.TimeoutExpired:
                proc.kill()
                proc.wait()
        time.sleep(.25)


def run(output, count, ring):
    rng = random.Random(42)
    order = ['k-dirsize-gui'] if ring else list(REGIONS)
    with (output / 'times.csv').open('x') as stream:
        writer = csv.writer(stream, lineterminator='\n')
        writer.writerow(['round', 'tool', 'wall_ms', 'cpu_ms', 'peak_kib', 'frame_gap_ms'])
        for i in range(count + 1):
            rng.shuffle(order)
            for tool in order:
                name = 'k-dirsize-ring' if ring else tool
                if tool == 'k-dirsize-gui':
                    # Only the temporary directory created below is passed as the root.
                    config = Path(os.environ["XDG_CONFIG_HOME"]) / 'k-dirsize/settings.conf'
                    config.write_text('update_check=false\nresult_layout=tree\nexpert_start=true\nstart_view=folders\nlang=en\n')
                values = measure(tool, output / f'{name}-{i}.png', ring)
                writer.writerow([i, name, *values])
                stream.flush()


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('frames', type=Path)
    parser.add_argument('--runs', type=int, default=5)
    parser.add_argument('--ring', action='store_true', help='DirectorySize + Disk analysis click only')
    args = parser.parse_args()
    args.frames.mkdir(mode=0o700)
    with tempfile.TemporaryDirectory() as home:
        env = dict(os.environ, MESA_SHADER_CACHE_DISABLE='true', HOME=home, XDG_CONFIG_HOME=home+'/config',
                   XDG_DATA_HOME=home+'/data', XDG_CACHE_HOME=home+'/cache',
                   XDG_RUNTIME_DIR=home, LC_ALL='C.UTF-8', GSETTINGS_BACKEND='memory',
                   XDG_SESSION_TYPE='x11', QT_QPA_PLATFORM='xcb', GDK_BACKEND='x11')
        for key in ['WAYLAND_DISPLAY', 'DBUS_SESSION_BUS_ADDRESS', 'DISPLAY']:
            env.pop(key, None)
        (Path(home) / 'config/k-dirsize').mkdir(parents=True)
        # Run the driver only inside a dedicated X server and D-Bus session.
        driver = ("import runpy,sys,pathlib; runpy.run_path(sys.argv[1])['run']("
                  "pathlib.Path(sys.argv[2]), int(sys.argv[3]), sys.argv[4]=='True')")
        sp.run(['xvfb-run', '-a', '-s', '-screen 0 1280x900x24',
                'dbus-run-session', '--', sys.executable, '-c', driver, __file__,
                args.frames, str(args.runs), str(args.ring)], env=env, check=True)
