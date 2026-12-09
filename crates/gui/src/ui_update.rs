//! Update notice in the status bar and the confirmation dialog (see `updater.rs`).

use super::*;
use dirsize_core::update::{self as core_update, InstallKind};
use updater::UpdateState;

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl DirectorySizeApp {
    /// At start: tidy up after an update, then check once a day (if enabled).
    pub(super) fn init_updates(&mut self) {
        if self.update_kind.can_self_update() {
            updater::cleanup_after_update();
        }
        if !self.update_kind.checks_for_updates() || !self.settings.update_check {
            return;
        }
        let now = now_secs();
        let due =
            now.saturating_sub(self.settings.update_last_check) >= updater::CHECK_INTERVAL_SECS;
        if due || updater::force_check() {
            self.settings.update_last_check = now;
            self.save_settings();
            self.update = UpdateState::start_check();
        }
    }

    /// Advances the background check/install; restarts once the new version is in place.
    pub(super) fn poll_update(&mut self, ctx: &egui::Context) {
        let was_installing = matches!(self.update, UpdateState::Installing(..));
        if self.update.poll() {
            ctx.request_repaint_after(std::time::Duration::from_millis(300));
        }
        if was_installing && matches!(self.update, UpdateState::Installed(_)) {
            self.update_restart = true;
        }
        if !std::mem::take(&mut self.update_restart) {
            return;
        }
        if let UpdateState::Installed(exe) = &self.update {
            // Unsaved text in the editor would be lost: restart later from the status bar.
            if self.editor_modal.as_ref().is_some_and(|ed| ed.doc.dirty) {
                let tr = self.settings.lang.strings();
                self.status_toast = Some((tr.upd_save_first.to_string(), true));
                return;
            }
            let exe = exe.clone();
            self.save_settings();
            let open = self.vm.store().map(|s| s.root_path().to_path_buf());
            if let Err(e) = updater::restart(&exe, open.as_deref()) {
                self.status_toast = Some((e, true));
                self.update = UpdateState::Idle;
            }
        }
    }

    /// Status bar (right-to-left layout): "Update vX" while one is available.
    pub(super) fn update_status_widget(&mut self, ui: &mut egui::Ui) {
        let pal = self.palette;
        let tr = self.settings.lang.strings();
        let (text, color) = match &self.update {
            UpdateState::Available(rel) => {
                (format!("{} v{}", tr.upd_available, rel.version), pal.accent)
            }
            UpdateState::Installing(..) => (tr.upd_installing.to_string(), pal.text_secondary),
            UpdateState::Failed(..) => (tr.upd_failed.to_string(), pal.danger),
            UpdateState::Installed(_) => (tr.upd_restart.to_string(), pal.accent),
            _ => return,
        };
        let resp = ui.add(
            egui::Button::new(RichText::new(text).size(11.5).strong().color(color)).frame(false),
        );
        if resp.clicked() {
            match self.update {
                UpdateState::Installing(..) => {}
                UpdateState::Installed(_) => self.update_restart = true,
                _ => self.update_dialog = true,
            }
        }
        ui.label(RichText::new("•").size(11.5).color(pal.text_muted));
    }

    pub(super) fn show_update_dialog(&mut self, ctx: &egui::Context) {
        if !self.update_dialog {
            return;
        }
        let (rel, error) = match &self.update {
            UpdateState::Available(rel) => (rel.clone(), None),
            UpdateState::Failed(rel, e) => (rel.clone(), Some(e.clone())),
            _ => {
                self.update_dialog = false;
                return;
            }
        };
        let tr = self.settings.lang.strings();
        let pal = self.palette;
        let kind = self.update_kind;
        let mut close = false;
        let mut install = false;
        let modal = egui::Modal::new(egui::Id::NULL.with("update_dialog")).show(ctx, |ui| {
            ui.set_max_width(460.0);
            ui.heading(format!("{} v{}", tr.upd_title, rel.version));
            ui.label(
                RichText::new(format!(
                    "v{}  »  v{}",
                    updater::current_version(),
                    rel.version
                ))
                .color(pal.text_muted),
            );
            ui.add_space(8.0);
            if let Some(e) = &error {
                ui.label(RichText::new(format!("{}: {e}", tr.upd_failed)).color(pal.danger));
                ui.add_space(6.0);
            }
            let command = match kind {
                InstallKind::Npm => Some("npm update -g @k-lani/k-dirsize"),
                InstallKind::Winget => Some("winget upgrade KLANI.DirectorySize"),
                _ => None,
            };
            match kind {
                InstallKind::Portable => {
                    ui.label(tr.upd_portable_text);
                }
                InstallKind::Npm | InstallKind::Winget => {
                    ui.label(if kind == InstallKind::Npm {
                        tr.upd_npm_text
                    } else {
                        tr.upd_winget_text
                    });
                    if let Some(c) = command {
                        ui.add_space(4.0);
                        ui.code(c);
                    }
                }
                _ => {
                    ui.label(tr.upd_manual_text);
                }
            }
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                match kind {
                    InstallKind::Portable => {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(tr.upd_install_now)
                                        .strong()
                                        .color(Color32::WHITE),
                                )
                                .fill(pal.accent),
                            )
                            .clicked()
                        {
                            install = true;
                        }
                    }
                    InstallKind::Npm | InstallKind::Winget => {
                        if let Some(c) = command {
                            if ui.button(tr.upd_copy).clicked() {
                                ui.ctx().copy_text(c.to_string());
                                close = true;
                            }
                        }
                    }
                    _ => {
                        if ui.button(tr.upd_open_download).clicked() {
                            let _ = platform::open_url(core_update::RELEASES_PAGE);
                            close = true;
                        }
                    }
                }
                if ui.button(tr.upd_changes).clicked() {
                    let _ = platform::open_url(core_update::RELEASES_PAGE);
                }
                if ui.button(tr.upd_later).clicked() {
                    close = true;
                }
            });
        });
        if modal.should_close() {
            close = true;
        }
        if install {
            self.update = UpdateState::start_install(rel);
            close = true;
        }
        if close {
            self.update_dialog = false;
        }
    }
}
