use super::json_file::{invalid, number, read_v1, string};
use dirsize_core::{json::Json, NodeId, TreeStore};
use dirsize_scanner::filesystem_space;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Write};
use std::path::Path;

#[derive(Debug, PartialEq, Eq, Clone, Copy, Default)]
pub struct Totals {
    pub logical: u64,
    pub allocated: u64,
    pub files: u32,
}

#[derive(Debug)]
pub struct Snapshot {
    pub utc: String,
    pub root: String,
    pub backend: String,
    pub elevated: bool,
    pub excludes: Vec<String>,
    pub errors: u64,
    pub volume: Option<Volume>,
    directories: BTreeMap<String, Totals>,
}

#[derive(Debug)]
pub struct Volume {
    pub total: u64,
    pub used: u64,
    pub available: u64,
}

fn elevated() -> bool {
    #[cfg(windows)]
    {
        #[link(name = "shell32")]
        extern "system" {
            fn IsUserAnAdmin() -> i32;
        }
        unsafe { IsUserAnAdmin() != 0 }
    }
    #[cfg(unix)]
    {
        unsafe { libc::geteuid() == 0 }
    }
    #[cfg(not(any(windows, unix)))]
    {
        false
    }
}

// Escape only exceptional names, so snapshots stay readable without merging distinct OS paths.
fn path_key(path: &Path) -> String {
    if let Some(s) = path.to_str() {
        return if s.starts_with('~') {
            format!("~{s}")
        } else {
            s.to_owned()
        };
    }
    let bytes = path.as_os_str().as_encoded_bytes();
    let mut key = String::from("~hex:");
    use std::fmt::Write;
    for byte in bytes {
        write!(key, "{byte:02x}").unwrap();
    }
    key
}

/// Settings that affect which entries can contribute to a directory total.
pub fn scan_scope(
    options: &dirsize_scanner::ScanOptions,
    excludes: &[dirsize_core::exclude::ExcludeEntry],
) -> Vec<String> {
    let mut scope: Vec<_> = excludes.iter().map(|e| e.to_config_value()).collect();
    scope.extend([
        format!("one_file_system={}", options.one_file_system),
        format!("skip_pseudo_fs={}", options.skip_pseudo_fs),
    ]);
    scope
}

pub fn capture(
    store: &TreeStore,
    backend: &str,
    errors: u64,
    mut excludes: Vec<String>,
) -> io::Result<Snapshot> {
    let root = store.root_path();
    let mut directories = BTreeMap::new();
    for index in 0..store.len() {
        let id = NodeId(index as u32);
        let Some(n) = store.get(id) else { continue };
        if !n.is_dir() || n.is_deleted() || store.is_excluded(id) {
            continue;
        }
        let path = store.full_path(id);
        let rel = path.strip_prefix(root).map_err(io::Error::other)?;
        let key = if id == NodeId::ROOT {
            ".".into()
        } else {
            path_key(rel)
        };
        directories.insert(
            key,
            Totals {
                logical: n.logical_size,
                allocated: n.allocated_size,
                files: n.file_count,
            },
        );
    }
    excludes.sort();
    Ok(Snapshot {
        utc: dirsize_core::report::filename_timestamp(),
        root: path_key(&std::fs::canonicalize(root)?),
        backend: backend.into(),
        elevated: elevated(),
        excludes,
        errors,
        directories,
        volume: filesystem_space(root).map(|v| Volume {
            total: v.total_bytes,
            used: v.used_bytes,
            available: v.free_bytes,
        }),
    })
}

impl Snapshot {
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let excludes = Json::Arr(self.excludes.iter().map(Json::str).collect());
        let volume = self.volume.as_ref().map_or(Json::Null, |v| {
            Json::obj(vec![
                ("total", v.total.into()),
                ("used", v.used.into()),
                ("available", v.available.into()),
            ])
        });
        super::save_new(path, |out| {
            write!(
                out,
                r#"{{"version":1,"utc":{},"root":{},"backend":{},"elevated":{},"errors":{},"excludes":{},"volume":{},"directories":{{"#,
                Json::str(&self.utc).to_string_compact(),
                Json::str(&self.root).to_string_compact(),
                Json::str(&self.backend).to_string_compact(),
                self.elevated,
                self.errors,
                excludes.to_string_compact(),
                volume.to_string_compact()
            )?;
            for (index, (name, totals)) in self.directories.iter().enumerate() {
                if index > 0 {
                    out.write_all(b",")?;
                }
                write!(
                    out,
                    r#"{}:{{"logical":{},"allocated":{},"files":{}}}"#,
                    Json::str(name).to_string_compact(),
                    totals.logical,
                    totals.allocated,
                    totals.files
                )?;
            }
            out.write_all(b"}}")
        })
    }
    pub fn open(path: &Path) -> io::Result<Self> {
        let mut doc = read_v1(path)?;
        let Json::Obj(fields) = &mut doc else {
            return Err(invalid("snapshot"));
        };
        let pos = fields
            .iter()
            .position(|(key, _)| key == "directories")
            .ok_or_else(|| invalid("directories"))?;
        let Json::Obj(entries) = fields.swap_remove(pos).1 else {
            return Err(invalid("directories"));
        };
        let mut directories = BTreeMap::new();
        for (name, totals) in entries {
            directories.insert(
                name,
                Totals {
                    logical: number(&totals, "logical")?,
                    allocated: number(&totals, "allocated")?,
                    files: number(&totals, "files")?
                        .try_into()
                        .map_err(io::Error::other)?,
                },
            );
        }
        if !directories.contains_key(".") {
            return Err(invalid("directories"));
        }
        let volume = match doc.get("volume") {
            None | Some(Json::Null) => None,
            Some(v) => Some(Volume {
                total: number(v, "total")?,
                used: number(v, "used")?,
                available: number(v, "available")?,
            }),
        };
        let excludes = doc
            .get("excludes")
            .and_then(Json::as_array)
            .ok_or_else(|| invalid("excludes"))?
            .iter()
            .map(|v| {
                v.as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| invalid("excludes"))
            })
            .collect::<io::Result<_>>()?;
        Ok(Self {
            utc: string(&doc, "utc")?.into(),
            root: string(&doc, "root")?.into(),
            backend: string(&doc, "backend")?.into(),
            elevated: doc
                .get("elevated")
                .and_then(Json::as_bool)
                .ok_or_else(|| invalid("elevated"))?,
            errors: number(&doc, "errors")?,
            excludes,
            volume,
            directories,
        })
    }
}

pub struct Delta<'a> {
    pub path: &'a str,
    pub status: &'static str,
    pub allocated: i128,
    pub logical: i128,
    pub files: i64,
}

pub fn compare<'a>(before: &'a Snapshot, after: &'a Snapshot) -> io::Result<Vec<Delta<'a>>> {
    if before.root != after.root {
        return Err(io::Error::other(
            "Verschiedene Scanwurzeln / Different scan roots",
        ));
    }
    let keys: BTreeSet<_> = before
        .directories
        .keys()
        .chain(after.directories.keys())
        .collect();
    let mut result = Vec::new();
    for key in keys {
        let a = before.directories.get(key);
        let b = after.directories.get(key);
        if a == b {
            continue;
        }
        let (old, new) = (
            a.copied().unwrap_or_default(),
            b.copied().unwrap_or_default(),
        );
        let allocated = i128::from(new.allocated) - i128::from(old.allocated);
        let logical = i128::from(new.logical) - i128::from(old.logical);
        let status = match (a, b) {
            (None, _) => "new",
            (_, None) => "removed",
            _ if allocated > 0 => "grew",
            _ if allocated < 0 => "shrank",
            _ => "changed",
        };
        result.push(Delta {
            path: key,
            status,
            allocated,
            logical,
            files: i64::from(new.files) - i64::from(old.files),
        });
    }
    result.sort_by_key(|row| {
        (
            std::cmp::Reverse(row.allocated.abs()),
            std::cmp::Reverse(row.logical.abs()),
            row.path,
        )
    });
    Ok(result)
}

pub fn comparison_text(before: &Snapshot, after: &Snapshot) -> io::Result<String> {
    use std::fmt::Write;
    let deltas = compare(before, after)?;
    let mut report = String::new();
    for snap in [before, after] {
        writeln!(
            report,
            "{}  {}  backend={}  admin={}  errors={}  excludes={:?}",
            snap.utc, snap.root, snap.backend, snap.elevated, snap.errors, snap.excludes
        )
        .unwrap();
        if let Some(v) = &snap.volume {
            writeln!(
                report,
                "Volume (B)  total={}  used={}  available={}",
                v.total, v.used, v.available
            )
            .unwrap();
        }
    }
    if before.backend != after.backend
        || before.elevated != after.elevated
        || before.excludes != after.excludes
        || before.errors != 0
        || after.errors != 0
    {
        writeln!(
            report,
            "Scanumfang prüfen / Check scan coverage before interpreting differences."
        )
        .unwrap();
    }
    writeln!(
        report,
        "Status\tΔ allocated (B)\tΔ logical (B)\tΔ files\tDirectory"
    )
    .unwrap();
    for row in deltas {
        writeln!(
            report,
            "{}\t{:+}\t{:+}\t{:+}\t{}",
            row.status, row.allocated, row.logical, row.files, row.path
        )
        .unwrap();
    }
    Ok(report)
}
