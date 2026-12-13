//! Take the selection from the scan, never enumerate new paths after confirmation.
use super::*;
use std::io;

pub(super) struct Plan {
    folder: Destination,
    groups: Vec<(FileInfo, Vec<PathBuf>)>,
    copies: usize,
    bytes: u64,
}

fn stale() -> io::Error {
    io::Error::other(
        "Auswahl geändert oder geschützt. Neu prüfen. / Selection changed or protected. Rescan.",
    )
}

impl Plan {
    pub(super) fn prepare(
        root: &Path,
        chosen: &Path,
        list: &Listing,
        busy: impl Fn(&Path) -> bool,
    ) -> io::Result<Self> {
        let folder = Destination::new(chosen)?;
        let base = root.canonicalize()?;
        let relative = folder
            .folder
            .strip_prefix(&base)
            .map_err(|_| io::Error::other("Ordner außerhalb des Scans / Outside scan"))?;
        let prefix = root.join(relative);
        let mut groups = Vec::new();
        let mut copies = 0;
        let mut bytes = 0u64;
        for g in &list.groups {
            if g.managed {
                continue;
            }
            let paths: Vec<_> = g
                .names
                .iter()
                .filter(|p| p.starts_with(&prefix))
                .cloned()
                .collect();
            if paths.is_empty() {
                continue;
            }
            if paths.len() as u64 > g.info.links
                || g.info.stamp.volume != folder.volume()
                || paths.iter().any(|p| busy(p) || blocked(p))
            {
                return Err(stale());
            }
            let n = paths.len().min(g.info.links.saturating_sub(1) as usize);
            copies += n;
            bytes = bytes.saturating_add(g.info.stamp.len.saturating_mul(n as u64));
            groups.push((g.info.clone(), paths));
        }
        if copies == 0 {
            return Err(io::Error::other(
                "Keine erfassten Hardlinks im Ordner / No scanned links in folder",
            ));
        }
        Ok(Self {
            folder,
            groups,
            copies,
            bytes,
        })
    }

    pub(super) fn count(&self) -> usize {
        self.copies
    }

    pub(super) fn review(&self, ui: &mut egui::Ui, lang: Lang, unit: SizeUnitStyle) {
        ui.strong(self.folder.folder.display().to_string());
        ui.heading(format!(
            "{} {} · ≈ +{}",
            self.copies,
            lang.text("Kopien", "copies"),
            format_size_locale(self.bytes, unit, lang)
        ));
        ui.label(lang.text("Nur die aufgeführten Pfade aus dem Scan. Programme vorher schließen. Die Kopien übernehmen den aktuellen Inhalt, auch bei einer Abweichung. Stopp lässt fertige Kopien bestehen.",
            "Only paths listed from the scan. Close applications first. Copies keep current contents, even if changed. Stopping keeps completed copies."));
        ScrollArea::vertical()
            .max_height(ui.available_height() * 0.7)
            .show(ui, |ui| {
                for (info, paths) in &self.groups {
                    for (i, p) in paths.iter().enumerate() {
                        if (i + 1) as u64 == info.links {
                            ui.weak(format!(
                                "{} · {}",
                                p.display(),
                                lang.text("bleibt als letzter Name", "retained as last name")
                            ));
                        } else {
                            ui.label(p.display().to_string());
                        }
                    }
                }
            });
    }

    fn execute(&self, progress: &Progress, log: impl Fn(&Detach)) -> Result<(), String> {
        let check = || {
            if progress.cancel.load(Ordering::Relaxed) {
                Err(io::ErrorKind::Interrupted.into())
            } else {
                Ok(())
            }
        };
        let run = || -> io::Result<()> {
            self.folder.check()?;
            if dirsize_scanner::filesystem_space(&self.folder.folder)
                .is_some_and(|s| s.free_bytes < self.bytes)
            {
                return Err(io::Error::other(
                    "Nicht genug freier Platz / Insufficient free space",
                ));
            }
            // Preflight every reviewed group before replacing the first path.
            for (info, paths) in &self.groups {
                for p in paths {
                    check()?;
                    platform::require_destination_access(p).map_err(io::Error::other)?;
                    if !p.canonicalize()?.starts_with(&self.folder.folder)
                        || p.symlink_metadata()?.permissions().readonly()
                    {
                        return Err(io::Error::other(format!(
                            "Schreibschutz oder Pfad prüfen / Check write protection or path: {}",
                            p.display()
                        )));
                    }
                    Detach::prepare(p, info)?;
                }
            }
            for (info, paths) in &self.groups {
                let mut expected = info.clone();
                for (index, path) in paths.iter().enumerate() {
                    check()?;
                    self.folder.check()?;
                    if !path.canonicalize()?.starts_with(&self.folder.folder) {
                        return Err(stale());
                    }
                    if index > 0 {
                        let current = file_info(path)?;
                        if !current.stamp.same_object(&info.stamp)
                            || current.stamp.modified != info.stamp.modified
                            || current.stamp.len != info.stamp.len
                            || current.links != info.links - index as u64
                        {
                            return Err(stale());
                        }
                        expected = current;
                    }
                    if expected.links == 1 {
                        break;
                    }
                    let plan = Detach::prepare(path, &expected)?;
                    plan.apply(check)
                        .map_err(|e| io::Error::other(format!("{} · {e}", path.display())))?;
                    log(&plan);
                    progress.checked.fetch_add(1, Ordering::Relaxed);
                }
            }
            Ok(())
        };
        run().map_err(|e| e.to_string())
    }

    pub(super) fn run(self, progress: &Progress, lang: Lang) -> Outcome {
        let error = self.execute(progress, Detach::log).err();
        let done = progress.checked.load(Ordering::Relaxed);
        let mut lines = vec![format!(
            "{done} / {} {}",
            self.copies,
            lang.text("Kopien erstellt", "copies created")
        )];
        let failed = error.is_some();
        lines.extend(error);
        Outcome::Done {
            changed: done > 0,
            failed,
            lines,
            files: vec![],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dirsize_core::temp_dir::TempDir;
    use std::fs;

    #[test]
    fn detach_only_reviewed_names_inside_folder_and_stop_on_stale_input() {
        let d = TempDir::new().unwrap();
        let root = d.path();
        let app = root.join("app");
        fs::create_dir(&app).unwrap();
        let outside = root.join("app-other");
        let a = app.join("a");
        let b = app.join("b");
        let c = app.join("c");
        let last = app.join("last");
        let new = app.join("added-after-review");
        fs::write(&outside, b"original").unwrap();
        fs::hard_link(&outside, &a).unwrap();
        fs::hard_link(&outside, &b).unwrap();
        fs::write(&c, b"other").unwrap();
        fs::hard_link(&c, &last).unwrap();
        let plan = || {
            let inventory = hardlinks::inspect(
                vec![
                    outside.clone(),
                    a.clone(),
                    b.clone(),
                    c.clone(),
                    last.clone(),
                ],
                &Progress::default(),
            )
            .unwrap();
            let list = Listing {
                groups: inventory
                    .groups
                    .into_iter()
                    .map(|g| Set {
                        managed: false,
                        names: g.paths,
                        info: g.info,
                        check: None,
                        original_mode: None,
                        readonly: false,
                        copies: vec![],
                        saved: 0,
                    })
                    .collect(),
                skipped: 0,
            };
            Plan::prepare(root, &app, &list, |_| false).unwrap()
        };
        let p = plan();
        assert_eq!(p.count(), 3);
        let progress = Progress::default();
        progress.cancel.store(true, Ordering::Relaxed);
        assert!(p.execute(&progress, |_| {}).is_err());
        assert_eq!(file_info(&a).unwrap().links, 3);
        progress.cancel.store(false, Ordering::Relaxed);
        fs::write(&c, b"new version").unwrap();
        assert!(p.execute(&progress, |_| {}).is_err());
        assert_eq!(file_info(&a).unwrap().links, 3);
        let p = plan();
        fs::write(&new, b"never touch").unwrap();
        p.execute(&progress, |_| {}).unwrap();
        assert_eq!(progress.checked.load(Ordering::Relaxed), 3);
        for f in [&outside, &a, &b, &c, &last] {
            assert_eq!(file_info(f).unwrap().links, 1);
        }
        fs::write(&a, b"updated").unwrap();
        assert_eq!(fs::read(&b).unwrap(), b"original");
        assert_eq!(fs::read(&outside).unwrap(), b"original");
        assert_eq!(fs::read(&new).unwrap(), b"never touch");
    }
}
