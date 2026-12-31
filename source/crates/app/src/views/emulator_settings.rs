//! Emulator settings: the whole `emulator_settings` table of the hotel, read and edited through the same MariaDB
//! login as the SQL Editor.
//!
//! The other windows each name the few keys they need, so every setting a newer Polaris adds stays out of the manager
//! until someone writes it down. This one names none: it lists the rows the hotel really has, grouped by what comes
//! before the first dot, with a search over key, value and the emulator's own comment. A key an emulator update
//! brings is here the next time the window is opened.
//!
//! The emulator reads these settings when it starts. **Reload in the hotel** sends `:update_config` over RCON
//! (`executecommand`) as an online staff player, which makes it read again the ones it can pick up while it runs;
//! the others wait for a restart.

use std::sync::Arc;

use aio_remote::emulator_settings::{self as admin, Setting};
use aio_remote::rcon::{self, Answer};
use aio_remote::sql_session::SqlSession;
use aio_remote::Server;
use eframe::egui::{self, RichText};
use parking_lot::Mutex;

use super::sql_editor::login::{self, Outcome, Prompt};
use crate::gui::theme::Palette;
use crate::gui::{widgets, Page as AppPage, Request, Shared, View};
use crate::i18n::{t, tf};

const FIELD_HEIGHT: f32 = 26.0;
/// The line under a setting's field (its comment, a problem, or what it was).
const NOTE_HEIGHT: f32 = 18.0;
const KEY_WIDTH: f32 = 320.0;
const VALUE_WIDTH: f32 = 240.0;

#[derive(Default, Clone)]
struct Status {
    text: String,
    error: bool,
}

#[derive(Default)]
struct State {
    /// The table as it was read.
    settings: Vec<Setting>,
    /// The edited value per key, in the order the settings were read.
    edits: Vec<(String, String)>,
    /// The group whose keys are listed, or every key when None.
    group: Option<String>,
    search: String,
    staff: String,
    generation: u64,
    session: Option<Arc<SqlSession>>,
    session_for: Option<usize>,
    opening: bool,
    prompt: Option<Prompt>,
    login_visible: bool,
    database: String,
    subtitle: String,
    loaded: bool,
    busy: bool,
    status: Status,
}

impl State {
    fn close(&mut self, shared: &Shared) {
        self.generation += 1;
        if let Some(session) = self.session.take() {
            shared.spawn(async move {
                if let Ok(session) = Arc::try_unwrap(session) {
                    session.close().await;
                }
            });
        }
        let generation = self.generation;
        let staff = std::mem::take(&mut self.staff);
        *self = State { generation, staff, ..State::default() };
    }

    fn ok(&mut self, text: String) {
        self.status = Status { text, error: false };
    }

    fn error(&mut self, text: String) {
        self.status = Status { text, error: true };
    }

    /// The settings whose value was edited away from what the table holds.
    fn changed(&self) -> impl Iterator<Item = &(String, String)> {
        let stored = self.settings.as_slice();
        self.edits.iter().filter(move |(key, value)| stored.iter().find(|s| &s.key == key).is_some_and(|s| s.value != *value))
    }

    /// Takes a freshly read table; edits that are still different are kept, so a reload does not throw them away.
    fn loaded(&mut self, settings: Vec<Setting>, keep: bool) {
        let kept: Vec<(String, String)> = if keep { self.changed().cloned().collect() } else { Vec::new() };
        self.edits = settings
            .iter()
            .map(|setting| {
                let edited = kept.iter().find(|(key, _)| key == &setting.key).map(|(_, value)| value.clone());
                (setting.key.clone(), edited.unwrap_or_else(|| setting.value.clone()))
            })
            .collect();
        self.settings = settings;
        self.loaded = true;
    }
}

pub struct EmulatorSettings {
    state: Arc<Mutex<State>>,
}

#[derive(Clone)]
struct Ctl {
    state: Arc<Mutex<State>>,
    shared: Shared,
}

impl Ctl {
    fn lock(&self) -> parking_lot::MutexGuard<'_, State> {
        self.state.lock()
    }

    fn with<R>(&self, generation: u64, change: impl FnOnce(&mut State) -> R) -> Option<R> {
        let result = {
            let mut state = self.lock();
            (state.generation == generation).then(|| change(&mut state))
        };
        self.shared.ctx.request_repaint();
        result
    }

    fn session(&self) -> Option<(u64, Arc<SqlSession>, String)> {
        let state = self.lock();
        state.session.clone().map(|s| (state.generation, s, state.database.clone()))
    }

    fn spawn<F: std::future::Future<Output = ()> + Send + 'static>(&self, task: impl FnOnce(Ctl) -> F) {
        self.shared.spawn(task(self.clone()));
    }

    async fn open(self, ask_first: bool) {
        let Some(server) = self.shared.session() else { return };
        let generation = {
            let mut state = self.lock();
            if state.opening {
                return;
            }
            state.opening = true;
            state.generation
        };
        if self.connect(server, ask_first, generation).await {
            self.load(false).await;
        }
        self.with(generation, |s| s.opening = false);
    }

    async fn connect(&self, server: Arc<dyn Server>, ask_first: bool, generation: u64) -> bool {
        if server.is_dry_run() {
            // A sample table to look at; nothing can be saved without a database.
            self.with(generation, |s| {
                s.loaded(sample_settings(), false);
                s.subtitle = t("A sample table: the dry run has no database.").into();
            });
            return false;
        }
        self.with(generation, |s| s.subtitle = t("Looking for the hotel database ...").into());
        let database = match aio_remote::catalog_admin::hotel_database(&*server).await {
            Ok(database) => database,
            Err(error) => {
                self.with(generation, |s| s.error(error.to_string()));
                return false;
            }
        };
        let host = server.login().host.clone();
        let session = match login::log_in(
            &*server,
            &self.shared,
            &host,
            ask_first,
            server.is_dry_run(),
            |prompt| self.with(generation, |s| s.prompt = Some(prompt)).is_some(),
            |subtitle| {
                self.with(generation, |s| s.subtitle = subtitle);
            },
        )
        .await
        {
            Outcome::Open(session) => session,
            Outcome::Cancelled => {
                self.with(generation, |s| {
                    s.login_visible = true;
                    s.subtitle = t("Not logged in to MariaDB. Click Log in to MariaDB.").into();
                });
                return false;
            }
            Outcome::Gone => return false,
        };
        let session = Arc::new(session);
        let subtitle = tf("The emulator settings in {database} on {host}, through the SSH tunnel.", &[("database", &database), ("host", &host)]);
        let kept = self.with(generation, |s| {
            s.session = Some(session.clone());
            s.database = database.clone();
            s.login_visible = false;
            s.subtitle = subtitle;
        });
        if kept.is_none() {
            if let Ok(session) = Arc::try_unwrap(session) {
                session.close().await;
            }
            return false;
        }
        true
    }

    async fn load(&self, keep: bool) {
        let Some((generation, session, database)) = self.session() else { return };
        self.with(generation, |s| s.busy = true);
        let loaded = admin::load(&session, &database).await;
        self.with(generation, |s| {
            s.busy = false;
            match loaded {
                Ok(settings) => s.loaded(settings, keep),
                Err(error) => s.error(error.to_string()),
            }
        });
    }

    async fn save(self) {
        let Some((generation, session, database)) = self.session() else { return };
        let changed: Vec<(String, String)> = self.lock().changed().cloned().collect();
        if changed.is_empty() {
            return;
        }
        if let Some((key, problem)) = changed.iter().find_map(|(k, v)| admin::problem(v).map(|p| (k.clone(), p))) {
            self.lock().error(format!("{key}: {problem}"));
            return;
        }
        self.with(generation, |s| s.busy = true);
        let mut written = 0u64;
        let mut failed = None;
        for (key, value) in &changed {
            match admin::save(&session, &database, key, value).await {
                Ok(rows) => written += rows,
                Err(error) => {
                    failed = Some(format!("{key}: {error}"));
                    break;
                }
            }
        }
        let worked = self.with(generation, |s| {
            s.busy = false;
            match failed {
                Some(problem) => {
                    s.error(problem);
                    false
                }
                // A key the hotel does not have changes no row: saying so is better than a silent success.
                None if written == 0 => {
                    s.error(t("No row changed: the hotel no longer has those keys. Refresh to read the table again.").into());
                    false
                }
                None => {
                    s.ok(tf(
                        "{count} settings saved. The emulator reads them with {command} or a restart.",
                        &[("count", &written.to_string()), ("command", admin::RELOAD_COMMAND)],
                    ));
                    true
                }
            }
        });
        if worked == Some(true) {
            self.load(true).await;
        }
    }

    async fn reload(self) {
        let Some(server) = self.shared.session() else { return };
        let Some((generation, session, database)) = self.session() else { return };
        let name = self.lock().staff.trim().to_string();
        if name.is_empty() {
            self.lock().error(t("Type the name of a staff player who is online in the hotel.").into());
            return;
        }
        self.with(generation, |s| s.busy = true);
        let user = aio_remote::hotel_view_admin::online_user(&session, &database, &name).await;
        let user = match user {
            Ok(Some(user)) => user,
            Ok(None) => {
                self.with(generation, |s| {
                    s.busy = false;
                    s.error(tf("{name} is not online in the hotel. Log in to the hotel with a staff account first.", &[("name", &name)]));
                });
                return;
            }
            Err(error) => {
                self.with(generation, |s| {
                    s.busy = false;
                    s.error(error.to_string());
                });
                return;
            }
        };
        let answer = admin::reload(&*server, user.0).await;
        self.with(generation, |s| {
            s.busy = false;
            match answer {
                Ok(answer) => {
                    let (text, error) = reload_text(&user.1, &answer);
                    s.status = Status { text, error };
                }
                Err(error) => s.error(error.to_string()),
            }
        });
    }
}

/// What the emulator answered to `:update_config`, in words.
fn reload_text(name: &str, answer: &Answer) -> (String, bool) {
    match answer.status {
        rcon::STATUS_OK => (tf("The emulator read its settings again ({name} got the confirmation).", &[("name", name)]), false),
        rcon::USER_NOT_FOUND => (tf("The emulator did not find {name} online.", &[("name", name)]), true),
        _ if answer.message == "command failed" => {
            (tf("{name} may not use {command} (the cmd_update_config permission).", &[("name", name), ("command", admin::RELOAD_COMMAND)]), true)
        }
        _ if answer.message == "command not allowed" => {
            (tf("The emulator does not allow {command} over RCON (rcon.execute_command.* in emulator_settings).", &[("command", admin::RELOAD_COMMAND)]), true)
        }
        _ => (tf("The emulator answered: {message}", &[("message", &answer.message)]), true),
    }
}

fn server_id(server: &Arc<dyn Server>) -> usize {
    Arc::as_ptr(server) as *const () as usize
}

impl EmulatorSettings {
    pub fn new(_shared: &Shared) -> Self {
        Self { state: Arc::new(Mutex::new(State::default())) }
    }

    fn ctl(&self, shared: &Shared) -> Ctl {
        Ctl { state: self.state.clone(), shared: shared.clone() }
    }

    fn connect_if_needed(&mut self, shared: &Shared) {
        let Some(server) = shared.session() else { return };
        let id = server_id(&server);
        {
            let mut state = self.state.lock();
            if state.session_for == Some(id) {
                return;
            }
            state.close(shared);
            state.session_for = Some(id);
        }
        self.ctl(shared).spawn(|ctl| ctl.open(false));
    }
}

enum Action {
    Login,
    Refresh,
    Reload,
    Save,
    Undo,
}

fn frame(palette: &Palette) -> egui::Frame {
    widgets::card_frame(palette).inner_margin(10).corner_radius(10)
}

fn small(text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_string()).size(12.5)).corner_radius(8).min_size(egui::vec2(0.0, 28.0))
}

impl View for EmulatorSettings {
    fn show(&mut self, ui: &mut egui::Ui, palette: &Palette, shared: &Shared) {
        self.connect_if_needed(shared);
        let ctx = ui.ctx().clone();
        let mut actions = Vec::new();
        {
            let mut guard = self.state.lock();
            let s = &mut *guard;
            if let Some(prompt) = s.prompt.as_mut() {
                if prompt.show(&ctx, palette) {
                    s.prompt = None;
                }
            }
            egui::Frame::new().inner_margin(egui::Margin { left: 0, right: 0, top: 0, bottom: 18 }).show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                header(ui, palette, s, shared, &mut actions);
                ui.add_space(8.0);
                egui::Frame::new().show(ui, |ui| {
                    frame(palette).show(ui, |ui| {
                        ui.set_min_size(ui.available_size());
                        body(ui, palette, s, &mut actions);
                    });
                });
            });
        }
        let ctl = self.ctl(shared);
        for action in actions {
            match action {
                Action::Login => ctl.spawn(|c| c.open(true)),
                Action::Refresh => ctl.spawn(|c| async move { c.load(false).await }),
                Action::Reload => ctl.spawn(|c| c.reload()),
                Action::Save => ctl.spawn(|c| c.save()),
                Action::Undo => {
                    let mut state = ctl.lock();
                    let stored = state.settings.clone();
                    state.loaded(stored, false);
                }
            }
        }
    }

    fn busy(&self) -> bool {
        self.state.lock().busy
    }

    fn session_changed(&mut self, shared: &Shared) {
        self.state.lock().close(shared);
    }
}

fn header(ui: &mut egui::Ui, palette: &Palette, s: &mut State, shared: &Shared, actions: &mut Vec<Action>) {
    let ready = s.session.is_some() && !s.busy;
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.add(widgets::secondary_button(t("Back"))).clicked() {
                shared.request(Request::Go(AppPage::Dashboard));
            }
            if widgets::button(ui, ready, widgets::Look::Small, t("Refresh")).clicked() {
                actions.push(Action::Refresh);
            }
            if s.login_visible && ui.add(widgets::primary_button(t("Log in to MariaDB"))).clicked() {
                actions.push(Action::Login);
            }
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.label(RichText::new(t("Emulator settings")).size(13.0).strong());
                ui.add(egui::Label::new(RichText::new(&s.subtitle).size(12.0).color(palette.muted)).wrap());
            });
        });
    });
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        let hover = tf("Sends {command} as the staff player typed here, who must be online. Settings the emulator only reads at start need a restart.", &[("command", admin::RELOAD_COMMAND)]);
        if widgets::button(ui, ready, widgets::Look::Small, t("Reload in the hotel")).on_hover_text(hover).clicked() {
            actions.push(Action::Reload);
        }
        ui.label(RichText::new(t("Staff player:")).size(12.5));
        ui.add_sized([180.0, FIELD_HEIGHT], egui::TextEdit::singleline(&mut s.staff).hint_text(t("Online staff player")));
        widgets::muted(ui, palette, &tf("Or type {command} in the hotel.", &[("command", admin::RELOAD_COMMAND)]), 12.0);
    });
    if !s.status.text.is_empty() {
        ui.add_space(4.0);
        let color = if s.status.error { palette.error_text } else { palette.muted };
        ui.add(egui::Label::new(RichText::new(&s.status.text).size(12.0).color(color)).wrap());
    }
    if s.changed().count() > 0 {
        ui.label(RichText::new(t("There are unsaved changes.")).size(12.0).color(palette.warning_text));
    }
}

fn body(ui: &mut egui::Ui, palette: &Palette, s: &mut State, actions: &mut Vec<Action>) {
    if !s.loaded {
        widgets::muted(ui, palette, t("Not loaded yet."), 12.5);
        return;
    }
    if s.settings.is_empty() {
        widgets::muted(ui, palette, t("The emulator_settings table of this hotel is empty."), 12.5);
        return;
    }
    let groups = admin::groups(&s.settings);
    ui.horizontal_wrapped(|ui| {
        let all = tf("All ({count})", &[("count", &s.settings.len().to_string())]);
        if ui.selectable_label(s.group.is_none(), RichText::new(all).size(12.5)).clicked() {
            s.group = None;
        }
        for (name, count) in &groups {
            let label = format!("{name} ({count})");
            if ui.selectable_label(s.group.as_deref() == Some(name), RichText::new(label).size(12.5)).clicked() {
                s.group = Some(name.clone());
            }
        }
    });
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.label(RichText::new(t("Search")).size(12.5));
        ui.add_sized([260.0, FIELD_HEIGHT], egui::TextEdit::singleline(&mut s.search).hint_text(t("Key, value or comment")));
        if !s.search.trim().is_empty() && ui.add(small(t("Clear"))).clicked() {
            s.search.clear();
        }
    });
    widgets::muted(ui, palette, t("Every row of emulator_settings, as the hotel has it. A key the emulator added but this hotel never got is not here: start the updated emulator once."), 12.0);
    ui.separator();
    // The rows to draw, by their index, which is also their place in the edits.
    let shown = admin::matching(&s.settings, s.group.clone().as_deref(), &s.search.clone());
    if shown.is_empty() {
        widgets::muted(ui, palette, t("No setting matches the search."), 12.5);
    }
    // Rows of one height (the field and one line under it), so only the ones on screen are drawn: a hotel has some
    // 600 settings, each with a text box, and typing in one drew them all again.
    let row_height = FIELD_HEIGHT + NOTE_HEIGHT + ui.spacing().item_spacing.y;
    // Room under the list for Save and Undo.
    let list_height = (ui.available_height() - 48.0).max(120.0);
    egui::ScrollArea::vertical().id_salt("emulator-settings-rows").auto_shrink([false, false]).max_height(list_height).show_rows(ui, row_height, shown.len(), |ui, rows| {
        for &index in &shown[rows] {
            let width = ui.available_width();
            ui.allocate_ui_with_layout(egui::vec2(width, row_height), egui::Layout::left_to_right(egui::Align::Min), |ui| {
                ui.set_min_height(row_height);
                ui.spacing_mut().item_spacing.x = 12.0;
                let setting = &s.settings[index];
                let (key, comment, stored) = (setting.key.as_str(), setting.comment.as_str(), setting.value.as_str());
                let label = ui.add_sized([KEY_WIDTH, FIELD_HEIGHT], egui::Label::new(RichText::new(key).size(12.5)).truncate());
                label.on_hover_text(if comment.is_empty() { key.to_string() } else { format!("{key}\n{comment}") });
                let shape = admin::shape(key, stored);
                ui.vertical(|ui| {
                    let Some((_, value)) = s.edits.get_mut(index) else { return };
                    // Only a key whose own name says switch, and that holds 0 or 1, gets a tick box: an amount
                    // sitting at 0 or 1 keeps its text box, so a number is never written as a switch.
                    if shape == admin::Shape::Switch {
                        let mut on = value == "1";
                        let label = if on { t("On (1)") } else { t("Off (0)") };
                        if ui.add_sized([VALUE_WIDTH, FIELD_HEIGHT], egui::Checkbox::new(&mut on, label)).changed() {
                            *value = if on { "1" } else { "0" }.to_string();
                        }
                    } else {
                        ui.add_sized([VALUE_WIDTH, FIELD_HEIGHT], egui::TextEdit::singleline(value));
                    }
                    // One line under the field (the whole text on hover), so every row has the same height.
                    let note = |ui: &mut egui::Ui, text: String, color: egui::Color32| {
                        ui.add(egui::Label::new(RichText::new(&text).size(12.0).color(color)).truncate()).on_hover_text(text);
                    };
                    let doubt = (value.as_str() != stored).then(|| admin::doubt(key, stored, value)).flatten();
                    if let Some(problem) = admin::problem(value) {
                        note(ui, problem.to_string(), palette.error_text);
                    } else if let Some(doubt) = doubt {
                        // A warning, not a refusal: the emulator decides what it accepts, and the save goes through.
                        note(ui, doubt.to_string(), palette.warning_text);
                    } else if value.as_str() != stored {
                        note(ui, tf("Was: {value}", &[("value", stored)]), palette.muted);
                    } else if !comment.is_empty() {
                        note(ui, comment.to_string(), palette.muted);
                    }
                });
            });
        }
    });
    ui.add_space(8.0);
    let changed = s.changed().count();
    let ready = s.session.is_some() && !s.busy;
    ui.horizontal(|ui| {
        if widgets::button(ui, ready && changed > 0, widgets::Look::Primary, t("Save settings")).clicked() {
            actions.push(Action::Save);
        }
        if widgets::button(ui, changed > 0, widgets::Look::Small, t("Undo changes")).clicked() {
            actions.push(Action::Undo);
        }
        if changed > 0 {
            widgets::muted(ui, palette, &tf("{count} changed.", &[("count", &changed.to_string())]), 12.0);
        }
    });
}

/// The settings the dry run shows: a few groups, switches, numbers and a long comment.
fn sample_settings() -> Vec<Setting> {
    let mut list = Vec::new();
    for i in 0..300 {
        let (group, value) = match i % 4 {
            0 => ("hotel", "1"),
            1 => ("pathfinder", "250"),
            2 => ("camera", "http://localhost/camera/"),
            _ => ("runtime", "0"),
        };
        let key = if i % 4 == 0 { format!("{group}.setting_{i}.enabled") } else { format!("{group}.setting_{i}") };
        let comment = if i % 3 == 0 { "A comment that explains what this setting does, long enough that it would wrap onto a second line when the window is narrow.".to_string() } else { String::new() };
        list.push(Setting { key, value: value.into(), comment });
    }
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setting(key: &str, value: &str) -> Setting {
        Setting { key: key.into(), value: value.into(), comment: String::new() }
    }

    fn state(settings: Vec<Setting>) -> State {
        let mut state = State::default();
        state.loaded(settings, false);
        state
    }

    #[test]
    fn an_edit_counts_only_while_it_differs_from_the_table() {
        let mut s = state(vec![setting("hotel.name", "Polaris"), setting("hotel.max_users", "100")]);
        assert_eq!(s.changed().count(), 0);
        s.edits[0].1 = "My hotel".into();
        assert_eq!(s.changed().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), ["hotel.name"]);
        // Typed back to what the table holds: nothing to save.
        s.edits[0].1 = "Polaris".into();
        assert_eq!(s.changed().count(), 0);
    }

    #[test]
    fn a_reload_keeps_the_edits_that_are_still_edits() {
        let mut s = state(vec![setting("hotel.name", "Polaris"), setting("hotel.max_users", "100")]);
        s.edits[0].1 = "My hotel".into();
        s.edits[1].1 = "200".into();
        // The table comes back with max_users already at 200 (someone else saved it) and a key more.
        s.loaded(vec![setting("hotel.name", "Polaris"), setting("hotel.max_users", "200"), setting("hotel.new_key", "1")], true);
        assert_eq!(s.edits.len(), 3);
        assert_eq!(s.changed().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), ["hotel.name"]);
        assert_eq!(s.edits[1].1, "200");
        // Reading without keeping throws the edits away.
        s.loaded(s.settings.clone(), false);
        assert_eq!(s.changed().count(), 0);
    }

    #[test]
    fn a_key_the_table_lost_is_not_saved() {
        let mut s = state(vec![setting("hotel.name", "Polaris")]);
        s.edits[0].1 = "My hotel".into();
        // The key is gone from the table: the edit has nothing to write to.
        s.settings.clear();
        assert_eq!(s.changed().count(), 0);
    }

    #[test]
    fn the_emulator_answer_reads_as_words() {
        let (_, error) = reload_text("bob", &Answer { status: rcon::STATUS_OK, message: String::new() });
        assert!(!error);
        let (_, error) = reload_text("bob", &Answer { status: rcon::USER_NOT_FOUND, message: String::new() });
        assert!(error);
        let (text, error) = reload_text("bob", &Answer { status: 1, message: "command failed".into() });
        assert!(error && text.contains("cmd_update_config"), "{text}");
    }
}
