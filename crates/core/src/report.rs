use crate::{format_iso_date_utc, NodeId, TreeStore};
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

/// Sortable UTC timestamp suitable for a report filename on all supported platforms.
pub fn filename_timestamp() -> String {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let date = crate::format_utc_datetime(elapsed.as_secs(), 'T').replace(':', "-");
    format!("{date}.{:03}Z", elapsed.subsec_millis())
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileFilter {
    pub extension: String,
    pub min_mib: u64,
    pub min_age_days: u32,
}

impl FileFilter {
    pub fn largest(
        &self,
        store: &TreeStore,
        root: NodeId,
        limit: usize,
        allocated: bool,
    ) -> Vec<NodeId> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;
        self.largest_with(store, root, limit, allocated, now, |_, _| true)
    }

    pub fn largest_with(
        &self,
        store: &TreeStore,
        root: NodeId,
        limit: usize,
        allocated: bool,
        now: i64,
        mut include: impl FnMut(NodeId, &crate::Node) -> bool,
    ) -> Vec<NodeId> {
        let ext = self.extension.trim();
        let ext = ext
            .strip_prefix("*.")
            .or_else(|| ext.strip_prefix('.'))
            .unwrap_or(ext)
            .as_bytes();
        let cutoff = now.saturating_sub(i64::from(self.min_age_days) * 86_400);
        store.top_files_matching(root, limit, allocated, |id, node, bytes| {
            if !include(id, node) {
                return false;
            }
            if (bytes >> 20) < self.min_mib
                || (self.min_age_days > 0 && (node.mtime_secs == 0 || node.mtime_secs > cutoff))
            {
                return false;
            }
            if ext.is_empty() {
                return true;
            }
            let name = store.name_bytes(id);
            name.len() > ext.len()
                && name[name.len() - ext.len() - 1] == b'.'
                && name[name.len() - ext.len()..].eq_ignore_ascii_case(ext)
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ReportFormat {
    Csv,
    Html,
}

impl ReportFormat {
    pub fn from_path(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?;
        if ext.eq_ignore_ascii_case("csv") {
            Some(Self::Csv)
        } else if ext.eq_ignore_ascii_case("html") {
            Some(Self::Html)
        } else {
            None
        }
    }

    pub fn save_new(
        self,
        path: &Path,
        store: &TreeStore,
        root: NodeId,
        rows: &[NodeId],
        de: bool,
    ) -> io::Result<()> {
        let mut out = BufWriter::new(File::create_new(path)?);
        let result = self
            .write_to(&mut out, store, root, rows, de)
            .and_then(|_| out.flush());
        drop(out);
        if result.is_err() {
            let _ = fs::remove_file(path);
        }
        result
    }

    fn write_to(
        self,
        out: &mut impl Write,
        store: &TreeStore,
        root: NodeId,
        rows: &[NodeId],
        de: bool,
    ) -> io::Result<()> {
        self.write_columns(out, store, root, rows, de, &Column::ALL)
    }

    pub fn write_columns(
        self,
        out: &mut impl Write,
        store: &TreeStore,
        root: NodeId,
        rows: &[NodeId],
        de: bool,
        columns: &[Column],
    ) -> io::Result<()> {
        match self {
            Self::Csv => {
                write!(
                    out,
                    "\u{feff}{}\r\n",
                    columns
                        .iter()
                        .map(|c| c.key())
                        .collect::<Vec<_>>()
                        .join(",")
                )?;
            }
            Self::Html => {
                let (lang, title) = if de {
                    ("de", "Top-Dateien")
                } else {
                    ("en", "Top files")
                };
                let scope = escape_html(&store.full_path(root).to_string_lossy());
                write!(out, "<!doctype html><html lang=\"{lang}\"><meta charset=\"utf-8\"><title>{title}</title><style>@page{{size:A4 landscape;margin:12mm}}body{{font:1rem system-ui}}table{{border-collapse:collapse;width:100%}}td,th{{text-align:left;padding:.4em;border-bottom:1px solid #ccc;overflow-wrap:anywhere}}tr{{break-inside:avoid}}</style><h1>{title}</h1><p>{scope}</p><table><thead><tr>")?;
                for c in columns {
                    write!(out, "<th>{}</th>", c.label(de))?
                }
                writeln!(out, "</tr></thead><tbody>")?;
            }
        }
        for &id in rows {
            let Some(n) = store.get(id) else { continue };
            if self == Self::Html {
                write!(out, "<tr>")?
            }
            for (index, c) in columns.iter().enumerate() {
                let value = c.value(store, id, n);
                match self {
                    Self::Html => write!(out, "<td>{}</td>", escape_html(&value))?,
                    Self::Csv => {
                        if index != 0 {
                            write!(out, ",")?
                        }
                        if *c == Column::Path {
                            let prefix = if value.trim_start().starts_with(['=', '+', '-', '@']) {
                                "'"
                            } else {
                                ""
                            };
                            write!(out, "\"{prefix}{}\"", value.replace('"', "\"\""))?;
                        } else {
                            write!(out, "{value}")?
                        }
                    }
                }
            }
            match self {
                Self::Csv => write!(out, "\r\n")?,
                Self::Html => writeln!(out, "</tr>")?,
            }
        }
        if self == Self::Html {
            writeln!(out, "</tbody></table></html>")?
        }
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Column {
    Path,
    Logical,
    Allocated,
    Modified,
}

impl Column {
    pub const ALL: [Column; 4] = [Self::Path, Self::Logical, Self::Allocated, Self::Modified];

    pub fn key(self) -> &'static str {
        match self {
            Self::Path => "path",
            Self::Logical => "logical_bytes",
            Self::Allocated => "allocated_bytes",
            Self::Modified => "modified_utc",
        }
    }
    pub fn label(self, de: bool) -> &'static str {
        match (self, de) {
            (Self::Path, true) => "Pfad",
            (Self::Path, false) => "Path",
            (Self::Logical, true) => "Logisch (Bytes)",
            (Self::Logical, false) => "Logical bytes",
            (Self::Allocated, true) => "Belegt (Bytes)",
            (Self::Allocated, false) => "Allocated bytes",
            (Self::Modified, true) => "Geändert (UTC)",
            (Self::Modified, false) => "Modified (UTC)",
        }
    }
    pub fn value(self, store: &TreeStore, id: NodeId, n: &crate::Node) -> String {
        match self {
            Self::Path => store.full_path(id).to_string_lossy().into_owned(),
            Self::Logical => n.logical_size.to_string(),
            Self::Allocated => n.allocated_size.to_string(),
            Self::Modified => format_iso_date_utc(n.mtime_secs),
        }
    }
}
fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::EntrySpec;

    fn add(
        store: &mut TreeStore,
        name: &[u8],
        logical_mib: u64,
        allocated_mib: u64,
        mtime: i64,
    ) -> NodeId {
        store
            .add_entry_unpropagated(
                NodeId::ROOT,
                EntrySpec {
                    name,
                    is_dir: false,
                    is_symlink: false,
                    has_error: false,
                    logical_size: logical_mib << 20,
                    allocated_size: allocated_mib << 20,
                    mtime_secs: mtime,
                    dev: 1,
                    ino: 0,
                    nlink: 1,
                },
            )
            .id
    }

    #[test]
    fn applies_all_filters_before_ranking_in_the_selected_size_mode() {
        let mut tree = TreeStore::new("root".into(), 0, 0);
        let now = 5 * 86_400;
        add(&mut tree, b"largest.iso", 100, 100, 1);
        add(&mut tree, b"unknown.zip", 80, 80, 0);
        add(&mut tree, b"recent.zip", 70, 70, now);
        let sparse = add(&mut tree, b"sparse.ZIP", 60, 1, 1);
        let boundary = add(&mut tree, b"boundary.zip", 2, 2, now - 86_400);
        let filter = FileFilter {
            extension: "*.zip".into(),
            min_mib: 2,
            min_age_days: 1,
        };
        assert_eq!(
            filter.largest_with(&tree, NodeId::ROOT, 1, true, now, |_, _| true),
            [boundary]
        );
        assert_eq!(
            filter.largest_with(&tree, NodeId::ROOT, 1, false, now, |_, _| true),
            [sparse]
        );
        assert!(filter
            .largest_with(&tree, sparse, 1, true, now, |_, _| true)
            .is_empty());
        assert!(filter
            .largest_with(&tree, NodeId::ROOT, 0, false, now, |_, _| true)
            .is_empty());
    }

    #[test]
    fn exports_selected_rows_with_literal_filenames_in_csv_and_html() {
        let mut tree = TreeStore::new("root".into(), 0, 0);
        let selected = add(&mut tree, br#"A,"<&>.zip"#, 2, 1, 86_400);
        add(&mut tree, b"omitted", 1, 1, 0);
        for (format, expected) in [
            (ReportFormat::Csv, "A,\"\"<&>.zip\""),
            (ReportFormat::Html, "A,\"&lt;&amp;&gt;.zip"),
        ] {
            let mut out = Vec::new();
            format
                .write_to(&mut out, &tree, NodeId::ROOT, &[selected], true)
                .unwrap();
            let text = String::from_utf8(out).unwrap();
            assert!(text.contains(expected));
            assert!(text.contains("1970-01-02"));
            assert!(text.contains("2097152"));
            assert!(!text.contains("omitted"));
        }
    }
}
