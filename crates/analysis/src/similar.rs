//! Similar photos: series shots and near-identical pictures, found with a perceptual
//! "difference hash" (dHash). No AI model and no extra crates: the caller decodes the pictures
//! (the desktop app uses its image library) and this module compares 64-bit fingerprints.
//!
//! Nothing is deleted here. The result lists groups with the suggested picture to keep first
//! (the largest file, usually the one with the most detail).

use crate::duplicates::Progress;
use dirsize_core::{NodeId, TreeStore};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

/// File types that are compared.
pub const EXTENSIONS: &[&str] = &["jpg", "jpeg", "png", "webp"];
/// Smaller files are icons, stickers and thumbnails rather than photos.
const MIN_BYTES: u64 = 30 * 1024;
/// Fingerprints that differ in at most this many of 64 bits count as the same motif.
pub const DEFAULT_DISTANCE: u32 = 6;

/// A picture found in the scan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Photo {
    pub path: PathBuf,
    pub id: NodeId,
    pub bytes: u64,
    /// Allocated bytes potentially freed by removing this name. Existing hardlinks contribute zero.
    pub reclaimable_bytes: u64,
    pub device: Option<u64>,
    pub mtime: i64,
}

/// A decoded picture as 8-bit gray values, row by row.
pub struct Gray {
    pub luma: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// A picture with its fingerprint.
#[derive(Clone, Debug)]
pub struct Hashed {
    pub photo: Photo,
    pub hash: u64,
}

/// Pictures that show the same motif; the suggested one to keep comes first.
#[derive(Clone, Debug)]
pub struct Group {
    pub photos: Vec<Hashed>,
}

impl Group {
    /// Bytes freed when all but the first picture go.
    pub fn reclaimable(&self) -> u64 {
        self.photos
            .iter()
            .skip(1)
            .map(|h| h.photo.reclaimable_bytes)
            .sum()
    }
}

#[derive(Clone, Debug, Default)]
pub struct Findings {
    pub groups: Vec<Group>,
    /// Pictures that could not be read or decoded.
    pub skipped: usize,
    pub checked: usize,
}

impl Findings {
    pub fn reclaimable(&self) -> u64 {
        self.groups.iter().map(Group::reclaimable).sum()
    }
}

/// All pictures below `root` that are worth comparing.
pub fn candidates(store: &TreeStore, root: NodeId) -> Vec<Photo> {
    comparison_candidates(store, root, false)
}

pub fn comparison_candidates(store: &TreeStore, root: NodeId, exact: bool) -> Vec<Photo> {
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        let Some(n) = store.get(id) else { continue };
        if n.is_deleted() || n.has_error() || n.is_symlink() || store.is_excluded(id) {
            continue;
        }
        if n.is_dir() {
            stack.extend(store.children(id));
            continue;
        }
        if n.logical_size == 0 || (!exact && n.logical_size < MIN_BYTES) || n.is_hardlink_deduped()
        {
            continue;
        }
        let name = store.name_lossy(id);
        let Some((_, ext)) = name.rsplit_once('.') else {
            continue;
        };
        if EXTENSIONS.iter().any(|e| e.eq_ignore_ascii_case(ext)) {
            out.push(Photo {
                path: store.full_path(id),
                id,
                bytes: n.logical_size,
                reclaimable_bytes: if n.is_hardlink_primary() {
                    0
                } else {
                    n.allocated_size
                },
                device: None,
                mtime: n.mtime_secs,
            });
        }
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

/// The duplicate scanner verifies the full byte stream after size and fingerprint filtering.
pub fn exact(photos: Vec<Photo>, progress: &Progress) -> std::io::Result<Findings> {
    let files =
        super::duplicates::Candidates::from_paths(photos.iter().map(|p| (p.bytes, p.path.clone())));
    let mut by_path: std::collections::HashMap<_, _> =
        photos.into_iter().map(|p| (p.path.clone(), p)).collect();
    let result = super::duplicates::find_with_devices(files, progress, |path, device| {
        if let Some(p) = by_path.get_mut(path) {
            p.device = Some(device);
        }
    })?;
    let groups = result
        .groups
        .into_iter()
        .map(|g| Group {
            photos: g
                .paths
                .into_iter()
                .map(|p| Hashed {
                    photo: by_path.remove(&p).expect("known candidate"),
                    hash: 0,
                })
                .collect(),
        })
        .collect();
    Ok(Findings {
        groups,
        skipped: result.skipped,
        checked: progress.checked.load(Ordering::Relaxed),
    })
}

/// 64-bit difference hash: the picture is reduced to 9×8 average gray values, and each bit says
/// whether a cell is brighter than its right neighbor. Robust against scaling, recompression and
/// small edits; different motifs differ in many bits.
pub fn dhash(g: &Gray) -> Option<u64> {
    let (w, h) = (g.width as usize, g.height as usize);
    if w < 3 || h < 3 || g.luma.len() < w * h {
        return None;
    }
    let mut cells = [[0u32; 9]; 8];
    for (cy, row) in cells.iter_mut().enumerate() {
        let y0 = cy * h / 8;
        let y1 = ((cy + 1) * h / 8).max(y0 + 1).min(h);
        for (cx, cell) in row.iter_mut().enumerate() {
            let x0 = cx * w / 9;
            let x1 = ((cx + 1) * w / 9).max(x0 + 1).min(w);
            let mut sum = 0u64;
            for y in y0..y1 {
                let line = &g.luma[y * w + x0..y * w + x1];
                sum += line.iter().map(|&v| u64::from(v)).sum::<u64>();
            }
            *cell = (sum / ((y1 - y0) * (x1 - x0)) as u64) as u32;
        }
    }
    let mut hash = 0u64;
    for row in &cells {
        for cx in 0..8 {
            hash = (hash << 1) | u64::from(row[cx] > row[cx + 1]);
        }
    }
    Some(hash)
}

/// Fingerprints all pictures on several threads. `decode` turns a file into gray values.
pub fn hash_all(
    photos: Vec<Photo>,
    decode: &(dyn Fn(&Path) -> Option<Gray> + Sync),
    progress: &Progress,
) -> (Vec<Hashed>, usize) {
    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(1, 8);
    let next = AtomicUsize::new(0);
    let out = Mutex::new(Vec::with_capacity(photos.len()));
    let skipped = AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| loop {
                if progress.cancel.load(Ordering::Relaxed) {
                    return;
                }
                let i = next.fetch_add(1, Ordering::Relaxed);
                let Some(photo) = photos.get(i) else { return };
                match decode(&photo.path).as_ref().and_then(dhash) {
                    Some(hash) => out.lock().unwrap().push(Hashed {
                        photo: photo.clone(),
                        hash,
                    }),
                    None => {
                        skipped.fetch_add(1, Ordering::Relaxed);
                    }
                }
                progress.checked.fetch_add(1, Ordering::Relaxed);
            });
        }
    });
    let mut out = out.into_inner().unwrap();
    out.sort_by(|a, b| a.photo.path.cmp(&b.photo.path));
    (out, skipped.into_inner())
}

/// The proportion of the 64 local brightness comparisons that agree.
pub fn similarity_percent(a: u64, b: u64) -> f32 {
    (64 - (a ^ b).count_ones()) as f32 * 100.0 / 64.0
}

pub fn max_distance(min_percent: u32) -> u32 {
    (100 - min_percent.min(100)) * 64 / 100
}

/// Each member meets the threshold against the largest (reference) photo.
/// A match to an intermediate photo alone does not qualify.
pub fn group(mut hashed: Vec<Hashed>, max_distance: u32) -> Vec<Group> {
    hashed.sort_by(|a, b| {
        b.photo
            .bytes
            .cmp(&a.photo.bytes)
            .then_with(|| a.photo.path.cmp(&b.photo.path))
    });
    let mut groups: Vec<Group> = Vec::new();
    for photo in hashed {
        if let Some(g) = groups
            .iter_mut()
            .find(|g| (g.photos[0].hash ^ photo.hash).count_ones() <= max_distance)
        {
            g.photos.push(photo);
        } else {
            groups.push(Group {
                photos: vec![photo],
            });
        }
    }
    groups.retain(|g| g.photos.len() > 1);
    groups.sort_by(|a, b| {
        b.reclaimable()
            .cmp(&a.reclaimable())
            .then_with(|| a.photos[0].photo.path.cmp(&b.photos[0].photo.path))
    });
    groups
}

/// The whole search: fingerprints, then groups.
pub fn find(
    photos: Vec<Photo>,
    decode: &(dyn Fn(&Path) -> Option<Gray> + Sync),
    progress: &Progress,
    max_distance: u32,
) -> Findings {
    let (hashed, skipped) = hash_all(photos, decode, progress);
    let checked = hashed.len();
    Findings {
        groups: group(hashed, max_distance),
        skipped,
        checked,
    }
}

/// The small preview picture a camera stores in a JPEG's EXIF block (usually 160×120).
/// Decoding it instead of the full picture is many times faster and good enough for a
/// fingerprint. Reads at most the first 128 KiB of the file.
pub fn exif_thumbnail(path: &Path) -> Option<Vec<u8>> {
    let mut head = Vec::with_capacity(128 * 1024);
    std::fs::File::open(path)
        .ok()?
        .take(128 * 1024)
        .read_to_end(&mut head)
        .ok()?;
    exif_thumbnail_in(&head).map(<[u8]>::to_vec)
}

/// Finds the EXIF thumbnail in the first bytes of a JPEG file.
pub fn exif_thumbnail_in(jpeg: &[u8]) -> Option<&[u8]> {
    if jpeg.get(..2)? != [0xFF, 0xD8] {
        return None;
    }
    let mut pos = 2;
    loop {
        if *jpeg.get(pos)? != 0xFF {
            return None;
        }
        let marker = *jpeg.get(pos + 1)?;
        // Start of scan: the picture data begins, no more metadata.
        if marker == 0xDA {
            return None;
        }
        let len = usize::from(u16::from_be_bytes([
            *jpeg.get(pos + 2)?,
            *jpeg.get(pos + 3)?,
        ]));
        let data = jpeg.get(pos + 4..pos + 2 + len)?;
        if marker == 0xE1 && data.starts_with(b"Exif\0\0") {
            return tiff_thumbnail(&data[6..]);
        }
        pos += 2 + len;
    }
}

fn tiff_thumbnail(t: &[u8]) -> Option<&[u8]> {
    let le = match t.get(..2)? {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let u16_at = |o: usize| -> Option<u16> {
        let b = [*t.get(o)?, *t.get(o + 1)?];
        Some(if le {
            u16::from_le_bytes(b)
        } else {
            u16::from_be_bytes(b)
        })
    };
    let u32_at = |o: usize| -> Option<u32> {
        let b = [*t.get(o)?, *t.get(o + 1)?, *t.get(o + 2)?, *t.get(o + 3)?];
        Some(if le {
            u32::from_le_bytes(b)
        } else {
            u32::from_be_bytes(b)
        })
    };
    if u16_at(2)? != 42 {
        return None;
    }
    let ifd0 = u32_at(4)? as usize;
    let count0 = usize::from(u16_at(ifd0)?);
    let ifd1 = u32_at(ifd0 + 2 + count0 * 12)? as usize;
    if ifd1 == 0 {
        return None;
    }
    let count1 = usize::from(u16_at(ifd1)?);
    let (mut offset, mut length) = (None, None);
    for i in 0..count1 {
        let e = ifd1 + 2 + i * 12;
        match u16_at(e)? {
            0x0201 => offset = Some(u32_at(e + 8)? as usize),
            0x0202 => length = Some(u32_at(e + 8)? as usize),
            _ => {}
        }
    }
    let (offset, length) = (offset?, length?);
    let thumb = t.get(offset..offset.checked_add(length)?)?;
    thumb.starts_with(&[0xFF, 0xD8]).then_some(thumb)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gradient(w: u32, h: u32, f: impl Fn(u32, u32) -> u8) -> Gray {
        let mut luma = Vec::with_capacity((w * h) as usize);
        for y in 0..h {
            for x in 0..w {
                luma.push(f(x, y));
            }
        }
        Gray {
            luma,
            width: w,
            height: h,
        }
    }

    #[test]
    fn same_motif_at_other_size_matches_other_motif_does_not() {
        let scene = |x: u32, y: u32, w: u32, h: u32| -> u8 {
            // A bright disc on a dark left-to-right gradient.
            let (cx, cy) = (w as f32 * 0.35, h as f32 * 0.5);
            let d = ((x as f32 - cx).powi(2) + (y as f32 - cy).powi(2)).sqrt();
            if d < h as f32 * 0.25 {
                230
            } else {
                (x * 120 / w) as u8
            }
        };
        let big = gradient(640, 480, |x, y| scene(x, y, 640, 480));
        let small = gradient(160, 120, |x, y| scene(x, y, 160, 120));
        // Mirrored: the disc on the right, the gradient falling to the right.
        let other = gradient(640, 480, |x, y| scene(639 - x, y, 640, 480));
        let (a, b, c) = (
            dhash(&big).unwrap(),
            dhash(&small).unwrap(),
            dhash(&other).unwrap(),
        );
        assert!((a ^ b).count_ones() <= 2, "{}", (a ^ b).count_ones());
        assert!((a ^ c).count_ones() > 16, "{}", (a ^ c).count_ones());
    }

    fn hashed(name: &str, bytes: u64, hash: u64) -> Hashed {
        Hashed {
            photo: Photo {
                path: PathBuf::from(name),
                id: NodeId::ROOT,
                bytes,
                reclaimable_bytes: bytes,
                device: None,
                mtime: 0,
            },
            hash,
        }
    }

    #[test]
    fn exact_compares_metadata_and_rejects_hash_only_matches() {
        let dir = std::env::temp_dir().join(format!("dirsize-exact-photos-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // Same pixels could have different metadata. Every byte, including the last, matters.
        let mut files = Vec::new();
        for (i, (name, bytes)) in [
            ("a.jpg", b"same pixels; metadata A"),
            ("copy.jpg", b"same pixels; metadata A"),
            ("different.jpg", b"same pixels; metadata B"),
        ]
        .into_iter()
        .enumerate()
        {
            let path = dir.join(name);
            std::fs::write(&path, bytes).unwrap();
            files.push(Photo {
                path,
                id: NodeId(i as u32 + 1),
                mtime: 0,
                bytes: bytes.len() as u64,
                reclaimable_bytes: bytes.len() as u64,
                device: None,
            });
        }
        let found = exact(files, &Progress::default()).unwrap();
        assert_eq!(found.groups.len(), 1);
        assert_eq!(
            found.groups[0]
                .photos
                .iter()
                .map(|p| p.photo.id.0)
                .collect::<Vec<_>>(),
            [1, 2]
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn visual_threshold_applies_to_every_photo_against_the_reference() {
        let groups = group(
            vec![
                hashed("ref", 300, 0),
                hashed("near", 200, 3),
                hashed("chain", 100, 15),
            ],
            2,
        );
        assert_eq!(groups[0].photos.len(), 2);
        assert_eq!(similarity_percent(0, 3), 96.875);
        assert_eq!(max_distance(97), 1);
    }

    #[test]
    fn groups_against_the_largest_reference() {
        let groups = group(
            vec![
                hashed("a.jpg", 100, 0b0000),
                hashed("b.jpg", 300, 0b0011), // 2 bits from a
                hashed("c.jpg", 200, 0b1111), // 2 bits from b, 4 from a: same series
                hashed("d.jpg", 500, u64::MAX),
            ],
            2,
        );
        assert_eq!(groups.len(), 1);
        let names: Vec<_> = groups[0]
            .photos
            .iter()
            .map(|h| h.photo.path.to_str().unwrap())
            .collect();
        assert_eq!(names, ["b.jpg", "c.jpg", "a.jpg"]);
        assert_eq!(groups[0].reclaimable(), 300);
    }

    #[test]
    fn exif_thumbnail_is_found_in_both_byte_orders() {
        for le in [true, false] {
            let p16 = |v: u16| if le { v.to_le_bytes() } else { v.to_be_bytes() };
            let p32 = |v: u32| if le { v.to_le_bytes() } else { v.to_be_bytes() };
            let thumb = [0xFF, 0xD8, 1, 2, 3, 0xFF, 0xD9];
            // TIFF: header, IFD0 with no entries -> IFD1 with offset/length, then the thumbnail.
            let mut t = Vec::new();
            t.extend_from_slice(if le { b"II" } else { b"MM" });
            t.extend_from_slice(&p16(42));
            t.extend_from_slice(&p32(8));
            t.extend_from_slice(&p16(0)); // IFD0: 0 entries
            t.extend_from_slice(&p32(14)); // next IFD at 14
            t.extend_from_slice(&p16(2));
            let data_at = 14 + 2 + 2 * 12 + 4;
            for (tag, v) in [(0x0201u16, data_at as u32), (0x0202, thumb.len() as u32)] {
                t.extend_from_slice(&p16(tag));
                t.extend_from_slice(&p16(4));
                t.extend_from_slice(&p32(1));
                t.extend_from_slice(&p32(v));
            }
            t.extend_from_slice(&p32(0));
            t.extend_from_slice(&thumb);
            let mut app1 = b"Exif\0\0".to_vec();
            app1.extend_from_slice(&t);
            let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xE1];
            jpeg.extend_from_slice(&((app1.len() + 2) as u16).to_be_bytes());
            jpeg.extend_from_slice(&app1);
            jpeg.extend_from_slice(&[0xFF, 0xDA, 0, 2]);
            assert_eq!(exif_thumbnail_in(&jpeg), Some(&thumb[..]));
        }
        assert_eq!(exif_thumbnail_in(&[0xFF, 0xD8, 0xFF, 0xDA, 0, 2]), None);
        assert_eq!(exif_thumbnail_in(b"not a jpeg"), None);
    }
}
