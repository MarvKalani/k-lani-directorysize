use dirsize_analysis::report::{parse_columns, FormatKind};
use dirsize_core::exclude::{load_from_settings, ExcludeSet};
use dirsize_core::report::{Column, FileFilter};
use dirsize_core::NodeId;
use dirsize_scanner::{scan_path, BackendKind, ScanOptions};
use std::path::Path;

pub fn run(args: &[String], de: bool) -> Result<(), String> {
    let (root, flags) = args
        .split_first()
        .filter(|(root, _)| !root.starts_with("--"))
        .ok_or("report <PFAD> --output <DATEI>")?;
    let root = std::path::absolute(root).map_err(|e| e.to_string())?;
    let mut filter = FileFilter::default();
    let mut columns = Column::ALL.to_vec();
    let mut allocated = true;
    let mut limit = 100;
    let mut backend = BackendKind::Auto;
    let mut output = None;
    let mut flags = flags.iter().map(String::as_str);
    while let Some(flag) = flags.next() {
        if flag == "--logical" {
            allocated = false;
            continue;
        }
        let value = flags
            .next()
            .filter(|v| !v.starts_with("--"))
            .ok_or_else(|| format!("{flag}: missing value"))?;
        match flag {
            "--preset" => {
                (filter, columns) =
                    dirsize_analysis::preset::load(Path::new(value)).map_err(|e| e.to_string())?
            }
            "--columns" => columns = parse_columns(value)?,
            "--output" => output = Some(Path::new(value)),
            "--extension" => filter.extension = value.to_owned(),
            "--min-mib" => {
                filter.min_mib = value.parse().map_err(|_| "--min-mib: invalid number")?
            }
            "--min-age-days" => {
                filter.min_age_days = value
                    .parse()
                    .map_err(|_| "--min-age-days: invalid number")?
            }
            "--limit" => limit = value.parse().map_err(|_| "--limit: invalid number")?,
            "--backend" => {
                backend =
                    BackendKind::parse(value).ok_or_else(|| format!("Unknown backend: {value}"))?
            }
            _ => return Err(format!("Unknown report option: {flag}")),
        }
    }
    let output = output.ok_or("Missing --output <FILE>")?;
    let output = dated_path(output)?;
    let format = FormatKind::from_path(&output).ok_or("Expected .csv, .html, .xlsx or .pdf")?;
    if output.exists() {
        return Err(format!("File already exists: {}", output.display()));
    }
    let options = ScanOptions {
        backend,
        exclude: std::sync::Arc::new(ExcludeSet::new(&load_from_settings())),
        ..ScanOptions::default()
    };
    let scan = scan_path(&root, &options)?;
    let rows = filter.largest(&scan.store, NodeId::ROOT, limit, allocated);
    format
        .save(&output, &scan.store, NodeId::ROOT, &rows, de, &columns)
        .map_err(|e| format!("{}: {e}", output.display()))?;
    println!(
        "{}: {} {} ({}: {})",
        output.display(),
        rows.len(),
        if de { "Dateien" } else { "files" },
        if de { "Scanfehler" } else { "scan errors" },
        scan.errors
    );
    Ok(())
}

pub(super) fn dated_path(output: &Path) -> Result<std::path::PathBuf, String> {
    let name = output
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or("Missing report filename")?;
    let output = if name.contains("{timestamp}") {
        output.with_file_name(
            name.replace("{timestamp}", &dirsize_core::report::filename_timestamp()),
        )
    } else {
        output.to_path_buf()
    };
    Ok(output)
}
