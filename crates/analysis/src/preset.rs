use super::json_file::{number, read_v1, string};
use dirsize_core::{
    json::Json,
    report::{Column, FileFilter},
};
use std::{
    io::{self, Write},
    path::Path,
};

pub fn save(path: &Path, filter: &FileFilter, columns: &[Column]) -> io::Result<()> {
    let columns = columns
        .iter()
        .map(|c| c.key())
        .collect::<Vec<_>>()
        .join(",");
    let doc = Json::obj(vec![
        ("version", 1u32.into()),
        ("extension", Json::str(&filter.extension)),
        ("min_mib", filter.min_mib.into()),
        ("min_age_days", filter.min_age_days.into()),
        ("columns", columns.into()),
    ]);
    super::save_new(path, |out| {
        out.write_all(doc.to_string_compact().as_bytes())
    })
}

pub fn load(path: &Path) -> io::Result<(FileFilter, Vec<Column>)> {
    let doc = read_v1(path)?;
    let columns =
        super::report::parse_columns(string(&doc, "columns")?).map_err(io::Error::other)?;
    Ok((
        FileFilter {
            extension: string(&doc, "extension")?.to_owned(),
            min_mib: number(&doc, "min_mib")?,
            min_age_days: number(&doc, "min_age_days")?
                .try_into()
                .map_err(io::Error::other)?,
        },
        columns,
    ))
}
