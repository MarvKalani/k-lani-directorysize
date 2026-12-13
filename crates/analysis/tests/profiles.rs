use dirsize_analysis::{
    duplicates::Progress,
    profiles::{ignored, Detection, Part, Profile, ALL},
};
use dirsize_core::{
    cleanup::{scope::Scope, Risk},
    temp_dir::TempDir,
    NodeId,
};
use std::{fs, path::Path, sync::atomic::Ordering};

fn put(root: &Path, rel: &str, bytes: &[u8]) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

#[test]
fn profiles_are_combinable_and_use_the_filtered_scan() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path();
    put(dir, "src/Cargo.toml", b"");
    put(dir, "src/target/debug/deps/cache.rlib", b"artifact");
    put(dir, "src/node_modules/tool/example.png", &vec![6; 200_000]);
    put(dir, "models/M-Q4_K.gguf", b"one");
    put(dir, "models/M-Q8_0.GGUF", b"one");
    put(dir, "models/other.gguf", b"two");
    put(dir, "archive/picture.NEF", b"image");
    put(dir, "archive/picture.JPG", &vec![9; 150_000]);
    put(
        dir,
        "web/optimization_guide_model_store/model.tflite",
        b"one",
    );
    put(dir, "__hidden/model.gguf", b"one");
    put(dir, ".git/model.gguf", b"one");
    put(dir, "test.qcow2", b"one");
    put(dir, "test2.qcow2", b"one");
    put(dir, "videos/test.mkv", b"one");
    put(dir, "Downloads/Tool-2.0.deb", b"1234");
    put(dir, "Downloads/Tool-3.0.deb", b"12345");
    put(dir, "Downloads/Tool-x64-2.1.deb", b"123456");
    put(dir, "Downloads/other/Tool-1.0.deb", b"1234567");
    let store = dirsize_scanner::scan_path(dir, &Default::default())
        .unwrap()
        .store;
    let scope = Scope::build(&store, &[], &[dir.join("__hidden")], true);
    let d = Detection::new(&store, &scope);
    assert_eq!(d.stats[&Profile::Ai].parts[&Part::Gguf].count, 3);
    assert_eq!(d.stats[&Profile::Ai].parts[&Part::Browser].count, 1);
    assert_eq!(d.stats[&Profile::Photos].files, 2);
    assert!(d.stats[&Profile::Dev].strong && d.stats[&Profile::Ai].detected);
    assert!(d.stats.values().map(|s| s.bytes).sum::<u64>() <= scope.totals(&store, NodeId::ROOT).0);
    let out = d
        .prepare(
            &store,
            &scope,
            &[
                Profile::Ai,
                Profile::Photos,
                Profile::Disks,
                Profile::General,
            ],
        )
        .unwrap()
        .run(&Progress::default())
        .unwrap();
    assert_eq!(out.len(), 4);
    assert_eq!(out[&Profile::Ai].related, 1);
    assert_eq!(out[&Profile::Ai].copies.len(), 1);
    assert_eq!(out[&Profile::Ai].copies[0].paths.len(), 2);
    assert_eq!(out[&Profile::Disks].disks.len(), 2);
    assert!(out[&Profile::Disks].copies.is_empty());
    assert_eq!(out[&Profile::General].older.len(), 1);
    assert_eq!(out[&Profile::Photos].related, 1);
    assert_eq!(
        ignored("profile_ignore=dev,video,bad,video"),
        [Profile::Dev, Profile::Video]
    );
    let progress = Progress::default();
    progress.cancel.store(true, Ordering::Relaxed);
    assert!(d
        .prepare(&store, &scope, &ALL)
        .unwrap()
        .run(&progress)
        .is_err());
    assert_eq!(fs::read(dir.join("models/M-Q4_K.gguf")).unwrap(), b"one");
}

#[test]
fn rotation_is_recognized_but_database_recovery_files_are_not_suggested() {
    let tmp = TempDir::new().unwrap();
    let base = tmp.path();
    for file in [
        "app.log",
        "app.log.1.gz",
        "app.LOG-20261111",
        "app.log.xz",
        "db/000003.log",
        "db/CURRENT",
        "app.log.old.exe",
    ] {
        put(base, file, b"unused");
    }
    let store = dirsize_scanner::scan_path(base, &Default::default())
        .unwrap()
        .store;
    let area = Scope::build(&store, &[], &[], true);
    let d = Detection::new(&store, &area);
    let s = &d.stats[&Profile::Logs];
    assert_eq!(s.parts[&Part::Rotated].count, 3);
    assert_eq!(s.files, 4);
    let _held = fs::File::open(base.join("app.log")).unwrap();
    let out = d
        .prepare(&store, &area, &[Profile::Logs])
        .unwrap()
        .run(&Progress::default())
        .unwrap();
    assert_eq!(out[&Profile::Logs].logs.len(), 4);
    #[cfg(target_os = "linux")]
    assert!(out[&Profile::Logs]
        .logs
        .iter()
        .any(|r| r.open && r.path.ends_with("app.log")));
    assert!(out[&Profile::Logs].logs.iter().all(|r| r.growth == 0));
}

#[test]
fn developer_drill_down_validates_cargo_instead_of_trusting_a_folder_name() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    put(root, "Cargo.toml", b"[package]");
    put(root, "target/.rustc_info.json", b"{}");
    put(root, "target/debug/.cargo-lock", b"");
    put(
        root,
        "target/debug/incremental/test-123456789abcd/s-abc-abc-xyz/dep-graph.bin",
        b"data",
    );
    put(root, "target/debug/app.exe", b"keep");
    let store = dirsize_scanner::scan_path(root, &Default::default())
        .unwrap()
        .store;
    let scope = Scope::build(&store, &[], &[], true);
    let detection = Detection::new(&store, &scope);
    let out = detection
        .prepare(&store, &scope, &[Profile::Dev])
        .unwrap()
        .run(&Progress::default())
        .unwrap();
    let caches = &out[&Profile::Dev].caches;
    assert_eq!(caches.len(), 1);
    assert_eq!(caches[0].risk, Risk::Rebuild);
    assert_eq!(out[&Profile::Dev].low(), 0);
    assert_eq!(
        fs::read(root.join("target/debug/app.exe")).unwrap(),
        b"keep"
    );
}

#[test]
fn classification_has_no_file_io_and_stale_paths_cannot_enter_the_report() {
    let dir = TempDir::new().unwrap();
    put(dir.path(), "a.gguf", b"1234");
    put(dir.path(), "b.gguf", b"1234");
    let store = dirsize_scanner::scan_path(dir.path(), &Default::default())
        .unwrap()
        .store;
    let scope = Scope::build(&store, &[], &[], true);
    fs::rename(dir.path().join("b.gguf"), dir.path().join("moved")).unwrap();
    let d = Detection::new(&store, &scope);
    assert_eq!(d.stats[&Profile::Ai].files, 2);
    let output = d
        .prepare(&store, &scope, &[Profile::Ai])
        .unwrap()
        .run(&Progress::default())
        .unwrap();
    assert_eq!(output[&Profile::Ai].skipped, 1);
    assert!(output[&Profile::Ai].copies.is_empty());
    assert_eq!(fs::read(dir.path().join("moved")).unwrap(), b"1234");
}

#[cfg(unix)]
#[test]
fn duplicate_names_and_excluded_hardlink_aliases_are_never_counted_as_copies() {
    let dir = TempDir::new().unwrap();
    let p = dir.path();
    put(p, "a.gguf", b"model");
    fs::hard_link(p.join("a.gguf"), p.join("b.gguf")).unwrap();
    let store = dirsize_scanner::scan_path(p, &Default::default())
        .unwrap()
        .store;
    let scope = Scope::build(&store, &[], &[], true);
    let d = Detection::new(&store, &scope);
    assert_eq!(d.stats[&Profile::Ai].files, 1);
    let output = d
        .prepare(&store, &scope, &[Profile::Ai])
        .unwrap()
        .run(&Progress::default())
        .unwrap();
    assert_eq!(output[&Profile::Ai].redundant(), 0);
    let thinner = Scope::build(&store, &[], &[p.join("b.gguf")], true);
    assert_eq!(
        Detection::new(&store, &thinner).stats[&Profile::Ai].bytes,
        0
    );
}
