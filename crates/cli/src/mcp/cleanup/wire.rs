//! Compact discovery schema and paged JSON representations.
use super::*;

pub(crate) fn definition(allow_trash: bool, allow_empty: bool) -> Json {
    let ty = |v: &str| Json::obj(vec![("type", Json::str(v))]);
    let choices = |v: &[&str]| {
        Json::obj(vec![
            ("type", Json::str("string")),
            ("enum", Json::Arr(v.iter().map(|s| Json::str(*s)).collect())),
        ])
    };
    let array = |t: &str| Json::obj(vec![("type", Json::str("array")), ("items", ty(t))]);
    let mut actions = vec!["preview"];
    if allow_trash || allow_empty {
        actions.push("apply");
    }
    if allow_empty {
        actions.push("empty_trash");
    }
    let properties = Json::obj(vec![
        ("action", choices(&actions)),
        ("kind", choices(&["cargo_target", "trash", "suggestions"])),
        ("path", ty("string")),
        ("plan_id", ty("string")),
        ("include_only", array("integer")),
        ("exclude_ids", array("integer")),
        ("exclude_patterns", array("string")),
        ("format", choices(&["auto", "list", "tree"])),
        ("limit", ty("integer")),
        ("cursor", ty("integer")),
        ("expand", ty("integer")),
    ]);
    let description =
        "suggestions: read-only [path,MB,risk,rule]. Preview cargo_target (idle incremental ≥24h) or trash; apply plan_id. \
        Subtree IDs; exclusions win. Pages limit view only. Skip <1 MB. [id,path,MB,entries,status?].";
    Json::obj(vec![
        ("name", Json::str("cleanup")),
        ("description", Json::str(description)),
        (
            "inputSchema",
            Json::obj(vec![
                ("type", Json::str("object")),
                ("properties", properties),
                ("additionalProperties", Json::Bool(false)),
            ]),
        ),
        (
            "annotations",
            Json::obj(vec![
                ("readOnlyHint", Json::Bool(!allow_trash && !allow_empty)),
                ("destructiveHint", Json::Bool(allow_trash || allow_empty)),
            ]),
        ),
    ])
}

#[derive(Default)]
struct Branch<'a> {
    children: BTreeMap<&'a str, Branch<'a>>,
    data: Option<&'a Row>,
}
impl Branch<'_> {
    fn json(self) -> Json {
        let mut fields = Vec::new();
        if let Some(r) = self.data {
            fields.extend([
                ("id", Json::from(r.id)),
                ("mb", Json::from(r.bytes / BYTES_PER_MB)),
                ("entries", Json::from(r.count)),
            ]);
            if let Some(s) = &r.status {
                fields.push(("status", Json::str(s)));
            }
        }
        if !self.children.is_empty() {
            fields.push((
                "p",
                Json::obj(
                    self.children
                        .into_iter()
                        .map(|(k, v)| (k, v.json()))
                        .collect(),
                ),
            ));
        }
        Json::obj(fields)
    }
}
pub(super) fn total_mb(rows: &[Row]) -> Json {
    Json::from(rows.iter().map(|r| r.bytes).sum::<u64>() / BYTES_PER_MB)
}

pub(super) fn free_delta_mb(bytes: i128) -> Json {
    let mb = bytes / i128::from(BYTES_PER_MB);
    if mb < 0 {
        Json::Num(mb as f64)
    } else {
        Json::from(mb as u64)
    }
}

pub(super) fn render(
    rows: &[Row],
    m: &Manifest,
    id: &str,
    format: &str,
    offset: usize,
    limit: usize,
    applied: bool,
) -> Json {
    let page: Vec<_> = rows.iter().skip(offset).take(limit).collect();
    let paths: Vec<_> = page
        .iter()
        .map(|r| {
            r.path
                .iter()
                .map(|s| s.to_str().unwrap())
                .collect::<Vec<_>>()
                .join("/")
        })
        .collect();
    let list = || {
        Json::Arr(
            page.iter()
                .zip(&paths)
                .map(|(r, p)| {
                    let mut values = vec![
                        Json::from(r.id),
                        Json::str(p),
                        Json::from(r.bytes / BYTES_PER_MB),
                        Json::from(r.count),
                    ];
                    if let Some(s) = &r.status {
                        values.push(Json::str(s));
                    }
                    Json::Arr(values)
                })
                .collect(),
        )
    };
    let tree = || {
        let mut root = Branch::default();
        for (r, p) in page.iter().zip(&paths) {
            let mut n = &mut root;
            for part in p.splitn(48, '/') {
                n = n.children.entry(part).or_default();
            }
            n.data = Some(r);
        }
        root.json()
            .get("p")
            .cloned()
            .unwrap_or_else(|| Json::Obj(Vec::new()))
    };
    let (key, data) = match format {
        "list" => ("paths", list()),
        "tree" => ("p", tree()),
        _ => {
            let l = list();
            let t = tree();
            if t.to_string_compact().len() + 1 < l.to_string_compact().len() + 5 {
                ("p", t)
            } else {
                ("paths", l)
            }
        }
    };
    let mut fields = vec![
        ("plan_id", Json::str(id)),
        (
            "state",
            Json::str(if applied { "applied" } else { "preview" }),
        ),
        ("operation", Json::str(m.kind.operation())),
        ("base", Json::str(&m.base)),
        ("total_candidates", Json::from(rows.len())),
        ("total_mb", total_mb(rows)),
        (
            "total_entries",
            Json::from(rows.iter().map(|r| r.count).sum::<usize>()),
        ),
        (key, data),
    ];
    if m.kind == Kind::Cargo {
        fields.push(("risk", Json::str("low")));
        fields.push(("scope", Json::str("incremental_only")));
        if m.withheld != [0; 3] {
            fields.push((
                "withheld",
                Json::obj(vec![
                    ("recent", m.withheld[0].into()),
                    ("review", m.withheld[1].into()),
                    ("protected", m.withheld[2].into()),
                ]),
            ));
        }
    }
    if m.unavailable != 0 {
        fields.push(("unavailable", Json::from(m.unavailable)));
    }
    if limit > 0 && offset.saturating_add(limit) < rows.len() {
        fields.push(("next_cursor", Json::from(offset + limit)));
    }
    Json::obj(fields)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn signed_mb_are_truncated_towards_zero() {
        for (bytes, expected) in [
            (999_999, "0"),
            (-999_999, "0"),
            (1_000_000, "1"),
            (-1_999_999, "-1"),
        ] {
            assert_eq!(free_delta_mb(bytes).to_string_compact(), expected);
        }
    }
}
