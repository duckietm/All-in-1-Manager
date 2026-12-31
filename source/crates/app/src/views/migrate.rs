//! The move from Polaris (Java) to Octane-Emulator (Rust). After a login the server is looked at: when Polaris still
//! runs the hotel, a window asks to migrate, and the rest of the program waits until that has been done. The database
//! and the CMS stay as they are; Polaris' start script, service and config.ini are kept beside the new ones.

use std::sync::Arc;

use aio_remote::emulator::{self, EmulatorSource};
use eframe::egui::{self, RichText};
use parking_lot::Mutex;

use crate::gui::log_view::{self, LogLines};
use crate::gui::theme::Palette;
use crate::gui::{widgets, Request, Shared};
use crate::i18n::{t, tf};
use crate::views::emulator::{self as step, Setup};

#[derive(Default)]
struct State {
    /// The login the look at the server was for; a newer login drops the answer of an older one.
    generation: u64,
    /// Polaris runs this hotel: the window is open.
    needed: bool,
    running: bool,
    source: EmulatorSource,
    whitelist: String,
    /// The setup steps done, with what each said.
    done: Vec<String>,
    log: LogLines,
    error: Option<String>,
    /// The migration has been done: what runs now.
    finished: Option<String>,
}

#[derive(Default, Clone)]
pub struct MigrateView {
    state: Arc<Mutex<State>>,
}

/// What the window asks of the program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Disconnect,
}

impl MigrateView {
    /// Looks at the new login's server: Polaris there opens the window.
    pub fn session_changed(&self, shared: &Shared) {
        let generation = {
            let mut s = self.state.lock();
            let generation = s.generation + 1;
            *s = State { generation, ..State::default() };
            generation
        };
        let Some(server) = shared.session() else { return };
        let state = self.state.clone();
        let status = shared.clone();
        shared.spawn(async move {
            // Octane UI in its old folder (/var/www/Octane): moved to the new one first, so every tool finds it.
            match aio_remote::octane::move_to_new_folder(server.as_ref(), &|_| {}).await {
                Ok(moved) if !moved.is_empty() => {
                    status.request(Request::ReloadVersions);
                    status.set_status(&tf("Octane UI moved to {folder}: the site serves it from there.", &[("folder", &moved.join(", "))]));
                }
                Ok(_) => {}
                Err(error) => status.set_status(&tf("Octane UI could not be moved to its new folder: {error}", &[("error", &format!("{error:#}"))])),
            }
            // A server the look fails on is left alone: the Emulator step says what it finds.
            let Ok(found) = emulator::inspect(server.as_ref()).await else { return };
            let mut s = state.lock();
            if s.generation == generation && found.needs_migration() {
                s.needed = true;
                s.whitelist = step::whitelist_for(&found, &server.login().host);
            }
        });
    }

    pub fn busy(&self) -> bool {
        self.state.lock().running
    }

    /// The window is open: everything else waits.
    pub fn blocking(&self) -> bool {
        self.state.lock().needed
    }

    fn migrate(&self, shared: &Shared) {
        let Some(server) = shared.session() else { return };
        let setup = {
            let mut s = self.state.lock();
            s.running = true;
            s.error = None;
            s.done.clear();
            s.log.clear();
            Setup { source: s.source, timezone: None, whitelist: s.whitelist.clone(), migrate: true }
        };
        let state = self.state.clone();
        let ctx = shared.ctx.clone();
        let shared = shared.clone();
        shared.clone().spawn(async move {
            let log = {
                let (state, ctx) = (state.clone(), ctx.clone());
                move |line: &str| {
                    state.lock().log.push(line);
                    ctx.request_repaint_after(crate::gui::step::LOG_REDRAW);
                }
            };
            let done = {
                let state = state.clone();
                move |text: &str| state.lock().done.push(text.to_string())
            };
            let result = step::setup(server.as_ref(), &setup, &log, &done).await;
            let mut s = state.lock();
            s.running = false;
            match result {
                Ok(started) => {
                    s.finished = Some(step::started_message(&started));
                    drop(s);
                    shared.request(Request::ReloadVersions);
                    shared.set_status(t("The emulator is migrated: Octane-Emulator runs the hotel."));
                }
                Err(error) => {
                    s.log.push(format!("ERROR: {error:#}"));
                    s.error = Some(format!("{error:#}"));
                }
            }
        });
    }

    /// Draws the window while it is needed, over everything else.
    pub fn show(&self, ctx: &egui::Context, palette: &Palette, shared: &Shared) -> Option<Action> {
        if !self.blocking() {
            return None;
        }
        let mut action = None;
        let mut start = false;
        let mut close = false;
        egui::Modal::new(egui::Id::new("migrate-emulator")).frame(widgets::card_frame(palette).inner_margin(egui::Margin::symmetric(26, 22))).show(ctx, |ui| {
            ui.set_width(760.0);
            let mut s = self.state.lock();
            ui.label(RichText::new(t("Migrate the emulator")).size(19.0).strong());
            ui.add_space(4.0);
            widgets::muted(
                ui,
                palette,
                t("This hotel still runs Polaris (Java). The All-in-1 Manager now runs Octane-Emulator (Rust) instead: the same hotel on the same database, so every table, user, room and the CMS stay as they are. Everything else waits until the emulator is migrated."),
                13.0,
            );
            ui.add_space(8.0);
            for line in [
                t("Polaris is stopped; its start script, emulator.service and config.ini are kept as *.polaris, the jar stays in target/."),
                t("Octane-Emulator comes in its place, with config.ini's database settings and db.ssl.mode=disable, under emulator.service."),
                t("On its first start it copies the database (backups/database beside config.ini), then brings it up to date. The hotel is offline for a few minutes."),
            ] {
                ui.label(RichText::new(format!("•  {line}")).size(12.5));
            }
            ui.add_space(10.0);
            let idle = !s.running && s.finished.is_none();
            ui.add_enabled_ui(idle, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(t("Where the emulator comes from")).size(12.0).strong().color(palette.muted));
                    if ui.radio(s.source == EmulatorSource::Release, t("The newest release (recommended)")).clicked() {
                        s.source = EmulatorSource::Release;
                    }
                    if ui.radio(s.source == EmulatorSource::Dev, t("The dev branch, built on the server")).clicked() {
                        s.source = EmulatorSource::Dev;
                    }
                });
            });
            if s.running || !s.done.is_empty() || s.finished.is_some() || s.error.is_some() {
                ui.add_space(10.0);
                for (i, check) in step::setup_checks().iter().enumerate() {
                    let (mark, detail) = match s.done.get(i) {
                        Some(detail) => ("✔", detail.as_str()),
                        None if s.running && i == s.done.len() => ("…", ""),
                        None if s.error.is_some() && i == s.done.len() => ("✖", ""),
                        None => ("·", ""),
                    };
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(mark).monospace());
                        ui.label(t(check));
                        if !detail.is_empty() {
                            ui.label(RichText::new(detail).size(12.0).color(palette.subtle));
                        }
                    });
                }
                ui.add_space(8.0);
                log_view::show(ui, "migrate-emulator", &mut s.log, Some(240.0), "");
            }
            if let Some(error) = &s.error {
                ui.add_space(6.0);
                ui.label(RichText::new(tf("The migration stopped: {error}", &[("error", error)])).color(palette.error_text));
                ui.label(RichText::new(t("Polaris' files are kept (*.polaris): fix the cause and try again.")).size(12.0).color(palette.subtle));
            }
            if let Some(finished) = &s.finished {
                ui.add_space(6.0);
                ui.label(RichText::new(t("The emulator is migrated")).strong().color(palette.success_text));
                ui.label(RichText::new(finished).size(12.5));
            }
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                if s.finished.is_some() {
                    close = ui.add(widgets::primary_button(t("Continue"))).clicked();
                } else {
                    let label = if s.error.is_some() { t("Try again") } else { t("Migrate emulator") };
                    start = widgets::button(ui, !s.running, widgets::Look::Primary, label).clicked();
                    if widgets::button(ui, !s.running, widgets::Look::Secondary, t("Disconnect")).clicked() {
                        action = Some(Action::Disconnect);
                    }
                    if s.running {
                        ui.spinner();
                        ui.label(RichText::new(t("Migrating ... this can take a few minutes.")).color(palette.subtle));
                    }
                }
            });
        });
        if start {
            self.migrate(shared);
        }
        if close {
            self.state.lock().needed = false;
        }
        action
    }
}
