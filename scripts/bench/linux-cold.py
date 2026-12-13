#!/usr/bin/env python3
"""Pair guest-cold and warm scans of a synthetic ext4 image in a disposable KVM."""
import argparse
import csv
from pathlib import Path
import random
import re
import shlex
import shutil
import subprocess as sp
import sys
import tempfile

from linux import commands


def initramfs(tmp, cmds, delay_module, compare):
    root = tmp / 'initrd'
    for d in ['bin', 'dev', 'proc', 'sys', 'mnt', 'tmp', 'root']:
        (root / d).mkdir(parents=True)
    tools = {'busybox', 'time'} | {cmd[0] for cmd in cmds.values()}
    if delay_module:
        tools.add('dmsetup')
        shutil.copy(delay_module, root / 'dm-delay.ko')
    for name in sorted(tools):
        exe = shutil.which(name)
        if not exe:
            raise FileNotFoundError(name)
        shutil.copy(exe, root / 'bin' / name)
        deps = sp.run(['ldd', exe], capture_output=True, text=True)
        for lib in re.findall(r'(/[^\s]+) \(', deps.stdout):
            dest = root / lib[1:]
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy(lib, dest)

    init = root / 'init'
    with init.open('w') as f:
        print("""#!/bin/busybox sh
set -e
export PATH=/bin HOME=/root LC_ALL=C
trap 'busybox poweroff -f' EXIT
busybox mount -t devtmpfs devtmpfs /dev
busybox mount -t proc proc /proc
busybox mount -t sysfs sysfs /sys
busybox mkdir -p /tmp
""", file=f)
        device = '/dev/vda'
        if delay_module:
            # Operate only on the synthetic 1 GiB disk in the disposable guest.
            print('busybox insmod /dm-delay.ko', file=f)
            print('dmsetup create delayed --readonly --noudevsync --table "0 2097152 delay /dev/vda 0 1"', file=f)
            device = '/dev/dm-0'
        rng = random.Random(42)
        order = list(cmds)
        for i in range(6):
            rng.shuffle(order)
            for name in order:
                print(f'busybox mount -t ext4 -o ro,noload {device} /mnt', file=f)
                for cache in ['cold', 'warm']:
                    fmt = f'RESULT,{i},{name},{cache},%e,%U,%S,%M'
                    cmd = shlex.join([*cmds[name], '/mnt/tree'])
                    dest = '/tmp/out' if compare else '/dev/null'
                    print(f"/bin/time -f '{fmt}' {cmd} >{dest}", file=f)
                    if compare:
                        print('busybox head -n 5 /tmp/out', file=f)
                print('busybox umount /mnt', file=f)
    init.chmod(0o755)
    with (tmp / 'init.cpio').open('wb') as out:
        names = '\n'.join(str(p.relative_to(root)) for p in root.rglob('*')) + '\n'
        sp.run(['cpio', '-o', '-H', 'newc'], cwd=root, input=names.encode(),
               stdout=out, check=True)


def run(kernel, tmp, compare, delay_module):
    if compare:
        flags = ['scan', '--depth', '0', '--ext-top', '0']
        cmds = {'before': ['before', *flags], 'after': ['after', *flags],
                'fixed11': ['after', *flags, '--threads', '11']}
    else:
        cmds = commands()
    initramfs(tmp, cmds, delay_module, compare)
    for i in range(4096):
        d = tmp / 'data/tree' / str(i)
        d.mkdir(parents=True)
        for j in range(32):
            (d / str(j)).write_bytes(b'x')
    disk = tmp / 'test.img'
    sp.run(['mke2fs', '-q', '-t', 'ext4', '-b', '4096', '-N', '150000', '-d',
            tmp / 'data', disk, '1G'], check=True, stdout=sys.stderr)
    output = sp.check_output([
        'qemu-system-x86_64', '-enable-kvm', '-cpu', 'host', '-smp', '12',
        '-m', '2048', '-nodefaults', '-display', 'none', '-serial', 'stdio',
        '-no-reboot', '-kernel', kernel, '-initrd', tmp / 'init.cpio',
        '-append', 'console=ttyS0 quiet panic=1', '-drive',
        f'file={disk},format=raw,if=virtio,readonly=on'], timeout=180, text=True)
    rows = [line.split(',')[1:] for line in output.splitlines() if line.startswith('RESULT,')]
    if len(rows) != len(cmds) * 12:
        raise RuntimeError(output[-1500:])
    writer = csv.writer(sys.stdout, lineterminator='\n')
    header = ['round', 'tool', 'cache', 'wall_s', 'user_s', 'sys_s', 'peak_kib']
    if compare:
        stats = re.findall(r'[(](\d+)T[)] [|] ([0-9.]+) ms .*Errors: 0', output)
        totals = [line for line in output.splitlines() if '131072' in line and '▸ tree' in line]
        if len(stats) != len(rows) or len(totals) != len(rows) or len(set(totals)) != 1:
            raise RuntimeError("Missing or inconsistent scan totals")
        header += ['threads', 'scan_ms']
        for row, stat in zip(rows, stats):
            row.extend(stat)
    writer.writerow(header)
    writer.writerows(rows)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('kernel', type=Path)
    parser.add_argument('--compare', action='store_true', help='Compare two binaries named before and after on PATH')
    parser.add_argument('--delay-module', type=Path, help='Guest kernel dm-delay.ko, 1 ms read delay')
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as work:
        run(args.kernel.resolve(strict=True), Path(work), args.compare, args.delay_module)
