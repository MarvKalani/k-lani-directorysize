use dirsize_core::json::{self, Json};
use std::{io, path::Path};

pub fn read_v1(path: &Path) -> io::Result<Json> {
    let doc = json::parse(&std::fs::read_to_string(path)?).map_err(io::Error::other)?;
    if number(&doc, "version")? != 1 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Unknown format version",
        ));
    }
    Ok(doc)
}

pub fn invalid(key: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("Missing or invalid field: {key}"),
    )
}

pub fn number(doc: &Json, key: &str) -> io::Result<u64> {
    doc.get(key)
        .and_then(Json::as_u64)
        .ok_or_else(|| invalid(key))
}

pub fn string<'a>(doc: &'a Json, key: &str) -> io::Result<&'a str> {
    doc.get(key)
        .and_then(Json::as_str)
        .ok_or_else(|| invalid(key))
}
