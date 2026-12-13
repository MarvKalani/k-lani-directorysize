# Linux disk usage benchmarks

On this machine, K-LANI DirectorySize displayed a completed size tree in **246 ms** and a ring chart in **308 ms**. Most of the time saved came at the cost of parallel CPU work. GNU `du` used much less memory and less CPU time than DirectorySize in the terminal test.

These are measurements from one machine on 2026-12-12. The desktop, terminal and virtual machine tests have different endpoints and workloads. Compare rows within a table.

## Desktop on a warm /usr

Time starts before launching a fresh process with `/usr` as its argument and ends on the first captured frame showing the result. Five launches per row after one warm-up, in shuffled order. The extra DirectorySize ring test ran separately and includes waiting for the tree, an automated click on **Disk analysis** and drawing the ring. That build used the older navigation. To reproduce it exactly, use the benchmark script from commit `447ef2b`. The updated driver targets the dedicated Ring tab.

| App and first result | Median | Min–max | CPU time | Peak RSS |
| --- | ---: | ---: | ---: | ---: |
| DirectorySize 0.1.2612121, default tree | 246 ms | 221–247 ms | 1.45 s | 182 MiB |
| DirectorySize, ring including click | 308 ms | 307–318 ms | 1.69 s | 186 MiB |
| Filelight 25.12.3, ring | 592 ms | 558–593 ms | 2.61 s | 341 MiB |
| QDirStat 2.0, treemap | 1,898 ms | 1,889–1,936 ms | 1.48 s | 277 MiB |
| Baobab 49.1, ring | 2,856 ms | 2,845–2,877 ms | 3.34 s | 485 MiB |

A private Xvfb desktop at 1280 × 900 used default window sizes, English labels and software rendering. We sampled frames about every 34 ms. The detector looks for the completed scan message or colored chart in specific screen regions. We inspected all 30 trigger frames. Filelight can still be animating when the result becomes visible. Each app includes its own initialization and rendering costs. A hardware-accelerated desktop, other themes or different layouts can change the results. Baobab logged a scanner-results assertion during these runs but displayed the expected rounded size and chart.

The apps count different things. DirectorySize's default binary units display 32.6 GB for 32.57 GiB. Baobab shows 35.0 GB in decimal and QDirStat shows 32.6 GiB allocated. Filelight shows 32.3 GiB. We did not verify exact byte totals from the graphical interfaces.

[Desktop data](benchmarks/linux-gui.csv) · [Ring data](benchmarks/linux-ring.csv) · [Frame detector](../scripts/bench/linux-gui.py)

## Command line on the same warm /usr

Each row measures a fresh process through exit, including output and cleanup. Nine timed runs per command after one warm-up. DirectorySize scans the full tree and prints a root summary. The other tools run in summary mode except ncdu, which streams a JSON export to `/dev/null`. That includes serialization and omits the interactive tree.

| Command | Median | Min–max | CPU time | Peak RSS |
| --- | ---: | ---: | ---: | ---: |
| DirectorySize, 11 workers | 131 ms | 130–134 ms | 1.31 s | 69.8 MiB |
| DirectorySize, default 8 workers | 155 ms | 153–165 ms | 1.18 s | 66.6 MiB |
| gdu 5.25.0 | 263 ms | 254–281 ms | 2.44 s | 414.5 MiB |
| dust 1.2.4 | 417 ms | 407–437 ms | 2.93 s | 148.5 MiB |
| GNU du 9.7 | 993 ms | 984–1,022 ms | 0.99 s | 5.3 MiB |
| ncdu 1.22, export | 1,013 ms | 995–1,025 ms | 1.01 s | 2.5 MiB |
| uutils du 0.10.0 | 1,245 ms | 1,221–1,268 ms | 1.37 s | 58.0 MiB |

**Size check.** GNU du returned 34,971,013,120 allocated bytes before and after the benchmark. DirectorySize's snapshot and separate 11-worker byte check matched exactly, with zero scan errors. So did both the uutils du and dust summaries and a separate ncdu JSON export summed with hard links counted once. The timed DirectorySize summary rounds the size and the timed ncdu export is discarded. Their CSV byte fields are empty.

gdu consistently reported 34,946,514,944 bytes. The 24,498,176-byte difference equals the sum of allocated directory bytes above a flat 4 KiB per directory on this tree. This observation is specific to the tested tree and version. Check it with `find /usr -xdev -type d -printf '%b\n' | awk '{d += $1 * 512 - 4096} END {print d}'`.

[Command-line data](benchmarks/linux-cli.csv) · [Commands and checks](../scripts/bench/linux.py)

## Cold and warm metadata in an isolated VM

To avoid evicting the desktop's caches, the guest mounts a synthetic read-only ext4 image afresh for each tool, scans twice and unmounts it. The first run starts with cold guest filesystem metadata. The host backs the image in tmpfs and can serve the blocks from memory. **This test cannot predict a cold SSD scan of /usr.** It uses 4,096 directories with 32 one-byte files each, 12 virtual CPUs, 2 GiB RAM and a virtio block device. Each median covers five pairs after discarding the first pair. GNU time reports in 10 ms increments, so small gaps are inconclusive.

| Tool | Guest cold | Immediate repeat |
| --- | ---: | ---: |
| DirectorySize, 11 workers | 130 ms | 30 ms |
| DirectorySize, automatic | 140 ms | 30 ms |
| gdu | 130 ms | 40 ms |
| dust | 170 ms | 80 ms |
| GNU du | 610 ms | 180 ms |
| ncdu, export | 630 ms | 180 ms |
| uutils du | 670 ms | 230 ms |

The guest checks process success. The byte comparison above is for the host dataset only.

[VM data including CPU and RSS](benchmarks/linux-vm.csv) · [VM setup](../scripts/bench/linux-cold.py)

## Reproduce

- Host running Ubuntu 26.04.1, Linux 7.0.0-48-generic, Ryzen 5 7600X (6 cores, 12 hardware threads), 30 GiB usable RAM, ext4 on NVMe. DirectorySize commit `c884d58`, release build, Linux POSIX statx backend.
- Unprivileged user, no nested mounts under `/usr`. DirectorySize counted 540,792 entries including the root, with 52,101 directories and 488,691 other entries. Dataset and background activity will vary. Round 0 in each CSV is the discarded warm-up. The scripts use seed 42 to shuffle tool order.
- CPU time is the median sum of user and kernel time across threads. It can exceed wall time. Peak RSS is the median high-water mark per run. CLI uses a monotonic timer around GNU time, wait4 for CPU and GNU time for RSS. Desktop uses the main process's Linux procfs counters at detection, excluding Xvfb, the observer and desktop services.
- Put GNU time, GNU du (either `du` or `gnudu`), ncdu, gdu and dust on PATH. Ubuntu's default `du` here was uutils. Use a stable, readable directory for the byte comparison. The script loads the ncdu JSON into memory outside the timed rounds.
- Desktop needs Baobab, Filelight, QDirStat, Python 3 with Pillow/XCB, xvfb-run, xauth, dbus-run-session and xdotool for the ring. Inspect the saved PNGs before using the numbers. If fonts or window sizes change, recalibrate the pixel regions. Each output directory must be new.

```sh
cargo build --release --workspace --locked
export PATH="$PWD/target/release:$PATH"
python3 scripts/bench/linux.py /usr > cli.csv
k-dirsize bench /usr --backend posix --threads 11 --runs 1 --compare-du
python3 scripts/bench/linux-gui.py frames
python3 scripts/bench/linux-gui.py --ring ring-frames
```

The optional VM run requires KVM access, QEMU for x86-64, a readable kernel with built-in virtio-blk and ext4, static BusyBox, cpio, ldd, mke2fs and temporary space for 131,072 files plus a 1 GiB image. It attaches only the generated image and uses no host block devices. On this host the kernel came from an unpacked Ubuntu kernel package.

```sh
TMPDIR=/tmp python3 -B scripts/bench/linux-cold.py /path/to/vmlinuz > vm.csv
```

## Automatic worker count under I/O waits

On 13 December 2026 we repeated the guest test above with the previous build (88d4103), the adaptive build, and the adaptive build with 11 explicitly requested workers. The Linux automatic mode starts with up to 8 workers. Two workers must independently observe sustained waiting during directory reads, with at least four queued directories per worker, before the scanner doubles the pool once. An explicit thread count disables this adjustment.

Median scanner times in milliseconds over five measured pairs per configuration, after discarding round zero. Every scan reported 131,072 files, 528.1 MiB allocated, 128.0 KiB logical and zero errors.

| Guest disk | Previous cold | Adaptive cold | Previous warm | Adaptive warm |
| --- | ---: | ---: | ---: | ---: |
| Standard virtio | 136.2 | 136.3 | 32.6 | 32.7 |
| 1 ms added per block read | 797.8 | 555.4 | 32.2 | 31.7 |

The delayed cold runs used 16 workers each time. The median fell by 30.4%, with 0.74 vs 0.70 seconds of combined CPU time. All other automatic runs stayed at 8 workers. The undelayed difference is within measurement noise. The delay models slow metadata reads and does not predict speed on a specific machine.

[Control data](benchmarks/linux-adaptive-vm.csv) · [Delayed disk data](benchmarks/linux-adaptive-vm-delay.csv)

For reproduction, put the two Linux binaries on PATH as `before` and `after`. The delay variant also requires dmsetup on the host and an uncompressed dm-delay.ko matching the guest kernel. The script loads the module exclusively in the disposable guest and mounts the temporary image read-only.

```sh
python3 -B scripts/bench/linux-cold.py /path/to/vmlinuz --compare
python3 -B scripts/bench/linux-cold.py /path/to/vmlinuz --compare --delay-module /path/to/dm-delay.ko
```
