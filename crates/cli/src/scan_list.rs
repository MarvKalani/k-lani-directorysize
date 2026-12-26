//! Chooses which rows `scan` prints: everything worth a look, the rest as one sum
//! per folder.
use dirsize_viewmodel::{SizeMode, VisibleRow};

pub const DEFAULT_MIN: u64 = 1 << 30;

/// `500M`, `2G`, `10KiB` or `0`. A bare number is refused, because it could mean
/// bytes, MB or GB.
pub fn parse_size(text: &str) -> Option<u64> {
    let text = text.trim().to_ascii_uppercase();
    if text == "0" {
        return Some(0);
    }
    let digits = text.find(|c: char| !c.is_ascii_digit())?;
    let (number, unit) = text.split_at(digits);
    let factor = match unit {
        "K" | "KB" | "KIB" => 1 << 10,
        "M" | "MB" | "MIB" => 1 << 20,
        "G" | "GB" | "GIB" => 1 << 30,
        "T" | "TB" | "TIB" => 1u64 << 40,
        _ => return None,
    };
    number.parse::<u64>().ok()?.checked_mul(factor)
}

/// What a folder still holds besides its printed entries.
#[derive(Default)]
pub struct Rest {
    pub depth: u16,
    pub entries: usize,
    pub files: u64,
    pub allocated: u64,
    pub logical: u64,
    pub percent_of_parent: f32,
    pub percent_of_root: f32,
}

pub enum Line {
    Row(VisibleRow),
    Rest(Rest),
}

#[derive(Default)]
pub struct List {
    pub lines: Vec<Line>,
    /// Entries below the minimum size were left out.
    pub below_min: bool,
    /// More entries reached the minimum size than `top` allows.
    pub cut_by_top: bool,
}

/// `rows` is the expanded tree in display order, each folder sorted by `mode`,
/// largest first.
pub fn choose(rows: &[VisibleRow], mode: SizeMode, min: u64, top: usize) -> List {
    let mut list = List::default();
    if top == 0 {
        return list;
    }
    let size = |allocated, logical| match mode {
        SizeMode::Allocated => allocated,
        SizeMode::Logical => logical,
    };
    let row_size = |row: &VisibleRow| size(row.allocated_size, row.logical_size);

    // The scanned folder itself always gets its line. A folder is never smaller than
    // its entries and comes before them, so it is chosen whenever one of them is.
    let mut chosen: Vec<usize> = (0..rows.len())
        .filter(|&i| rows[i].depth == 0 || row_size(&rows[i]) >= min)
        .collect();
    list.below_min = chosen.len() < rows.len();
    list.cut_by_top = chosen.len() > top;
    chosen.sort_by_key(|&i| (std::cmp::Reverse(row_size(&rows[i])), i));
    chosen.truncate(top);
    let mut show = vec![false; rows.len()];
    for i in chosen {
        show[i] = true;
    }

    // Largest first means that the left-out entries of a folder follow its printed
    // ones, so one open sum is enough.
    let mut open: Option<Rest> = None;
    for (i, row) in rows.iter().enumerate() {
        if let Some(rest) = open.take_if(|rest| row.depth < rest.depth) {
            list.push_rest(rest, min, size);
        }
        if show[i] {
            list.lines.push(Line::Row(*row));
            continue;
        }
        let rest = open.get_or_insert_with(|| Rest {
            depth: row.depth,
            ..Rest::default()
        });
        // Deeper rows are already part of the left-out folder above them.
        if row.depth == rest.depth {
            rest.entries += 1;
            rest.files += if row.is_dir { row.file_count.into() } else { 1 };
            rest.allocated += row.allocated_size;
            rest.logical += row.logical_size;
            rest.percent_of_parent += row.percent_of_parent;
            rest.percent_of_root += row.percent_of_root;
        }
    }
    if let Some(rest) = open {
        list.push_rest(rest, min, size);
    }
    list
}

impl List {
    /// A sum below the minimum size is no more worth a line than a single entry.
    fn push_rest(&mut self, rest: Rest, min: u64, size: impl Fn(u64, u64) -> u64) {
        if size(rest.allocated, rest.logical) >= min {
            self.lines.push(Line::Rest(rest));
        }
    }
}
