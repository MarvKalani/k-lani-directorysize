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
    fs::write(t.join("debug/demo.o"), vec![57; 1_200_000]).unwrap();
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
        .ends_with("debug")));
    let filtered = c
        .cleanup(vec![
            ("plan_id", id.clone()),
            ("include_only", Json::Arr(root_ids.clone())),
            ("exclude_ids", Json::Arr(vec![root_ids[2].clone()])),
            ("exclude_patterns", Json::Arr(vec![Json::str("*.mp3")])),
        ])
        .unwrap();
    assert_ne!(get(&filtered, "plan_id"), id);
    fs::write(home.join("b/target/debug/new"), b"new").unwrap();
    let apply = || {
        vec![
            ("action", Json::str("apply")),
            ("plan_id", get(&filtered, "plan_id").clone()),
            ("format", Json::str("list")),
        ]
    };
    let out = c.cleanup(apply()).unwrap();
    assert_eq!(get(&out, "skipped_or_partial").as_u64(), Some(1));
    assert_eq!(get(&out, "total_entries").as_u64(), Some(2));
    assert!(home.join("a/target/debug/song.MP3").exists());
    assert!(!home.join("a/target/debug/demo.o").exists());
    for name in ["b", "c"] {
        assert!(home.join(name).join("target/debug/demo.o").exists());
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
    assert!(home.join("outside/target/debug/demo.o").exists());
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
    assert_eq!(get(&expanded, "children").as_u64(), Some(2));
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
                .ends_with("/debug")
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
    let file = paths(&leaves)
        .iter()
        .find(|r| {
            r.as_array().unwrap()[1]
                .as_str()
                .unwrap()
                .ends_with("/demo.o")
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
        home.join("data/Trash/info/demo.o.trashinfo"),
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
    assert!(home.join("data/Trash/files/demo.o").exists());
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
