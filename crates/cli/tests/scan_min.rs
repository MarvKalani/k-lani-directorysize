//! `scan` lists what is worth a look and folds everything smaller into its folder.
use dirsize_core::temp_dir::TempDir;
use std::fs::File;
use std::path::Path;
use std::process::Command;

const MIB: u64 = 1 << 20;
const GIB: u64 = 1 << 30;

/// Sparse files have a logical size without filling the disk, so every scan below
/// runs with `--logical`.
fn tree(files: &[(&str, u64)]) -> TempDir {
    let temp = TempDir::new().unwrap();
    for (path, size) in files {
        let path = temp.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        File::create(path).unwrap().set_len(*size).unwrap();
    }
    temp
}

fn scan(temp: &TempDir, args: &[&str]) -> String {
    let out = run(temp.path(), args);
    assert!(out.status.success(), "{out:?}");
    String::from_utf8(out.stdout).unwrap()
}

fn run(root: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_k-dirsize"))
        .env("LC_ALL", "de_DE.UTF-8")
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root)
        .env("APPDATA", root)
        .arg("scan")
        .arg(root)
        .args(["--logical", "--ext-top", "0"])
        .args(args)
        .output()
        .unwrap()
}

/// The size column (logical) and the name of every row of the tree.
fn rows(text: &str) -> Vec<String> {
    let line = "-".repeat(96);
    text.split(&line)
        .nth(2)
        .unwrap()
        .lines()
        .skip(1)
        .take_while(|l| !l.is_empty())
        .map(|l| {
            let cells: Vec<_> = l.split_whitespace().collect();
            format!("{} {} {}", cells[2], cells[3], cells[7..].join(" "))
        })
        .collect()
}

#[test]
fn entries_below_one_gib_are_folded_into_their_folder() {
    let temp = tree(&[
        ("big/video.bin", GIB),
        ("big/note.txt", 5),
        ("many/a", 600 * MIB),
        ("many/b", 500 * MIB),
        ("tiny/x", 7),
    ]);
    let text = scan(&temp, &[]);
    assert_eq!(
        rows(&text)[1..],
        [
            // Two files, each too small for a line, but together worth a look.
            "1.07 GiB ▾ many",
            "1.07 GiB … 2 weitere Einträge",
            "1.00 GiB ▾ big",
            "1.00 GiB video.bin",
        ],
        "{text}"
    );
    assert!(
        !text.contains("note.txt") && !text.contains("tiny"),
        "{text}"
    );
    assert!(text.contains("--min 0"), "{text}");
}

#[test]
fn the_limit_can_be_chosen() {
    let temp = tree(&[("a", 20 * MIB), ("b", 3 * MIB), ("c", 1024)]);
    assert_eq!(rows(&scan(&temp, &["--min", "10M"]))[1..], ["20.00 MiB a"]);
    assert_eq!(
        rows(&scan(&temp, &["--min", "3mib"]))[1..],
        ["20.00 MiB a", "3.00 MiB b"]
    );
    let all = scan(&temp, &["--min", "0"]);
    assert_eq!(rows(&all)[1..], ["20.00 MiB a", "3.00 MiB b", "1.00 KiB c"]);
    assert!(!all.contains("--min"), "{all}");
}

#[test]
fn a_size_without_a_unit_is_refused() {
    let temp = tree(&[("a", 1)]);
    for bad in ["5", "x", "G", "-1G", "1Q", "99999999999T"] {
        let out = run(temp.path(), &["--min", bad]);
        assert!(!out.status.success(), "{bad}");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("--min"),
            "{bad}"
        );
    }
}

#[test]
fn a_short_list_keeps_the_largest_entries_of_the_whole_tree() {
    let temp = tree(&[
        ("first/a", 4 * MIB),
        ("first/b", 2 * MIB),
        ("first/c", 2 * MIB),
        ("second/d", 5 * MIB),
    ]);
    let text = scan(&temp, &["--min", "1M", "--top", "4"]);
    assert_eq!(
        rows(&text)[1..],
        [
            "8.00 MiB ▾ first",
            "8.00 MiB … 3 weitere Einträge",
            "5.00 MiB ▾ second",
            "5.00 MiB d",
        ],
        "{text}"
    );
    assert!(text.contains("--top"), "{text}");
}
