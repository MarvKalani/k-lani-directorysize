//! Aggregate receipts without paths. Free space is a volume observation, including concurrent I/O.
use crate::ActionLog;
use std::{
    fs,
    io::{self, Write},
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};
fn path() -> Option<PathBuf> {
    Some(ActionLog::default_path()?.with_file_name("cleanup-history.tsv"))
}
pub fn day() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        / 86400
}
#[derive(Default, Debug)]
pub struct Daily {
    pub runs: u64,
    pub items: u64,
    pub bytes: u64,
    pub delta: i128,
    pub measured: u64,
}
impl Daily {
    pub fn add(&mut self, other: &Self) {
        self.runs = self.runs.saturating_add(other.runs);
        self.items = self.items.saturating_add(other.items);
        self.bytes = self.bytes.saturating_add(other.bytes);
        self.delta = self.delta.saturating_add(other.delta);
        self.measured = self.measured.saturating_add(other.measured);
    }
}
pub fn record(items: usize, bytes: u64, delta: Option<i128>) -> io::Result<()> {
    if items == 0 || !ActionLog::is_persistent() {
        return Ok(());
    }
    let Some(path) = path() else { return Ok(()) };
    fs::create_dir_all(path.parent().unwrap())?;
    if fs::symlink_metadata(&path).is_ok_and(|m| !m.is_file()) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut opts = fs::OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600)
            .custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        opts.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let mut file = opts.open(&path)?;
    let delta = delta.map(|v| v.to_string()).unwrap_or_else(|| "-".into());
    file.write_all(format!("{}\t{items}\t{bytes}\t{delta}\n", day()).as_bytes())
}
pub fn clear() -> Result<(), String> {
    if let Some(path) = path() {
        ActionLog::clear_at_path(&path)?;
    }
    Ok(())
}
pub fn load() -> io::Result<std::collections::BTreeMap<u64, Daily>> {
    let Some(p) = path().filter(|_| ActionLog::is_persistent()) else {
        return Ok(Default::default());
    };
    match fs::symlink_metadata(&p) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Default::default()),
        Err(e) => Err(e),
        Ok(m) if m.is_file() => Ok(parse(&fs::read_to_string(p)?)),
        _ => Err(io::ErrorKind::InvalidInput.into()),
    }
}
fn parse(s: &str) -> std::collections::BTreeMap<u64, Daily> {
    let mut days = std::collections::BTreeMap::<u64, Daily>::new();
    for line in s.lines() {
        let mut cols = line.split('\t');
        let (Some(d), Some(items), Some(bytes), Some(delta), None) = (
            cols.next(),
            cols.next(),
            cols.next(),
            cols.next(),
            cols.next(),
        ) else {
            continue;
        };
        let (Ok(d), Ok(items), Ok(bytes)) = (d.parse(), items.parse(), bytes.parse()) else {
            continue;
        };
        let (delta, measured) = match delta {
            "-" => (0, 0),
            s => {
                if let Ok(v) = s.parse() {
                    (v, 1)
                } else {
                    continue;
                }
            }
        };
        days.entry(d).or_default().add(&Daily {
            runs: 1,
            items,
            bytes,
            delta,
            measured,
        });
    }
    days
}
#[test]
fn observed_and_processed_are_separate() {
    let days = parse("1\t2\t4000\t-300\n1\t1\t9000\t4200\n1\t3\t6000\t-\n2\t1\t42\t50\nbad");
    assert_eq!(
        (days[&1].delta, days[&1].bytes, days[&1].measured),
        (3900, 19000, 2)
    );
    assert_eq!(days.len(), 2);
}
