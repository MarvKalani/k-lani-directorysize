#!/usr/bin/env python3
"""Compare Linux disk usage tools. CSV to stdout, diagnostics to stderr."""
import argparse
import csv
import json
import os
from pathlib import Path
import random
import re
import shutil
import subprocess as sp
import sys
import tempfile
import time


def commands():
    du = ['-sx', '-B1']
    scan = ['k-dirsize', 'scan', '--depth', '0', '--ext-top', '0']
    result = {
        'k-dirsize': scan,
        'k-dirsize-11': scan + ['--threads', '11'],
        'gdu': ['gdu', '-npcxs', '--no-prefix'],
        'dust': ['dust', '-d', '0', '-b', '-c', '-P', '-x', '-o', 'b'],
        'ncdu-export': ['ncdu', '--ignore-config', '-0', '-x', '-o', '/dev/null'],
    }
    for exe in ['du', 'gnudu']:
        if shutil.which(exe):
            version = sp.check_output([exe, '--version'], text=True).splitlines()[0]
            print(version, file=sys.stderr)
            result['GNU-du' if 'GNU coreutils' in version else 'system-du'] = [exe, *du]
    return result


def ncdu_total(path):
    # JSON export omits zeros. ncdu records the inode of multiply-linked files.
    data = sp.check_output(['ncdu', '--ignore-config', '-0', '-x', '-o', '-', path])
    todo = [json.loads(data)[3]]
    seen = set()
    total = 0
    while todo:
        entry = todo.pop()
        if isinstance(entry, list):
            todo.extend(entry[1:])
            entry = entry[0]
        if 'read_error' in entry or 'excluded' in entry:
            raise ValueError('incomplete ncdu scan')
        if 'ino' in entry:
            if entry['ino'] in seen:
                continue
            seen.add(entry['ino'])
        total += entry.get('dsize', 0)
    return total


def measure(cmd):
    # All measured stdout fits in a small file. ncdu exports to /dev/null.
    # A small time(1) parent avoids inheriting Python's peak RSS from JSON parsing.
    with tempfile.TemporaryFile() as out, tempfile.NamedTemporaryFile() as rss:
        cmd = ['time', '-f', '%M', '-o', rss.name, *cmd]
        start = time.monotonic_ns()
        with sp.Popen(cmd, stdout=out) as proc:
            _, status, usage = os.wait4(proc.pid, 0)
            elapsed = time.monotonic_ns() - start
            proc.returncode = os.waitstatus_to_exitcode(status)
            if proc.returncode:
                raise sp.CalledProcessError(proc.returncode, cmd)
        out.seek(0)
        peak = int(rss.read())
        text = out.read().decode(errors='replace')
    cpu = usage.ru_utime + usage.ru_stime
    return round(elapsed / 1e6, 2), round(cpu * 1000, 2), peak, text


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('path', nargs='?', default='/usr', type=Path)
    parser.add_argument('--runs', type=int, default=9)
    args = parser.parse_args()
    path = args.path.resolve(strict=True)
    if not path.is_dir() or args.runs < 1:
        parser.error('expected a directory and positive --runs')
    cmds = commands()
    reference = cmds['GNU-du'] + [path]
    expected = int(sp.check_output(reference).split()[0])
    with tempfile.TemporaryDirectory() as tmp:
        os.environ.update(HOME=tmp, XDG_CONFIG_HOME=tmp, LC_ALL='C.UTF-8')
        snapshot = Path(tmp) / 'root.json'
        sp.run(['k-dirsize', 'snapshot', path, '--output', snapshot],
               stdout=sp.DEVNULL, check=True)
        data = json.loads(snapshot.read_bytes())
        root = data['directories']['.']
        exported = ncdu_total(path)
        print('DirectorySize', root, 'ncdu', exported, 'GNU du', expected, file=sys.stderr)
        if data['errors'] or root['allocated'] != expected or exported != expected:
            raise ValueError('preflight size mismatch or read errors')
        csv_out = csv.writer(sys.stdout, lineterminator='\n')
        csv_out.writerow(['round', 'tool', 'wall_ms', 'cpu_ms', 'peak_kib', 'allocated_B'])
        rng = random.Random(42)
        order = list(cmds)
        for i in range(args.runs + 1):
            rng.shuffle(order)
            for name in order:
                wall, cpu, peak, text = measure([*cmds[name], path])
                if name.startswith('k-dirsize'):
                    if not re.search(r'(Errors|Fehler): 0\b', text) or f" {root['files']} " not in text:
                        raise ValueError(text)
                    size = ''  # rounded CLI result, exact bytes checked separately
                elif name == 'ncdu-export':
                    size = ''
                else:
                    size = int(re.match(r'\s*(\d+)', text)[1])
                csv_out.writerow([i, name, wall, cpu, peak, size])
                sys.stdout.flush()
        if int(sp.check_output(reference).split()[0]) != expected:
            raise ValueError('reference changed during benchmark')


if __name__ == '__main__':
    main()
