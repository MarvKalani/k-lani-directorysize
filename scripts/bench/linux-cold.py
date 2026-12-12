#!/usr/bin/env python3
"""Pair guest-cold and warm scans of a synthetic ext4 image in a disposable KVM."""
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


def initramfs(tmp, cmds):
    root = tmp / 'initrd'
    for d in ['bin', 'dev', 'proc', 'sys', 'mnt', 'tmp', 'root']:
        (root / d).mkdir(parents=True)
    for name in sorted({'busybox', 'time'} | {cmd[0] for cmd in cmds.values()}):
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
        rng = random.Random(42)
        order = list(cmds)
        for i in range(6):
            rng.shuffle(order)
            for name in order:
                print('busybox mount -t ext4 -o ro,noload /dev/vda /mnt', file=f)
                for cache in ['cold', 'warm']:
                    fmt = f'RESULT,{i},{name},{cache},%e,%U,%S,%M'
                    cmd = shlex.join([*cmds[name], '/mnt/tree'])
                    print(f"/bin/time -f '{fmt}' {cmd} >/dev/null", file=f)
                print('busybox umount /mnt', file=f)
    init.chmod(0o755)
    with (tmp / 'init.cpio').open('wb') as out:
        names = '\n'.join(str(p.relative_to(root)) for p in root.rglob('*')) + '\n'
        sp.run(['cpio', '-o', '-H', 'newc'], cwd=root, input=names.encode(),
               stdout=out, check=True)


def run(kernel, tmp):
    cmds = commands()
    initramfs(tmp, cmds)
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
    writer.writerow(['round', 'tool', 'cache', 'wall_s', 'user_s', 'sys_s', 'peak_kib'])
    writer.writerows(rows)


if __name__ == '__main__':
    with tempfile.TemporaryDirectory() as work:
        run(Path(sys.argv[1]).resolve(strict=True), Path(work))
