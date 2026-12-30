//! Installs Octane-Emulator (its release, or the dev branch built on the server) and runs it as the "emulator" account
//! with its own database account. A server that still runs Polaris is migrated: [`setup`] with `migrate`. (EmulatorStep.cs)

use std::sync::Arc;

use aio_core::settings::InstallerSettings;
use aio_core::{config_dir, credentials, layout::ROOT_ACCOUNT};
use aio_remote::emulator::{self, EmulatorSource, EmulatorState};
use aio_remote::{fail, Server};
use async_trait::async_trait;
use eframe::egui::{self, RichText};
use parking_lot::Mutex;

use crate::gui::icons::Icon;
use crate::gui::step::{InstallStep, Intro, StepOutcome, StepUi};
use crate::gui::theme::Palette;
use crate::gui::widgets::ResultKind;
use crate::i18n::{n, t, tf};

const DEFAULT_TIMEZONE: &str = "Europe/Amsterdam";

/// Zones offered when the server lists none (the C# falls back to this computer's IANA zones).
const FALLBACK_ZONES: &[&str] = &[
    "Africa/Cairo", "Africa/Johannesburg", "Africa/Lagos", "America/Argentina/Buenos_Aires", "America/Bogota",
    "America/Chicago", "America/Denver", "America/Halifax", "America/Los_Angeles", "America/Mexico_City",
    "America/New_York", "America/Phoenix", "America/Santiago", "America/Sao_Paulo", "America/Toronto",
    "America/Vancouver", "Asia/Bangkok", "Asia/Dubai", "Asia/Hong_Kong", "Asia/Jakarta", "Asia/Jerusalem",
    "Asia/Karachi", "Asia/Kolkata", "Asia/Manila", "Asia/Seoul", "Asia/Shanghai", "Asia/Singapore", "Asia/Taipei",
    "Asia/Tokyo", "Atlantic/Reykjavik", "Australia/Adelaide", "Australia/Brisbane", "Australia/Perth",
    "Australia/Sydney", "Europe/Amsterdam", "Europe/Athens", "Europe/Berlin", "Europe/Brussels", "Europe/Bucharest",
    "Europe/Budapest", "Europe/Copenhagen", "Europe/Dublin", "Europe/Helsinki", "Europe/Istanbul", "Europe/Kyiv",
    "Europe/Lisbon", "Europe/London", "Europe/Madrid", "Europe/Moscow", "Europe/Oslo", "Europe/Paris",
    "Europe/Prague", "Europe/Rome", "Europe/Stockholm", "Europe/Vienna", "Europe/Warsaw", "Europe/Zurich",
    "Pacific/Auckland", "Pacific/Honolulu", "UTC",
];

/// The settings on the intro: where the program comes from, the timezone and the websocket whitelist.
#[derive(Default)]
struct Options {
    source: EmulatorSource,
    /// The choice was made by hand (else it follows what is installed).
    source_chosen: bool,
    zones: Vec<String>,
    timezone: Option<String>,
    whitelist: String,
    filter: String,
    popup_open: bool,
}

pub struct EmulatorStep {
    options: Mutex<Options>,
}

pub fn step() -> Arc<dyn InstallStep> {
    Arc::new(EmulatorStep { options: Mutex::new(Options::default()) })
}

/// The server's zones (what Java and MariaDB there accept), sorted; the fallback list when the server lists none.
fn zone_list(server_zones: &[String]) -> Vec<String> {
    let mut zones: Vec<String> =
        if server_zones.is_empty() { FALLBACK_ZONES.iter().map(|z| z.to_string()).collect() } else { server_zones.to_vec() };
    zones.sort();
    zones.dedup();
    zones
}

/// Zones for the typed text: those starting with it first, then those containing it (case-insensitive).
fn matching_zones<'a>(zones: &'a [String], filter: &str) -> Vec<&'a String> {
    let filter = filter.trim().to_lowercase();
    if filter.is_empty() {
        return zones.iter().collect();
    }
    let mut starts: Vec<&String> = zones.iter().filter(|z| z.to_lowercase().starts_with(&filter)).collect();
    starts.extend(zones.iter().filter(|z| {
        let lower = z.to_lowercase();
        !lower.starts_with(&filter) && lower.contains(&filter)
    }));
    starts
}

/// "localhost,127.0.0.1,<host>" without duplicates (ignoring case).
fn default_whitelist(host: &str) -> String {
    let mut hosts: Vec<&str> = Vec::new();
    for h in ["localhost", "127.0.0.1", host] {
        if !hosts.iter().any(|x| x.eq_ignore_ascii_case(h)) {
            hosts.push(h);
        }
    }
    hosts.join(",")
}

/// The whitelist's problem, or None.
fn whitelist_problem(list: &str) -> Option<&'static str> {
    let list = list.trim();
    if list.is_empty() {
        return Some(n("Enter at least one host for the websocket whitelist (e.g. localhost)."));
    }
    if list.split(',').any(|h| h.trim().contains(' ') || h.trim().contains("://")) {
        return Some(n("The whitelist holds host names only (no spaces or http://), separated by commas."));
    }
    None
}

fn clean_whitelist(list: &str) -> String {
    list.split(',').map(str::trim).filter(|h| !h.is_empty()).collect::<Vec<_>>().join(",")
}

/// The whitelist a hotel has already (not "*"), else [`default_whitelist`].
pub fn whitelist_for(state: &EmulatorState, host: &str) -> String {
    match state.configured_whitelist.as_deref() {
        Some(configured) if !configured.is_empty() && configured != "*" => configured.to_string(),
        _ => default_whitelist(host),
    }
}

/// Where the emulator comes from, as Settings → Repository branches says: dev is built on the server, any other
/// branch takes the release.
pub fn chosen_source() -> EmulatorSource {
    let branch = InstallerSettings::load().branch_for(emulator::OCTANE_EMULATOR);
    if branch.eq_ignore_ascii_case(emulator::DEV_BRANCH) {
        EmulatorSource::Dev
    } else {
        EmulatorSource::Release
    }
}

/// Remembers the choice on the Settings page, so the Update emulator tool follows it.
pub fn remember_source(source: EmulatorSource) {
    let mut settings = InstallerSettings::load();
    let branch = match source {
        EmulatorSource::Release => aio_core::settings::DEFAULT_BRANCH,
        EmulatorSource::Dev => emulator::DEV_BRANCH,
    };
    if settings.branch_for(emulator::OCTANE_EMULATOR) != branch {
        settings.set_branch(emulator::OCTANE_EMULATOR, branch);
        let _ = settings.save();
    }
}

/// What [`setup`] does.
pub struct Setup {
    pub source: EmulatorSource,
    /// None keeps the time zone config.ini has (a migration).
    pub timezone: Option<String>,
    pub whitelist: String,
    /// Polaris runs now: stop it and keep its files first.
    pub migrate: bool,
}

/// The steps of [`setup`], for its progress list.
pub fn setup_checks() -> Vec<&'static str> {
    vec![
        n("Check the server"),
        n("Stop Polaris, if it runs this hotel (its files are kept)"),
        n("Create the emulator account and folder"),
        n("Get Octane-Emulator"),
        n("Database account, config.ini and service"),
        n("Start the emulator"),
    ]
}

/// Puts Octane-Emulator on the server and starts it: the emulator step, and the migration from Polaris. `done` marks
/// each of [`setup_checks`] done. Returns what was started.
pub async fn setup(server: &dyn Server, setup: &Setup, log: &(dyn Fn(&str) + Send + Sync), done: &(dyn Fn(&str) + Send + Sync)) -> anyhow::Result<emulator::EmulatorStartResult> {
    let host = server.login().host.clone();
    log("> Checking the server ...");
    // The emulator's database password is saved before anything changes. A hotel set up elsewhere, without saved
    // passwords, keeps the database settings of its config.ini.
    let credentials = match config_dir::load_database_credentials(&host) {
        Some(mut credentials) => {
            if credentials.emulator_password.is_empty() {
                credentials.emulator_password = credentials::new_password();
                config_dir::save_database_credentials(&credentials)?;
                log(&format!(
                    "  Generated a password for the MariaDB account '{}', saved in {}",
                    credentials.emulator_user,
                    config_dir::database_credentials_path(&host).display()
                ));
            }
            Some(credentials)
        }
        None if setup.migrate => {
            log("  No saved MariaDB passwords for this server: config.ini keeps its database settings.");
            None
        }
        None => fail!("There are no saved MariaDB passwords for this server. Run the MariaDB step first."),
    };
    remember_source(setup.source);
    let source = match setup.source {
        EmulatorSource::Release => t("the newest release"),
        EmulatorSource::Dev => t("the dev branch, built on the server"),
    };
    log(&format!("  Octane-Emulator from {source}, whitelist {}", setup.whitelist));
    done(source);

    if setup.migrate {
        emulator::stop_polaris(server, log).await?;
        done(t("stopped"));
    } else {
        done(t("not needed"));
    }
    emulator::create_account(server, log).await?;
    done(&format!("{} (www-data), {}", emulator::account(), emulator::log_directory()));
    let installed = emulator::install(server, setup.source, log).await?;
    done(&version_label(&installed.version, None));
    emulator::configure(server, credentials.as_ref(), setup.timezone.as_deref(), log).await?;
    done(&format!("{}, config.ini, emulator.service", credentials.as_ref().map(|c| format!("{}@localhost", c.emulator_user)).unwrap_or_default()));
    let started = emulator::start(server, &setup.whitelist, log).await?;
    done(&tf("port {port} listening", &[("port", &started.port)]));
    Ok(started)
}

/// The result line of [`setup`].
/// What runs, for the step's messages: "v1.05" for a release, "the dev build of abc1234 (2026-12-30 13:31 · Fix
/// pets)" for a dev build, with the commit's date and title when the source folder has it.
pub fn version_label(source: &str, built: Option<&str>) -> String {
    if let Some(commit) = source.strip_prefix("dev ") {
        return match built.filter(|b| !b.trim().is_empty()) {
            Some(built) => tf("the dev build of {commit} ({built})", &[("commit", commit), ("built", built)]),
            None => tf("the dev build of {commit}", &[("commit", commit)]),
        };
    }
    source.trim_start_matches("release ").to_string()
}

pub fn started_message(started: &emulator::EmulatorStartResult) -> String {
    let boot = if started.systemd {
        t("It starts automatically at boot (emulator.service).")
    } else {
        t("This machine has no systemd: it was started once, not at boot.")
    };
    let errors = if started.errors > 0 {
        tf(" ({errors} ERROR lines: worth a look).", &[("errors", &started.errors.to_string())])
    } else {
        ".".into()
    };
    format!(
        "{}{errors}",
        tf(
            "Octane-Emulator {version} on port {port}. {boot} Log: {logs}/emulator.log",
            &[("version", &version_label(&started.version, None)), ("port", &started.port), ("boot", boot), ("logs", &emulator::log_directory())]
        )
    )
}

impl EmulatorStep {
    // Defaults: what is configured already, else Europe/Amsterdam; the source of what is installed, else the release.
    fn fill_options(&self, state: &EmulatorState, host: &str) {
        let mut o = self.options.lock();
        let wanted = o.timezone.clone().or_else(|| state.configured_timezone.clone()).unwrap_or_else(|| DEFAULT_TIMEZONE.into());
        o.zones = zone_list(&state.timezones);
        o.timezone = o
            .zones
            .iter()
            .find(|z| **z == wanted)
            .or_else(|| o.zones.iter().find(|z| *z == DEFAULT_TIMEZONE))
            .or_else(|| o.zones.first())
            .cloned();
        if !o.source_chosen {
            o.source = chosen_source();
        }
        if o.whitelist.trim().is_empty() {
            o.whitelist = whitelist_for(state, host);
        }
    }
}

fn labelled(ui: &mut egui::Ui, palette: &Palette, label: &str, input: impl FnOnce(&mut egui::Ui), help: Option<&str>) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 5.0;
        ui.label(RichText::new(label).size(12.0).strong().color(palette.muted));
        input(ui);
        if let Some(help) = help {
            ui.label(RichText::new(help).size(11.5).color(palette.subtle));
        }
    });
}

#[async_trait]
impl InstallStep for EmulatorStep {
    fn title(&self) -> String {
        t("Emulator").into()
    }

    fn caption(&self) -> String {
        t("Octane-Emulator").into()
    }

    fn install_label(&self) -> String {
        t("Install and start the emulator").into()
    }

    fn rerun_label(&self) -> String {
        t("Update and restart").into()
    }

    fn intro(&self) -> Intro {
        let account = emulator::account();
        let (repository, logs) = (emulator::repository(), emulator::log_directory());
        Intro {
            icon: Icon::Cog,
            heading: t("Install and run Octane-Emulator").into(),
            description: tf(
                "Octane-Emulator (Rust) in {directory}, run as a service under its own account. The newest release is downloaded; choose the dev branch below to build it on the server instead.",
                &[("directory", &emulator::directory())],
            ),
            bullets: vec![
                if account == ROOT_ACCOUNT {
                    tf(
                        "Runs the emulator as root (Settings → Server layout; a normal account is safer); root owns {repository} and the log folder {logs}.",
                        &[("repository", &repository), ("logs", &logs)],
                    )
                } else {
                    tf(
                        "Creates the account '{account}' (member of www-data); it owns {repository} and the log folder {logs}.",
                        &[("account", &account), ("repository", &repository), ("logs", &logs)],
                    )
                },
                t("Downloads the newest release from github.com/Octane-Emulator/Octane-Emulator and checks its SHA-256, or builds the dev branch with Rust (10 minutes or more).").into(),
                t("Creates a MariaDB account just for the emulator, with a generated password saved in the configuration folder.").into(),
                t("Writes config.ini with the database settings (db.ssl.mode=disable), the start script and emulator.service, starts it at boot, and waits until the hotel is open.").into(),
            ],
            footnote: Some(t("The first start creates all database tables; on a hotel's database it copies the database first, then brings it up to date.").into()),
        }
    }

    fn checks(&self) -> Vec<String> {
        setup_checks().into_iter().map(|c| t(c).to_string()).collect()
    }

    fn options(&self, ui: &mut egui::Ui, palette: &Palette) {
        let mut guard = self.options.lock();
        let o = &mut *guard;
        ui.add_space(8.0);
        labelled(
            ui,
            palette,
            t("Where the emulator comes from"),
            |ui| {
                ui.horizontal(|ui| {
                    if ui.radio(o.source == EmulatorSource::Release, t("The newest release (recommended)")).clicked() {
                        o.source = EmulatorSource::Release;
                        o.source_chosen = true;
                    }
                    if ui.radio(o.source == EmulatorSource::Dev, t("The dev branch, built on the server")).clicked() {
                        o.source = EmulatorSource::Dev;
                        o.source_chosen = true;
                    }
                });
            },
            Some(t("The release is ready to run. The dev branch has the newest changes, and needs Rust and a build on the server.")),
        );
        ui.add_space(12.0);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 16.0;
            labelled(
                ui,
                palette,
                t("Timezone (config.ini db.params)"),
                |ui| {
                    // Typing the first letters, like "Europe/Am", jumps to the zone; Enter takes the first match.
                    let selected = o.timezone.clone().unwrap_or_default();
                    let shown = egui::ComboBox::from_id_salt("emulator_timezone")
                        .width(340.0)
                        .height(340.0)
                        .selected_text(selected.clone())
                        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                        .show_ui(ui, |ui| {
                            let filter = ui.add(
                                egui::TextEdit::singleline(&mut o.filter)
                                    .hint_text(t("Type the first letters to jump, e.g. Europe/Am"))
                                    .desired_width(f32::INFINITY),
                            );
                            if !o.popup_open {
                                o.popup_open = true;
                                filter.request_focus();
                            }
                            let enter = filter.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                            ui.separator();
                            let matches = matching_zones(&o.zones, &o.filter);
                            let mut chosen = if enter { matches.first().map(|z| z.to_string()) } else { None };
                            if matches.is_empty() {
                                ui.label(RichText::new(t("No timezone matches.")).size(12.0).color(palette.subtle));
                            }
                            for (i, zone) in matches.iter().enumerate() {
                                let response = ui.selectable_label(**zone == selected, zone.as_str());
                                if i == 0 && filter.changed() {
                                    response.scroll_to_me(Some(egui::Align::Min));
                                }
                                if response.clicked() {
                                    chosen = Some(zone.to_string());
                                }
                            }
                            if let Some(zone) = chosen {
                                o.timezone = Some(zone);
                                ui.memory_mut(|m| m.close_popup());
                            }
                        });
                    if shown.inner.is_none() && o.popup_open {
                        o.popup_open = false;
                        o.filter.clear();
                    }
                },
                Some(t("Type the first letters to jump, e.g. Europe/Am")),
            );
        });
        ui.add_space(12.0);
        labelled(
            ui,
            palette,
            t("Websocket whitelist (hosts the client may connect from)"),
            |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut o.whitelist)
                        .hint_text("localhost,127.0.0.1,hotel.example.com,*.hotel.example.com")
                        .desired_width(ui.available_width().clamp(420.0, 560.0)),
                );
            },
            Some(t("Comma separated; *.domain.com allows all subdomains. Add your hotel's domain here.")),
        );
    }

    fn validate(&self) -> Option<String> {
        let o = self.options.lock();
        if o.timezone.as_ref().is_none_or(|z| !o.zones.contains(z)) {
            return Some(t("Choose a timezone for the emulator.").into());
        }
        whitelist_problem(&o.whitelist).map(|p| t(p).to_string())
    }

    async fn detect(&self, server: Arc<dyn Server>, ui: StepUi) -> anyhow::Result<bool> {
        let state = emulator::inspect(server.as_ref()).await?;
        self.fill_options(&state, &server.login().host);
        ui.wake();

        if state.needs_migration() {
            ui.detected(
                ResultKind::Warning,
                t("Polaris (Java) runs this hotel"),
                t("This step stops Polaris and puts Octane-Emulator in its place, on the same database. Polaris' files are kept (*.polaris)."),
            );
            return Ok(false);
        }
        if state.is_complete() {
            let version = version_label(state.source.as_deref().unwrap_or(""), state.built.as_deref());
            ui.detected(
                ResultKind::Success,
                t("The emulator is installed and running"),
                &format!(
                    "{} {}",
                    tf(
                        "Octane-Emulator {version} runs as '{account}'{service}.",
                        &[("version", &version), ("account", &emulator::account()), ("service", if state.service_installed { " (emulator.service)" } else { "" })]
                    ),
                    t("You can skip this step, or update and restart it.")
                ),
            );
            return Ok(true);
        }
        let choose = t("Choose where it comes from, the timezone and the whitelist below, then install and start it.");
        let detail = match state.source.as_deref().filter(|_| state.program) {
            Some(source) => format!("{} {choose}", tf("Installed: Octane-Emulator {version}.", &[("version", &version_label(source, state.built.as_deref()))])),
            None => choose.to_string(),
        };
        ui.detected(
            ResultKind::Info,
            if !state.program { t("The emulator is not installed yet") } else { t("The emulator is installed, but not running") },
            &detail,
        );
        Ok(false)
    }

    async fn run(&self, server: Arc<dyn Server>, ui: StepUi) -> anyhow::Result<StepOutcome> {
        let log = ui.logger();
        let server = server.as_ref();
        let (source, timezone, whitelist) = {
            let o = self.options.lock();
            (o.source, o.timezone.clone().unwrap_or_default(), clean_whitelist(&o.whitelist))
        };
        let state = emulator::inspect(server).await?;
        let setup_choices = Setup { source, timezone: Some(timezone), whitelist, migrate: state.needs_migration() };
        let done = |text: &str| ui.done(text);
        let started = setup(server, &setup_choices, &log, &done).await?;
        Ok(ui.succeeded(t("The emulator is running"), &started_message(&started)))
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dev_build_names_its_commit() {
        assert_eq!(version_label("release v1.05", None), "v1.05");
        assert_eq!(version_label("dev abc1234", None), "the dev build of abc1234");
        assert_eq!(version_label("dev abc1234", Some("2026-12-30 13:31 · Fix pets")), "the dev build of abc1234 (2026-12-30 13:31 · Fix pets)");
    }

    #[test]
    fn whitelist() {
        assert_eq!(default_whitelist("LOCALHOST"), "localhost,127.0.0.1");
        assert_eq!(default_whitelist("hotel.example.com"), "localhost,127.0.0.1,hotel.example.com");
        assert!(whitelist_problem(" ").is_some());
        assert!(whitelist_problem("localhost, http://x").is_some());
        assert!(whitelist_problem("local host").is_some());
        assert!(whitelist_problem("localhost, *.example.com").is_none());
        assert_eq!(clean_whitelist(" a , ,b,"), "a,b");
    }

    #[test]
    fn zones_jump() {
        let zones = zone_list(&[]);
        assert!(zones.windows(2).all(|w| w[0] < w[1]));
        assert_eq!(matching_zones(&zones, "europe/am")[0], "Europe/Amsterdam");
        assert_eq!(matching_zones(&zones, "york")[0], "America/New_York");
    }
}
