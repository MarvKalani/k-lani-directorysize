#!/usr/bin/env python3
"""Writes THIRD-PARTY-LICENSES.txt for the shipped programs (k-dirsize, k-dirsize-gui).

    python3 scripts/third-party-licenses.py > THIRD-PARTY-LICENSES.txt

Lists every crate compiled into the binaries for the release targets (from Cargo.lock via
`cargo metadata`), with its license and the license/notice files it ships, plus the fonts
bundled by egui. Identical texts are printed once. Crates whose package has no license file
are listed with their authors; the matching standard texts are included at the end.
Needs the crate sources (`cargo fetch --locked`). Set CARGO_NET_OFFLINE=true to run offline.
The Rust standard library's notices are shipped separately as RUST-STD-COPYRIGHT.html.
"""
import hashlib
import json
import os
import re
import subprocess
import sys

TARGETS = [
    "x86_64-unknown-linux-gnu",
    "aarch64-unknown-linux-gnu",
    "aarch64-apple-darwin",
    "x86_64-apple-darwin",
    "x86_64-pc-windows-msvc",
]
ROOTS = {"dirsize-cli", "dirsize-gui"}
TOP = re.compile(r"^(licen[cs]e|copying|notice|copyright|unlicense)", re.I)
# Signature line -> SPDX id, to find a standard text for crates that ship none.
STANDARD = {
    "MIT": "Permission is hereby granted, free of charge",
    "Apache-2.0": "Apache License",
    "Zlib": "This software is provided 'as-is', without any express or implied",
    "BSL-1.0": "Boost Software License - Version 1.0",
}


def crates():
    found = {}
    for target in TARGETS:
        out = subprocess.run(
            # --all-features: also list optional crates of the Store builds (e.g. zstd for the
            # Mac App Store); listing a crate a download does not contain is harmless.
            ["cargo", "metadata", "--format-version", "1", "--locked", "--all-features",
             "--filter-platform", target],
            check=True, capture_output=True, text=True,
        ).stdout
        meta = json.loads(out)
        pkgs = {p["id"]: p for p in meta["packages"]}
        nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
        stack = [p["id"] for p in meta["packages"] if p["name"] in ROOTS]
        seen = set()
        while stack:
            pid = stack.pop()
            if pid in seen:
                continue
            seen.add(pid)
            for dep in nodes[pid]["deps"]:
                if any(k["kind"] in (None, "normal") for k in dep["dep_kinds"]):
                    stack.append(dep["pkg"])
        for pid in seen:
            p = pkgs[pid]
            if p["source"]:  # skip our own workspace crates
                found[(p["name"], p["version"])] = p
    return [found[k] for k in sorted(found)]


def license_files(pkg):
    root = os.path.dirname(pkg["manifest_path"])
    files = [os.path.join(root, f) for f in sorted(os.listdir(root))
             if TOP.match(f) and os.path.isfile(os.path.join(root, f))]
    fonts = os.path.join(root, "fonts")
    if os.path.isdir(fonts):  # egui's bundled fonts keep their licenses next to them
        files += [os.path.join(fonts, f) for f in sorted(os.listdir(fonts)) if f.endswith(".txt")]
    return files


def read(path):
    with open(path, encoding="utf-8", errors="replace") as f:
        return f.read().replace("\r\n", "\n").strip("\n")


def main():
    pkgs = crates()
    texts = {}  # hash -> [text, [(crate label, file name)]]
    without = []
    for p in pkgs:
        label = f"{p['name']} {p['version']}"
        files = license_files(p)
        if not files:
            without.append(p)
        for path in files:
            text = read(path)
            key = hashlib.sha256(re.sub(r"\s+", " ", text).encode()).hexdigest()
            texts.setdefault(key, [text, []])[1].append((label, os.path.basename(path)))

    out = []
    w = out.append
    w("Third-party software in K-LANI DirectorySize (k-dirsize, k-dirsize-gui)")
    w("=" * 72)
    w("")
    w("The programs are built from Rust crates by other authors and include the fonts")
    w("bundled by egui. Their licenses and copyright notices follow. Where a crate offers")
    w("several licenses (e.g. \"MIT OR Apache-2.0\"), any one of them applies.")
    w("Notices of the Rust standard library: RUST-STD-COPYRIGHT.html.")
    w("")
    w(f"Crates ({len(pkgs)})")
    w("-" * 72)
    for p in pkgs:
        repo = p.get("repository") or ""
        w(f"{p['name']} {p['version']}  [{p.get('license') or 'see license file'}]  {repo}".rstrip())
    w("")
    w("Fonts bundled by egui (crate epaint_default_fonts)")
    w("-" * 72)
    w("Ubuntu-Light (Ubuntu Font Licence 1.0), Hack (MIT / Bitstream Vera),")
    w("Noto Emoji (SIL Open Font License 1.1), emoji-icon-font (OFL 1.1 / MIT).")
    w("Their license files are part of the texts below.")
    w("")

    if without:
        w("Crates whose package contains no license file")
        w("-" * 72)
        w("Copyright by the listed authors; the standard text of their license is included")
        w("below under \"Standard license texts\".")
        for p in without:
            authors = ", ".join(a.split(" <")[0] for a in p.get("authors") or []) or "the crate authors"
            w(f"{p['name']} {p['version']}  [{p.get('license')}]  Copyright (c) {authors}")
        w("")

    w("License texts")
    w("-" * 72)
    for text, users in sorted(texts.values(), key=lambda t: (t[1][0][0], t[1][0][1])):
        names = ", ".join(f"{c} ({f})" for c, f in users)
        w("")
        w("=" * 72)
        w(f"Used by: {names}")
        w("=" * 72)
        w(text)

    if without:
        needed = set()
        for p in without:
            for spdx in STANDARD:
                if re.search(rf"(^|[^\w-]){re.escape(spdx)}($|[^\w.-])", p.get("license") or ""):
                    needed.add(spdx)
        w("")
        w("Standard license texts")
        w("-" * 72)
        for spdx in sorted(needed):
            sig = STANDARD[spdx]
            match = next((t for t, _ in texts.values() if sig in t), None)
            if match is None:
                sys.exit(f"no standard text found for {spdx}")
            w("")
            w("=" * 72)
            w(f"{spdx}")
            w("=" * 72)
            w(match[match.index(sig):])  # without the copyright line of the crate it came from

    sys.stdout.write("\n".join(out) + "\n")


if __name__ == "__main__":
    main()
