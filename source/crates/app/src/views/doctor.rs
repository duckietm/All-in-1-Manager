//! Health check (Tools → Health check): one button reads the server (aio_remote::doctor, read only) and shows every
//! part of the hotel as a green, yellow or red line, the problems first, with a Fix button that runs the matching tool.

use std::sync::Arc;

use aio_remote::doctor::{self, Facts, RconState, Service};
use aio_remote::schema_contract::{self, Found, NAMED_IN_A_LINE};
use eframe::egui::{self, RichText};
use parking_lot::Mutex;

use super::dashboard::chip;
use crate::gui::theme::Palette;
use crate::gui::{step, widgets, Shared, View};
use crate::i18n::{t, tf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Status {
    Problem,
    Warning,
    Ok,
}

/// What a Fix button runs: a tool of the Tools page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fix {
    RestartEmulator,
    RestartMariaDb,
    RestartNginx,
    RestartTraefik,
    UpdateSystem,
    BackupDatabase,
    EnableFirewall,
    CleanupEmulator,
    CameraUpload,
    CameraServer,
    RconSecret,
}

impl Fix {
    fn label(self) -> &'static str {
        match self {
            Fix::RestartEmulator => t("Restart emulator"),
            Fix::RestartMariaDb => t("Restart MariaDB"),
            Fix::RestartNginx => t("Restart NGINX"),
            Fix::RestartTraefik => t("Restart Traefik"),
            Fix::UpdateSystem => t("Update system"),
            Fix::BackupDatabase => t("Create full database backup"),
            Fix::EnableFirewall => t("Enable firewall"),
            Fix::CleanupEmulator => t("Clean up emulator folder"),
            Fix::CameraUpload => t("Camera: browser draws"),
            Fix::CameraServer => t("Camera: server draws"),
            Fix::RconSecret => t("Set RCON secret"),
        }
    }
}

/// "1.2 MB" for a size in KB.
pub fn size_text(kb: u64) -> String {
    if kb >= 1024 * 1024 {
        format!("{:.1} GB", kb as f64 / (1024.0 * 1024.0))
    } else if kb >= 1024 {
        format!("{:.1} MB", kb as f64 / 1024.0)
    } else {
        format!("{kb} KB")
    }
}

// A redirect (to the https address, or a CMS' login page) is an answer too.
fn answers(code: u16) -> bool {
    (200..400).contains(&code)
}

/// The hotel site where Traefik sends it: NGINX on 127.0.0.1:85, or with a CMS on its own port that port for the site
/// and 85 for Octane on /client/ (85 answers 404 on `/` then, by design).
fn hotel_site(lines: &mut Vec<Line>, facts: &Facts) {
    let Some(status) = facts.hotel_status else { return };
    let code = status.to_string();
    let Some(port) = facts.cms_port else {
        lines.push(match status {
            0 => line(Status::Problem, t("Hotel site"), t("Does not answer on 127.0.0.1:85.").into(), Some(Fix::RestartNginx)),
            _ if answers(status) => line(Status::Ok, t("Hotel site"), tf("Answers on 127.0.0.1:85 (HTTP {code}).", &[("code", &code)]), None),
            _ => line(Status::Problem, t("Hotel site"), tf("Answers HTTP {code} instead of 200.", &[("code", &code)]), Some(Fix::RestartNginx)),
        });
        return;
    };
    let cms = facts.cms_name.clone().unwrap_or_else(|| "CMS".into());
    let port = port.to_string();
    let values = [("cms", cms.as_str()), ("port", port.as_str()), ("code", code.as_str())];
    lines.push(match status {
        0 => line(Status::Problem, t("Hotel site"), tf("{cms} does not answer on 127.0.0.1:{port}, where Traefik sends the site.", &values), Some(Fix::RestartNginx)),
        _ if answers(status) => line(Status::Ok, t("Hotel site"), tf("{cms} answers on 127.0.0.1:{port} (HTTP {code}), where Traefik sends the site.", &values), None),
        _ => line(Status::Problem, t("Hotel site"), tf("{cms} on 127.0.0.1:{port} answers HTTP {code} instead of 200.", &values), None),
    });
    if let Some(client) = facts.client_status {
        let code = client.to_string();
        lines.push(match client {
            0 => line(Status::Problem, t("Octane UI client"), t("Does not answer on 127.0.0.1:85/client/.").into(), Some(Fix::RestartNginx)),
            _ if answers(client) => line(Status::Ok, t("Octane UI client"), tf("Answers on 127.0.0.1:85/client/ (HTTP {code}).", &[("code", &code)]), None),
            _ => line(Status::Problem, t("Octane UI client"), tf("127.0.0.1:85/client/ answers HTTP {code} instead of 200.", &[("code", &code)]), Some(Fix::RestartNginx)),
        });
    }
}

/// ufw is on: are 80/443 open the way web access says (only Cloudflare's ranges behind Cloudflare, otherwise everyone),
/// and is the emulator's 2096 closed to everyone but the websocket proxy?
fn firewall_line(facts: &Facts) -> Line {
    let rerun = t("Run the Web access or Harden step again: they set the rules for 80 and 443 to the Cloudflare choice (the websocket proxy's rules stay).");
    if facts.cloudflare && facts.web_open_to_all {
        line(Status::Problem, t("Firewall"), format!("{} {rerun}", t("Behind Cloudflare, but ports 80 and 443 are open to everyone: visitors can go around Cloudflare.")), None)
    } else if facts.cloudflare && facts.cloudflare_web_rules == 0 {
        line(Status::Warning, t("Firewall"), format!("{} {rerun}", t("Behind Cloudflare, but no rule lets Cloudflare's ranges reach ports 80 and 443.")), None)
    } else if !facts.cloudflare && facts.cloudflare_web_rules > 0 && !facts.web_open_to_all {
        line(Status::Problem, t("Firewall"), format!("{} {rerun}", t("Ports 80 and 443 are only open to Cloudflare, but the hotel is not behind Cloudflare.")), None)
    } else if facts.polaris_open_to_all {
        line(
            Status::Warning,
            t("Firewall"),
            t("Port 2096 (the emulator) is open to everyone; only the websocket proxy needs it. Run the Harden step again.").into(),
            None,
        )
    } else if facts.cloudflare {
        line(Status::Ok, t("Firewall"), t("ufw is on; ports 80 and 443 only for Cloudflare.").into(), None)
    } else {
        line(Status::Ok, t("Firewall"), t("ufw is on.").into(), None)
    }
}

/// The hotel's database against the schema the emulator publishes in its jar. None when there is nothing to
/// compare: an emulator that was never built, one older than the contract, or a database that could not be read.
/// What is missing means a migration never ran, so the fix is the restart that runs it.
pub fn schema_line(found: &Found) -> Option<Line> {
    let contract = found.contract.as_ref()?;
    if !found.compared() {
        return None;
    }
    let tables = contract.tables.len().to_string();
    let columns = contract.column_count().to_string();
    let gaps = found.gaps();
    if gaps.is_empty() {
        return Some(line(
            Status::Ok,
            t("Database schema"),
            tf("Every table and column this emulator reads is there ({tables} tables, {columns} columns).", &[("tables", &tables), ("columns", &columns)]),
            None,
        ));
    }
    let mut names: Vec<String> = Vec::new();
    for gap in gaps.iter().take(NAMED_IN_A_LINE) {
        if gap.table_missing {
            names.push(tf("{table} (the whole table)", &[("table", &gap.table)]));
        } else {
            names.extend(gap.missing_columns.iter().map(|c| format!("{}.{c}", gap.table)));
        }
    }
    if gaps.len() > NAMED_IN_A_LINE {
        names.push(tf("and {count} more", &[("count", &(gaps.len() - NAMED_IN_A_LINE).to_string())]));
    }
    let missing_tables = gaps.iter().filter(|g| g.table_missing).count();
    let missing_columns: usize = gaps.iter().map(|g| g.missing_columns.len()).sum();
    Some(line(
        Status::Problem,
        t("Database schema"),
        tf(
            "The database is missing {tables} table(s) and {columns} column(s) this emulator reads: {names}. A migration never ran: the emulator runs the ones it needs when it starts, so restarting it usually settles this. If it comes back, a migration failed and the emulator's log says which.",
            &[("tables", &missing_tables.to_string()), ("columns", &missing_columns.to_string()), ("names", &names.join(", "))],
        ),
        Some(Fix::RestartEmulator),
    ))
}

/// Tables the hotel database still has that this emulator's own migrations made and it no longer reads. None when
/// there are none, and none when the migrations could not be read at all: this never guesses from the contract
/// alone, because the hotel database holds the CMS' tables too and those are nobody's leftovers.
pub fn retired_line(found: &Found) -> Option<Line> {
    if !found.compared() {
        return None;
    }
    let retired = found.retired();
    if retired.is_empty() {
        return None;
    }
    let mut names: Vec<String> = retired.iter().take(NAMED_IN_A_LINE).cloned().collect();
    if retired.len() > NAMED_IN_A_LINE {
        names.push(tf("and {count} more", &[("count", &(retired.len() - NAMED_IN_A_LINE).to_string())]));
    }
    Some(line(
        Status::Warning,
        t("Tables the emulator no longer reads"),
        tf(
            "{count} table(s) this emulator's own migrations made are still in the database and it reads none of them: {names}. A restart removes the ones whose removal is still waiting; one left behind by a migration that stopped halfway stays until someone looks. The CMS' own tables are not in this list.",
            &[("count", &retired.len().to_string()), ("names", &names.join(", "))],
        ),
        Some(Fix::RestartEmulator),
    ))
}

/// One line of the result.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub status: Status,
    pub title: String,
    pub detail: String,
    pub fix: Option<Fix>,
}

/// Who draws photos: the client and the emulator must agree (each refuses what the other mode sends), and the
/// emulator needs bundles to draw with. Its Fix sets both to what the client does now.
fn camera_line(facts: &Facts) -> Option<Line> {
    use aio_remote::camera::{CameraMode, Verdict};
    let title = t("Camera");
    let fix = |mode: CameraMode| Some(if mode == CameraMode::Upload { Fix::CameraUpload } else { Fix::CameraServer });
    Some(match facts.camera.verdict() {
        Verdict::Unknown => return None,
        Verdict::EmulatorOnly(mode) => line(Status::Ok, title, tf("The emulator's camera.render.mode is {mode}; Octane UI is not built yet.", &[("mode", &mode)]), None),
        Verdict::Draws(mode) => line(Status::Ok, title, camera_text(mode).into(), None),
        Verdict::Differ { client, emulator } => line(
            Status::Problem,
            title,
            tf(
                "Octane UI's camera.render.mode is {client} but the emulator's is {emulator}: the emulator refuses every photo. The Fix sets both to {client}.",
                &[("client", client.value()), ("emulator", &emulator)],
            ),
            fix(client),
        ),
        Verdict::NoAssets => line(
            Status::Problem,
            title,
            t("The client sends the room for the server to draw, but the emulator has no camera.render.assets.* to draw with: photos fail. Camera: server draws points them at the gamedata.").into(),
            Some(Fix::CameraServer),
        ),
    })
}

/// What a camera mode means, in one sentence.
pub fn camera_text(mode: aio_remote::camera::CameraMode) -> &'static str {
    match mode {
        aio_remote::camera::CameraMode::Upload => t("The browser draws photos and uploads them (camera.render.mode upload)."),
        aio_remote::camera::CameraMode::Server => t("The server draws photos from the room (camera.render.mode server)."),
    }
}

fn line(status: Status, title: &str, detail: String, fix: Option<Fix>) -> Line {
    Line { status, title: title.to_string(), detail, fix }
}

fn size(bytes: u64) -> String {
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let gb = bytes as f64 / GB;
    if gb >= 10.0 {
        format!("{gb:.0} GB")
    } else if gb >= 1.0 {
        format!("{gb:.1} GB")
    } else {
        format!("{:.0} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

fn service(lines: &mut Vec<Line>, name: &str, state: Service, fix: Option<Fix>) {
    match state {
        Service::Missing => {}
        Service::Running => lines.push(line(Status::Ok, name, t("Running.").into(), None)),
        Service::Stopped => lines.push(line(Status::Problem, name, t("Not running.").into(), fix)),
    }
}

/// The lines for what the check found: problems first, then warnings, then what is fine.
pub fn classify(facts: &Facts) -> Vec<Line> {
    let mut lines = Vec::new();
    match (facts.emulator, facts.emulator_port) {
        (Service::Running, false) => lines.push(line(
            Status::Warning,
            t("Emulator"),
            tf("Running, but port {port} does not answer: it may still be loading, or it is stuck.", &[("port", &facts.emulator_port_number.to_string())]),
            Some(Fix::RestartEmulator),
        )),
        (Service::Running, true) => {
            lines.push(line(Status::Ok, t("Emulator"), tf("Running; port {port} answers.", &[("port", &facts.emulator_port_number.to_string())]), None))
        }
        (state, _) => service(&mut lines, t("Emulator"), state, Some(Fix::RestartEmulator)),
    }
    service(&mut lines, "MariaDB", facts.mariadb, Some(Fix::RestartMariaDb));
    service(&mut lines, "NGINX", facts.nginx, Some(Fix::RestartNginx));
    service(&mut lines, "PHP-FPM 8.5", facts.php_fpm, Some(Fix::RestartNginx));
    hotel_site(&mut lines, facts);
    if facts.docker == Service::Stopped {
        lines.push(line(Status::Problem, "Docker", t("Not running: Traefik and the addons in Docker are down. On the server: systemctl start docker").into(), None));
    }
    match facts.traefik_running {
        Some(true) => lines.push(line(Status::Ok, "Traefik", t("Running.").into(), None)),
        Some(false) => lines.push(line(Status::Problem, "Traefik", t("Stopped: the hotel cannot be reached from the internet.").into(), Some(Fix::RestartTraefik))),
        None => {}
    }
    if facts.fail2ban == Service::Stopped {
        lines.push(line(Status::Warning, "Fail2Ban", t("Installed, but not running: SSH has no brute-force protection.").into(), None));
    }
    if facts.crowdsec_running == Some(false) {
        lines.push(line(Status::Warning, "CrowdSec", t("Stopped: attackers are not blocked in Traefik.").into(), None));
    }

    if let Some(used) = facts.disk_used_percent {
        let free = facts.disk_free_bytes.map(size).unwrap_or_default();
        let detail = tf("{used}% used, {free} free.", &[("used", &used.to_string()), ("free", &free)]);
        let status = if used >= 90 { Status::Problem } else if used >= 80 { Status::Warning } else { Status::Ok };
        lines.push(line(status, t("Disk"), detail, None));
    }
    if let (Some(total), Some(available)) = (facts.memory_total_bytes, facts.memory_available_bytes) {
        let percent = (available * 100).checked_div(total).unwrap_or(100);
        let detail = tf("{available} of {total} free.", &[("available", &size(available)), ("total", &size(total))]);
        lines.push(line(if percent < 10 { Status::Warning } else { Status::Ok }, t("Memory"), detail, None));
    }
    if let (Some(load), Some(cores)) = (facts.load, facts.cores) {
        let detail = tf("Load {load} on {cores} cores.", &[("load", &format!("{load:.2}")), ("cores", &cores.to_string())]);
        lines.push(line(if load > cores as f64 * 1.5 { Status::Warning } else { Status::Ok }, "CPU", detail, None));
    }
    if let Some(address) = &facts.https_address {
        match facts.certificate_days {
            Some(days) if days < 7 => lines.push(line(
                Status::Problem,
                t("Certificate"),
                tf("{address}: expires in {days} days. Let's Encrypt renews it from 30 days before: is port 80 reachable?", &[("address", address), ("days", &days.to_string())]),
                Some(Fix::RestartTraefik),
            )),
            Some(days) if days < 21 => lines.push(line(
                Status::Warning,
                t("Certificate"),
                tf("{address}: expires in {days} days and should have been renewed by now.", &[("address", address), ("days", &days.to_string())]),
                Some(Fix::RestartTraefik),
            )),
            Some(days) => lines.push(line(Status::Ok, t("Certificate"), tf("{address}: valid for {days} more days.", &[("address", address), ("days", &days.to_string())]), None)),
            None => lines.push(line(Status::Warning, t("Certificate"), tf("{address}: the certificate could not be read on port 443.", &[("address", address)]), None)),
        }
    }
    if facts.mariadb != Service::Missing {
        // Where the backups are, and which one is the newest: the folder is the server profile's backup folder.
        let folder = facts.backup_folder.as_deref().unwrap_or("?");
        let newest = |text: String| match &facts.backup_file {
            Some(file) => format!("{text} {}", tf("Newest: {folder}/{file}", &[("folder", folder), ("file", file)])),
            None => text,
        };
        match facts.backup_age_days {
            None => lines.push(line(
                Status::Warning,
                t("Database backup"),
                tf("No backup of the hotel database yet in {folder}.", &[("folder", folder)]),
                Some(Fix::BackupDatabase),
            )),
            Some(days) if days > 7 => lines.push(line(
                Status::Warning,
                t("Database backup"),
                newest(tf("The newest backup is {days} days old.", &[("days", &days.to_string())])),
                Some(Fix::BackupDatabase),
            )),
            Some(0) => lines.push(line(Status::Ok, t("Database backup"), newest(t("The newest backup is from today.").into()), None)),
            Some(days) => lines.push(line(Status::Ok, t("Database backup"), newest(tf("The newest backup is {days} days old.", &[("days", &days.to_string())])), None)),
        }
    }
    match facts.octane_old_names {
        // The client reads the name that replaced the older one, so an older name beside it is simply not read; the
        // Octane configuration step moves the hotel's value onto the new name and takes the older one out.
        Some(count) if count > 0 => lines.push(line(
            Status::Warning,
            t("Client settings"),
            tf(
                "{count} setting(s) are under a name a newer Octane UI replaced. Update Octane UI (or the Octane UI step) moves them, and takes out an older name set next to its new name when both say the same. Where the two differ its log names them: keep the one you mean in the client's config/ and delete the other.",
                &[("count", &count.to_string())],
            ),
            None,
        )),
        Some(_) => lines.push(line(Status::Ok, t("Client settings"), t("Every setting is under the name this Octane UI reads.").into(), None)),
        None => {}
    }
    match facts.emulator_leftovers {
        Some((count, kb)) if count > 0 => lines.push(line(
            Status::Warning,
            t("Emulator folder"),
            tf(
                "{count} item(s) ({size}) that Octane-Emulator does not use, such as Polaris' files after the migration. Clean up emulator folder lists them, packs them into an archive in /root and removes them.",
                &[("count", &count.to_string()), ("size", &size_text(kb))],
            ),
            Some(Fix::CleanupEmulator),
        )),
        Some(_) => lines.push(line(Status::Ok, t("Emulator folder"), t("Holds only what Octane-Emulator uses.").into(), None)),
        None => {}
    }
    match facts.rcon {
        Some(RconState::Missing) => lines.push(line(
            Status::Warning,
            t("RCON"),
            t("config.ini has no rcon.secret: any program that reaches the emulator's RCON port may have the hotel do anything (a hotel migrated from Polaris keeps its old config.ini). Set RCON secret adds one and gives Octane CMS the same.").into(),
            Some(Fix::RconSecret),
        )),
        Some(RconState::Set) => lines.push(line(Status::Ok, t("RCON"), t("RCON asks for its secret (rcon.secret).").into(), None)),
        Some(RconState::AtomCms) => lines.push(line(
            Status::Ok,
            t("RCON"),
            t("No rcon.secret, because Atom CMS sends none; RCON only answers the addresses in rcon.allowed.").into(),
            None,
        )),
        None => {}
    }
    if let Some(camera) = camera_line(facts) {
        lines.push(camera);
    }
    match (facts.security_updates, facts.updates) {
        (Some(security), _) if security > 0 => lines.push(line(
            Status::Warning,
            t("Updates"),
            tf("{security} security updates waiting.", &[("security", &security.to_string())]),
            Some(Fix::UpdateSystem),
        )),
        (_, Some(count)) if count > 0 => {
            lines.push(line(Status::Ok, t("Updates"), tf("{count} updates waiting, none for security.", &[("count", &count.to_string())]), Some(Fix::UpdateSystem)))
        }
        (_, Some(_)) => lines.push(line(Status::Ok, t("Updates"), t("The system is up to date.").into(), None)),
        _ => {}
    }
    if facts.reboot_required {
        lines.push(line(Status::Warning, t("Reboot"), t("The server needs a reboot for its updates (a new kernel). In the SSH terminal: sudo reboot").into(), None));
    }
    match (facts.ufw_installed, facts.ufw_active) {
        (true, true) => lines.push(firewall_line(facts)),
        (true, false) => lines.push(line(Status::Warning, t("Firewall"), t("ufw is off: every port is reachable.").into(), Some(Fix::EnableFirewall))),
        (false, _) => lines.push(line(Status::Warning, t("Firewall"), t("ufw is not installed: the Harden step sets it up.").into(), None)),
    }
    match facts.clock_synchronized {
        Some(true) => lines.push(line(Status::Ok, t("Clock"), t("Synchronised (NTP).").into(), None)),
        Some(false) => lines.push(line(Status::Warning, t("Clock"), t("Not synchronised: certificates and apt need the right time.").into(), None)),
        None => {}
    }
    if let Some(cpu) = &facts.processor {
        let host = t("On a VPS: ask the host to set the CPU type to \"host\" (or x86-64-v2 or newer).");
        let missing = cpu.missing.join(", ");
        if cpu.is_fine() {
            lines.push(line(Status::Ok, t("Processor"), t("x86-64-v2 or newer.").into(), None));
        } else if cpu.blocks_node_build() {
            let detail = tf(
                "Not x86-64-v2 (missing: {features}): building Octane CMS stops with \"Wasm SIMD unsupported\", because Node.js needs SSSE3 and SSE4.1 for WebAssembly SIMD.",
                &[("features", &missing)],
            );
            lines.push(line(Status::Problem, t("Processor"), format!("{detail} {host}"), None));
        } else {
            let detail = tf("Not x86-64-v2 (missing: {features}): the hotel runs, but more and more prebuilt tools require it.", &[("features", &missing)]);
            lines.push(line(Status::Warning, t("Processor"), format!("{detail} {host}"), None));
        }
    }
    lines.sort_by_key(|l| l.status);
    lines
}

#[derive(Default)]
struct State {
    checking: bool,
    result: Option<Result<Vec<Line>, String>>,
    at: Option<chrono::DateTime<chrono::Local>>,
    /// The login the result belongs to.
    session: Option<usize>,
}

pub struct DoctorView {
    state: Arc<Mutex<State>>,
    fix: Option<Fix>,
}

fn session_id(shared: &Shared) -> Option<usize> {
    shared.session().map(|s| Arc::as_ptr(&s) as *const () as usize)
}

impl DoctorView {
    pub fn new(_shared: &Shared) -> Self {
        Self { state: Arc::new(Mutex::new(State::default())), fix: None }
    }

    /// The Fix that was clicked, once (the Tools page runs it).
    pub fn take_fix(&mut self) -> Option<Fix> {
        self.fix.take()
    }

    pub fn check(&self, shared: &Shared) {
        let Some(server) = shared.session() else { return };
        {
            let mut state = self.state.lock();
            if state.checking {
                return;
            }
            state.checking = true;
            state.session = session_id(shared);
        }
        let state = self.state.clone();
        shared.spawn(async move {
            let result = match doctor::check(server.as_ref()).await {
                Ok(facts) => {
                    let mut lines = classify(&facts);
                    // A read of its own: an emulator with no contract in its jar, or a database that cannot be read,
                    // leaves the rest of the check exactly as it was.
                    if let Ok(found) = schema_contract::check(server.as_ref()).await {
                        lines.extend(schema_line(&found));
                        lines.extend(retired_line(&found));
                        lines.sort_by_key(|l| l.status);
                    }
                    Ok(lines)
                }
                Err(e) => Err(step::error_message(&e)),
            };
            let mut state = state.lock();
            state.result = Some(result);
            state.at = Some(chrono::Local::now());
            state.checking = false;
        });
    }
}

impl View for DoctorView {
    fn session_changed(&mut self, _shared: &Shared) {
        *self.state.lock() = State::default();
    }

    fn show(&mut self, ui: &mut egui::Ui, palette: &Palette, shared: &Shared) {
        // The first look at the page (or a new login) checks at once.
        let (checking, result, at, stale) = {
            let state = self.state.lock();
            (state.checking, state.result.clone(), state.at, state.session != session_id(shared))
        };
        if stale && !checking {
            self.check(shared);
        }
        widgets::card(ui, palette, egui::Margin::symmetric(24, 20), |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(widgets::title_text(t("Health check"), 17.0));
                    let when = at.map(|a| tf("Checked at {time}. Nothing on the server is changed by the check.", &[("time", &a.format("%H:%M:%S").to_string())]));
                    widgets::muted(ui, palette, &when.unwrap_or_else(|| t("Reads the services, disk, memory, certificate, backups, updates, firewall, clock and the database schema.").into()), 12.5);
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if widgets::button(ui, !checking, widgets::Look::Primary, t("Check again")).clicked() {
                        self.check(shared);
                    }
                    if checking {
                        ui.spinner();
                    }
                });
            });
            ui.add_space(10.0);
            match &result {
                None => {
                    ui.label(RichText::new(t("Checking the server ...")).color(palette.muted));
                }
                Some(Err(error)) => widgets::result_banner(ui, palette, widgets::ResultKind::Error, t("The health check failed"), error),
                Some(Ok(lines)) => {
                    let problems = lines.iter().filter(|l| l.status == Status::Problem).count();
                    let warnings = lines.iter().filter(|l| l.status == Status::Warning).count();
                    let (kind, heading) = match (problems, warnings) {
                        (0, 0) => (widgets::ResultKind::Success, t("Everything looks fine").to_string()),
                        (0, 1) => (widgets::ResultKind::Warning, t("1 thing to look at").to_string()),
                        (0, w) => (widgets::ResultKind::Warning, tf("{count} things to look at", &[("count", &w.to_string())])),
                        (1, 0) => (widgets::ResultKind::Error, t("1 problem").to_string()),
                        (p, 0) => (widgets::ResultKind::Error, tf("{count} problems", &[("count", &p.to_string())])),
                        (1, w) => (widgets::ResultKind::Error, tf("1 problem, {warnings} to look at", &[("warnings", &w.to_string())])),
                        (p, w) => (widgets::ResultKind::Error, tf("{problems} problems, {warnings} to look at", &[("problems", &p.to_string()), ("warnings", &w.to_string())])),
                    };
                    widgets::result_banner(ui, palette, kind, &heading, t("A Fix button runs the matching tool, with its question and log on the Tools page."));
                    ui.add_space(8.0);
                    for item in lines {
                        ui.horizontal(|ui| {
                            let (text, back, fore) = match item.status {
                                Status::Ok => (t("OK"), palette.success_back, palette.success_text),
                                Status::Warning => (t("LOOK AT IT"), palette.warning_back, palette.warning_text),
                                Status::Problem => (t("PROBLEM"), palette.error_back, palette.error_text),
                            };
                            // Fixed columns, so the chips, titles and details line up whatever the chip says.
                            ui.allocate_ui_with_layout(egui::vec2(124.0, 22.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                ui.set_min_width(124.0);
                                chip(ui, text, back, fore);
                            });
                            ui.allocate_ui_with_layout(egui::vec2(170.0, 22.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                ui.set_width(170.0);
                                ui.add(egui::Label::new(RichText::new(&item.title).size(13.0).strong()).wrap());
                            });
                            // The Fix button keeps its own room on the right, so a long detail wraps before it.
                            let fix = item.fix.filter(|_| item.status != Status::Ok).map(|fix| (fix, tf("Fix: {tool}", &[("tool", fix.label())])));
                            let button_width = fix.as_ref().map_or(0.0, |(_, text)| {
                                let font = egui::TextStyle::Button.resolve(ui.style());
                                let text = ui.fonts(|f| f.layout_no_wrap(text.clone(), font, egui::Color32::WHITE).size().x);
                                text + 2.0 * ui.spacing().button_padding.x + 16.0
                            });
                            let detail_width = (ui.available_width() - button_width).max(120.0);
                            ui.allocate_ui_with_layout(egui::vec2(detail_width, 22.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                ui.set_width(detail_width);
                                ui.add(egui::Label::new(RichText::new(&item.detail).size(12.5).color(palette.muted)).wrap());
                            });
                            if let Some((fix, text)) = fix {
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if ui.add(widgets::secondary_button(&text)).clicked() {
                                        self.fix = Some(fix);
                                    }
                                });
                            }
                        });
                        ui.add_space(4.0);
                    }
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(output: &str) -> Facts {
        doctor::parse(output)
    }

    #[test]
    fn the_camera_line() {
        let check = |output: &str| camera_line(&facts(output)).map(|l| (l.status, l.fix));
        assert_eq!(check(""), None);
        assert_eq!(check("camera_client=upload\ncamera_emulator=upload\n"), Some((Status::Ok, None)));
        assert_eq!(check("camera_client=server\ncamera_emulator=server\ncamera_assets=3\n"), Some((Status::Ok, None)));
        assert_eq!(check("camera_client=server\ncamera_emulator=auto\ncamera_assets=0\n"), Some((Status::Problem, Some(Fix::CameraServer))));
        assert_eq!(check("camera_client=upload\ncamera_emulator=auto\n"), Some((Status::Ok, None)));
        // Each side refuses what the other sends: the Fix follows the client.
        assert_eq!(check("camera_client=upload\ncamera_emulator=server\ncamera_assets=3\n"), Some((Status::Problem, Some(Fix::CameraUpload))));
        assert_eq!(check("camera_client=server\ncamera_emulator=upload\n"), Some((Status::Problem, Some(Fix::CameraServer))));
        // Polaris: the client's side only.
        assert_eq!(check("camera_client=upload\n"), Some((Status::Ok, None)));
        assert_eq!(check("camera_emulator=server\ncamera_assets=1\n"), Some((Status::Ok, None)));
    }

    #[test]
    fn the_backup_line_names_the_folder_and_the_newest_file() {
        let backup = |output: &str| classify(&facts(output)).into_iter().find(|l| l.title == "Database backup").unwrap().detail;
        let old = backup("mariadb=active\nbackup_folder=/var/backups/all-in-1\nbackup_age=10\nbackup_file=hotel-20261223-031500.sql.gz\n");
        assert!(old.contains("10 days old") && old.contains("/var/backups/all-in-1/hotel-20261223-031500.sql.gz"), "{old}");
        let none = backup("mariadb=active\nbackup_folder=/var/backups/all-in-1\n");
        assert!(none.contains("in /var/backups/all-in-1"), "{none}");
    }

    #[test]
    fn problems_come_first_with_their_fix() {
        let lines = classify(&facts(
            "emulator=failed\nmariadb=active\nnginx=active\nhotel=502\ndisk_used=93\ndisk_free=1073741824\nufw_installed=yes\nufw=yes\nupdates=0\nsecurity=0\n",
        ));
        assert_eq!(lines[0].status, Status::Problem);
        let emulator = lines.iter().find(|l| l.title == "Emulator").unwrap();
        assert_eq!((emulator.status, emulator.fix), (Status::Problem, Some(Fix::RestartEmulator)));
        let site = lines.iter().find(|l| l.title == "Hotel site").unwrap();
        assert_eq!(site.fix, Some(Fix::RestartNginx));
        assert!(site.detail.contains("502"));
        assert_eq!(lines.iter().find(|l| l.title == "Disk").unwrap().status, Status::Problem);
        // MariaDB runs and has no backup yet.
        assert_eq!(lines.iter().find(|l| l.title == "Database backup").unwrap().fix, Some(Fix::BackupDatabase));
        assert!(lines.windows(2).all(|w| w[0].status <= w[1].status));
    }

    #[test]
    fn a_cms_on_its_own_port_is_checked_there() {
        // The site on 85 answers 404 on / with a CMS on its own port: that is not a problem.
        let lines = classify(&facts("nginx=active\ncms_port=88\ncms_name=Octane CMS\nhotel=200\nclient=200\n"));
        let site = lines.iter().find(|l| l.title == "Hotel site").unwrap();
        assert_eq!(site.status, Status::Ok);
        assert!(site.detail.contains("Octane CMS") && site.detail.contains("127.0.0.1:88"), "{}", site.detail);
        assert_eq!(lines.iter().find(|l| l.title == "Octane UI client").unwrap().status, Status::Ok);
        let lines = classify(&facts("nginx=active\ncms_port=88\ncms_name=AtomCMS\nhotel=302\nclient=404\n"));
        assert_eq!(lines.iter().find(|l| l.title == "Hotel site").unwrap().status, Status::Ok);
        let client = lines.iter().find(|l| l.title == "Octane UI client").unwrap();
        assert_eq!((client.status, client.fix), (Status::Problem, Some(Fix::RestartNginx)));
        let lines = classify(&facts("nginx=active\ncms_port=88\nhotel=0\nclient=200\n"));
        assert!(lines.iter().find(|l| l.title == "Hotel site").unwrap().detail.contains("CMS does not answer on 127.0.0.1:88"));
    }

    #[test]
    fn the_firewall_follows_the_cloudflare_choice() {
        let firewall = |output: &str| classify(&facts(output)).into_iter().find(|l| l.title == "Firewall").unwrap();
        let open = firewall("ufw_installed=yes\nufw=yes\ncloudflare=yes\nwebopen=yes\nwebcf=15\n");
        assert_eq!(open.status, Status::Problem);
        assert!(open.detail.contains("open to everyone"), "{}", open.detail);
        assert_eq!(firewall("ufw_installed=yes\nufw=yes\ncloudflare=yes\nwebcf=0\n").status, Status::Warning);
        assert_eq!(firewall("ufw_installed=yes\nufw=yes\nwebcf=15\n").status, Status::Problem);
        assert_eq!(firewall("ufw_installed=yes\nufw=yes\ncloudflare=yes\nwebcf=15\npolarisopen=yes\n").status, Status::Warning);
        let good = firewall("ufw_installed=yes\nufw=yes\ncloudflare=yes\nwebcf=15\n");
        assert_eq!(good.status, Status::Ok);
        assert!(good.detail.contains("Cloudflare"));
        assert_eq!(firewall("ufw_installed=yes\nufw=yes\nwebopen=yes\n").status, Status::Ok);
    }

    #[test]
    fn a_healthy_server_is_green() {
        let lines = classify(&facts(
            "emulator=active\nemulator_port=yes\nmariadb=active\nnginx=active\nphp=active\ndocker=active\ntraefik=true\nhotel=200\n\
             disk_used=41\ndisk_free=52613349376\nmem_total=8331239424\nmem_available=5123345408\nload=0.42\ncores=4\n\
             https=hotel.example.com\ncert_days=63\nbackup_age=0\nupdates=0\nsecurity=0\nufw_installed=yes\nufw=yes\nntp=yes\n",
        ));
        assert!(lines.iter().all(|l| l.status == Status::Ok), "{lines:?}");
        assert!(lines.iter().any(|l| l.title == "Certificate"));
    }

    #[test]
    fn certificate_and_updates_thresholds() {
        let lines = classify(&facts("https=hotel.example.com\ncert_days=5\nupdates=4\nsecurity=2\nreboot=yes\n"));
        let certificate = lines.iter().find(|l| l.title == "Certificate").unwrap();
        assert_eq!(certificate.status, Status::Problem);
        let updates = lines.iter().find(|l| l.title == "Updates").unwrap();
        assert_eq!((updates.status, updates.fix), (Status::Warning, Some(Fix::UpdateSystem)));
        assert!(lines.iter().any(|l| l.title == "Reboot"));
        // Services that are not installed are not listed.
        assert!(!lines.iter().any(|l| l.title == "MariaDB" || l.title == "Database backup"));
    }

    #[test]
    fn the_processor_line() {
        let cpu = |output: &str| classify(&facts(output)).into_iter().find(|l| l.title == "Processor");
        let generic = cpu("machine=x86_64\ncpu_flags= fpu sse sse2 pni cx16 lahf_lm hypervisor\n").unwrap();
        assert_eq!(generic.status, Status::Problem);
        assert!(generic.detail.contains("SSSE3, SSE4.1, SSE4.2, POPCNT") && generic.detail.contains("Octane CMS"), "{}", generic.detail);
        let almost = cpu("machine=x86_64\ncpu_flags= sse sse2 pni ssse3 cx16 sse4_1 lahf_lm\n").unwrap();
        assert_eq!(almost.status, Status::Warning);
        assert!(almost.detail.contains("SSE4.2, POPCNT"), "{}", almost.detail);
        assert_eq!(cpu("machine=x86_64\ncpu_flags= pni ssse3 cx16 sse4_1 sse4_2 popcnt lahf_lm\n").unwrap().status, Status::Ok);
        assert!(cpu("machine=aarch64\ncpu_flags= fp asimd\n").is_none());
    }

    /// A script output the schema check would give: the contract in the jar, then the database's own columns.
    fn found(columns: &str) -> Found {
        let contract = r#"{"schemaVersion": 1, "tables": {"users": ["id", "online_time"], "hotel_view": ["id", "christmas_enabled"]}}"#;
        schema_contract::parse(&format!("jar=/x.jar\ndatabase=hotel\ncontract\n{contract}\n=== end ===\ncolumns\n{columns}\n=== end ===\n"))
    }

    #[test]
    fn the_schema_line_is_green_when_the_database_has_everything() {
        let line = schema_line(&found("users.id\nusers.online_time\nhotel_view.id\nhotel_view.christmas_enabled")).unwrap();
        assert_eq!((line.status, line.fix), (Status::Ok, None));
        assert!(line.detail.contains("2 tables") && line.detail.contains("4 columns"), "{}", line.detail);
    }

    #[test]
    fn a_column_a_migration_never_added_is_a_problem_the_restart_fixes() {
        let line = schema_line(&found("users.id\nusers.online_time\nhotel_view.id")).unwrap();
        assert_eq!((line.status, line.fix), (Status::Problem, Some(Fix::RestartEmulator)));
        assert!(line.detail.contains("hotel_view.christmas_enabled"), "{}", line.detail);
        assert!(line.detail.contains("0 table(s) and 1 column(s)"), "{}", line.detail);
    }

    #[test]
    fn a_table_that_is_not_there_at_all_is_named_as_the_whole_table() {
        let line = schema_line(&found("users.id\nusers.online_time")).unwrap();
        assert_eq!(line.status, Status::Problem);
        assert!(line.detail.contains("hotel_view (the whole table)"), "{}", line.detail);
        assert!(line.detail.contains("1 table(s) and 0 column(s)"), "{}", line.detail);
    }

    /// The same output with the migrations' statements the script sends from the jar.
    fn found_with_statements(columns: &str, statements: &str) -> Found {
        let contract = r#"{"schemaVersion": 1, "tables": {"users": ["id", "online_time"], "hotel_view": ["id", "christmas_enabled"]}}"#;
        schema_contract::parse(&format!(
            "jar=/x.jar\ndatabase=hotel\ncontract\n{contract}\n=== end ===\ncolumns\n{columns}\n=== end ===\nstatements\n{statements}\n=== end ===\n"
        ))
    }

    const EVERY_COLUMN: &str = "users.id\nusers.online_time\nhotel_view.id\nhotel_view.christmas_enabled";

    #[test]
    fn a_table_the_emulator_stopped_reading_is_a_warning_the_restart_may_clear() {
        let columns = format!("{EVERY_COLUMN}\npet_foods.id\nwebsite_settings.id");
        // A later migration drops pet_foods; users_reserved_names is newer than the contract and still read.
        let columns = format!("{columns}\nusers_reserved_names.id");
        let statements = "CREATE TABLE `users` (`id` INT,\nCREATE TABLE IF NOT EXISTS `pet_foods` (`id` INT,\nCREATE TABLE `users_reserved_names` (\nDROP TABLE `pet_foods`;";
        let line = retired_line(&found_with_statements(&columns, statements)).unwrap();
        assert_eq!((line.status, line.fix), (Status::Warning, Some(Fix::RestartEmulator)));
        assert!(line.detail.contains("pet_foods"), "{}", line.detail);
        // website_settings is AtomCMS', in the same database and in none of Polaris' migrations.
        assert!(!line.detail.contains("website_settings"), "{}", line.detail);
        assert!(!line.detail.contains("users_reserved_names"), "{}", line.detail);
        assert!(line.detail.contains("1 table(s)"), "{}", line.detail);
    }

    #[test]
    fn a_database_with_nothing_left_over_adds_no_line() {
        let statements = "CREATE TABLE `users` (`id` INT,\nCREATE TABLE `hotel_view` (`id` INT,";
        assert!(retired_line(&found_with_statements(EVERY_COLUMN, statements)).is_none());
        // And a jar whose migrations could not be read says nothing rather than naming what the contract leaves out.
        assert!(retired_line(&found(&format!("{EVERY_COLUMN}\npet_foods.id"))).is_none());
    }

    #[test]
    fn an_emulator_without_a_contract_adds_no_line() {
        assert!(schema_line(&schema_contract::parse("jar=\ndatabase=hotel\nnote=no jar\n")).is_none());
        // The contract alone, with a database that could not be read, says nothing either.
        assert!(schema_line(&found("")).is_none());
    }
}
