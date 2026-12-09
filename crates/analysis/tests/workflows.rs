use dirsize_analysis::{
    history, preset,
    report::{parse_columns, FormatKind},
    schedule,
};
use dirsize_core::{
    report::{Column, FileFilter},
    NodeId,
};
use dirsize_scanner::scan_path;
use std::fs;
use std::path::Path;

#[test]
fn v1_snapshot_roundtrips_exact_byte_counts() {
    let dir = dirsize_core::temp_dir::TempDir::new().unwrap();
    let before = dir.path().join("before.json");
    let after = dir.path().join("after.json");
    let legacy = r#"{"version":1,"utc":"2026-01-01","root":"/","backend":"test","elevated":false,"excludes":[],"errors":0,"volume":null,"directories":{".":{"logical":18446744073709551615,"allocated":9007199254740993,"files":1}}}"#;
    fs::write(&before, legacy).unwrap();
    let snapshot = history::Snapshot::open(&before).unwrap();
    snapshot.save(&after).unwrap();
    let output = fs::read_to_string(after).unwrap();
    assert!(output.contains("18446744073709551615"));
    assert!(output.contains("9007199254740993"));
}

#[test]
fn historical_deltas_include_new_removed_and_modified_directories() {
    let dir = dirsize_core::temp_dir::TempDir::new().unwrap();
    let data = dir.path().join("data");
    fs::create_dir_all(data.join("old")).unwrap();
    fs::write(data.join("old/file"), "A").unwrap();
    let capture = || {
        let scan = scan_path(&data, &Default::default()).unwrap();
        history::capture(&scan.store, scan.backend_name, scan.errors, Vec::new()).unwrap()
    };
    let before = capture();
    let snap = dir.path().join("scan.json");
    before.save(&snap).unwrap();
    assert!(before.save(&snap).is_err());
    fs::rename(data.join("old"), data.join("new")).unwrap();
    fs::write(data.join("new/file"), "abc").unwrap();
    let after = capture();
    let before = history::Snapshot::open(&snap).unwrap();
    let rows = history::compare(&before, &after).unwrap();
    assert!(rows
        .iter()
        .any(|r| r.path == "old" && r.status == "removed" && r.files == -1));
    assert!(rows
        .iter()
        .any(|r| r.path == "new" && r.status == "new" && r.files == 1));
    assert!(rows.iter().any(|r| r.path == "." && r.logical == 2));
    let mut other = after;
    other.root = "different".into();
    assert!(history::compare(&before, &other).is_err());
}

#[test]
fn all_report_formats_share_filters_and_columns() {
    let dir = dirsize_core::temp_dir::TempDir::new().unwrap();
    let file = dir.path().join("sample.x");
    fs::write(file, b"test").unwrap();
    let scan = scan_path(dir.path(), &Default::default()).unwrap();
    let filter = FileFilter {
        extension: "x".into(),
        ..Default::default()
    };
    let cols = parse_columns("path,logical_bytes").unwrap();
    let template = dir.path().join("preset.json");
    preset::save(&template, &filter, &cols).unwrap();
    let (loaded, columns) = preset::load(&template).unwrap();
    assert_eq!((filter.clone(), cols), (loaded, columns.clone()));
    assert!(parse_columns("path,path").is_err());
    assert!(parse_columns("unknown").is_err());
    let rows = filter.largest(&scan.store, NodeId::ROOT, 10, false);
    for kind in [FormatKind::Csv, FormatKind::Html, FormatKind::Xlsx] {
        let path = dir.path().join(format!("out.{}", kind.extension()));
        kind.save(&path, &scan.store, NodeId::ROOT, &rows, true, &columns)
            .unwrap();
        assert!(kind
            .save(&path, &scan.store, NodeId::ROOT, &rows, true, &columns)
            .is_err());
        let bytes = fs::read(path).unwrap();
        if kind == FormatKind::Xlsx {
            assert_eq!(&bytes[..4], b"PK\x03\x04")
        } else {
            let text = String::from_utf8(bytes).unwrap();
            assert!(text.contains("sample.x"));
            assert!(!text.contains(Column::Allocated.key()));
            assert!(!text.contains(Column::Allocated.label(true)));
        }
    }
}

#[test]
fn scheduler_preserves_drive_roots_spaces_and_literal_timestamp() {
    let args = schedule::arguments(
        Path::new(r"C:\"),
        Path::new(r"D:\My reports\report-{timestamp}.html"),
    )
    .unwrap();
    assert_eq!(
        args,
        r#"report "C:\\" --output "D:\My reports\report-{timestamp}.html""#
    );
    for t in ["00:00", "23:59"] {
        schedule::validate_time(t).unwrap();
    }
    for t in ["12:60", "24:00", "3:15", "+1:01"] {
        assert!(schedule::validate_time(t).is_err());
    }
}
