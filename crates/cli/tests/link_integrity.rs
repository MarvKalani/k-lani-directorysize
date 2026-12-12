//! End-to-end checks with separate processes and isolated log and trash.
use dirsize_core::temp_dir::TempDir;
use std::{fs, path::Path, process::Command};

fn run(home: &Path, args: &[&str], ok: bool) -> String {
    let result = Command::new(env!("CARGO_BIN_EXE_k-dirsize"))
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_DATA_HOME", home.join("data"))
        .current_dir(home)
        .args(args)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&result.stdout).to_string()
        + &String::from_utf8_lossy(&result.stderr);
    assert_eq!(result.status.success(), ok, "{args:?} {text}");
    text
}

#[test]
fn existing_link_is_unknown_until_user_records_it_and_changed_bytes_are_remembered() {
    let temp = TempDir::new().unwrap();
    let home = temp.path();
    let dll = home.join("zip.dll");
    let other = home.join("alias.dll");
    fs::write(&dll, b"0.1.0").unwrap();
    fs::hard_link(&dll, &other).unwrap();
    assert!(run(home, &["verify-link", "zip.dll"], false).contains("No reference"));
    run(home, &["remember-link", "zip.dll", "--apply"], true);
    assert!(run(home, &["verify-link", "zip.dll"], true).contains("Content matches"));
    let old = fs::metadata(&dll).unwrap().modified().unwrap();
    fs::write(&other, b"1.0.0").unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&dll)
        .unwrap()
        .set_modified(old)
        .unwrap();
    let msg = run(home, &["verify-link", "zip.dll"], false);
    assert!(msg.contains("Content changed") && msg.contains("First observed mismatch"));
    run(home, &["remember-link", "zip.dll", "--apply"], false);
    fs::write(&other, b"0.1.0").unwrap();
    assert!(run(home, &["verify-link", "zip.dll"], false).contains("changed before"));
    let new = home.join("replacement");
    fs::write(&new, b"0.1.0").unwrap();
    fs::rename(new, &dll).unwrap();
    assert!(run(home, &["verify-link", "zip.dll"], false).contains("replaced"));
}

#[test]
fn old_log_rows_do_not_invent_baselines() {
    let temp = TempDir::new().unwrap();
    let home = temp.path();
    let dir = home.join("data/k-dirsize");
    fs::create_dir_all(&dir).unwrap();
    fs::write(home.join("one"), b"original").unwrap();
    fs::hard_link(home.join("one"), home.join("two")).unwrap();
    fs::write(
        dir.join("actions.log"),
        "2026-01-01 UTC\tHARDLINK\t0\t1\tone\ttwo\t\n",
    )
    .unwrap();
    assert!(run(home, &["verify-link", "two"], false).contains("No reference"));
}

#[cfg(target_os = "linux")]
#[test]
fn creation_stores_sha512_from_the_verified_bytes_once_and_keeps_first_baseline() {
    let temp = TempDir::new().unwrap();
    let home = temp.path();
    let initial = vec![42u8; 2 * 65536 + 113];
    for n in ["a", "b"] {
        fs::write(home.join(n), &initial).unwrap();
    }
    run(home, &["dedupe", "a", "b", "--hardlink"], true);
    assert!(!home.join("data/k-dirsize/actions.log").exists());
    run(home, &["dedupe", "a", "b", "--hardlink", "--apply"], true);
    let sum = dirsize_core::update::sha512(&initial)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    assert!(fs::read_to_string(home.join("data/k-dirsize/actions.log"))
        .unwrap()
        .contains(&sum));
    run(home, &["verify-link", "b"], true);
    fs::write(home.join("b"), b"updated").unwrap();
    fs::write(home.join("c"), b"updated").unwrap();
    run(home, &["dedupe", "a", "c", "--hardlink", "--apply"], true);
    assert!(run(home, &["verify-link", "c"], false).contains("Content changed"));
    run(home, &["detach", "b", "--apply"], true);
    assert!(run(home, &["verify-link", "b"], false).contains("replaced"));
    assert!(run(home, &["verify-link", "a"], false).contains("Content changed"));
}
