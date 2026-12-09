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
        self.largest_at(store, root, limit, allocated, now)
    }

    fn largest_at(
        &self,
        store: &TreeStore,
        root: NodeId,
        limit: usize,
        allocated: bool,
        now: i64,
    ) -> Vec<NodeId> {
        let ext = self.extension.trim();
        let ext = ext
            .strip_prefix("*.")
            .or_else(|| ext.strip_prefix('.'))
            .unwrap_or(ext)
            .as_bytes();
        let cutoff = now.saturating_sub(i64::from(self.min_age_days) * 86_400);
        store.top_files_matching(root, limit, allocated, |id, node, bytes| {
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
        match self {
            Self::Csv => write!(
                out,
                "\u{feff}path,logical_bytes,allocated_bytes,modified_utc\r\n"
            )?,
            Self::Html => {
                let (lang, title, labels) = if de {
                    (
                        "de",
                        "Top-Dateien",
                        [
                            "Pfad",
                            "Logisch (Bytes)",
                            "Belegt (Bytes)",
                            "Geändert (UTC)",
                        ],
                    )
                } else {
                    (
                        "en",
                        "Top files",
                        ["Path", "Logical bytes", "Allocated bytes", "Modified (UTC)"],
                    )
                };
                let scope = escape_html(&store.full_path(root).to_string_lossy());
                write!(out, "<!doctype html><html lang=\"{lang}\"><meta charset=\"utf-8\"><title>{title}</title><style>body{{font:1rem system-ui;margin:2em}}table{{border-collapse:collapse;width:100%}}td,th{{text-align:right;padding:.4em;border-bottom:1px solid #ccc}}td:first-child,th:first-child{{text-align:left;overflow-wrap:anywhere}}tr{{break-inside:avoid}}</style><h1>{title}</h1><p>{scope}</p><table><thead><tr>")?;
                for label in labels {
                    write!(out, "<th>{label}</th>")?;
                }
                writeln!(out, "</tr></thead><tbody>")?;
            }
        }
        for &id in rows {
            let Some(node) = store.get(id) else { continue };
            let path = store.full_path(id);
            let path = path.to_string_lossy();
            let date = format_iso_date_utc(node.mtime_secs);
            match self {
                Self::Csv => {
                    let prefix = if path.trim_start().starts_with(['=', '+', '-', '@']) {
                        "'"
                    } else {
                        ""
                    };
                    write!(
                        out,
                        "\"{prefix}{}\",{},{},{date}\r\n",
                        path.replace('"', "\"\""),
                        node.logical_size,
                        node.allocated_size
                    )?;
                }
                Self::Html => writeln!(
                    out,
                    "<tr><td>{}</td><td>{}</td><td>{}</td><td>{date}</td></tr>",
                    escape_html(&path),
                    node.logical_size,
                    node.allocated_size
                )?,
            }
        }
        if self == Self::Html {
            writeln!(out, "</tbody></table></html>")?;
        }
        Ok(())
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
            filter.largest_at(&tree, NodeId::ROOT, 1, true, now),
            [boundary]
        );
        assert_eq!(
            filter.largest_at(&tree, NodeId::ROOT, 1, false, now),
            [sparse]
        );
        assert!(filter.largest_at(&tree, sparse, 1, true, now).is_empty());
        assert!(filter
            .largest_at(&tree, NodeId::ROOT, 0, false, now)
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
