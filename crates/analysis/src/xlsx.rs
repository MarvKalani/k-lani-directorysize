//! A single SpreadsheetML worksheet, packaged with the same ZIP backend as file operations.
use dirsize_core::{
    mc_tools::create_archive, report::Column, temp_dir::TempDir, NodeId, TreeStore,
};
use std::{
    fs::{self, File},
    io::{self, BufWriter, Write},
};

const PARTS: &[(&str, &str)] = &[
    (
        "[Content_Types].xml",
        include_str!("xlsx/content-types.xml"),
    ),
    ("_rels/.rels", include_str!("xlsx/package-rels.xml")),
    ("xl/workbook.xml", include_str!("xlsx/workbook.xml")),
    (
        "xl/_rels/workbook.xml.rels",
        include_str!("xlsx/workbook-rels.xml"),
    ),
    ("xl/styles.xml", include_str!("xlsx/styles.xml")),
];

fn column_name(mut number: usize) -> String {
    let mut reversed = Vec::new();
    while number > 0 {
        number -= 1;
        reversed.push(b'A' + (number % 26) as u8);
        number /= 26;
    }
    reversed.into_iter().rev().map(char::from).collect()
}

// Inline strings preserve leading spaces and keep formula-like filenames literal.
fn text_cell(out: &mut impl Write, address: &str, value: &str, header: bool) -> io::Result<()> {
    if value.encode_utf16().count() > 32_767 {
        return Err(io::Error::other("Text exceeds the Excel cell limit"));
    }
    let style = if header { " s=\"1\"" } else { "" };
    write!(
        out,
        r#"<c r="{address}" t="inlineStr"{style}><is><t xml:space="preserve">"#
    )?;
    for (offset, ch) in value.char_indices() {
        match ch {
            '&' => out.write_all(b"&amp;")?,
            '<' => out.write_all(b"&lt;")?,
            '>' => out.write_all(b"&gt;")?,
            '_' if value
                .as_bytes()
                .get(offset + 1..offset + 7)
                .is_some_and(|s| {
                    s[0] == b'x' && s[1..5].iter().all(u8::is_ascii_hexdigit) && s[5] == b'_'
                }) =>
            {
                out.write_all(b"_x005F_")?
            }
            '\t' | '\n' => write!(out, "{ch}")?,
            c if c < ' ' || matches!(c, '\u{fffe}' | '\u{ffff}') => {
                write!(out, "_x{:04X}_", c as u32)?
            }
            _ => write!(out, "{ch}")?,
        }
    }
    out.write_all(b"</t></is></c>")
}

pub fn write(
    out: &mut impl Write,
    store: &TreeStore,
    rows: &[NodeId],
    de: bool,
    columns: &[Column],
) -> io::Result<()> {
    if rows.len() >= 1_048_576 || columns.is_empty() || columns.len() > 16_384 {
        return Err(io::Error::other(
            "Report exceeds Excel worksheet dimensions",
        ));
    }
    let dir = TempDir::new()?;
    let root = dir.path();
    for name in ["_rels", "xl/_rels", "xl/worksheets"] {
        fs::create_dir_all(root.join(name))?;
    }
    for (name, contents) in PARTS {
        fs::write(root.join(name), contents)?;
    }
    let mut sheet = BufWriter::new(File::create(root.join("xl/worksheets/sheet1.xml"))?);
    sheet.write_all(br#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetViews><sheetView workbookViewId="0"><pane ySplit="1" topLeftCell="A2" activePane="bottomLeft" state="frozen"/></sheetView></sheetViews><cols>"#)?;
    let names: Vec<_> = (1..=columns.len()).map(column_name).collect();
    for (i, column) in columns.iter().enumerate() {
        let n = i + 1;
        let width = if *column == Column::Path { 80 } else { 22 };
        write!(
            sheet,
            r#"<col min="{n}" max="{n}" width="{width}" customWidth="1"/>"#
        )?;
    }
    sheet.write_all(br#"</cols><sheetData><row r="1">"#)?;
    for (name, column) in names.iter().zip(columns) {
        text_cell(&mut sheet, &format!("{name}1"), column.label(de), true)?;
    }
    sheet.write_all(b"</row>")?;
    for (i, &id) in rows.iter().enumerate() {
        let Some(node) = store.get(id) else { continue };
        let r = i + 2;
        write!(sheet, r#"<row r="{r}">"#)?;
        for (name, column) in names.iter().zip(columns) {
            let address = format!("{name}{r}");
            let bytes = match column {
                Column::Logical => Some(node.logical_size),
                Column::Allocated => Some(node.allocated_size),
                _ => None,
            };
            if let Some(size) = bytes.filter(|v| *v < 1_000_000_000_000_000) {
                write!(sheet, r#"<c r="{address}"><v>{size}</v></c>"#)?;
            } else {
                text_cell(&mut sheet, &address, &column.value(store, id, node), false)?;
            }
        }
        sheet.write_all(b"</row>")?;
    }
    sheet.write_all(b"</sheetData>")?;
    if !rows.is_empty() {
        write!(
            sheet,
            r#"<autoFilter ref="A1:{}{}"/>"#,
            names[columns.len() - 1],
            rows.len() + 1
        )?;
    }
    sheet.write_all(b"</worksheet>")?;
    sheet.flush()?;
    drop(sheet);

    let archive = root.join("report.zip");
    let members = ["[Content_Types].xml", "_rels", "xl"].map(String::from);
    create_archive(root, &members, &archive).map_err(io::Error::other)?;
    io::copy(&mut File::open(archive)?, out)?;
    Ok(())
}
