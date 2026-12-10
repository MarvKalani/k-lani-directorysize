//! Background deletion for both file panes, the basket and verified photo copies.
use super::*;
use dirsize_core::{CoreError, DeleteProgress};
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex};

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Phase {
    #[default]
    Running,
    PauseRequested,
    Paused,
    Stopping,
    Refreshing,
}

#[derive(Clone, Default)]
struct State {
    phase: Phase,
    path: PathBuf,
    done: u64,
    errors: u64,
}

#[derive(Default)]
pub(super) struct Control {
    state: Mutex<State>,
    wake: Condvar,
}

impl Control {
    pub(super) fn before(&self, path: &Path) -> bool {
        let mut state = self.state.lock().unwrap();
        if state.path != path {
            state.path.clear();
            state.path.push(path);
        }
        while matches!(state.phase, Phase::PauseRequested | Phase::Paused) {
            state.phase = Phase::Paused;
            state = self.wake.wait(state).unwrap();
        }
        state.phase != Phase::Stopping
    }
    pub(super) fn removed(&self) {
        self.state.lock().unwrap().done += 1;
    }
    pub(super) fn failed(&self) {
        self.state.lock().unwrap().errors += 1;
    }
    fn pause(&self) {
        let mut s = self.state.lock().unwrap();
        if s.phase == Phase::Running {
            s.phase = Phase::PauseRequested;
        }
    }
    fn resume(&self) {
        let mut s = self.state.lock().unwrap();
        if matches!(s.phase, Phase::PauseRequested | Phase::Paused) {
            s.phase = Phase::Running;
        }
        self.wake.notify_all();
    }
    pub(super) fn stop(&self) {
        self.state.lock().unwrap().phase = Phase::Stopping;
        self.wake.notify_all();
    }
    pub(super) fn stopped(&self) -> bool {
        self.state.lock().unwrap().phase == Phase::Stopping
    }
    fn count(&self) -> u64 {
        self.state.lock().unwrap().done
    }
    pub(super) fn dialog(
        &self,
        ctx: &egui::Context,
        lang: Lang,
        title: &str,
        permanent: bool,
        total: u64,
    ) {
        let s = self.state.lock().unwrap().clone();
        egui::Modal::new(egui::Id::unique("deletion-progress")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 60.).clamp(200., 590.));
            ui.heading(title);
            let phase = match s.phase {
                Phase::Running => lang.text("Wird bearbeitet", "Processing"),
                Phase::PauseRequested => lang.text(
                    "Pause angefordert …",
                    "Pausing after the current operation…",
                ),
                Phase::Paused => lang.text("Pausiert", "Paused"),
                Phase::Stopping => {
                    lang.text("Wird gestoppt …", "Stopping after the current operation…")
                }
                Phase::Refreshing => {
                    lang.text("Verzeichnis wird aktualisiert …", "Refreshing directory…")
                }
            };
            ui.label(phase);
            if let Some(name) = s.path.file_name() {
                ui.strong(name.to_string_lossy());
            }
            ui.add(egui::Label::new(s.path.to_string_lossy().as_ref()).wrap());
            let n = format_int_locale(s.done, lang);
            let total_label = format_int_locale(total, lang);
            ui.label(if permanent {
                format!(
                    "{n} {} · {} {total_label}",
                    lang.text("Einträge gelöscht", "entries deleted"),
                    lang.text("laut Scan", "in scan")
                )
            } else {
                format!(
                    "{n} / {total_label} {}",
                    lang.text("Auswahlobjekte abgeschlossen", "selected items completed")
                )
            });
            ui.add(egui::ProgressBar::new(
                (s.done as f64 / total.max(1) as f64).min(1.) as f32,
            ));
            if s.errors > 0 {
                ui.label(format!("{} {}", s.errors, lang.text("Fehler", "errors")));
            }
            ui.horizontal(|ui| {
                if matches!(s.phase, Phase::PauseRequested | Phase::Paused) {
                    if ui
                        .add(
                            egui::Button::new(lang.text("Fortsetzen", "Resume"))
                                .min_size(Vec2::new(108., 26.)),
                        )
                        .clicked()
                    {
                        self.resume();
                    }
                } else if ui
                    .add_enabled(
                        s.phase == Phase::Running,
                        egui::Button::new(lang.text("Pause", "Pause"))
                            .min_size(Vec2::new(108., 26.)),
                    )
                    .clicked()
                {
                    self.pause();
                }
                if ui
                    .add_enabled(
                        !matches!(s.phase, Phase::Stopping | Phase::Refreshing),
                        egui::Button::new(lang.text("Stoppen", "Stop")),
                    )
                    .clicked()
                {
                    self.stop();
                }
            });
        });
        if self.state.lock().unwrap().phase != Phase::Paused || s.phase != Phase::Paused {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
    }
}

struct Observer<'a> {
    control: &'a Control,
    interrupted: bool,
}
impl DeleteProgress for Observer<'_> {
    fn before(&mut self, path: &Path) -> Result<(), CoreError> {
        if self.control.before(path) {
            Ok(())
        } else {
            self.interrupted = true;
            Err(CoreError::Io("Stopped".into()))
        }
    }
    fn removed(&mut self) {
        self.control.removed();
    }
}

pub(super) struct Request {
    paths: Vec<PathBuf>,
    mode: DeleteMode,
    right: bool,
}

#[derive(Default)]
struct Summary {
    stopped: bool,
    targets: usize,
    error: Option<String>,
    freed: u64,
    os_elapsed: Duration,
    tree_elapsed: Duration,
}

pub(super) struct Job {
    control: Arc<Control>,
    worker: std::thread::JoinHandle<(ViewModel, Option<SecondaryPane>, Summary)>,
    mode: DeleteMode,
    right: bool,
    total: u64,
    close: bool,
    anchor: Option<(usize, Vec<PathBuf>)>,
    root: PathBuf,
    other_refresh_path: Option<PathBuf>,
}

impl DirectorySizeApp {
    pub(super) fn queue_delete_paths(
        &mut self,
        paths: Vec<PathBuf>,
        mode: DeleteMode,
        right: bool,
    ) {
        if self.queued_delete.is_none()
            && self.delete_job.is_none()
            && self.photo_batch.is_none()
            && !paths.is_empty()
        {
            self.queued_delete = Some(Request { paths, mode, right });
        }
    }
    pub(super) fn queue_delete_nodes(&mut self, ids: &[NodeId], mode: DeleteMode, right: bool) {
        let store = if right {
            self.secondary_pane.as_ref().and_then(|p| p.vm.store())
        } else {
            self.vm.store()
        };
        let Some(store) = store else {
            return;
        };
        let paths: Vec<_> = store
            .dedup_selection(ids)
            .into_iter()
            .map(|id| store.full_path(id))
            .collect();
        if paths.is_empty() {
            self.status_toast = Some((self.settings.lang.strings().err_root_delete.into(), true));
            return;
        }
        self.queue_delete_paths(paths, mode, right);
    }
    fn launch_delete(&mut self, req: Request, ctx: egui::Context) {
        let opts = self.scan_options();
        let other_refresh_path = self.secondary_pane.as_ref().map(|sp| sp.current_dir_path());
        let anchor = self
            .secondary_pane
            .as_ref()
            .and_then(|sp| sp.cursor_anchor());
        let vm = if req.right {
            let Some(sp) = self.secondary_pane.as_mut() else {
                return;
            };
            &mut sp.vm
        } else {
            &mut self.vm
        };
        let Some(store) = vm.store() else {
            return;
        };
        let Some(ids) = req
            .paths
            .iter()
            .map(|p| store.find_node_by_path(p).filter(|id| *id != NodeId::ROOT))
            .collect::<Option<Vec<_>>>()
        else {
            self.status_toast = Some((
                self.settings
                    .lang
                    .text(
                        "Auswahl hat sich geändert. Bitte erneut prüfen.",
                        "Selection changed. Please review it again.",
                    )
                    .into(),
                true,
            ));
            return;
        };
        let ids = store.dedup_selection(&ids);
        let total = if req.mode == DeleteMode::Permanent {
            ids.iter()
                .filter_map(|&id| store.get(id))
                .map(|n| {
                    if n.is_dir() {
                        1 + u64::from(n.file_count) + u64::from(n.dir_count)
                    } else {
                        1
                    }
                })
                .sum()
        } else {
            ids.len() as u64
        };
        let root = store.root_path().to_owned();
        let control = Arc::new(Control::default());
        let run = control.clone();
        let mut vm = std::mem::take(vm);
        let mut peer = if !req.right && self.dual_pane {
            self.secondary_pane.take()
        } else {
            None
        };
        let mode = req.mode;
        let worker = std::thread::spawn(move || {
            let mut out = Summary::default();
            let mut observer = Observer {
                control: &run,
                interrupted: false,
            };
            let mut partial = Vec::new();
            for id in ids {
                if run.stopped() {
                    break;
                }
                let Some(store) = vm.store() else {
                    break;
                };
                let path = store.full_path(id);
                let before = run.count();
                match vm.delete_node(id, mode, Some(&mut observer)) {
                    Ok(CommandOutcome::Deleted {
                        delta,
                        os_elapsed,
                        tree_elapsed,
                        ..
                    }) => {
                        out.os_elapsed += os_elapsed;
                        out.tree_elapsed += tree_elapsed;
                        out.targets += 1;
                        out.freed += delta.freed_allocated;
                    }
                    Err(e) => {
                        if !observer.interrupted {
                            run.failed();
                            out.error = Some(format!("{} — {e}", path.display()));
                        }
                        let removed = run.count() - before;
                        if removed > 0 {
                            let _ = ActionLog::append(&ActionLogEntry::now(
                                ActionKind::PartialPermanent,
                                0,
                                removed.min(u32::MAX as u64) as u32,
                                path.clone(),
                                None,
                            ));
                            partial.push(path);
                        }
                    }
                    _ => {}
                }
            }
            out.stopped = run.stopped();
            if !partial.is_empty() {
                {
                    let mut s = run.state.lock().unwrap();
                    s.phase = Phase::Refreshing;
                }
                for path in partial {
                    let Some(id) = vm.store().and_then(|s| s.find_node_by_path(&path)) else {
                        continue;
                    };
                    if let Err(e) = vm.dispatch(Command::RefreshSubtree {
                        id,
                        options: opts.clone(),
                    }) {
                        out.error = Some(e);
                    }
                }
            }
            if run.count() > 0 {
                if let Some(sp) = peer.as_mut() {
                    run.state.lock().unwrap().phase = Phase::Refreshing;
                    sp.refresh_current(&opts);
                }
            }
            ctx.request_repaint();
            (vm, peer, out)
        });
        self.delete_job = Some(Job {
            worker,
            control,
            mode,
            right: req.right,
            total,
            close: false,
            anchor,
            root,
            other_refresh_path,
        });
    }

    pub(super) fn show_delete_job(&mut self, ui: &mut egui::Ui) -> bool {
        let ctx = ui.ctx();
        if let Some(req) = &self.queued_delete {
            let busy = if req.right {
                self.secondary_pane
                    .as_ref()
                    .is_some_and(|sp| sp.vm.is_busy())
            } else {
                self.vm.is_busy()
            };
            if busy {
                if req.right {
                    if let Some(sp) = self.secondary_pane.as_mut() {
                        let _ = sp.vm.poll_async_jobs();
                    }
                } else {
                    self.poll_jobs(ctx);
                }
                let lang = self.settings.lang;
                egui::Modal::new(egui::Id::unique("prepare-delete")).show(ctx, |ui| {
                    ui.spinner();
                    ui.label(lang.text(
                        "Löschvorgang wird nach dem laufenden Scan gestartet.",
                        "Deletion will start when the current scan finishes.",
                    ));
                    if ui.button(lang.text("Stoppen", "Stop")).clicked() {
                        self.queued_delete = None;
                    }
                });
                ctx.request_repaint_after(Duration::from_millis(50));
                return true;
            }
        }
        if let Some(req) = self.queued_delete.take() {
            self.launch_delete(req, ctx.clone());
        }
        let Some(job) = self.delete_job.as_mut() else {
            return false;
        };
        if ctx.input(|i| i.viewport().close_requested()) {
            job.close = true;
            job.control.stop();
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
        let lang = self.settings.lang;
        let permanent = job.mode == DeleteMode::Permanent;
        if !job.worker.is_finished() {
            job.control.dialog(
                ctx,
                lang,
                if permanent {
                    lang.text("Endgültig löschen", "Permanently deleting")
                } else {
                    lang.text("In den Papierkorb verschieben", "Moving to trash")
                },
                permanent,
                job.total,
            );
            return true;
        }
        let job = self.delete_job.take().unwrap();
        if job.close {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        let Ok((vm, peer, out)) = job.worker.join() else {
            self.status_toast = Some((
                lang.text(
                    "Löschvorgang unterbrochen. Verzeichnis erneut scannen.",
                    "Delete worker interrupted. Rescan the directory.",
                )
                .into(),
                true,
            ));
            if !job.right {
                self.start_scan_with(job.root, false);
            } else {
                self.refresh_secondary_if_open();
            }
            return false;
        };
        let count = job.control.count();
        if job.right {
            if let Some(sp) = self.secondary_pane.as_mut() {
                sp.vm = vm;
                sp.marked.clear();
                sp.restore_cursor(job.anchor);
            }
            if count > 0 {
                self.refresh_main_for_paths(&[job.other_refresh_path.unwrap_or(job.root)]);
            }
        } else {
            self.vm = vm;
            self.multi_selected.clear();
            self.ensure_valid_nav_dir();
            if peer.is_some() {
                self.secondary_pane = peer;
            }
        }
        self.log_dirty = true;
        self.basket_sync_key = None;
        self.mount_refresh.request();
        if permanent && count > 0 && !out.stopped && out.error.is_none() {
            self.deletion_celebration = Some((std::time::Instant::now(), out.targets));
        }
        let mut msg = format!(
            "{} {}",
            format_int_locale(count, lang),
            if permanent {
                lang.text("Einträge gelöscht", "entries deleted")
            } else {
                lang.text("Objekte im Papierkorb", "items moved to trash")
            }
        );
        if !out.stopped && out.error.is_none() {
            msg.push_str(&format!(" · {}", self.fmt_size(out.freed)));
            if !job.right {
                msg.push_str(&format!(
                    " · OS {:.1} ms, {} {:.1} µs",
                    out.os_elapsed.as_secs_f64() * 1000.,
                    lang.strings().toast_tree_delta,
                    out.tree_elapsed.as_secs_f64() * 1_000_000.
                ));
            }
        }
        if out.stopped {
            msg.push_str(lang.text(" · gestoppt", " · stopped"));
        }
        let error = out.error.is_some();
        if let Some(e) = out.error {
            msg.push_str(&format!(
                " · {} {} · {e}",
                job.control.state.lock().unwrap().errors.max(1),
                lang.text("Fehler", "errors")
            ));
        }
        self.status_toast = Some((msg, error));
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn paused_worker_sleeps_and_can_resume_or_stop() {
        for stop in [false, true] {
            let control = Arc::new(Control::default());
            assert!(control.before(Path::new("one")));
            control.removed();
            control.pause();
            let c = control.clone();
            let worker = std::thread::spawn(move || {
                if c.before(Path::new("two")) {
                    c.removed();
                }
            });
            let deadline = std::time::Instant::now() + Duration::from_secs(3);
            while control.state.lock().unwrap().phase != Phase::Paused {
                assert!(std::time::Instant::now() < deadline);
                std::thread::yield_now();
            }
            assert_eq!(control.count(), 1);
            if stop {
                control.stop()
            } else {
                control.resume()
            }
            worker.join().unwrap();
            assert_eq!(control.count(), if stop { 1 } else { 2 });
        }
    }
}
