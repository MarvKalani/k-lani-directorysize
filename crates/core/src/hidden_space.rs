//! "Where is the rest?" – compares what a drive reports as used with what a scan of the whole
//! drive found, and names the likely reasons for the difference.
//!
//! Pure logic: the caller supplies the numbers (statvfs / GetDiskFreeSpaceEx, the scan root's
//! allocated size, counters from the scan) and shows the texts.

/// Operating system the numbers come from (decides which reasons apply).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Os {
    Linux,
    MacOs,
    Windows,
    Other,
}

impl Os {
    pub const CURRENT: Os = if cfg!(target_os = "linux") {
        Os::Linux
    } else if cfg!(target_os = "macos") {
        Os::MacOs
    } else if cfg!(windows) {
        Os::Windows
    } else {
        Os::Other
    };
}

/// Numbers for one drive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpaceCheck {
    /// Used according to the file system (total − free, including system areas).
    pub drive_used: u64,
    pub drive_total: u64,
    /// Allocated bytes the scan found below the drive root.
    pub scanned: u64,
    /// Folders the scan could not open.
    pub denied_dirs: usize,
    /// Active "skip these folders" entries.
    pub excluded: usize,
    /// File system type as the system names it (`ext4`, `btrfs`, `apfs`, `NTFS` …), if known.
    pub fs_type: String,
    pub os: Os,
}

/// Result of the comparison.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Drive and scan agree within the tolerance.
    Matches,
    /// The drive uses this much more than the scan found.
    Hidden(u64),
    /// The scan found this much more than the drive uses.
    Over(u64),
}

/// Why the numbers may differ.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    NoAccess(usize),
    Excluded(usize),
    Snapshots,
    ApfsContainer,
    ShadowCopies,
    Metadata,
    OpenDeleted,
    ClonesAndCompression,
    ChangedDuringScan,
}

impl SpaceCheck {
    /// Differences below 1 % of the used space (at least 64 MiB) count as a match: file system
    /// bookkeeping and files changing during the scan always cause a little noise.
    pub fn verdict(&self) -> Verdict {
        let tolerance = (self.drive_used / 100).max(64 << 20);
        if self.drive_used > self.scanned + tolerance {
            Verdict::Hidden(self.drive_used - self.scanned)
        } else if self.scanned > self.drive_used + tolerance {
            Verdict::Over(self.scanned - self.drive_used)
        } else {
            Verdict::Matches
        }
    }

    fn is_apfs(&self) -> bool {
        let fs = self.fs_type.to_ascii_lowercase();
        fs == "apfs" || (self.os == Os::MacOs && fs.is_empty())
    }

    /// The drive's numbers cover a pool of several subvolumes or volumes (btrfs, ZFS, APFS),
    /// so the difference is only a rough guide.
    pub fn pooled(&self) -> bool {
        self.is_apfs()
            || matches!(
                self.fs_type.to_ascii_lowercase().as_str(),
                "btrfs" | "zfs" | "bcachefs"
            )
    }

    /// Likely reasons for the verdict, the most concrete first.
    pub fn reasons(&self) -> Vec<Reason> {
        let mut out = Vec::new();
        match self.verdict() {
            Verdict::Matches => {}
            Verdict::Hidden(_) => {
                // Pooled file systems report the space of the whole pool, so other subvolumes
                // or volumes are the biggest and most likely part of the difference.
                if self.pooled() {
                    out.push(if self.is_apfs() {
                        Reason::ApfsContainer
                    } else {
                        Reason::Snapshots
                    });
                }
                if self.denied_dirs > 0 {
                    out.push(Reason::NoAccess(self.denied_dirs));
                }
                if self.excluded > 0 {
                    out.push(Reason::Excluded(self.excluded));
                }
                if self.os == Os::Windows {
                    out.push(Reason::ShadowCopies);
                }
                out.push(Reason::Metadata);
                if matches!(self.os, Os::Linux | Os::MacOs) {
                    out.push(Reason::OpenDeleted);
                }
            }
            Verdict::Over(_) => {
                out.push(Reason::ClonesAndCompression);
                out.push(Reason::ChangedDuringScan);
            }
        }
        out
    }
}

impl SpaceCheck {
    /// Headline for terminals and reports, e.g. "12.4 GiB used but not in any folder".
    pub fn headline(&self, de: bool, size: impl Fn(u64) -> String) -> String {
        let approx = match (self.pooled(), de) {
            (false, _) => "",
            (true, true) => " (ungefähr)",
            (true, false) => " (approximate)",
        };
        match (self.verdict(), de) {
            (Verdict::Matches, true) => "Laufwerk und Scan stimmen überein.".into(),
            (Verdict::Matches, false) => "Drive and scan agree.".into(),
            (Verdict::Hidden(b), true) => {
                format!("{} belegt, aber in keinem Ordner zu sehen{approx}", size(b))
            }
            (Verdict::Hidden(b), false) => {
                format!("{} used but not in any folder{approx}", size(b))
            }
            (Verdict::Over(b), true) => {
                format!("{} mehr gezählt, als das Laufwerk belegt", size(b))
            }
            (Verdict::Over(b), false) => format!("{} more counted than the drive uses", size(b)),
        }
    }

    /// Plain-text block: numbers, headline and reasons, one line each.
    pub fn lines(&self, de: bool, size: impl Fn(u64) -> String) -> Vec<String> {
        let mut out = vec![
            if de {
                format!(
                    "Laufwerk belegt: {} · Scan gefunden: {}",
                    size(self.drive_used),
                    size(self.scanned)
                )
            } else {
                format!(
                    "Drive used: {} · Scan found: {}",
                    size(self.drive_used),
                    size(self.scanned)
                )
            },
            self.headline(de, &size),
        ];
        out.extend(
            self.reasons()
                .into_iter()
                .map(|r| format!("  • {}", r.text(de, self.os))),
        );
        out
    }
}

impl Reason {
    pub fn text(self, de: bool, os: Os) -> String {
        match self {
            Reason::NoAccess(n) => {
                let how = match (os, de) {
                    (Os::Windows, true) => "Als Administrator öffnen zeigt mehr.",
                    (Os::Windows, false) => "Opening as administrator shows more.",
                    (Os::MacOs, true) => "Festplattenvollzugriff für die App zeigt mehr.",
                    (Os::MacOs, false) => "Full Disk Access for the app shows more.",
                    (_, true) => "Ein Scan mit sudo zeigt mehr.",
                    (_, false) => "Scanning with sudo shows more.",
                };
                if de {
                    format!("{n} Ordner ohne Leserecht: ihr Inhalt fehlt im Scan. {how}")
                } else {
                    let folders = if n == 1 { "folder" } else { "folders" };
                    format!("{n} {folders} without read access: their content is missing. {how}")
                }
            }
            Reason::Excluded(n) => {
                if de {
                    let verb = if n == 1 { "wurde" } else { "wurden" };
                    format!("{n} ausgelassene Ordner oder Muster (Einstellungen) {verb} nicht gezählt.")
                } else {
                    let what = if n == 1 { "skipped folder or pattern" } else { "skipped folders or patterns" };
                    format!("{n} {what} (settings) were not counted.")
                }
            }
            Reason::Snapshots => if de {
                "Andere Subvolumes und Snapshots im selben Speicherpool belegen Platz, der hier in \
                 keinem Ordner auftaucht."
            } else {
                "Other subvolumes and snapshots in the same storage pool use space that shows up in \
                 no folder here."
            }
            .into(),
            Reason::ApfsContainer => if de {
                "APFS: lokale Time-Machine-Snapshots, Auslagerung (VM) und die anderen Volumes im \
                 selben Container (Preboot, Recovery, Update) zählen mit."
            } else {
                "APFS: local Time Machine snapshots, swap (VM) and the other volumes in the same \
                 container (Preboot, Recovery, Update) count too."
            }
            .into(),
            Reason::ShadowCopies => if de {
                "Schattenkopien der Systemwiederherstellung liegen in „System Volume Information“, \
                 das nur Windows selbst lesen darf."
            } else {
                "System Restore shadow copies live in \"System Volume Information\", which only \
                 Windows itself may read."
            }
            .into(),
            Reason::Metadata => if de {
                "Verwaltung des Dateisystems: Journal, Inode- bzw. MFT-Tabellen."
            } else {
                "File system bookkeeping: journal, inode or MFT tables."
            }
            .into(),
            Reason::OpenDeleted => if de {
                "Gelöschte Dateien, die ein laufendes Programm noch offen hält; der Platz wird erst \
                 frei, wenn es sie schließt."
            } else {
                "Deleted files a running program still holds open; the space is freed once it \
                 closes them."
            }
            .into(),
            Reason::ClonesAndCompression => if de {
                "Geklonte Dateien (APFS, btrfs) teilen sich Speicher, komprimierte Dateien belegen \
                 weniger als gezählt."
            } else {
                "Cloned files (APFS, btrfs) share storage, compressed files take less than counted."
            }
            .into(),
            Reason::ChangedDuringScan => if de {
                "Während des Scans wurden Dateien gelöscht oder verkleinert."
            } else {
                "Files were deleted or shrunk during the scan."
            }
            .into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1 << 30;

    fn check(used: u64, scanned: u64, fs: &str, os: Os) -> SpaceCheck {
        SpaceCheck {
            drive_used: used,
            drive_total: 500 * GIB,
            scanned,
            denied_dirs: 0,
            excluded: 0,
            fs_type: fs.into(),
            os,
        }
    }

    #[test]
    fn small_differences_count_as_a_match() {
        assert_eq!(
            check(100 * GIB, 100 * GIB - (500 << 20), "ext4", Os::Linux).verdict(),
            Verdict::Matches
        );
        // Tiny drives: at least 64 MiB tolerance.
        assert_eq!(
            check(1 << 30, (1 << 30) - (40 << 20), "vfat", Os::Linux).verdict(),
            Verdict::Matches
        );
        assert_eq!(
            check(100 * GIB, 80 * GIB, "ext4", Os::Linux).verdict(),
            Verdict::Hidden(20 * GIB)
        );
        assert_eq!(
            check(80 * GIB, 100 * GIB, "apfs", Os::MacOs).verdict(),
            Verdict::Over(20 * GIB)
        );
    }

    #[test]
    fn reasons_follow_system_and_counters() {
        let mut c = check(100 * GIB, 60 * GIB, "btrfs", Os::Linux);
        c.denied_dirs = 3;
        c.excluded = 1;
        assert_eq!(
            c.reasons(),
            vec![
                Reason::Snapshots,
                Reason::NoAccess(3),
                Reason::Excluded(1),
                Reason::Metadata,
                Reason::OpenDeleted
            ]
        );
        let w = check(100 * GIB, 60 * GIB, "NTFS", Os::Windows);
        assert_eq!(w.reasons(), vec![Reason::ShadowCopies, Reason::Metadata]);
        let m = check(100 * GIB, 60 * GIB, "apfs", Os::MacOs);
        assert_eq!(m.reasons()[0], Reason::ApfsContainer);
        assert!(check(80 * GIB, 100 * GIB, "apfs", Os::MacOs)
            .reasons()
            .contains(&Reason::ClonesAndCompression));
        assert!(check(100 * GIB, 100 * GIB, "ext4", Os::Linux)
            .reasons()
            .is_empty());
        assert!(Reason::NoAccess(3)
            .text(true, Os::Windows)
            .contains("Administrator"));
    }
}
