#![cfg(feature = "mcp")]
use dirsize_core::json::{self, Json};
use dirsize_core::temp_dir::TempDir;
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
};

struct Client {
    child: Child,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
}
impl Client {
    fn new(home: &Path, scope: &Path, flags: &[&str]) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_k-dirsize"))
            .args(["mcp", "--root"])
            .arg(scope)
            .args(flags)
            .env("HOME", home)
            .env("XDG_DATA_HOME", home.join("data"))
            .env("XDG_CONFIG_HOME", home.join("config"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        Self {
            input: child.stdin.take(),
            output: BufReader::new(child.stdout.take().unwrap()),
            child,
        }
    }
    fn rpc(&mut self, method: &str, params: Json) -> Json {
        let request = Json::obj(vec![
            ("jsonrpc", Json::str("2.0")),
            ("id", 1usize.into()),
            ("method", Json::str(method)),
            ("params", params),
        ]);
        let input = self.input.as_mut().unwrap();
        writeln!(input, "{}", request.to_string_compact()).unwrap();
        input.flush().unwrap();
        let mut line = String::new();
        self.output.read_line(&mut line).unwrap();
        json::parse(&line).unwrap().get("result").unwrap().clone()
    }
    fn cleanup(&mut self, args: Vec<(&str, Json)>) -> Result<Json, String> {
        let res = self.rpc(
            "tools/call",
            Json::obj(vec![
                ("name", Json::str("cleanup")),
                ("arguments", Json::obj(args)),
            ]),
        );
        let j = json::parse(
            res.get("content").unwrap().as_array().unwrap()[0]
                .get("text")
                .unwrap()
                .as_str()
                .unwrap(),
        )
        .unwrap();
        if res.get("isError").and_then(Json::as_bool) == Some(true) {
            Err(j.get("error").unwrap().as_str().unwrap().into())
        } else {
            Ok(j)
        }
    }
}
impl Drop for Client {
    fn drop(&mut self) {
        drop(self.input.take());
        let _ = self.child.wait();
    }
}
fn path(p: &Path) -> Json {
    Json::str(p.to_str().unwrap())
}
const SESSION: &str = "target/debug/incremental/demo-123456789abcd/s-abcdef-xyz-session";
fn cache_file(project: &Path) -> std::path::PathBuf {
    project.join(SESSION).join("dep-graph.bin")
}

fn make_old(path: &Path) {
    let mut options = fs::OpenOptions::new();
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.access_mode(0x100).custom_flags(0x02000000);
    }
    #[cfg(not(windows))]
    options.read(true);
    options
        .open(path)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(3 * 86400))
        .unwrap();
}
fn target(base: &Path, name: &str) {
    let dir = base.join(name);
    let t = dir.join("target");
    fs::create_dir_all(t.join("debug")).unwrap();
    fs::write(dir.join("Cargo.toml"), "[package]").unwrap();
    fs::write(
        t.join("CACHEDIR.TAG"),
        format!(
            "{}\n# cargo cache",
            dirsize_core::cleanup::CACHEDIR_SIGNATURE
        ),
    )
    .unwrap();
    fs::write(t.join("debug/song.MP3"), "music").unwrap();
    fs::write(t.join("debug/.cargo-lock"), "").unwrap();
    let session = dir.join(SESSION);
    fs::create_dir_all(&session).unwrap();
    fs::write(session.join("dep-graph.bin"), vec![57; 1_200_000]).unwrap();
    fs::write(session.join("query-cache.bin"), b"keep").unwrap();
    fs::write(t.join("release.exe"), b"release").unwrap();
    fs::write(t.join("settings.toml"), b"user configuration").unwrap();
    make_old(&session.join("query-cache.bin"));
    make_old(&cache_file(&dir));
    for d in session.ancestors().take(3) {
        make_old(d);
    }
}
fn get<'a>(j: &'a Json, key: &str) -> &'a Json {
    j.get(key).unwrap()
}
fn paths(j: &Json) -> &[Json] {
    get(j, "paths").as_array().unwrap()
}

#[test]
fn compact_discovery_and_stable_pages() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path();
    target(home, "a");
    target(home, "b");
    fs::create_dir_all(home.join("fake/target")).unwrap();
    let mut c = Client::new(home, home, &[]);
    let defs = c.rpc("tools/list", Json::obj(Vec::<(&str, Json)>::new()));
    let tools = get(&defs, "tools").as_array().unwrap();
    assert_eq!(tools.len(), 7);
    let def = tools
        .iter()
        .find(|t| get(t, "name").as_str() == Some("cleanup"))
        .unwrap();
    assert!(def.to_string_compact().len() < 1200);
    assert_eq!(
        get(get(def, "annotations"), "readOnlyHint").as_bool(),
        Some(true)
    );
    let preview = c
        .cleanup(vec![
            ("path", path(home)),
            ("kind", Json::str("cargo_target")),
            ("format", Json::str("list")),
            ("limit", 1usize.into()),
        ])
        .unwrap();
    let id = get(&preview, "plan_id").clone();
    assert_eq!(get(&preview, "total_candidates").as_u64(), Some(2));
    assert_eq!(get(&preview, "next_cursor").as_u64(), Some(1));
    let row = paths(&preview)[0].as_array().unwrap();
    let second = c
        .cleanup(vec![
            ("plan_id", id.clone()),
            ("format", Json::str("list")),
            ("cursor", 1usize.into()),
        ])
        .unwrap();
    assert_ne!(paths(&second)[0].as_array().unwrap()[0], row[0]);
    let tree = c
        .cleanup(vec![("plan_id", id.clone()), ("format", Json::str("tree"))])
        .unwrap();
    let leaf = get(
        get(
            get(
                get(&tree, "p"),
                row[1].as_str().unwrap().split('/').next().unwrap(),
            ),
            "p",
        ),
        "target",
    );
    let leaf = get(get(get(get(leaf, "p"), "debug"), "p"), "incremental");
    assert_eq!(get(leaf, "id"), &row[0]);
    for invalid in [
        Json::Null,
        Json::str("1"),
        Json::from(0usize),
        Json::from(999999usize),
    ] {
        assert!(c
            .cleanup(vec![
                ("plan_id", id.clone()),
                ("exclude_ids", Json::Arr(vec![invalid]))
            ])
            .is_err());
    }
    let empty = c
        .cleanup(vec![
            ("plan_id", id.clone()),
            ("include_only", Json::Arr(vec![])),
        ])
        .unwrap();
    assert_eq!(get(&empty, "total_entries").as_u64(), Some(0));
    assert!(c
        .cleanup(vec![("action", Json::str("apply")), ("plan_id", id)])
        .is_err());
    assert!(c
        .cleanup(vec![("action", Json::str("empty_trash"))])
        .is_err());
}

#[cfg(unix)]
#[test]
fn filtered_cargo_plan_preserves_exceptions_and_skips_changed_units() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path();
    for name in ["a", "b", "c"] {
        target(home, name);
    }
    let mut c = Client::new(home, home, &["--allow-trash"]);
    let r = c
        .cleanup(vec![
            ("kind", Json::str("cargo_target")),
            ("path", path(home)),
            ("format", Json::str("list")),
        ])
        .unwrap();
    let id = get(&r, "plan_id");
    let root_ids: Vec<_> = paths(&r)
        .iter()
        .map(|r| r.as_array().unwrap()[0].clone())
        .collect();
    let expanded = c
        .cleanup(vec![
            ("plan_id", id.clone()),
            ("expand", root_ids[0].clone()),
            ("format", Json::str("list")),
        ])
        .unwrap();
    assert!(paths(&expanded).iter().any(|r| r.as_array().unwrap()[1]
        .as_str()
        .unwrap()
        .ends_with("demo-123456789abcd")));
    let filtered = c
        .cleanup(vec![
            ("plan_id", id.clone()),
            ("include_only", Json::Arr(root_ids.clone())),
            ("exclude_ids", Json::Arr(vec![root_ids[2].clone()])),
            (
                "exclude_patterns",
                Json::Arr(vec![Json::str("query-*.bin")]),
            ),
        ])
        .unwrap();
    assert_ne!(get(&filtered, "plan_id"), id);
    fs::write(home.join("b/target/debug/incremental/new"), b"new").unwrap();
    let apply = || {
        vec![
            ("action", Json::str("apply")),
            ("plan_id", get(&filtered, "plan_id").clone()),
            ("format", Json::str("list")),
        ]
    };
    let out = c.cleanup(apply()).unwrap();
    assert_eq!(get(&out, "skipped_or_partial").as_u64(), Some(1));
    assert_eq!(get(&out, "total_entries").as_u64(), Some(1));
    assert!(home
        .join("a")
        .join(SESSION)
        .join("query-cache.bin")
        .exists());
    assert!(home.join("a/target/debug/song.MP3").exists());
    assert!(!cache_file(&home.join("a")).exists());
    for name in ["b", "c"] {
        assert!(cache_file(&home.join(name)).exists());
    }
    assert_eq!(c.cleanup(apply()).unwrap(), out);
    let t = c.cleanup(vec![("kind", Json::str("trash"))]).unwrap();
    assert!(c
        .cleanup(vec![
            ("action", Json::str("apply")),
            ("plan_id", get(&t, "plan_id").clone())
        ])
        .is_err());
}

#[cfg(unix)]
#[test]
fn empty_trash_only_removes_bound_items_and_preserves_metadata_for_survivors() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path();
    let trash = home.join("data/Trash");
    let files = trash.join("files");
    let info = trash.join("info");
    fs::create_dir_all(files.join("album")).unwrap();
    fs::create_dir_all(&info).unwrap();
    fs::write(files.join("album/keep.mp3"), "music").unwrap();
    for name in ["album/remove", "single"] {
        fs::write(files.join(name), vec![21; 1_200_000]).unwrap();
    }
    for name in ["album", "single"] {
        fs::write(
            info.join(format!("{name}.trashinfo")),
            format!("[Trash Info]\nPath=/{name}\n"),
        )
        .unwrap();
    }
    let mut c = Client::new(home, home, &["--allow-empty-trash"]);
    let plan = c
        .cleanup(vec![
            ("kind", Json::str("trash")),
            ("exclude_patterns", Json::Arr(vec![Json::str("*.mp3")])),
        ])
        .unwrap();
    fs::write(files.join("later"), b"stay").unwrap();
    fs::write(info.join("later.trashinfo"), b"[Trash Info]\nPath=/later\n").unwrap();
    let result = c
        .cleanup(vec![
            ("action", Json::str("apply")),
            ("plan_id", get(&plan, "plan_id").clone()),
        ])
        .unwrap();
    assert_eq!(get(&result, "total_entries").as_u64(), Some(2));
    assert!(files.join("album/keep.mp3").exists() && info.join("album.trashinfo").exists());
    assert!(files.join("later").exists() && !info.join("single.trashinfo").exists());
    let direct = c
        .cleanup(vec![("action", Json::str("empty_trash"))])
        .unwrap();
    assert_eq!(get(&direct, "total_entries").as_u64(), Some(3));
    assert_eq!(fs::read_dir(files).unwrap().count(), 0);
    assert_eq!(fs::read_dir(info).unwrap().count(), 0);
}

#[cfg(unix)]
#[test]
fn redirected_candidate_and_foreign_bins_stay_untouched() {
    use std::os::unix::fs::symlink;
    let tmp = TempDir::new().unwrap();
    let home = tmp.path();
    let scope = home.join("projects");
    target(&scope, "a");
    target(home, "outside");
    let mut c = Client::new(home, &scope, &["--allow-trash", "--allow-empty-trash"]);
    let plan = c
        .cleanup(vec![
            ("kind", Json::str("cargo_target")),
            ("path", path(&scope)),
        ])
        .unwrap();
    fs::rename(scope.join("a"), scope.join("saved")).unwrap();
    symlink(home.join("outside"), scope.join("a")).unwrap();
    let r = c
        .cleanup(vec![
            ("plan_id", get(&plan, "plan_id").clone()),
            ("action", Json::str("apply")),
        ])
        .unwrap();
    assert_eq!(get(&r, "total_entries").as_u64(), Some(0));
    assert!(cache_file(&home.join("outside")).exists());
    assert!(c
        .cleanup(vec![
            ("kind", Json::str("cargo_target")),
            ("path", path(&home.join("outside")))
        ])
        .is_err());
    fs::create_dir_all(home.join("data/Trash/files")).unwrap();
    fs::create_dir_all(home.join("data/Trash/info")).unwrap();
    fs::write(home.join("data/Trash/files/keep"), "keep").unwrap();
    fs::write(
        home.join("data/Trash/info/keep.trashinfo"),
        "[Trash Info]\nPath=/keep\n",
    )
    .unwrap();
    c.cleanup(vec![("action", Json::str("empty_trash"))])
        .unwrap();
    assert!(home.join("data/Trash/files/keep").exists());
}

#[test]
fn auto_uses_the_smaller_page_and_expansion_keeps_plan_totals() {
    let tmp = TempDir::new().unwrap();
    let shared = tmp
        .path()
        .join("a-very-long-common-directory-name-for-every-project-in-this-workspace")
        .join("a-second-deeply-shared-component-in-the-same-workspace");
    for i in 0..10 {
        target(&shared, &format!("project-{i}"));
    }
    let mut c = Client::new(tmp.path(), tmp.path(), &[]);
    let args = vec![
        ("kind", Json::str("cargo_target")),
        ("path", path(tmp.path())),
        ("format", Json::str("list")),
    ];
    let list = c.cleanup(args).unwrap();
    let id = get(&list, "plan_id").clone();
    let tree = c
        .cleanup(vec![("plan_id", id.clone()), ("format", Json::str("tree"))])
        .unwrap();
    let auto = c.cleanup(vec![("plan_id", id.clone())]).unwrap();
    assert!(tree.to_string_compact().len() < list.to_string_compact().len());
    assert_eq!(auto, tree);
    let first = paths(&list)[0].as_array().unwrap()[0].clone();
    let expanded = c
        .cleanup(vec![("plan_id", id), ("expand", first.clone())])
        .unwrap();
    assert_eq!(get(&expanded, "expanded_id"), &first);
    assert_eq!(get(&expanded, "total_mb"), get(&list, "total_mb"));
    assert_eq!(
        get(&expanded, "total_candidates"),
        get(&list, "total_candidates")
    );
    assert_eq!(get(&expanded, "children").as_u64(), Some(1));
}

#[cfg(unix)]
#[test]
fn include_one_leaf_and_replaced_trash_metadata() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path();
    target(home, "a");
    let mut c = Client::new(home, home, &["--allow-trash", "--allow-empty-trash"]);
    let root = c
        .cleanup(vec![
            ("kind", Json::str("cargo_target")),
            ("path", path(home)),
            ("format", Json::str("list")),
        ])
        .unwrap();
    let id = get(&root, "plan_id").clone();
    let children = c
        .cleanup(vec![
            ("plan_id", id.clone()),
            ("expand", paths(&root)[0].as_array().unwrap()[0].clone()),
            ("format", Json::str("list")),
        ])
        .unwrap();
    let debug = paths(&children)
        .iter()
        .find(|r| {
            r.as_array().unwrap()[1]
                .as_str()
                .unwrap()
                .ends_with("/demo-123456789abcd")
        })
        .unwrap()
        .as_array()
        .unwrap()[0]
        .clone();
    let leaves = c
        .cleanup(vec![
            ("plan_id", id.clone()),
            ("expand", debug),
            ("format", Json::str("list")),
        ])
        .unwrap();
    let session = paths(&leaves)[0].as_array().unwrap()[0].clone();
    let leaves = c
        .cleanup(vec![
            ("plan_id", id.clone()),
            ("expand", session),
            ("format", Json::str("list")),
        ])
        .unwrap();
    let file = paths(&leaves)
        .iter()
        .find(|r| {
            r.as_array().unwrap()[1]
                .as_str()
                .unwrap()
                .ends_with("/dep-graph.bin")
        })
        .unwrap()
        .as_array()
        .unwrap()[0]
        .clone();
    let response = c
        .cleanup(vec![
            ("action", Json::str("apply")),
            ("plan_id", id),
            ("include_only", Json::Arr(vec![file])),
        ])
        .unwrap();
    assert_eq!(get(&response, "total_entries").as_u64(), Some(1));
    assert!(home.join("a/target/CACHEDIR.TAG").exists());
    assert!(home.join("a/target/debug/song.MP3").exists());
    let trash = c.cleanup(vec![("kind", Json::str("trash"))]).unwrap();
    fs::write(
        home.join("data/Trash/info/dep-graph.bin.trashinfo"),
        "[Trash Info]\nPath=/changed\n",
    )
    .unwrap();
    let skipped = c
        .cleanup(vec![
            ("action", Json::str("apply")),
            ("plan_id", get(&trash, "plan_id").clone()),
        ])
        .unwrap();
    assert_eq!(get(&skipped, "skipped_or_partial").as_u64(), Some(1));
    assert!(home.join("data/Trash/files/dep-graph.bin").exists());
}

#[cfg(unix)]
#[test]
fn action_log_filters_paths_before_taking_the_limit() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path();
    let scope = home.join("scope");
    fs::create_dir(&scope).unwrap();
    let scope = scope.canonicalize().unwrap();
    let dir = home.join("data/k-dirsize");
    fs::create_dir_all(&dir).unwrap();
    let row = |src: &Path, dst: &Path| {
        format!(
            "2026-01-01\tMOVE\t10\t1\t{}\t{}\n",
            src.display(),
            dst.display()
        )
    };
    fs::write(
        dir.join("actions.log"),
        row(&scope.join("in-a"), &scope.join("in-b"))
            + &row(&scope.join("hidden-source"), &home.join("outside"))
            + &row(&home.join("outside"), &scope),
    )
    .unwrap();
    let mut c = Client::new(home, &scope, &[]);
    let r = c.rpc(
        "tools/call",
        Json::obj(vec![
            ("name", Json::str("action_log")),
            ("arguments", Json::obj(vec![("limit", 1usize.into())])),
        ]),
    );
    let text = get(&get(&r, "content").as_array().unwrap()[0], "text")
        .as_str()
        .unwrap();
    assert!(text.contains("in-a") && !text.contains("outside") && !text.contains("hidden-source"));
}

#[cfg(unix)]
#[test]
fn whole_mb_threshold_binds_plan_but_direct_empty_includes_small_items() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path();
    let bin = home.join("data/Trash");
    let files = bin.join("files");
    let info = bin.join("info");
    fs::create_dir_all(files.join("album")).unwrap();
    fs::create_dir_all(&info).unwrap();
    for name in ["album", "small", "large"] {
        fs::write(
            info.join(format!("{name}.trashinfo")),
            format!("[Trash Info]\nPath=/{name}\n"),
        )
        .unwrap();
    }
    fs::write(files.join("small"), b"keep in ordinary plans").unwrap();
    fs::write(files.join("large"), vec![1; 1_600_000]).unwrap();
    for name in ["album/a.o", "album/b.mp3"] {
        fs::write(files.join(name), vec![3; 800_000]).unwrap();
    }
    let mut c = Client::new(home, home, &["--allow-empty-trash"]);
    let list = c
        .cleanup(vec![
            ("kind", Json::str("trash")),
            ("format", Json::str("list")),
        ])
        .unwrap();
    let id = get(&list, "plan_id").clone();
    assert_eq!(get(&list, "total_candidates").as_u64(), Some(2));
    assert_eq!(get(&list, "total_mb").as_u64(), Some(3));
    assert!(list.get("total_bytes").is_none());
    assert!(paths(&list)
        .iter()
        .all(|r| r.as_array().unwrap()[2].as_u64() == Some(1)));
    let album = paths(&list)
        .iter()
        .map(|r| r.as_array().unwrap())
        .find(|r| r[1].as_str().unwrap().ends_with("/album"))
        .unwrap()[0]
        .clone();
    let tree = c
        .cleanup(vec![("plan_id", id.clone()), ("format", Json::str("tree"))])
        .unwrap();
    let node = get(get(get(&tree, "p"), "home"), "p").get("album").unwrap();
    assert_eq!(get(node, "mb").as_u64(), Some(1));
    assert!(node.get("bytes").is_none());
    let partial = c
        .cleanup(vec![
            ("plan_id", id.clone()),
            ("include_only", Json::Arr(vec![album])),
            ("exclude_patterns", Json::Arr(vec![Json::str("*.mp3")])),
        ])
        .unwrap();
    assert_eq!(get(&partial, "total_candidates").as_u64(), Some(0));
    let none = c
        .cleanup(vec![
            ("action", Json::str("apply")),
            ("plan_id", get(&partial, "plan_id").clone()),
        ])
        .unwrap();
    assert_eq!(get(&none, "total_entries").as_u64(), Some(0));
    assert!(files.join("album/a.o").exists());

    let applied = c
        .cleanup(vec![("action", Json::str("apply")), ("plan_id", id)])
        .unwrap();
    assert_eq!(get(&applied, "total_mb").as_u64(), Some(3));
    assert!(applied.get("observed_free_delta").is_none());
    assert!(files.join("small").exists());
    let emptied = c
        .cleanup(vec![("action", Json::str("empty_trash"))])
        .unwrap();
    assert_eq!(get(&emptied, "total_mb").as_u64(), Some(0));
    assert_eq!(get(&emptied, "total_entries").as_u64(), Some(1));
    assert!(!files.join("small").exists());
}

#[test]
fn explicit_scope_is_not_itself_a_trash_target() {
    let tmp = TempDir::new().unwrap();
    let scope = tmp.path().join("allowed");
    fs::create_dir(&scope).unwrap();
    fs::write(scope.join("keep.txt"), "original").unwrap();
    let mut c = Client::new(tmp.path(), &scope, &["--allow-trash"]);
    let result = c.rpc(
        "tools/call",
        Json::obj(vec![
            ("name", Json::str("move_to_trash")),
            (
                "arguments",
                Json::obj(vec![("paths", Json::Arr(vec![path(&scope)]))]),
            ),
        ]),
    );
    assert_eq!(get(&result, "isError").as_bool(), Some(true));
    assert_eq!(fs::read(scope.join("keep.txt")).unwrap(), b"original");
}

#[test]
fn cargo_grant_needs_scope_and_rejects_broader_grants() {
    let tmp = TempDir::new().unwrap();
    let dir = tmp.path().to_str().unwrap();
    for args in [
        vec![],
        vec!["--root", dir, "--allow-trash"],
        vec!["--root", dir, "--allow-empty-trash"],
    ] {
        assert!(!Command::new(env!("CARGO_BIN_EXE_k-dirsize"))
            .args(["mcp", "--allow-cargo-trash"])
            .args(args)
            .stdin(Stdio::null())
            .status()
            .unwrap()
            .success());
    }
}

#[cfg(unix)]
#[test]
fn cargo_only_grant_cannot_trash_arbitrary_paths_or_empty_bins() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path();
    target(home, "inside");
    target(home, "outside");
    let scope = home.join("inside");
    let mut c = Client::new(home, &scope, &["--allow-cargo-trash"]);
    let list = c.rpc("tools/list", Json::obj(Vec::<(&str, Json)>::new()));
    assert!(!list.to_string_compact().contains("move_to_trash"));
    assert!(c
        .cleanup(vec![("action", Json::str("empty_trash"))])
        .is_err());
    assert!(c
        .cleanup(vec![
            ("kind", Json::str("cargo_target")),
            ("path", path(home))
        ])
        .is_err());
    let r = c
        .cleanup(vec![
            ("kind", Json::str("cargo_target")),
            ("path", path(&scope)),
        ])
        .unwrap();
    c.cleanup(vec![
        ("action", Json::str("apply")),
        ("plan_id", get(&r, "plan_id").clone()),
    ])
    .unwrap();
    assert!(!scope.join("target/debug/incremental").exists());
    for name in [
        "target/release.exe",
        "target/settings.toml",
        "target/debug/song.MP3",
        "target/CACHEDIR.TAG",
    ] {
        assert!(scope.join(name).exists());
    }
    assert!(cache_file(&home.join("outside")).is_file());
    assert!(scope.join("Cargo.toml").is_file());
}

#[cfg(target_os = "linux")]
#[test]
fn new_exception_after_preview_blocks_cargo_grant() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path();
    target(home, "work");
    let mut c = Client::new(home, home, &["--allow-cargo-trash"]);
    let r = c
        .cleanup(vec![
            ("kind", Json::str("cargo_target")),
            ("path", path(home)),
        ])
        .unwrap();
    let directory = home.join("config/k-dirsize");
    fs::create_dir_all(&directory).unwrap();
    let nested = home.join("work/target/debug");
    fs::write(
        directory.join("settings.conf"),
        format!("cleanup_ignore={}\n", path(&nested).to_string_compact()),
    )
    .unwrap();
    assert!(c
        .cleanup(vec![
            ("action", Json::str("apply")),
            ("plan_id", get(&r, "plan_id").clone())
        ])
        .is_err());
    let fresh = c
        .cleanup(vec![
            ("kind", Json::str("cargo_target")),
            ("path", path(home)),
        ])
        .unwrap();
    assert_eq!(get(&fresh, "total_candidates").as_u64(), Some(0));
    assert!(cache_file(&home.join("work")).is_file());
}

#[test]
fn cargo_keeps_recent_mixed_and_backup_trees_out_of_the_plan() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path();
    for name in ["recent", "mixed", "backup/demo", "Sicherung/demo", "ok"] {
        target(home, name);
    }
    fs::write(cache_file(&home.join("recent")), vec![1; 1_200_000]).unwrap();
    let mixed = home.join("mixed").join(SESSION);
    fs::write(mixed.join("settings.json"), b"private").unwrap();
    make_old(&mixed.join("settings.json"));
    make_old(&mixed);
    let mut c = Client::new(home, home, &[]);
    let plan = c
        .cleanup(vec![
            ("kind", Json::str("cargo_target")),
            ("path", path(home)),
            ("format", Json::str("list")),
        ])
        .unwrap();
    assert_eq!(get(&plan, "risk").as_str(), Some("low"));
    assert_eq!(paths(&plan).len(), 1);
    assert_eq!(
        paths(&plan)[0].as_array().unwrap()[1].as_str(),
        Some("ok/target/debug/incremental")
    );
    let withheld = get(&plan, "withheld");
    assert_eq!(get(withheld, "recent").as_u64(), Some(1));
    assert_eq!(get(withheld, "review").as_u64(), Some(1));
}

#[cfg(unix)]
#[test]
fn cargo_lock_acquired_after_preview_blocks_apply() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path();
    target(home, "project");
    let mut c = Client::new(home, home, &["--allow-cargo-trash"]);
    let plan = c
        .cleanup(vec![
            ("kind", Json::str("cargo_target")),
            ("path", path(home)),
        ])
        .unwrap();
    assert_eq!(get(&plan, "total_candidates").as_u64(), Some(1));
    let lock = fs::File::open(home.join("project/target/debug/.cargo-lock")).unwrap();
    lock.lock().unwrap();
    let r = c
        .cleanup(vec![
            ("plan_id", get(&plan, "plan_id").clone()),
            ("action", Json::str("apply")),
        ])
        .unwrap();
    assert_eq!(get(&r, "total_entries").as_u64(), Some(0));
    assert!(cache_file(&home.join("project")).is_file());
    drop(lock);
}

#[cfg(unix)]
#[test]
fn cargo_excludes_linked_cache_and_ignores_cache_tag_inside_disabled_venv() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path();
    target(home, "demo");
    let cache = home.join("demo").join(SESSION);
    std::os::unix::fs::symlink(home.join("demo/Cargo.toml"), cache.join("metadata.rmeta")).unwrap();
    let venv = home.join("python-env");
    fs::create_dir(&venv).unwrap();
    fs::write(venv.join("pyvenv.cfg"), b"").unwrap();
    fs::write(
        venv.join("CACHEDIR.TAG"),
        dirsize_core::cleanup::CACHEDIR_SIGNATURE,
    )
    .unwrap();
    fs::write(venv.join("data"), vec![1; 1_200_000]).unwrap();
    let mut c = Client::new(home, home, &["--allow-cargo-trash"]);
    for kind in ["cargo_target", "suggestions"] {
        let r = c
            .cleanup(vec![("kind", Json::str(kind)), ("path", path(home))])
            .unwrap();
        assert_eq!(get(&r, "total_candidates").as_u64(), Some(0));
        if kind == "suggestions" {
            assert!(r.get("plan_id").is_none());
        }
    }
    assert!(c
        .cleanup(vec![
            ("action", Json::str("apply")),
            ("kind", Json::str("suggestions")),
            ("path", path(home))
        ])
        .is_err());
}

#[test]
fn active_parent_survives_more_than_four_distinct_previews() {
    let tmp = TempDir::new().unwrap();
    let mut c = Client::new(tmp.path(), tmp.path(), &[]);
    for i in 0..7 {
        target(tmp.path(), &format!("proj-{i}"));
    }
    let base = c
        .cleanup(vec![
            ("kind", Json::str("cargo_target")),
            ("path", path(tmp.path())),
            ("format", Json::str("list")),
        ])
        .unwrap();
    let id = get(&base, "plan_id").clone();
    assert_eq!(paths(&base).len(), 7);
    for row in paths(&base) {
        let subset = c
            .cleanup(vec![
                ("plan_id", id.clone()),
                (
                    "include_only",
                    Json::Arr(vec![row.as_array().unwrap()[0].clone()]),
                ),
            ])
            .unwrap();
        assert_eq!(get(&subset, "total_candidates").as_u64(), Some(1));
    }
    let all = c.cleanup(vec![("plan_id", id)]).unwrap();
    assert_eq!(get(&all, "total_candidates").as_u64(), Some(7));
}

#[test]
fn direct_trash_cannot_bypass_cargo_or_backup_protection() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path();
    target(home, "proj");
    fs::create_dir(home.join("Backup")).unwrap();
    let mut c = Client::new(home, home, &["--allow-trash"]);
    for relative in [
        "proj/target",
        "proj/target/settings.toml",
        "proj/target/release.exe",
        "Backup",
    ] {
        let file = home.join(relative);
        let result = c.rpc(
            "tools/call",
            Json::obj(vec![
                ("name", Json::str("move_to_trash")),
                (
                    "arguments",
                    Json::obj(vec![("paths", Json::Arr(vec![path(&file)]))]),
                ),
            ]),
        );
        assert_eq!(get(&result, "isError").as_bool(), Some(true));
        assert!(file.exists());
    }
}

#[test]
fn cargo_counts_internal_links_once_after_filters_and_skips_external_links() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path();
    target(home, "a");
    let dir = home.join("a").join(SESSION);
    let primary = dir.join("dep-graph.bin");
    fs::remove_file(dir.join("query-cache.bin")).unwrap();
    fs::hard_link(&primary, dir.join("query-cache.bin")).unwrap();
    fs::write(home.join("keep"), vec![2u8; 2_400_000]).unwrap();
    fs::hard_link(home.join("keep"), dir.join("metadata.rmeta")).unwrap();
    make_old(&dir.join("metadata.rmeta"));
    make_old(&dir);
    let mut c = Client::new(home, home, &["--allow-cargo-trash"]);
    let preview = c
        .cleanup(vec![
            ("kind", Json::str("cargo_target")),
            ("path", path(home)),
        ])
        .unwrap();
    assert_eq!(get(&preview, "total_mb").as_u64(), Some(1), "{preview:?}");
    let id = get(&preview, "plan_id").clone();
    let excluded = c
        .cleanup(vec![
            ("plan_id", id.clone()),
            ("exclude_patterns", Json::Arr(vec![Json::str("query-*")])),
        ])
        .unwrap();
    assert_eq!(get(&excluded, "total_candidates").as_u64(), Some(0));
    assert_eq!(get(&excluded, "total_mb").as_u64(), Some(0));
    #[cfg(unix)]
    {
        let result = c
            .cleanup(vec![("action", Json::str("apply")), ("plan_id", id)])
            .unwrap();
        assert_eq!(get(&result, "total_mb").as_u64(), Some(1));
        assert_eq!(get(&result, "skipped_or_partial").as_u64(), Some(0));
        assert!(!primary.exists());
        assert_eq!(fs::read(home.join("keep")).unwrap(), vec![2u8; 2_400_000]);
    }
}

#[cfg(unix)]
#[test]
fn trash_counts_only_successfully_removed_link_groups() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path();
    let dir = home.join("data/Trash/files/shared");
    let info = home.join("data/Trash/info");
    fs::create_dir_all(&dir).unwrap();
    fs::create_dir_all(&info).unwrap();
    fs::write(
        info.join("shared.trashinfo"),
        "[Trash Info]\nPath=/shared\n",
    )
    .unwrap();
    fs::write(dir.join("a"), vec![4u8; 2_200_000]).unwrap();
    fs::hard_link(dir.join("a"), dir.join("b")).unwrap();
    let mut c = Client::new(home, home, &["--allow-empty-trash"]);
    let preview = c.cleanup(vec![("kind", Json::str("trash"))]).unwrap();
    assert_eq!(get(&preview, "total_mb").as_u64(), Some(2));
    let result = c
        .cleanup(vec![
            ("action", Json::str("apply")),
            ("plan_id", get(&preview, "plan_id").clone()),
        ])
        .unwrap();
    assert_eq!(get(&result, "total_mb").as_u64(), Some(2), "{result:?}");
    assert!(!dir.exists());
}

#[cfg(unix)]
#[test]
fn trash_link_totals_span_candidates_but_reject_changes_after_preview() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path();
    let files = home.join("data/Trash/files");
    let info = home.join("data/Trash/info");
    fs::create_dir_all(&info).unwrap();
    for dir in ["one", "two"] {
        fs::create_dir_all(files.join(dir)).unwrap();
        fs::write(files.join(dir).join("unique"), vec![5u8; 1_100_000]).unwrap();
        fs::write(
            info.join(format!("{dir}.trashinfo")),
            format!("[Trash Info]\nPath=/{dir}\n"),
        )
        .unwrap();
    }
    fs::write(files.join("one/shared"), vec![3u8; 2_100_000]).unwrap();
    fs::hard_link(files.join("one/shared"), files.join("two/shared")).unwrap();
    let mut c = Client::new(home, home, &["--allow-empty-trash"]);
    let p = c
        .cleanup(vec![
            ("kind", Json::str("trash")),
            ("format", Json::str("list")),
        ])
        .unwrap();
    assert_eq!(get(&p, "total_mb").as_u64(), Some(4));
    let subset = c
        .cleanup(vec![
            ("plan_id", get(&p, "plan_id").clone()),
            (
                "include_only",
                Json::Arr(vec![paths(&p)[0].as_array().unwrap()[0].clone()]),
            ),
        ])
        .unwrap();
    assert_eq!(get(&subset, "total_mb").as_u64(), Some(1));
    fs::hard_link(files.join("two/shared"), home.join("outside")).unwrap();
    let out = c
        .cleanup(vec![
            ("action", Json::str("apply")),
            ("plan_id", get(&p, "plan_id").clone()),
        ])
        .unwrap();
    assert_eq!(get(&out, "skipped_or_partial").as_u64(), Some(2));
    assert_eq!(get(&out, "total_entries").as_u64(), Some(0));
    assert!(files.join("one/unique").exists() && files.join("two/unique").exists());
    fs::remove_file(home.join("outside")).unwrap();
    let out = c
        .cleanup(vec![("action", Json::str("empty_trash"))])
        .unwrap();
    assert_eq!(get(&out, "total_mb").as_u64(), Some(4), "{out:?}");
    assert_eq!(get(&out, "skipped_or_partial").as_u64(), Some(0));
}

#[cfg(unix)]
#[test]
fn suggestions_accept_home_alias_but_still_refuse_sensitive_children() {
    let t = TempDir::new().unwrap();
    let real = t.path().join("real");
    let alias = t.path().join("home");
    fs::create_dir_all(real.join(".ssh")).unwrap();
    std::os::unix::fs::symlink(&real, &alias).unwrap();
    let mut c = Client::new(&alias, &alias, &[]);
    let ask = |p: &Path| vec![("kind", Json::str("suggestions")), ("path", path(p))];
    assert!(c.cleanup(ask(&alias)).is_ok());
    assert!(c.cleanup(ask(&alias.join(".ssh"))).is_err());
}
