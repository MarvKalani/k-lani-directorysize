#!/usr/bin/env python3
"""End-to-end test of the real k-dirsize TUI binary via a PTY (Linux/macOS).
Every check drives real keystrokes and then verifies the real file-system effect
(rename, mkdir, editor save, chmod, shell, archives, trash/undo, F5/F6 between panes,
folder compare, pattern select, symlink, bookmarks, feature toggles, action log)."""
import os, re, shutil, stat, subprocess, sys, tarfile, time, io
import tempfile
import pexpect
from pexpect.fdpexpect import fdspawn

# Usage: python3 scripts/e2e/tui_e2e.py [path/to/k-dirsize]   (needs: pip install pexpect)
# Runs in a throw-away sandbox (own HOME, XDG dirs, trash) – never touches your real files.
REPO = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
BIN = sys.argv[1] if len(sys.argv) > 1 else os.path.join(REPO, "target", "release", "k-dirsize")
# E2E_DIR names a parent. Never remove a caller-provided directory.
if os.environ.get("E2E_DIR"):
    os.makedirs(os.environ["E2E_DIR"], exist_ok=True)
BASE = tempfile.mkdtemp(prefix="k-dirsize-e2e-", dir=os.environ.get("E2E_DIR") or None)
ANSI = re.compile(rb"\x1b\[[0-9;?<>]*[ -/]*[@-~]|\x1b[()][0-9A-Za-z]|\x1b[=>78]")

F = {"F2": "\x1b[12~", "F3": "\x1b[13~", "F4": "\x1b[14~", "F5": "\x1b[15~", "F6": "\x1b[17~",
     "F7": "\x1b[18~", "F8": "\x1b[19~", "F9": "\x1b[20~", "F10": "\x1b[21~",
     "SF6": "\x1b[17;2~", "SF4": "\x1b[1;2S", "Up": "\x1b[A", "Down": "\x1b[B", "Right": "\x1b[C",
     "Left": "\x1b[D", "Home": "\x1b[H", "End": "\x1b[F", "Esc": "\x1b", "Enter": "\r", "Tab": "\t",
     "BS": "\x7f", "CtrlS": "\x13", "CtrlO": "\x0f", "CtrlC": "\x03", "CtrlZ": "\x1a"}

results = []
SLOW = float(os.environ.get("E2E_SLOW", "1"))  # e.g. E2E_SLOW=3 on slow/shared CI runners


def blocks(n):
    return b"x" * (4096 * n)


def setup():
    L = f"{BASE}/L"; R = f"{BASE}/R"
    for d in [f"{L}/docs", f"{L}/photos", f"{L}/music", f"{R}/photos", f"{BASE}/home", f"{BASE}/cfg/k-dirsize",
              f"{BASE}/data", f"{BASE}/bin"]:
        os.makedirs(d, exist_ok=True)
    # Distinct block counts -> deterministic size order
    open(f"{L}/docs/notes.txt", "w").write("first line\nsecond line with some words\n")
    open(f"{L}/docs/big.log", "wb").write(blocks(3))
    open(f"{L}/docs/-dash.txt", "w").write("dash")
    for i in range(1, 6):
        open(f"{L}/photos/p{i}.jpg", "wb").write(blocks(2 + i))
    for i in (1, 2):
        shutil.copy(f"{L}/photos/p{i}.jpg", f"{R}/photos/p{i}.jpg")
    open(f"{L}/music/song.mp3", "wb").write(blocks(20))
    open(f"{L}/.hiddenfile", "w").write("h")
    open(f"{L}/script.sh", "w").write("#!/bin/sh\necho hi\n")
    os.chmod(f"{L}/script.sh", 0o644)
    buf = io.BytesIO()
    with tarfile.open(f"{L}/bundle.tar.gz", "w:gz") as tf:
        data = b"inside archive\n"
        ti = tarfile.TarInfo("inner.txt"); ti.size = len(data)
        tf.addfile(ti, io.BytesIO(data))
    open(f"{BASE}/cfg/k-dirsize/settings.conf", "w").write("lang=en\n")
    # fake xdg-open that records its argument
    open(f"{BASE}/bin/xdg-open", "w").write(f"#!/bin/sh\necho \"$@\" >> {BASE}/xdg-open.log\n")
    os.chmod(f"{BASE}/bin/xdg-open", 0o755)
    return L, R


def env():
    e = {k: v for k, v in os.environ.items() if k not in ("WAYLAND_DISPLAY", "DISPLAY")}
    e.update(HOME=f"{BASE}/home", XDG_CONFIG_HOME=f"{BASE}/cfg", XDG_DATA_HOME=f"{BASE}/data",
             LANG="en_US.UTF-8", TERM="xterm-256color", SHELL="/bin/sh",
             PATH=f"{BASE}/bin:" + os.environ["PATH"])
    return e


class Tui:
    def __init__(self, path):
        self.p = pexpect.spawn(BIN, ["-t", path], env=env(), dimensions=(40, 160), encoding=None, timeout=5)
        self.buf = b""
        self.settle(1.0)

    def frame(self, key="Home"):
        """Force a fresh full redraw and return only that frame's text."""
        self.mark()
        self.send(key)
        return self.text()

    def settle(self, t=0.35):
        end = time.time() + t * SLOW
        while time.time() < end:
            try:
                self.buf += self.p.read_nonblocking(65536, timeout=0.05)
            except pexpect.TIMEOUT:
                pass
            except pexpect.EOF:
                break

    def mark(self):
        self.buf = b""

    def send(self, *keys, t=0.35):
        for k in keys:
            self.p.send(F.get(k, k))
            time.sleep(0.06 if k != "Esc" else 0.12)
        self.settle(t)

    def type(self, s, t=0.3):
        self.p.send(s)
        self.settle(t)

    def clear_prompt(self, n=120):
        self.p.send("\x7f" * n)
        self.settle(0.2)

    def text(self):
        return ANSI.sub(b"", self.buf).decode("utf-8", "replace")

    def sees(self, s):
        return s in self.text()

    def chdir(self, path):
        self.send("p"); self.clear_prompt(); self.type(path); self.send("Enter", t=0.6)

    def quit(self):
        self.send("Esc", "Esc")
        self.p.send("q")
        try:
            self.p.expect(pexpect.EOF, timeout=3)
        except Exception:
            self.p.terminate(force=True)


def check(name, cond, detail=""):
    results.append((name, bool(cond), detail))
    print(("PASS " if cond else "FAIL ") + name + ("" if cond else f"  [{detail}]"), flush=True)


def tail(t, n=400):
    return t.text()[-n:].replace("\n", " ")


def check_terminal_close(path):
    master, slave = os.openpty()
    with fdspawn(master, timeout=5) as terminal, os.fdopen(slave, "rb", buffering=0) as tty:
        # No controlling TTY: closing the master must work even without SIGHUP.
        with subprocess.Popen([BIN, "-t", path], stdin=tty, stdout=tty, stderr=tty,
                              env=env(), start_new_session=True) as child:
            try:
                terminal.expect_exact(b"photos")
                terminal.send(b"\x1b[<0;2;2m?")  # An ignored mouse release, then open Help.
                terminal.expect_exact(b"k-dirsize Help")
                terminal.close()
                check("closing the terminal exits the TUI", child.wait(timeout=2) == 0)
            except subprocess.TimeoutExpired:
                check("closing the terminal exits the TUI", False, "still running after 2 s")
            finally:
                if child.poll() is None:
                    child.kill()


def check_cleanup_targets():
    for key in ("F8", "D"):
        root = os.path.join(BASE, "cleanup-" + key)
        cache = os.path.join(root, "preview-cache")
        original = os.path.join(root, "original.bin")
        os.makedirs(cache)
        with open(original, "wb") as file:
            file.write(blocks(32))
        with open(os.path.join(cache, "CACHEDIR.TAG"), "w") as file:
            file.write("Signature: 8a477f597d28d172789f06886806bc55\n")
        tui = Tui(root)
        try:
            tui.send("t", "t")
            tui.mark()
            tui.send(key)
            check(key + " confirms the displayed cleanup path", tui.sees("preview-cache"), tail(tui))
            tui.send("y", t=0.6)
            check(key + " keeps unrelated top file", os.path.isfile(original) and not os.path.exists(cache))
        finally:
            tui.quit()


def main():
    L, R = setup()
    check_terminal_close(L)
    check_cleanup_targets()

    # ---------- single pane basics ----------
    t = Tui(L)
    fr = t.frame()
    check("starts and lists the scanned folders", all(n in fr for n in ("photos", "music", "docs", "bundle.tar.gz")), fr[-300:])
    # Filter before taking the top 100, then export exactly what is visible.
    t.send("t", "/")
    t.type("*.jpg")
    t.send("Enter")
    fr = t.frame()
    check("Top filter limits the displayed list", "p5.jpg" in fr and "song.mp3" not in fr, fr[-300:])
    export = f"{BASE}/top.csv"
    t.send("X")
    t.type(export)
    t.send("Enter")
    text = open(export, encoding="utf-8-sig").read() if os.path.isfile(export) else ""
    check("Top CSV contains only matching files", text.count(".jpg") == 5 and "song.mp3" not in text, text[:200])
    t.send("Esc")
    check("Esc clears the Top filter", "song.mp3" in t.frame(), tail(t))
    t.send("t", "t", "t")
    # F7 mkdir
    t.mark(); t.send("F7"); t.type("newdir"); t.send("Enter")
    check("F7 mkdir creates folder", os.path.isdir(f"{L}/newdir"), tail(t))
    # '.' hidden toggle: dotfile must be visible in exactly one of the two states
    t.mark(); t.send("."); a = ".hiddenfile" in t.text()
    t.mark(); t.send("."); b = ".hiddenfile" in t.text()
    check("'.' toggles hidden files (row appears/disappears)", a != b, f"a={a} b={b} {tail(t)}")
    # tree search f
    t.mark(); t.send("f"); t.type("song"); t.send("Enter", t=0.5)
    check("f tree search finds song.mp3", t.sees("song.mp3"), tail(t))
    t.send("Esc")
    t.quit()
    # live filter / (inside photos: p3 must stay, p4 must disappear, Esc restores)
    t = Tui(f"{L}/photos")
    t.mark(); t.send("/"); t.type("p3"); t.send("Enter", t=0.5)
    fr = t.frame()
    check("/ filter keeps matches and hides the rest", "p3.jpg" in fr and "p4.jpg" not in fr, fr[-300:])
    t.send("Esc")
    fr = t.frame()
    check("Esc clears the filter", "p4.jpg" in fr, fr[-300:])
    t.quit()

    # ---------- inside docs: rename, new file, editor, chmod, open ----------
    t = Tui(f"{L}/docs")
    # rows: 0 root, 1 big.log (3 blocks), 2.. small files
    t.send("Down")
    t.mark(); t.send("R")
    check("R opens the rename prompt", t.sees("Rename to"), tail(t))
    t.clear_prompt(); t.type("renamed.log"); t.send("Enter", t=0.5)
    check("R renames file", os.path.exists(f"{L}/docs/renamed.log") and not os.path.exists(f"{L}/docs/big.log"), tail(t))
    t.mark(); t.send("SF6"); t.clear_prompt(); t.type("renamed2.log"); t.send("Enter", t=0.5)
    check("Shift+F6 renames file", os.path.exists(f"{L}/docs/renamed2.log"), tail(t))
    # new file + editor save
    t.mark(); t.send("n"); t.type("new.txt"); t.send("Enter", t=0.5)
    t.type("hello world"); t.send("CtrlS", t=0.4); t.send("Esc", t=0.4)
    content = open(f"{L}/docs/new.txt").read() if os.path.exists(f"{L}/docs/new.txt") else None
    check("n creates file and editor saves", content in ("hello world", "hello world\n"), repr(content) + " " + tail(t))
    # open externally via 'o' on the cursor row (renamed2.log should be row 1)
    t.send("Home", "Down")
    t.mark(); t.send("o", t=0.6)
    log = open(f"{BASE}/xdg-open.log").read() if os.path.exists(f"{BASE}/xdg-open.log") else ""
    check("o opens the FILE (not folder) externally", log.strip().endswith("renamed2.log"), repr(log) + tail(t))
    # chmod
    t.send("Home")
    t.chdir(L)
    # find script.sh via search jump: use filter
    t.send("/"); t.type("script"); t.send("Enter", t=0.5); t.send("Down")
    t.mark(); t.send("a"); t.clear_prompt(); t.type("755"); t.send("Enter", t=0.4)
    mode = stat.S_IMODE(os.stat(f"{L}/script.sh").st_mode)
    check("a chmod 755", mode == 0o755, oct(mode) + " " + tail(t))
    t.send("Esc")
    # shell command !
    t.mark(); t.send("!")
    check("! opens the shell-command prompt", t.sees("Shell command in"), tail(t))
    t.type("touch shellmade.txt"); t.send("Enter", t=0.8); t.send("Enter", t=0.6)
    check("! runs shell command in current dir", os.path.exists(f"{L}/shellmade.txt"), tail(t))
    fr = t.frame()
    check("! refreshes the tree afterwards (new file listed)", "shellmade.txt" in fr, fr[-300:])
    # subshell Ctrl+O
    t.mark(); t.send("CtrlO", t=0.8); t.type("touch subshell.txt; exit\r", t=1.0)
    check("Ctrl+O subshell", os.path.exists(f"{L}/subshell.txt"), tail(t))
    # editor F4 + word wrap toggle F3, edit existing
    t.chdir(f"{L}/docs")
    t.send("/"); t.type("notes"); t.send("Enter", t=0.5); t.send("Down")
    t.mark(); t.send("F4", t=0.5)
    t.send("End"); t.type(" EDITED"); t.send("F3"); t.send("CtrlS", t=0.4); t.send("Esc", t=0.4)
    c = open(f"{L}/docs/notes.txt").read()
    check("F4 editor edits & saves existing file", c.startswith("first line EDITED\n"), repr(c) + tail(t))
    t.send("Esc")
    # F3 preview
    t.mark(); t.send("/"); t.type("notes"); t.send("Enter", t=0.5); t.send("Down"); t.send("F3", t=0.5)
    check("F3 preview shows file content", t.sees("second line"), tail(t))
    t.send("Esc"); t.send("Esc")
    t.quit()

    # ---------- archives ----------
    t = Tui(L)
    t.send("/"); t.type("bundle"); t.send("Enter", t=0.5); t.send("Down")
    t.mark(); t.send("A"); t.clear_prompt(200); t.type(f"{L}/unpacked"); t.send("Enter", t=0.8)
    check("A extracts .tar.gz", os.path.exists(f"{L}/unpacked/inner.txt"), tail(t))
    t.send("Esc")
    t.chdir(f"{L}/docs")
    t.send("Down", " ", " ")  # mark two items
    t.mark(); t.send("A"); t.clear_prompt(); t.type("pack.tar.gz"); t.send("Enter", t=0.8)
    ok = os.path.exists(f"{L}/docs/pack.tar.gz")
    names = tarfile.open(f"{L}/docs/pack.tar.gz").getnames() if ok else []
    check("A packs marked items into .tar.gz", ok and len(names) == 2, f"{names} {tail(t)}")
    t.quit()

    # ---------- trash + undo + permanent delete ----------
    t = Tui(f"{L}/music")
    t.send("Down")
    t.mark(); t.send("F8", t=0.4); t.send("y", t=0.8)
    gone = not os.path.exists(f"{L}/music/song.mp3")
    trash_files = os.listdir(f"{BASE}/data/Trash/files") if os.path.isdir(f"{BASE}/data/Trash/files") else []
    check("F8 moves file to trash", gone and "song.mp3" in trash_files, f"{trash_files} {tail(t)}")
    t.mark(); t.send("u", t=0.8)
    check("u undo restores from trash", os.path.exists(f"{L}/music/song.mp3"), tail(t))
    t.send("Home", "Down")
    t.mark(); t.send("D", t=0.4); t.send("y", t=0.8)
    check("D deletes permanently", not os.path.exists(f"{L}/music/song.mp3") and
          "song.mp3" not in os.listdir(f"{BASE}/data/Trash/files"), tail(t))
    t.quit()

    # ---------- dual pane commander ----------
    t = Tui(f"{L}/photos")
    t.mark(); t.send("F9", t=0.8)
    check("F9 opens dual pane", t.sees("Dual-pane"), tail(t))
    t.send("Tab"); t.chdir(f"{R}/photos"); t.send("Tab")
    t.mark(); t.send("=", t=0.4)
    marked_line = t.text().split("3 marked")[-1][:80] if "3 marked" in t.text() else ""
    check(
        "= compare marks 3 missing",
        t.sees("3 marked") and all(f"p{i}.jpg" in marked_line for i in (3, 4, 5)),
        tail(t),
    )
    t.mark(); t.send("F5", t=0.4); t.send("y", t=1.0)
    rp = sorted(os.listdir(f"{R}/photos"))
    check("F5 copies marked files to other pane", rp == [f"p{i}.jpg" for i in range(1, 6)], f"{rp} {tail(t)}")
    check("F5 keeps source files", len(os.listdir(f"{L}/photos")) == 5)
    t.mark(); t.send("=", t=0.4)
    check("= after copy finds nothing missing", t.sees("0 missing"), tail(t))
    # pattern select + move
    t.mark(); t.send("+"); t.clear_prompt(); t.type("p[45]*"); t.send("Enter")
    t.send("Esc")
    t.send("+"); t.clear_prompt(); t.type("p?.jpg"); t.send("Enter", t=0.4)
    check("+ pattern select marks 5", t.sees("5 marked"), tail(t))
    t.send("-"); t.clear_prompt(); t.type("p1*"); t.send("Enter", t=0.4)
    check("- pattern unselect", t.sees("4 marked") and "p1.jpg" not in t.text().split("4 marked")[-1][:80], tail(t))
    t.send("*", t=0.3)
    check("* inverts selection", t.sees("1 marked (12.0 KB): p1.jpg"), tail(t))
    os.makedirs(f"{R}/moved", exist_ok=True)
    t.send("Esc")
    t.send("Tab"); t.chdir(f"{R}/moved"); t.send("Tab")
    t.send("Home", "Down")  # biggest photo p5
    t.mark(); t.send("F6", t=0.4); t.send("y", t=1.0)
    check("F6 moves file to other pane", os.path.exists(f"{R}/moved/p5.jpg") and not os.path.exists(f"{L}/photos/p5.jpg"),
          f"{os.listdir(R + '/moved')} {tail(t)}")
    # symlink L into other pane
    t.send("Home", "Down")
    t.mark(); t.send("L", t=0.5)
    links = [f for f in os.listdir(f"{R}/moved") if os.path.islink(f"{R}/moved/{f}")]
    check("L creates symlink in other pane", len(links) == 1, f"{links} {tail(t)}")
    # mkdir in right pane via Tab + F7
    t.send("Tab"); t.send("F7"); t.type("rightdir"); t.send("Enter", t=0.5)
    check("F7 in right pane creates folder there", os.path.isdir(f"{R}/moved/rightdir"), tail(t))
    t.send("Tab")
    # W orientation
    t.mark(); t.send("W", t=0.4)
    check("W changes split layout", t.sees("Split layout"), tail(t))
    # bookmarks: add, then jump
    t.mark(); t.send("b", t=0.3); t.send("a", t=0.3)
    check("b opens bookmarks overlay", t.sees("Bookmark current folder"), tail(t))
    t.send("Esc")
    conf = open(f"{BASE}/cfg/k-dirsize/settings.conf").read()
    check("bookmark persisted to settings.conf", "photos" in conf and "bookmark" in conf.lower(), conf[-300:])
    t.quit()

    # ---------- feature toggles actually disable keys ----------
    open(f"{BASE}/cfg/k-dirsize/settings.conf", "a").write(
        "feat_file_ops=false\nfeat_search_filter=false\nfeat_batch_select=false\nfeat_shell_tools=false\nfeat_pro_extras=false\n")
    t = Tui(f"{L}/docs")
    t.send("Down"); t.mark(); t.send("R", t=0.3)
    check("disabled file_ops: R shows no rename prompt", not t.sees("Rename to"), tail(t))
    t.send("Esc"); t.mark(); t.send("!", t=0.3)
    check("disabled shell_tools: ! shows no prompt", not t.sees("Shell command in"), tail(t))
    t.send("Esc")
    t.quit()

    # ---------- action log content ----------
    logp = f"{BASE}/data/k-dirsize/actions.log"
    lg = open(logp).read() if os.path.exists(logp) else ""
    check("action log has entries for copy/move/trash", all(k in lg.lower() for k in ("copy", "move", "trash")), lg[-500:])

    failed = [r for r in results if not r[1]]
    print(f"\n{len(results) - len(failed)}/{len(results)} passed")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
