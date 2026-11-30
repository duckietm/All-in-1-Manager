//! The Room ripper: copies rooms from official Habbo or a retro through G-Earth (aio-catalog-rip's room module) and
//! imports them into the hotel as new rooms. The capture is passive: every room the user enters with their own
//! client is saved (configuration/plugins/room-rip/captures/); "Read the wired" opens the room's wired boxes where
//! the hotel lets the user read them. The import shows what it will make first (furni matched by class name, what
//! is cleaned off, wired converted or empty), writes everything in one transaction, and keeps a record for Undo.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;

use aio_catalog_rip::room::{
    self, BaseItem, CaptureEvent, CaptureOptions, CatalogPage, Catalogue, Command, Door, ImportChoice, ImportPlan, ImportRecord, PlanValue, Recording, RecordingInfo, RoomCapture, RoomCategory, Target,
    Valuable, ValuableItem,
};
use aio_catalog_rip::{HotelProfile, ProfileChoice};
use aio_remote::sql_session::{Linked, SqlSession, SqlValue};
use aio_remote::Server;
use eframe::egui::{self, RichText};
use parking_lot::Mutex;
use tokio::sync::mpsc::UnboundedSender;
use tokio_util::sync::CancellationToken;

use crate::gui::dialogs::Choice;
use crate::gui::log_view::{self, LogLines};
use crate::gui::theme::Palette;
use crate::gui::widgets::{self, ResultKind};
use crate::gui::Shared;
use crate::i18n::{t, tf};

/// configuration/plugins/room-rip/: captures, import records and G-Earth (shared with the catalogue ripper).
fn plugin_folder() -> PathBuf {
    aio_core::config_dir::directory().join("plugins").join("room-rip")
}

fn captures_folder() -> PathBuf {
    plugin_folder().join("captures")
}

fn imports_folder() -> PathBuf {
    plugin_folder().join("imports")
}

fn packets_folder() -> PathBuf {
    plugin_folder().join("packets")
}

fn open_folder(path: &std::path::Path) {
    let _ = std::fs::create_dir_all(path);
    #[cfg(windows)]
    let _ = std::process::Command::new("explorer.exe").arg(path).spawn();
    #[cfg(not(windows))]
    crate::gui::open_url(&path.display().to_string());
}

fn gearth_folder() -> PathBuf {
    aio_core::config_dir::directory().join("plugins").join("catalog-rip").join("G-Earth")
}

fn profiles_folder() -> PathBuf {
    aio_core::config_dir::directory().join("plugins").join("catalog-rip").join("profiles")
}

type Banner = Option<(ResultKind, String, String)>;

/// What the page remembers per hotel profile ("" = detect from the connection): the furnidata URL and the hotel's
/// name for clients G-Earth gives no host for. In configuration/plugins/room-rip/settings.json.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Remembered {
    #[serde(default)]
    furnidata_url: String,
    #[serde(default)]
    hotel_name: String,
}

fn settings_file() -> PathBuf {
    plugin_folder().join("settings.json")
}

fn load_remembered() -> BTreeMap<String, Remembered> {
    std::fs::read_to_string(settings_file()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn save_remembered(all: &BTreeMap<String, Remembered>) {
    let _ = std::fs::create_dir_all(plugin_folder());
    if let Ok(json) = serde_json::to_vec_pretty(all) {
        let _ = std::fs::write(settings_file(), json);
    }
}

#[derive(Default)]
struct State {
    capturing: bool,
    log: LogLines,
    cancel: Option<CancellationToken>,
    commands: Option<UnboundedSender<Command>>,
    connected: Option<String>,
    wired: Option<(usize, usize)>,
    reading: bool,
    /// The packet recording: waiting for a room, or recording (packets, wired packets).
    recording: Option<(bool, usize, usize)>,
    /// The folder of the last finished recording.
    recorded: Option<PathBuf>,
    /// The captures changed: the list is read again.
    refresh: bool,
    error: Option<String>,
    /// The preview of the import chosen, or what the import or undo did.
    plan: Option<(PathBuf, ImportPlan)>,
    working: bool,
    banner: Banner,
    /// How the last reading of the wired ended.
    wired_result: Banner,
    /// Rooms are being read again from a recording.
    rebuilding: bool,
    /// What the last rebuild did.
    rebuilt: Banner,
}

/// The import form of one capture.
struct Form {
    /// Import the furni known only by sprite id too (off: left out, see the preview).
    sprite_matches: bool,
    path: PathBuf,
    capture: RoomCapture,
    owner: String,
    name: String,
    door: Door,
    /// The valuables (LTD and rares) to import all the same, by their key in the preview.
    include: BTreeSet<(char, i32)>,
    /// The room category chosen in the preview (None: the first one a user may pick).
    category: Option<i64>,
    /// Copy the bots of the capture.
    bots: bool,
}

pub struct RoomRipView {
    state: Arc<Mutex<State>>,
    profiles: Vec<HotelProfile>,
    profile: Option<String>,
    furnidata_url: String,
    /// The hotel's name in file names, for clients G-Earth gives no host for.
    hotel_name: String,
    /// The furnidata URL and hotel name, by profile.
    remembered: BTreeMap<String, Remembered>,
    /// "Read the wired" may double click a box where Open is unknown or gets no answer (it blinks for everyone).
    double_click: bool,
    captures: Vec<(PathBuf, RoomCapture)>,
    /// The packet recordings, newest first, and the one chosen to rebuild rooms from.
    recordings: Vec<(PathBuf, RecordingInfo)>,
    recording: Option<PathBuf>,
    imports: Vec<(PathBuf, ImportRecord)>,
    form: Option<Form>,
}

fn banner(kind: ResultKind, heading: &str, message: &str) -> Banner {
    Some((kind, heading.to_string(), message.to_string()))
}

impl RoomRipView {
    pub fn new(_shared: &Shared) -> Self {
        let mut view = Self {
            state: Arc::new(Mutex::new(State { log: LogLines::with_limit(3000), ..State::default() })),
            profiles: aio_catalog_rip::load_profiles(&profiles_folder()).0,
            profile: None,
            furnidata_url: String::new(),
            hotel_name: String::new(),
            remembered: load_remembered(),
            double_click: false,
            captures: Vec::new(),
            recordings: Vec::new(),
            recording: None,
            imports: Vec::new(),
            form: None,
        };
        view.recall();
        view.reload();
        view
    }

    /// The key of the chosen profile in [`Remembered`].
    fn profile_key(&self) -> String {
        self.profile.clone().unwrap_or_default()
    }

    /// Fills the furnidata URL and hotel name remembered for the chosen profile ("Detect" remembers nothing: two retros
    /// detected alike would share one furnidata, and get the other's furni).
    fn recall(&mut self) {
        let remembered = if self.profile.is_some() { self.remembered.get(&self.profile_key()).cloned().unwrap_or_default() } else { Remembered::default() };
        self.furnidata_url = remembered.furnidata_url;
        self.hotel_name = remembered.hotel_name;
    }

    /// Keeps the furnidata URL and hotel name for the chosen profile.
    fn remember(&mut self) {
        if self.profile.is_none() {
            return;
        }
        let value = Remembered { furnidata_url: self.furnidata_url.trim().to_string(), hotel_name: self.hotel_name.trim().to_string() };
        if self.remembered.get(&self.profile_key()) != Some(&value) {
            self.remembered.insert(self.profile_key(), value);
            save_remembered(&self.remembered);
        }
    }

    fn reload(&mut self) {
        self.captures = room::list_captures(&captures_folder());
        self.recordings = room::list_recordings(&packets_folder());
        if !self.recording.as_ref().is_some_and(|r| self.recordings.iter().any(|(p, _)| p == r)) {
            self.recording = self.recordings.first().map(|(p, _)| p.clone());
        }
        self.imports = std::fs::read_dir(imports_folder())
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter_map(|p| std::fs::read_to_string(&p).ok().and_then(|t| serde_json::from_str::<ImportRecord>(&t).ok()).map(|r| (p, r)))
            .collect();
        self.imports.sort_by(|a, b| b.1.imported_at.cmp(&a.1.imported_at));
    }

    pub fn busy(&self) -> bool {
        let state = self.state.lock();
        state.capturing || state.working || state.rebuilding
    }

    pub fn show(&mut self, ui: &mut egui::Ui, palette: &Palette, shared: &Shared) {
        if std::mem::take(&mut self.state.lock().refresh) {
            self.reload();
        }
        self.capture_card(ui, palette, shared);
        ui.add_space(14.0);
        self.rooms_card(ui, palette, shared);
        if self.form.is_some() {
            ui.add_space(14.0);
            self.import_card(ui, palette, shared);
        }
        if !self.imports.is_empty() {
            ui.add_space(14.0);
            self.imports_card(ui, palette, shared);
        }
    }

    // ---- Capture ----

    fn capture_card(&mut self, ui: &mut egui::Ui, palette: &Palette, shared: &Shared) {
        let capturing = self.state.lock().capturing;
        widgets::card(ui, palette, egui::Margin::symmetric(24, 18), |ui| {
            ui.label(widgets::title_text(t("Capture rooms"), 17.0));
            ui.add_space(4.0);
            for (n, line) in [
                t("Start G-Earth (the ripper can download and start it for you), connect it to the hotel and log in with your own client."),
                t("Click Start, then walk into the rooms you want: each room you enter is saved with its floor plan, decoration and furni."),
                t("In a room whose wired you may read (your own, with rights, or where everyone may inspect it), click Read the wired."),
            ]
            .iter()
            .enumerate()
            {
                ui.label(RichText::new(format!("{}. {line}", n + 1)).size(12.5));
            }
            widgets::muted(
                ui,
                palette,
                t("Official Habbo and retros (Flash and Nitro) work. Nothing in the other hotel is changed: the capture only listens, and reading the wired opens the boxes the way their owner does. Copy only rooms you may copy."),
                12.0,
            );
            ui.add_space(8.0);
            ui.add_enabled_ui(!capturing, |ui| {
                egui::Grid::new("room-rip-options").num_columns(2).spacing([14.0, 8.0]).show(ui, |ui| {
                    ui.label(t("Hotel profile"));
                    let selected = self.profile.clone().unwrap_or_else(|| t("Detect from the connection").to_string());
                    let before = self.profile.clone();
                    let typed = (self.furnidata_url.clone(), self.hotel_name.clone());
                    egui::ComboBox::from_id_salt("room-rip-profile").selected_text(selected).width(320.0).show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.profile, None, t("Detect from the connection"));
                        for profile in &self.profiles {
                            ui.selectable_value(&mut self.profile, Some(profile.name.clone()), &profile.name);
                        }
                    });
                    if self.profile != before {
                        // What was typed stays with the profile it was typed for.
                        let chosen = std::mem::replace(&mut self.profile, before);
                        (self.furnidata_url, self.hotel_name) = typed;
                        self.remember();
                        self.profile = chosen;
                        self.recall();
                    }
                    ui.end_row();
                    ui.label(t("Furnidata of that hotel"));
                    ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut self.furnidata_url)
                                    .hint_text(t("Not needed for official Habbo; for a retro its furnidata URL or file"))
                                    .desired_width(420.0),
                            )
                            .on_hover_text(t("The class names of the furni: to match them with your items_base, to check them against your gamedata and to know which furni are wired boxes."));
                            if ui.add(widgets::secondary_button(t("File ..."))).clicked() {
                                if let Some(file) = rfd::FileDialog::new().add_filter("FurnitureData", &["json", "xml"]).pick_file() {
                                    self.furnidata_url = file.display().to_string();
                                }
                            }
                        });
                        if self.furnidata_url.trim().is_empty() {
                            ui.label(
                                RichText::new(t("A retro needs its furnidata: without it its furni are known only by sprite id, and another hotel's sprite id is often another furni here (left out of imports unless you choose otherwise)."))
                                    .size(11.5)
                                    .color(palette.warning_text),
                            );
                        }
                    });
                    ui.end_row();
                    ui.label(t("Hotel name"));
                    ui.add(egui::TextEdit::singleline(&mut self.hotel_name).hint_text(t("Only for a retro G-Earth shows no host for")).desired_width(260.0))
                        .on_hover_text(t("Some retro clients connect without a host: their rooms would all be saved as hotel_<room id> and could mix with another retro's. The name given here is used instead. Remembered with the furnidata for this profile."));
                    ui.end_row();
                });
            });
            ui.add_space(8.0);
            let (reading, wired, connected) = {
                let state = self.state.lock();
                (state.reading, state.wired, state.connected.clone())
            };
            ui.horizontal(|ui| {
                if capturing {
                    if ui.add(widgets::secondary_button(t("Stop"))).clicked() {
                        if let Some(cancel) = &self.state.lock().cancel {
                            cancel.cancel();
                        }
                    }
                    if reading {
                        if ui.add(widgets::secondary_button(t("Stop reading"))).clicked() {
                            self.command(Command::StopReading);
                        }
                    } else {
                        if ui.add_enabled(connected.is_some(), widgets::primary_button(t("Read the wired"))).clicked() {
                            let mut state = self.state.lock();
                            state.reading = true;
                            state.wired_result = None;
                            drop(state);
                            self.command(Command::ReadWired { double_click: self.double_click });
                        }
                        ui.checkbox(&mut self.double_click, t("Double click where Open does not work"))
                            .on_hover_text(t("Off: the boxes are opened only with Open, which nobody sees. On: where the hotel does not answer Open, each box is double clicked instead, and its light blinks for everyone in the room."));
                    }
                } else if ui.add(widgets::primary_button(t("Start"))).clicked() {
                    self.start(shared);
                }
                if let Some(connected) = &connected {
                    ui.label(RichText::new(connected).size(12.0).color(palette.success_text));
                }
            });
            if capturing {
                self.recording_row(ui, palette);
            }
            if let Some(folder) = self.state.lock().recorded.clone() {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(tf("Packet recording saved in {folder}", &[("folder", &folder.display().to_string())])).size(12.0).color(palette.success_text));
                    if ui.add(widgets::secondary_button(t("Open the recording"))).clicked() {
                        open_folder(&folder);
                    }
                });
            }
            if let Some((done, total)) = wired.filter(|_| reading) {
                ui.add_space(6.0);
                ui.add(egui::ProgressBar::new(done as f32 / total.max(1) as f32).text(tf("Wired: {done} of {total} boxes", &[("done", &done.to_string()), ("total", &total.to_string())])));
            }
            let wired_result = self.state.lock().wired_result.clone();
            if let Some((kind, heading, message)) = &wired_result {
                ui.add_space(6.0);
                widgets::result_banner(ui, palette, *kind, heading, message);
            }
            if let Some(error) = self.state.lock().error.clone() {
                ui.add_space(6.0);
                widgets::result_banner(ui, palette, ResultKind::Error, t("The capture stopped"), &error);
            }
            ui.add_space(8.0);
            log_view::show(ui, "room-rip", &mut self.state.lock().log, Some(200.0), t("The capture's log appears here."));
        });
    }

    /// For developers: record every packet, both ways.
    fn recording_row(&mut self, ui: &mut egui::Ui, palette: &Palette) {
        let recording = self.state.lock().recording;
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            match recording {
                None => {
                    if ui
                        .add(widgets::secondary_button(t("Record every packet (developers)")))
                        .on_hover_text(t("Records every packet between your client and the hotel, both ways, from the next room you enter: packets.jsonl (all of them) and wired.txt (the wired ones, decoded). For building the wired into the emulator."))
                        .clicked()
                    {
                        self.state.lock().recorded = None;
                        self.command(Command::RecordPackets(true));
                    }
                }
                Some((waiting, packets, wired)) => {
                    if ui.add(widgets::secondary_button(t("Stop recording"))).clicked() {
                        self.command(Command::RecordPackets(false));
                    }
                    let text = if waiting {
                        t("Recording starts in the next room you enter (so your login is not in it): enter or reload a room.").to_string()
                    } else {
                        tf("Recording: {packets} packets, {wired} of them wired", &[("packets", &packets.to_string()), ("wired", &wired.to_string())])
                    };
                    ui.label(RichText::new(text).size(12.0).color(palette.warning_text));
                }
            }
        });
        if recording.is_some() {
            widgets::muted(ui, palette, t("The recording holds everything your client and the hotel send in those rooms, chat too: share it only with people you trust."), 11.5);
        }
    }

    fn command(&self, command: Command) {
        if let Some(commands) = &self.state.lock().commands {
            let _ = commands.send(command);
        }
    }

    fn start(&mut self, shared: &Shared) {
        let cancel = CancellationToken::new();
        let (commands, receiver) = tokio::sync::mpsc::unbounded_channel();
        {
            let mut state = self.state.lock();
            state.capturing = true;
            state.log.clear();
            state.error = None;
            state.connected = None;
            state.wired = None;
            state.reading = false;
            state.recording = None;
            state.recorded = None;
            state.cancel = Some(cancel.clone());
            state.commands = Some(commands);
        }
        self.remember();
        let options = CaptureOptions {
            folder: captures_folder(),
            furnidata_url: Some(self.furnidata_url.trim().to_string()).filter(|s| !s.is_empty()),
            hotel_name: Some(self.hotel_name.trim().to_string()).filter(|s| !s.is_empty()),
            gearth_folder: Some(gearth_folder()),
            packets_folder: packets_folder(),
            ..CaptureOptions::default()
        };
        let choice = match self.profile.as_ref().and_then(|name| self.profiles.iter().find(|p| &p.name == name)) {
            Some(profile) => ProfileChoice::Fixed(profile.clone()),
            None => ProfileChoice::Detect(self.profiles.clone()),
        };
        let state = self.state.clone();
        let task_shared = shared.clone();
        shared.set_status(t("Capturing rooms: enter the rooms you want to copy."));
        shared.spawn(async move {
            let shared = task_shared;
            let ctx = shared.ctx.clone();
            let log_state = state.clone();
            let log_ctx = ctx.clone();
            let log = move |line: &str| {
                log_state.lock().log.push(line);
                log_ctx.request_repaint();
            };
            let dialogs = shared.dialogs.clone();
            let ask = move |question: String| -> futures::future::BoxFuture<'static, bool> {
                let dialogs = dialogs.clone();
                Box::pin(async move {
                    let options = vec![Choice::new(t("Yes"), "", true).primary(), Choice::new(t("No"), "", false)];
                    dialogs.choose(t("Room ripper"), t("Room ripper"), &question, false, options).await
                })
            };
            let event_state = state.clone();
            let sink_shared = shared.clone();
            let sink = move |event: CaptureEvent| {
                let mut s = event_state.lock();
                match event {
                    CaptureEvent::Connected { host, client_type, profile } => s.connected = Some(tf("Connected: {host} ({client}, {profile})", &[("host", &host), ("client", &client_type), ("profile", &profile)])),
                    CaptureEvent::Room { .. } => s.refresh = true,
                    CaptureEvent::WiredProgress { done, total } => s.wired = Some((done, total)),
                    CaptureEvent::WiredDone { read, total, no_rights } => {
                        s.reading = false;
                        s.refresh = true;
                        let (r, n) = (read.to_string(), total.to_string());
                        let (kind, heading, message, status) = if no_rights {
                            (
                                ResultKind::Warning,
                                t("The wired could not be read here"),
                                t("The hotel does not let you read the wired in this room: only its owner, someone with rights, or everyone when the owner allows it can. The room itself is captured; its wired will be left out of the import.").to_string(),
                                t("Reading the wired ended: no rights in this room."),
                            )
                        } else if total == 0 {
                            (
                                ResultKind::Info,
                                t("No wired box to read"),
                                t("This room has no wired box the capture knows of (or the hotel's Open packet is not known: see the log).").to_string(),
                                t("Reading the wired ended: nothing to read."),
                            )
                        } else if read >= total {
                            (
                                ResultKind::Success,
                                t("The wired is read"),
                                tf("All {total} wired boxes of the room are read and saved with the capture.", &[("total", &n)]),
                                t("Reading the wired ended: every box read."),
                            )
                        } else {
                            (
                                ResultKind::Warning,
                                t("Part of the wired is read"),
                                tf("{read} of {total} wired boxes are read; the others did not answer (see the log). Read the wired again to try them once more.", &[("read", &r), ("total", &n)]),
                                t("Reading the wired ended: some boxes did not answer."),
                            )
                        };
                        s.wired_result = banner(kind, heading, &message);
                        sink_shared.set_status(status);
                        // Shows the user, who may be in the hotel's window, that it ended: the taskbar button flashes.
                        sink_shared.ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Informational));
                    }
                    CaptureEvent::Recording(recording) => match recording {
                        Recording::Waiting => s.recording = Some((true, 0, 0)),
                        Recording::Running { packets, wired } => s.recording = Some((false, packets, wired)),
                        Recording::Finished(folder) => {
                            s.recording = None;
                            s.recorded = Some(folder);
                        }
                        Recording::Off => s.recording = None,
                    },
                }
                ctx.request_repaint();
            };
            let result = room::capture(&options, choice, &log, &ask, &sink, receiver, &cancel).await;
            let mut s = state.lock();
            s.capturing = false;
            s.reading = false;
            s.recording = None;
            s.cancel = None;
            s.commands = None;
            s.connected = None;
            s.refresh = true;
            if let Err(error) = result {
                s.error = Some(format!("{error:#}"));
            }
            shared.set_status(t("The room capture stopped."));
        });
    }

    // ---- The captured rooms ----

    fn rooms_card(&mut self, ui: &mut egui::Ui, palette: &Palette, shared: &Shared) {
        let mut open: Option<usize> = None;
        let mut delete: Option<usize> = None;
        widgets::card(ui, palette, egui::Margin::symmetric(24, 18), |ui| {
            ui.horizontal(|ui| {
                ui.label(widgets::title_text(t("Captured rooms"), 17.0));
                if ui.add(widgets::secondary_button(t("Open the folder"))).on_hover_text(captures_folder().display().to_string()).clicked() {
                    open_folder(&captures_folder());
                }
            });
            self.rebuild_row(ui, palette, shared);
            if self.captures.is_empty() {
                widgets::muted(ui, palette, t("No rooms yet: start the capture and enter a room."), 12.5);
                return;
            }
            ui.add_space(6.0);
            egui::Grid::new("room-rip-captures").num_columns(5).striped(true).spacing([16.0, 6.0]).show(ui, |ui| {
                for h in [t("Room"), t("Hotel"), t("Furni"), t("Wired read"), ""] {
                    ui.label(RichText::new(h).size(12.0).strong().color(palette.muted));
                }
                ui.end_row();
                for (index, (_, capture)) in self.captures.iter().enumerate() {
                    let summary = capture.summary();
                    ui.label(RichText::new(&summary.name).strong()).on_hover_text(tf("Room {id}, by {owner}", &[("id", &summary.room_id.to_string()), ("owner", &summary.owner)]));
                    ui.label(&capture.hotel);
                    let mut furni = tf("{floor} floor, {wall} wall", &[("floor", &summary.floor_items.to_string()), ("wall", &summary.wall_items.to_string())]);
                    if summary.bots > 0 {
                        furni.push_str(&tf(", {count} bots", &[("count", &summary.bots.to_string())]));
                    }
                    ui.label(furni);
                    let wired = if summary.wired_boxes == 0 { "-".to_string() } else { format!("{} / {}", summary.wired_read, summary.wired_boxes) };
                    ui.label(wired);
                    ui.horizontal(|ui| {
                        if ui.add_enabled(shared.session().is_some(), widgets::primary_button(t("Import ..."))).on_disabled_hover_text(t("Log in to the server of your hotel first.")).clicked() {
                            open = Some(index);
                        }
                        if ui.add(widgets::secondary_button(t("Delete"))).clicked() {
                            delete = Some(index);
                        }
                    });
                    ui.end_row();
                }
            });
        });
        if let Some(index) = open {
            let (path, capture) = self.captures[index].clone();
            let door = capture.door_or_guess().unwrap_or(Door { x: 0, y: 0, dir: 2 });
            self.form = Some(Form { path, owner: String::new(), name: capture.name(), door, capture, include: BTreeSet::new(), category: None, bots: true, sprite_matches: false });
            self.state.lock().plan = None;
            self.state.lock().banner = None;
        }
        if let Some(index) = delete {
            let path = self.captures[index].0.clone();
            let _ = std::fs::remove_file(&path);
            if self.form.as_ref().is_some_and(|f| f.path == path) {
                self.form = None;
            }
            self.reload();
        }
    }

    /// Reading the rooms of a packet recording again, with what the ripper knows now.
    fn rebuild_row(&mut self, ui: &mut egui::Ui, palette: &Palette, shared: &Shared) {
        if self.recordings.is_empty() {
            return;
        }
        let (rebuilding, capturing, rebuilt) = {
            let s = self.state.lock();
            (s.rebuilding, s.capturing, s.rebuilt.clone())
        };
        ui.add_space(6.0);
        let label = |path: &PathBuf, info: &RecordingInfo| {
            let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            if info.client.is_empty() {
                name
            } else {
                format!("{name} ({})", info.client)
            }
        };
        let mut go = false;
        ui.horizontal(|ui| {
            ui.label(t("From a packet recording"));
            let selected = self.recordings.iter().find(|(p, _)| Some(p) == self.recording.as_ref()).map(|(p, i)| label(p, i)).unwrap_or_default();
            ui.add_enabled_ui(!rebuilding, |ui| {
                egui::ComboBox::from_id_salt("room-rip-recording").selected_text(selected).width(360.0).show_ui(ui, |ui| {
                    for (path, info) in &self.recordings {
                        ui.selectable_value(&mut self.recording, Some(path.clone()), label(path, info));
                    }
                });
            });
            // Not while capturing: the capture may be writing the same rooms.
            if ui
                .add_enabled(!rebuilding && !capturing && self.recording.is_some(), widgets::secondary_button(t("Rebuild its rooms")))
                .on_hover_text(t("Reads the rooms of the recording again with what the ripper knows now, without entering them again. The furnidata above gives the class names (official Habbo finds its own). A capture of the same room already here is kept beside it (.json.bak-...)."))
                .on_disabled_hover_text(t("Stop the capture first."))
                .clicked()
            {
                go = true;
            }
            if rebuilding {
                ui.spinner();
            }
        });
        if let Some((kind, heading, message)) = &rebuilt {
            ui.add_space(4.0);
            widgets::result_banner(ui, palette, *kind, heading, message);
        }
        if go {
            if let Some((path, info)) = self.recordings.iter().find(|(p, _)| Some(p) == self.recording.as_ref()).cloned() {
                self.rebuild(shared, path, info);
            }
        }
    }

    fn rebuild(&mut self, shared: &Shared, recording: PathBuf, info: RecordingInfo) {
        self.remember();
        // The furnidata and name of the hotel the recording was made on: what is typed above only when that profile is
        // the one chosen, else what is remembered for it, its profile's furnidata, or official Habbo's. Another
        // hotel's furnidata would give its sprite ids wrong class names, and so wrong furni.
        let filled = |s: &str| Some(s.trim().to_string()).filter(|s| !s.is_empty());
        let typed = self.profile.as_deref() == Some(info.profile.as_str());
        let remembered = self.remembered.get(&info.profile).cloned().unwrap_or_default();
        let profile_url = self.profiles.iter().find(|p| p.name == info.profile).and_then(|p| p.furnidata_url.as_deref().and_then(filled));
        let furnidata = typed
            .then(|| filled(&self.furnidata_url))
            .flatten()
            .or_else(|| filled(&remembered.furnidata_url))
            .or(profile_url)
            .or_else(|| aio_catalog_rip::furnidata::official_url(&info.host));
        let hotel_name = typed.then(|| filled(&self.hotel_name)).flatten().or_else(|| filled(&remembered.hotel_name));
        let state = self.state.clone();
        {
            let mut s = state.lock();
            s.rebuilding = true;
            s.rebuilt = None;
        }
        let shared_task = shared.clone();
        shared.spawn(async move {
            let mut notes = Vec::new();
            let data = match &furnidata {
                Some(source) => match aio_catalog_rip::furnidata::load(source).await {
                    Ok(data) => {
                        notes.push(tf("Furnidata: {source}", &[("source", source)]));
                        Some(data)
                    }
                    Err(e) => {
                        notes.push(tf("The furnidata could not be read ({error}): furni are matched by sprite id.", &[("error", &format!("{e:#}"))]));
                        None
                    }
                },
                None => {
                    notes.push(t("No furnidata for the hotel of this recording (choose its profile above and fill in its furnidata URL): furni are matched by sprite id.").to_string());
                    None
                }
            };
            let folder = captures_folder();
            let result = tokio::task::spawn_blocking(move || room::rebuild(&recording, &folder, data, hotel_name.as_deref())).await.map_err(anyhow::Error::from).and_then(|r| r);
            let mut s = state.lock();
            s.rebuilding = false;
            s.refresh = true;
            match result {
                Ok(rebuilt) => {
                    for line in &rebuilt.log {
                        s.log.push(line);
                    }
                    let mut lines: Vec<String> = rebuilt
                        .rooms
                        .iter()
                        .map(|(_, r)| tf("{name}: {floor} floor and {wall} wall furni", &[("name", &r.name), ("floor", &r.floor_items.to_string()), ("wall", &r.wall_items.to_string())]))
                        .collect();
                    if lines.is_empty() {
                        lines.push(t("The recording has no room in it.").to_string());
                    }
                    if !rebuilt.kept.is_empty() {
                        let files: Vec<String> = rebuilt.kept.iter().filter_map(|p| p.file_name()).map(|n| n.to_string_lossy().to_string()).collect();
                        lines.push(tf("The captures that were here are kept as {files}.", &[("files", &files.join(", "))]));
                    }
                    if rebuilt.log.iter().any(|l| l.contains("logged in again")) {
                        lines.push(t("The client logged in again during the recording: what came after is not read.").to_string());
                    }
                    lines.extend(notes);
                    let kind = if rebuilt.rooms.is_empty() { ResultKind::Error } else { ResultKind::Success };
                    s.rebuilt = banner(kind, &tf("{count} rooms rebuilt from the recording", &[("count", &rebuilt.rooms.len().to_string())]), &lines.join("\n"));
                }
                Err(error) => s.rebuilt = banner(ResultKind::Error, t("The rooms could not be rebuilt"), &format!("{error:#}")),
            }
            shared_task.ctx.request_repaint();
        });
    }

    // ---- Import ----

    fn import_card(&mut self, ui: &mut egui::Ui, palette: &Palette, shared: &Shared) {
        let (working, plan, banner) = {
            let s = self.state.lock();
            (s.working, s.plan.clone(), s.banner.clone())
        };
        let mut close = false;
        let mut preview = false;
        let mut import = false;
        let mut add_missing: Option<(String, BTreeSet<String>)> = None;
        let Some(form) = self.form.as_mut() else { return };
        widgets::card(ui, palette, egui::Margin::symmetric(24, 18), |ui| {
            ui.horizontal(|ui| {
                ui.label(widgets::title_text(&tf("Import {room} into the hotel", &[("room", &form.capture.name())]), 17.0));
                if ui.small_button("✕").clicked() {
                    close = true;
                }
            });
            widgets::muted(
                ui,
                palette,
                t("A new room of the owner you choose, open to everyone, with the floor plan, decoration and furni of the capture. The furni are matched with your items_base by class name; LTD serials, engravings, group links and ads of the other hotel are removed. Nothing is written before you click Import, and Undo removes the room again."),
                12.0,
            );
            ui.add_space(6.0);
            let mut changed = false;
            ui.add_enabled_ui(!working, |ui| {
                egui::Grid::new("room-rip-import").num_columns(2).spacing([14.0, 8.0]).show(ui, |ui| {
                    ui.label(t("Owner (user name)"));
                    changed |= ui.add(egui::TextEdit::singleline(&mut form.owner).hint_text(t("a user of your hotel")).desired_width(260.0)).changed();
                    ui.end_row();
                    ui.label(t("Room name"));
                    changed |= ui.add(egui::TextEdit::singleline(&mut form.name).desired_width(260.0)).changed();
                    ui.end_row();
                    ui.label(t("Door"));
                    ui.horizontal(|ui| {
                        changed |= ui.add(egui::DragValue::new(&mut form.door.x).prefix("x ").range(0..=200)).changed();
                        changed |= ui.add(egui::DragValue::new(&mut form.door.y).prefix("y ").range(0..=200)).changed();
                        changed |= ui.add(egui::DragValue::new(&mut form.door.dir).prefix(t("direction ")).range(0..=7)).changed();
                        if !form.capture.door_from_hotel {
                            ui.label(RichText::new(t("guessed from the floor plan: check it")).size(11.5).color(palette.warning_text));
                        }
                    });
                    ui.end_row();
                });
            });
            if changed {
                self.state.lock().plan = None;
            }
            ui.add_space(8.0);
            let previewed = plan.as_ref().is_some_and(|(p, _)| p == &form.path);
            ui.horizontal(|ui| {
                if ui.add_enabled(!working && !form.owner.trim().is_empty(), widgets::secondary_button(t("Preview"))).clicked() {
                    preview = true;
                }
                if ui.add_enabled(!working && previewed, widgets::primary_button(t("Import"))).clicked() {
                    import = true;
                }
                if working {
                    ui.spinner();
                }
            });
            if let Some((_, plan)) = plan.filter(|(p, _)| p == &form.path) {
                ui.add_space(8.0);
                if ui.add_enabled_ui(!working, |ui| category(ui, &plan, &mut form.category)).inner {
                    preview = true;
                }
                report(ui, palette, &plan);
                // Furni your items_base lacks (known by class name): Import Assets adds them from the Habbo download.
                let names: BTreeSet<String> = plan.report.missing.iter().map(|(name, _)| name.clone()).filter(|n| !n.starts_with("sprite ")).collect();
                if !names.is_empty() {
                    let count: usize = plan.report.missing.iter().filter(|(n, _)| names.contains(n)).map(|(_, c)| c).sum();
                    if ui
                        .add_enabled(!working, widgets::secondary_button(&tf("Add the {kinds} missing furni ({count} in the room) to your hotel ...", &[("kinds", &names.len().to_string()), ("count", &count.to_string())])))
                        .on_hover_text(t("Opens Import Assets on just these furni (from your Habbo download in Get Assets): it shows them, adds them to items_base and the catalogue, and puts their files on the server. Then come back and preview again."))
                        .clicked()
                    {
                        add_missing = Some((form.capture.name(), names));
                    }
                }
                // No way to import them all the same: an empty box runs with Polaris' defaults (an empty "enter room ->
                // freeze" stack froze everyone who entered a ripped room).
                if plan.report.wired_boxes_left_out > 0 {
                    ui.label(
                        RichText::new(tf(
                            "{count} wired boxes are left out: on their tiles a box's settings were not read (only its owner, or someone with rights, can read them). Empty, they would run with Polaris' defaults and could freeze or move everyone who enters.",
                            &[("count", &plan.report.wired_boxes_left_out.to_string())],
                        ))
                        .size(12.0)
                        .color(palette.warning_text),
                    );
                }
                if !plan.report.sprite_matches.is_empty() {
                    let count: usize = plan.report.sprite_matches.iter().map(|m| m.3).sum();
                    let label = tf("Also import the {count} furni known only by sprite id (not checked: in a test 1 in 4 became another furni)", &[("count", &count.to_string())]);
                    if ui.add_enabled(!working, egui::Checkbox::new(&mut form.sprite_matches, RichText::new(label).color(palette.warning_text))).changed() {
                        preview = true;
                    }
                }
                if plan.report.captured_bots > 0 {
                    let label = tf("Copy the {count} bots of the room (as new bots of the owner)", &[("count", &plan.report.captured_bots.to_string())]);
                    if ui.add_enabled(!working, egui::Checkbox::new(&mut form.bots, label)).changed() {
                        preview = true;
                    }
                }
                // Disabled while a preview runs: a tick then would be lost or shown against the old plan.
                if ui.add_enabled_ui(!working, |ui| valuables(ui, palette, &plan, &mut form.include)).inner {
                    preview = true;
                }
            }
            if let Some((kind, heading, message)) = &banner {
                ui.add_space(8.0);
                widgets::result_banner(ui, palette, *kind, heading, message);
            }
        });
        if close {
            self.form = None;
            return;
        }
        if let Some((room, names)) = add_missing {
            crate::views::import_assets::focus_on(&room, names);
            shared.request(crate::gui::Request::Go(crate::gui::Page::ImportAssets));
        }
        if preview || import {
            if let Some(server) = shared.session() {
                self.run_import(shared, server, import);
            }
        }
    }

    fn run_import(&mut self, shared: &Shared, server: Arc<dyn Server>, write: bool) {
        let Some(form) = &self.form else { return };
        let (capture, path, owner, name, door, include, category, bots, sprite_matches) = (
            form.capture.clone(),
            form.path.clone(),
            form.owner.trim().to_string(),
            form.name.trim().to_string(),
            form.door,
            form.include.clone(),
            form.category,
            form.bots,
            form.sprite_matches,
        );
        let state = self.state.clone();
        let shared_task = shared.clone();
        {
            let mut s = state.lock();
            s.working = true;
            s.banner = None;
        }
        shared.spawn(async move {
            let result = import_task(&*server, &capture, &owner, &name, door, include, category, (bots, sprite_matches), write).await;
            let mut s = state.lock();
            s.working = false;
            match result {
                Ok((plan, None)) => s.plan = Some((path, plan)),
                Ok((_, Some(record))) => {
                    s.plan = None;
                    s.refresh = true;
                    s.banner = banner(
                        ResultKind::Success,
                        &tf("{room} is in the hotel", &[("room", &record.room_name)]),
                        &tf("Room {id} of {owner}, with {items} furni. Undo (below) removes it again.", &[("id", &record.room_id.to_string()), ("owner", &record.owner_name), ("items", &record.item_ids.len().to_string())]),
                    );
                    shared_task.set_status(&tf("{room} is imported as room {id}.", &[("room", &record.room_name), ("id", &record.room_id.to_string())]));
                }
                Err(error) => s.banner = banner(ResultKind::Error, if write { t("The import failed: nothing was written") } else { t("The preview failed") }, &format!("{error:#}")),
            }
            shared_task.ctx.request_repaint();
        });
    }

    // ---- Imported rooms ----

    fn imports_card(&mut self, ui: &mut egui::Ui, palette: &Palette, shared: &Shared) {
        let working = self.state.lock().working;
        let mut undo: Option<usize> = None;
        widgets::card(ui, palette, egui::Margin::symmetric(24, 18), |ui| {
            ui.label(widgets::title_text(t("Imported rooms"), 17.0));
            widgets::muted(ui, palette, t("Undo removes the room and the furni that came with it, only while nobody is in the room, its owner is offline and every one of those furni is still in it and still the owner's; bots, pets and furni others placed there go back to their owners. When the room was used since (furni picked up, moved or traded), Undo lists what is in the way and removes nothing."), 12.0);
            ui.add_space(6.0);
            egui::Grid::new("room-rip-imports").num_columns(4).striped(true).spacing([16.0, 6.0]).show(ui, |ui| {
                for (index, (_, record)) in self.imports.iter().enumerate() {
                    ui.label(RichText::new(&record.room_name).strong());
                    ui.label(tf("room {id} of {owner} on {server}", &[("id", &record.room_id.to_string()), ("owner", &record.owner_name), ("server", &record.server)]));
                    ui.label(RichText::new(&record.imported_at).size(11.5).color(palette.subtle));
                    let here = shared.session().is_some_and(|s| s.login().host == record.server);
                    if ui
                        .add_enabled(here && !working, widgets::secondary_button(t("Undo")))
                        .on_disabled_hover_text(tf("Log in to {server} to undo it.", &[("server", &record.server)]))
                        .clicked()
                    {
                        undo = Some(index);
                    }
                    ui.end_row();
                }
            });
        });
        if let (Some(index), Some(server)) = (undo, shared.session()) {
            let (path, record) = self.imports[index].clone();
            let state = self.state.clone();
            let dialogs = shared.dialogs.clone();
            let shared_task = shared.clone();
            shared.spawn(async move {
                let options = vec![Choice::new(t("Remove the room"), t("The room, its floor plan and the furni that came with it are deleted."), true).primary()];
                let question = tf("Remove {room} (room {id}) from the hotel again?", &[("room", &record.room_name), ("id", &record.room_id.to_string())]);
                if !dialogs.choose(t("Undo the import"), &question, t("Nothing is removed when someone is in the room or a furni of the import was picked up, moved or traded since."), false, options).await {
                    return;
                }
                state.lock().working = true;
                let result = undo_task(&*server, &record).await;
                let mut s = state.lock();
                s.working = false;
                s.refresh = true;
                match result {
                    Ok((gone, model_error)) => {
                        let _ = std::fs::remove_file(&path);
                        let mut text = tf("{room} is removed from the hotel.", &[("room", &record.room_name)]);
                        if !gone.is_empty() {
                            let ids = gone.iter().map(u64::to_string).collect::<Vec<_>>().join(", ");
                            text.push(' ');
                            text.push_str(&tf("Already gone before (deleted or recycled), skipped: {ids}.", &[("ids", &ids)]));
                        }
                        if let Some(error) = model_error {
                            text.push(' ');
                            text.push_str(&tf("Its custom floor plan (room_models_custom {id}) could not be deleted: {error}", &[("id", &record.room_id.to_string()), ("error", &error)]));
                        }
                        s.banner = banner(ResultKind::Success, t("Undone"), &text);
                    }
                    Err(error) => s.banner = banner(ResultKind::Error, t("Undo failed: nothing was removed"), &format!("{error:#}")),
                }
                shared_task.ctx.request_repaint();
            });
        }
    }
}

fn report(ui: &mut egui::Ui, palette: &Palette, plan: &ImportPlan) {
    let r = &plan.report;
    let line = |ui: &mut egui::Ui, text: String| {
        ui.label(RichText::new(text).size(12.5));
    };
    ui.label(RichText::new(t("What the import makes")).size(13.5).strong());
    line(ui, tf("{floor} floor and {wall} wall furni", &[("floor", &r.floor_items.to_string()), ("wall", &r.wall_items.to_string())]));
    // Where the furni of the capture that do not come went.
    let captured = r.captured_floor + r.captured_wall;
    let made = r.floor_items + r.wall_items;
    if made < captured {
        let valuables = r.valuables.iter().filter(|v| !v.included).count();
        let missing: usize = r.missing.iter().map(|(_, n)| n).sum();
        let mut why = Vec::new();
        if valuables > 0 {
            why.push(tf("{count} valuables left out (below)", &[("count", &valuables.to_string())]));
        }
        if missing > 0 {
            why.push(tf("{count} not in your items_base", &[("count", &missing.to_string())]));
        }
        if r.wall_not_fitting > 0 {
            why.push(tf("{count} with a wall position too long", &[("count", &r.wall_not_fitting.to_string())]));
        }
        if r.outside_plan > 0 {
            why.push(tf("{count} outside the floor plan", &[("count", &r.outside_plan.to_string())]));
        }
        if r.wired_boxes_left_out > 0 {
            why.push(tf("{count} wired boxes of tiles whose settings were not all read", &[("count", &r.wired_boxes_left_out.to_string())]));
        }
        if r.sprite_left_out > 0 {
            why.push(tf("{count} known only by sprite id (not checked)", &[("count", &r.sprite_left_out.to_string())]));
        }
        let broken: usize = r.broken.iter().map(|(_, _, n)| n).sum();
        if broken > 0 {
            why.push(tf("{count} that would break in your client", &[("count", &broken.to_string())]));
        }
        let text = tf("{made} of the {captured} furni of the capture: {why}", &[("made", &made.to_string()), ("captured", &captured.to_string()), ("why", &why.join(", "))]);
        ui.label(RichText::new(text).size(12.5).strong().color(palette.warning_text));
    }
    if r.bots > 0 {
        line(ui, tf("{count} bots", &[("count", &r.bots.to_string())]));
    }
    if r.gamedata_checked {
        ui.label(RichText::new(t("Every furni checked against your FurnitureData.json and furniture folder: only furni your client can show come.")).size(12.5).color(palette.success_text));
    } else {
        let error = r.gamedata_error.clone().unwrap_or_default();
        ui.label(
            RichText::new(tf("Not checked against your gamedata ({error}): furni your client cannot show may come. Check the gamedata paths in Settings.", &[("error", &error)]))
                .size(12.5)
                .strong()
                .color(palette.warning_text),
        );
    }
    if r.not_sold_imported > 0 {
        line(ui, tf("{count} furni your catalogue does not sell come as normal furni (the other hotel's furnidata says they are not rare)", &[("count", &r.not_sold_imported.to_string())]));
    }
    line(
        ui,
        if r.custom_model { t("Its own floor plan (a custom model)").to_string() } else { tf("The hotel's model {model}", &[("model", &r.model)]) },
    );
    if r.wired_converted > 0 {
        line(ui, tf("{count} wired boxes with their settings", &[("count", &r.wired_converted.to_string())]));
    }
    if r.matched_by_sprite > 0 {
        line(ui, tf("{count} furni matched by sprite id (their class name was not known)", &[("count", &r.matched_by_sprite.to_string())]));
    }
    let list = |ui: &mut egui::Ui, heading: &str, items: Vec<String>| {
        if items.is_empty() {
            return;
        }
        egui::CollapsingHeader::new(RichText::new(format!("{heading} ({})", items.len())).size(12.5).color(palette.warning_text)).show(ui, |ui| {
            for item in items.iter().take(200) {
                ui.label(RichText::new(item).size(12.0).monospace());
            }
        });
    };
    list(ui, t("Not in your items_base, left out"), r.missing.iter().map(|(name, n)| format!("{n} × {name}")).collect());
    list(ui, t("Would break in your client, left out"), r.broken.iter().map(|(name, why, n)| format!("{n} × {name}: {why}")).collect());
    list(
        ui,
        if r.sprite_left_out > 0 { t("Known only by sprite id, left out unless you tick them in (what each would become)") } else { t("Matched by sprite id: check that each became the right furni") },
        r.sprite_matches.iter().map(|(sprite, kind, name, n)| format!("{n} × sprite {sprite} ({}) → {name}", if *kind == 'i' { t("wall") } else { t("floor") })).collect(),
    );
    list(ui, t("Wired boxes that come empty"), r.wired_empty.clone());
    list(ui, t("Wired left out, a tile at a time (a box without its settings would run with the defaults)"), r.wired_left_out.clone());
    list(ui, t("Cleaned off"), r.cleaned.clone());
    list(ui, t("Notes"), r.notes.clone());
}

/// The room category of the preview: the ones a user may pick. True when the choice changed (the preview is made again).
fn category(ui: &mut egui::Ui, plan: &ImportPlan, chosen: &mut Option<i64>) -> bool {
    let r = &plan.report;
    let Some(current) = r.categories.iter().find(|c| Some(c.id) == r.category) else { return false };
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label(t("Category"));
        egui::ComboBox::from_id_salt("room-rip-category").selected_text(category_caption(&current.caption)).width(240.0).show_ui(ui, |ui| {
            for c in &r.categories {
                if ui.selectable_label(c.id == current.id, category_caption(&c.caption)).clicked() && c.id != current.id {
                    *chosen = Some(c.id);
                    changed = true;
                }
            }
        });
    });
    changed
}

/// A category's caption without the client's text key around it (`${navigator.flatcategory.global.CHAT}`: CHAT).
fn category_caption(caption: &str) -> String {
    match caption.trim().strip_prefix("${").and_then(|c| c.strip_suffix('}')) {
        Some(key) => key.rsplit('.').next().unwrap_or(key).to_string(),
        None => caption.trim().to_string(),
    }
}

/// The valuables of the preview (LTD, currency furni and rares), grouped by class name and reason: left out unless
/// ticked, a group at a time, every one of a reason, or all. True when the choice changed (the preview is made again).
fn valuables(ui: &mut egui::Ui, palette: &Palette, plan: &ImportPlan, include: &mut BTreeSet<(char, i32)>) -> bool {
    let items = &plan.report.valuables;
    if items.is_empty() {
        return false;
    }
    let mut changed = false;
    let mut set = |include: &mut BTreeSet<(char, i32)>, keys: &mut dyn Iterator<Item = (char, i32)>, on: bool| {
        for key in keys {
            if on {
                include.insert(key);
            } else {
                include.remove(&key);
            }
        }
        changed = true;
    };
    // By reason, then class name.
    let mut groups: BTreeMap<(u8, &str), Vec<&ValuableItem>> = BTreeMap::new();
    for v in items {
        groups.entry((reason_order(v.why), v.name.as_str())).or_default().push(v);
    }
    let reasons: BTreeMap<u8, Valuable> = items.iter().map(|v| (reason_order(v.why), v.why)).collect();
    let left_out = items.iter().filter(|v| !include.contains(&v.key)).count();
    let heading = tf("Valuables (LTD, rares and currency furni): {left} of {count} left out", &[("left", &left_out.to_string()), ("count", &items.len().to_string())]);
    egui::CollapsingHeader::new(RichText::new(heading).size(12.5).color(palette.warning_text)).default_open(true).show(ui, |ui| {
        ui.label(
            RichText::new(t("Polaris cannot mark a single furni as not tradeable: a valuable you include becomes a normal, tradeable copy in your hotel (an LTD loses its serial)."))
                .size(12.0)
                .color(palette.warning_text),
        );
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(left_out > 0, widgets::secondary_button(t("Include all")))
                .on_hover_text(t("Every LTD, rare and currency furni of the room becomes a tradeable copy in your hotel."))
                .clicked()
            {
                set(include, &mut items.iter().map(|v| v.key), true);
            }
            if ui.add_enabled(left_out < items.len(), widgets::secondary_button(t("Leave all out"))).clicked() {
                set(include, &mut items.iter().map(|v| v.key), false);
            }
            // Every one of a reason: an LTD or a furnidata rare is never in another reason's group.
            for (order, why) in &reasons {
                let keys: Vec<(char, i32)> = items.iter().filter(|v| reason_order(v.why) == *order).map(|v| v.key).collect();
                let all_in = keys.iter().all(|k| include.contains(k));
                if ui.add_enabled(!all_in, widgets::secondary_button(&tf("Include every one: {reason}", &[("reason", reason_text(*why))]))).clicked() {
                    set(include, &mut keys.into_iter(), true);
                }
            }
        });
        for ((_, name), group) in groups.iter().take(500) {
            let mut on = group.iter().all(|v| include.contains(&v.key));
            let mut label = format!("{} × {name}: {}", group.len(), reason_text(group[0].why));
            let serials: Vec<String> = group.iter().filter_map(|v| if let Valuable::Limited { serial, size } = v.why { Some(format!("{serial}/{size}")) } else { None }).collect();
            if !serials.is_empty() {
                label.push_str(&format!(" ({})", serials.join(", ")));
            }
            if ui.checkbox(&mut on, RichText::new(label).size(12.0)).changed() {
                set(include, &mut group.iter().map(|v| v.key), on);
            }
        }
    });
    changed
}

/// The order of a reason in the preview (its groups and buttons).
fn reason_order(why: Valuable) -> u8 {
    match why {
        Valuable::Limited { .. } => 0,
        Valuable::Currency => 1,
        Valuable::Rare => 2,
        Valuable::SoldAsLimited => 3,
        Valuable::NotSold => 4,
    }
}

/// Why a furni is a valuable, for the preview.
fn reason_text(why: Valuable) -> &'static str {
    match why {
        Valuable::Limited { .. } => t("LTD in the other hotel"),
        Valuable::Currency => t("can be redeemed for currency"),
        Valuable::Rare => t("rare in the other hotel's furnidata"),
        Valuable::SoldAsLimited => t("your catalogue sells it only as LTD"),
        Valuable::NotSold => t("your catalogue does not sell it"),
    }
}

fn to_linked(value: &PlanValue) -> Linked {
    match value {
        PlanValue::Int(i) => Linked::Value(SqlValue::Int(*i)),
        PlanValue::Double(d) => Linked::Value(SqlValue::Double(*d)),
        PlanValue::Text(text) => Linked::Value(SqlValue::Text(text.clone())),
        PlanValue::InsertId(n) => Linked::InsertId(*n),
        PlanValue::Template(text) => Linked::Text(text.clone()),
    }
}

fn int(value: &SqlValue) -> Option<i64> {
    match value {
        SqlValue::Int(i) => Some(*i),
        SqlValue::UInt(u) => i64::try_from(*u).ok(),
        SqlValue::Text(s) | SqlValue::Decimal(s) => s.trim().parse().ok(),
        SqlValue::Bytes(b) => String::from_utf8_lossy(b).trim().parse().ok(),
        _ => None,
    }
}

/// A yes/no column (None: NULL or missing).
fn flag(value: Option<&SqlValue>) -> Option<bool> {
    value.and_then(int).map(|v| v != 0)
}

fn text(value: &SqlValue) -> String {
    match value {
        SqlValue::Text(s) => s.clone(),
        SqlValue::Bytes(b) => String::from_utf8_lossy(b).into_owned(),
        SqlValue::Null => String::new(),
        other => int(other).map(|i| i.to_string()).unwrap_or_default(),
    }
}

/// The hotel's database through MariaDB, with the saved account (as the other database pages).
async fn open_hotel(server: &dyn Server) -> anyhow::Result<(SqlSession, String)> {
    let host = server.login().host.clone();
    let saved = aio_core::config_dir::load_database_credentials(&host)
        .ok_or_else(|| anyhow::anyhow!("No saved MariaDB account for {host}: open the Catalogue manager once to log in to MariaDB."))?;
    let user = if saved.root_user.is_empty() { "root".to_string() } else { saved.root_user.clone() };
    let port = if saved.port > 0 { saved.port } else { 3306 };
    let database = aio_remote::catalog_admin::hotel_database(server).await?;
    let session = SqlSession::open(server, &user, &saved.root_password, port).await?;
    Ok((session, database))
}

/// Prints the hotel's own gamedata for [`room::parse_our_gamedata`]: each FurnitureData.json furni (kind, class name,
/// id, xdim, ydim) and whether the furniture folder has its asset (`<class before *>.nitro` or `.hab`; `-` when the
/// folder cannot be read). Runs on the server, so the 50 MB furnidata never crosses the connection.
const OUR_GAMEDATA_SCRIPT: &str = "import json, os, sys
furnidata, folder = sys.argv[1], sys.argv[2]
names = set()
try:
    for f in os.listdir(folder):
        base, ext = os.path.splitext(f)
        if ext.lower() in ('.nitro', '.hab'):
            names.add(base.lower())
    assets = True
except Exception:
    assets = False
with open(furnidata, encoding='utf-8-sig') as fh:
    data = json.load(fh)
out = sys.stdout
for section, kind in (('roomitemtypes', 's'), ('wallitemtypes', 'i')):
    for f in ((data.get(section) or {}).get('furnitype') or []):
        c = str(f.get('classname', '')).strip()
        if not c or '\\t' in c or '\\n' in c:
            continue
        a = ('1' if c.split('*')[0].lower() in names else '0') if assets else '-'
        out.write('\\t'.join([kind, c, str(f.get('id', '')), str(f.get('xdim', '')), str(f.get('ydim', '')), a]) + '\\n')
";

/// The hotel's gamedata as last read, by server, for 10 minutes: each preview of an import would read it again.
static OUR_GAMEDATA: std::sync::Mutex<Option<(String, std::time::Instant, Arc<room::OurGamedata>)>> = std::sync::Mutex::new(None);

/// The hotel's FurnitureData.json and furniture folder (where the Manager's settings say they are), checked per furni
/// before an import so nothing comes that its client cannot show.
async fn our_gamedata(server: &dyn Server) -> anyhow::Result<Arc<room::OurGamedata>> {
    let host = server.login().host.clone();
    if let Some((cached, at, data)) = OUR_GAMEDATA.lock().unwrap().as_ref() {
        if *cached == host && at.elapsed() < std::time::Duration::from_secs(600) {
            return Ok(data.clone());
        }
    }
    let (furnidata, folder) = (aio_remote::octane::furnidata(), aio_remote::octane::gamedata_path("furniture"));
    let q = aio_remote::server::shell_quote;
    let result = server.run_as_root(&format!("python3 -c {} {} {}", q(OUR_GAMEDATA_SCRIPT), q(&furnidata), q(&folder))).await?;
    if !result.succeeded() {
        let message = format!("{}{}", result.output, result.error);
        let reason = message.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string();
        anyhow::bail!("{furnidata}: {reason}");
    }
    let data = room::parse_our_gamedata(&result.output);
    if data.is_empty() {
        anyhow::bail!("{furnidata} lists no furni");
    }
    let data = Arc::new(data);
    *OUR_GAMEDATA.lock().unwrap() = Some((host, std::time::Instant::now(), data.clone()));
    Ok(data)
}

/// Reads what the plan needs from the hotel and plans the import; with `write`, runs it and keeps the record.
#[allow(clippy::too_many_arguments)]
async fn import_task(
    server: &dyn Server,
    capture: &RoomCapture,
    owner: &str,
    name: &str,
    door: Door,
    include: BTreeSet<(char, i32)>,
    category: Option<i64>,
    (bots, sprite_matches): (bool, bool),
    write: bool,
) -> anyhow::Result<(ImportPlan, Option<ImportRecord>)> {
    let (session, database) = open_hotel(server).await?;
    let result = async {
        let db = aio_remote::sql_session::quote(&database);
        let owner_row = session.select(&format!("SELECT `id`, `username` FROM {db}.`users` WHERE `username` = ? LIMIT 1"), vec![SqlValue::Text(owner.to_string())]).await?;
        let Some(owner_row) = owner_row.first() else {
            anyhow::bail!("There is no user {owner} in the hotel: the owner must be a user of your hotel.");
        };
        let (owner_id, owner_name) = (owner_row.first().and_then(int).unwrap_or(0), owner_row.get(1).map(text).unwrap_or_default());
        let items_base = session
            .select(
                &format!("SELECT `id`, `sprite_id`, `item_name`, `type`, `interaction_type`, `allow_trade`, `allow_marketplace_sell`, `allow_recycle` FROM {db}.`items_base`"),
                Vec::new(),
            )
            .await?
            .into_iter()
            .filter_map(|row| {
                Some(BaseItem {
                    id: u32::try_from(int(row.first()?)?).ok()?,
                    sprite_id: row.get(1).and_then(int).unwrap_or(0) as i32,
                    item_name: text(row.get(2)?),
                    item_type: text(row.get(3)?),
                    interaction_type: text(row.get(4)?),
                    tradeable: room::can_change_hands(flag(row.get(5)), flag(row.get(6)), flag(row.get(7))),
                })
            })
            .collect();
        // What players can buy: offers on the pages they reach (catalog_rip works it out; catalog_mode may be missing).
        let catalogue_error = |e: anyhow::Error| anyhow::anyhow!("The catalogue could not be read, and the import needs it to tell the rares apart: {e:#}");
        let pages = match session.select(&room::catalog_pages_query(&database, true), Vec::new()).await {
            Ok(rows) => rows,
            // Only an old table without `catalog_mode` gets the query without it: on any other error the Builders
            // Club pages could not be told apart, and their furni would count as sold.
            Err(e) if room::missing_catalog_mode(&format!("{e:#}")) => {
                session.select(&room::catalog_pages_query(&database, false), Vec::new()).await.map_err(catalogue_error)?
            }
            Err(e) => return Err(catalogue_error(e)),
        };
        let pages: Vec<CatalogPage> = pages
            .iter()
            .filter_map(|row| {
                let n = |i: usize| row.get(i).and_then(int);
                Some(CatalogPage {
                    id: n(0)?,
                    parent_id: n(1).unwrap_or(0),
                    enabled: n(2) == Some(1),
                    visible: n(3) == Some(1),
                    min_rank: n(4).unwrap_or(i64::MAX),
                    builder: row.get(5).map(text).is_some_and(|m| m.trim().eq_ignore_ascii_case("BUILDER")),
                })
            })
            .collect();
        let offers = session.select(&room::catalog_offers_query(&database), Vec::new()).await.map_err(catalogue_error)?;
        let offers: Vec<(i64, String, i64)> =
            offers.iter().map(|row| (row.first().and_then(int).unwrap_or(0), row.get(1).map(text).unwrap_or_default(), row.get(2).and_then(int).unwrap_or(0))).collect();
        let catalogue = Catalogue::new(&pages, offers.iter().map(|(page, ids, limited)| (*page, ids.as_str(), *limited)));
        let mut target = Target { database: database.clone(), items_base, catalogue: Some(catalogue), ..Target::default() };
        match our_gamedata(server).await {
            Ok(data) => target.gamedata = Some((*data).clone()),
            Err(e) => target.gamedata_error = Some(format!("{e:#}")),
        }
        let columns = session
            .select(
                "SELECT `TABLE_NAME`, `COLUMN_NAME`, `CHARACTER_MAXIMUM_LENGTH`, `CHARACTER_SET_NAME` FROM information_schema.`COLUMNS` WHERE `TABLE_SCHEMA` = ? AND `TABLE_NAME` IN ('rooms', 'items', 'bots')",
                vec![SqlValue::Text(database.clone())],
            )
            .await?;
        for row in columns {
            let (table, column) = (row.first().map(text).unwrap_or_default(), row.get(1).map(text).unwrap_or_default());
            if let Some(length) = row.get(2).and_then(int) {
                target.lengths.insert(format!("{table}.{column}"), length as usize);
            }
            // A text column: what it can store (an emoji in a utf8mb3 column would fail the whole import).
            if let Some(charset) = row.get(3).map(text).filter(|c| !c.trim().is_empty()) {
                target.charsets.insert(format!("{table}.{column}"), charset);
            }
            match table.as_str() {
                "rooms" => target.room_columns.insert(column),
                "bots" => target.bot_columns.insert(column),
                _ => target.item_columns.insert(column),
            };
        }
        if target.room_columns.is_empty() || target.item_columns.is_empty() {
            anyhow::bail!("{database} has no rooms or items table: is it the hotel database?");
        }
        let model = session
            .select(&format!("SELECT `heightmap`, `door_x`, `door_y`, `door_dir` FROM {db}.`room_models` WHERE `name` = ? LIMIT 1"), vec![SqlValue::Text(capture.model_name.clone())])
            .await
            .unwrap_or_default();
        target.model = model.first().map(|row| {
            let n = |i: usize| row.get(i).and_then(int).unwrap_or(0) as i32;
            (row.first().map(text).unwrap_or_default(), Door { x: n(1), y: n(2), dir: n(3) })
        });
        // The categories a user may pick; a table without `public` or `order_num` by rank only; not readable at all: the
        // rooms table's default, and the preview says why.
        let categories = match session.select(&room::room_categories_query(&database, true), Vec::new()).await {
            Ok(rows) => Ok(rows),
            Err(_) => session.select(&room::room_categories_query(&database, false), Vec::new()).await,
        };
        match categories {
            Ok(rows) => {
                target.categories = rows
                    .iter()
                    .filter_map(|row| Some(RoomCategory { id: row.first().and_then(int)?, caption: row.get(1).map(text).unwrap_or_default(), max_users: row.get(2).and_then(int).unwrap_or(0) }))
                    .collect();
            }
            Err(e) => target.categories_error = Some(format!("{e:#}")),
        }
        let choice = ImportChoice { owner_id, owner_name: owner_name.clone(), room_name: name.to_string(), door, now: chrono::Utc::now().timestamp(), include, category, bots, sprite_matches, empty_wired: false };
        let plan = room::plan(capture, &target, &choice)?;
        if !write {
            return Ok((plan, None));
        }
        let statements: Vec<(String, Vec<Linked>)> = plan.statements.iter().map(|(sql, values)| (sql.clone(), values.iter().map(to_linked).collect())).collect();
        let ids = session.execute_linked(&statements).await?;
        let record = ImportRecord {
            server: server.login().host.clone(),
            database: database.clone(),
            room_id: ids.first().copied().unwrap_or(0),
            room_name: name.to_string(),
            owner_id,
            owner_name,
            item_ids: plan.item_statements.iter().filter_map(|s| ids.get(*s).copied()).collect(),
            bot_ids: plan.bot_statements.iter().filter_map(|s| ids.get(*s).copied()).collect(),
            custom_model: plan.report.custom_model,
            source: format!("{} room {}", capture.hotel, capture.room_id),
            imported_at: chrono::Local::now().format("%Y-%m-%d %H:%M").to_string(),
        };
        save_record(&record)?;
        Ok((plan, Some(record)))
    }
    .await;
    session.close().await;
    result
}

fn save_record(record: &ImportRecord) -> anyhow::Result<()> {
    let folder = imports_folder();
    std::fs::create_dir_all(&folder)?;
    let file: String = format!("{}_{}.json", record.server, record.room_id).chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' { c } else { '_' }).collect();
    std::fs::write(folder.join(file), serde_json::to_vec_pretty(record)?)?;
    Ok(())
}

/// Checks that the room can go ([`room::undo_problems`]: nobody in it, its owner offline, no group's home, every furni
/// that came with it still in it and still the owner's), makes the emulator unload it (Polaris unloads a room when
/// its owner is set again over RCON, saving its furni first), reads it again (the furni as the emulator saved them),
/// then deletes what the import made in one transaction, which is rolled back when the room is no longer the owner's
/// or `rooms.users` is no longer 0 by then. Returns the furni of the import that were already gone (deleted or
/// recycled since), skipped.
/// The custom floor plan is dropped after the commit; when that fails the room is gone anyway, and the error is
/// returned with the furni already gone.
async fn undo_task(server: &dyn Server, record: &ImportRecord) -> anyhow::Result<(Vec<u64>, Option<String>)> {
    let (session, _) = open_hotel(server).await?;
    let result = async {
        undo_check(&session, record).await?;
        let request = aio_remote::rcon::request("changeroomowner", serde_json::json!({ "room_id": record.room_id, "user_id": record.owner_id, "username": record.owner_name }));
        let answer = aio_remote::rcon::send(server, &request).await;
        // No answer: only an emulator that is surely not running has nothing loaded (it sets rooms.users to 0 when it
        // starts).
        let running = match &answer {
            Ok(_) => true,
            Err(_) => aio_remote::emulator::maybe_running(server).await?,
        };
        unloaded(answer.map_err(|e| e.to_string()), running)?;
        let gone = undo_check(&session, record).await?;
        let statements: Vec<(String, Vec<Linked>)> = room::undo_statements(record).iter().map(|(sql, values)| (sql.clone(), values.iter().map(to_linked).collect())).collect();
        let guard = "The room changed meanwhile (someone entered it, or its owner changed): nothing was removed.";
        session.execute_linked_guarded(&statements, &[(room::UNDO_ROOM_STATEMENT, guard)]).await?;
        let model_error = match room::undo_model_statement(record) {
            Some((sql, values)) => session.execute(&[(sql, sql_values(&values)?)]).await.err().map(|e| e.to_string()),
            None => None,
        };
        Ok((gone, model_error))
    }
    .await;
    session.close().await;
    result
}

fn sql_values(values: &[PlanValue]) -> anyhow::Result<Vec<SqlValue>> {
    values.iter().map(|v| to_linked(v).resolve(&[]).map_err(anyhow::Error::msg)).collect()
}

/// Reads the room and the furni of `record` as the hotel has them now ([`room::undo_check_queries`]); an error
/// listing what is in the way when Undo must not run, else the furni already gone ([`room::undo_already_gone`]).
async fn undo_check(session: &SqlSession, record: &ImportRecord) -> anyhow::Result<Vec<u64>> {
    let ((room_sql, room_values), item_queries) = room::undo_check_queries(record);
    let room_row = session.select(&room_sql, sql_values(&room_values)?).await?;
    let room_now = room_row.first().map(|row| {
        let n = |i: usize| row.get(i).and_then(int).unwrap_or(0);
        room::RoomNow { owner_id: n(0), users: n(1), guild_id: n(2), owner_online: n(3) != 0 }
    });
    let mut items = Vec::new();
    for (sql, values) in item_queries {
        let rows = session.select(&sql, sql_values(&values)?).await?;
        items.extend(rows.iter().filter_map(|row| {
            Some(room::ItemNow { id: u64::try_from(int(row.first()?)?).ok()?, user_id: row.get(1).and_then(int).unwrap_or(0), room_id: row.get(2).and_then(int).unwrap_or(0) })
        }));
    }
    let mut bots = Vec::new();
    for (sql, values) in room::undo_bot_queries(record) {
        let rows = session.select(&sql, sql_values(&values)?).await?;
        bots.extend(rows.iter().filter_map(|row| {
            Some(room::ItemNow { id: u64::try_from(int(row.first()?)?).ok()?, user_id: row.get(1).and_then(int).unwrap_or(0), room_id: row.get(2).and_then(int).unwrap_or(0) })
        }));
    }
    let problems = room::undo_problems(record, room_now.as_ref(), &items, &bots);
    if !problems.is_empty() {
        anyhow::bail!("Undo cannot run now, so nothing was removed:\n- {}", problems.join("\n- "));
    }
    Ok(room::undo_already_gone(record, &items))
}

/// Whether Undo may go on after the emulator's answer to `changeroomowner` (`Err`: nothing answered on RCON):
/// only when it unloaded the room, or when it did not answer because it is not running.
fn unloaded(answer: Result<aio_remote::rcon::Answer, String>, emulator_running: bool) -> anyhow::Result<()> {
    match answer {
        Ok(answer) if answer.ok() => Ok(()),
        Ok(answer) => {
            let message = if answer.message.is_empty() { format!("status {}", answer.status) } else { answer.message };
            anyhow::bail!("The emulator did not unload the room: {message}")
        }
        Err(_) if !emulator_running => Ok(()),
        Err(error) => anyhow::bail!("The emulator is running but did not unload the room, so it may still have it loaded: {error}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aio_remote::rcon::{Answer, ROOM_NOT_FOUND, STATUS_OK};

    #[test]
    fn a_category_shows_its_name_without_the_text_key() {
        assert_eq!(category_caption("${navigator.flatcategory.global.CHAT}"), "CHAT");
        assert_eq!(category_caption(" Games "), "Games");
    }

    #[test]
    fn undo_goes_on_only_when_the_emulator_unloaded_the_room_or_is_not_running() {
        assert!(unloaded(Ok(Answer { status: STATUS_OK, message: "updated room owner".into() }), true).is_ok());
        let refused = unloaded(Ok(Answer { status: ROOM_NOT_FOUND, message: "room not found".into() }), true).unwrap_err();
        assert!(refused.to_string().contains("room not found"));
        assert!(unloaded(Err("no answer".into()), false).is_ok());
        let silent = unloaded(Err("no answer".into()), true).unwrap_err();
        assert!(silent.to_string().contains("no answer"));
    }
}
