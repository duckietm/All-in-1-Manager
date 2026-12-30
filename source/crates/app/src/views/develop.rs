//! Addons → Development server: a second hotel on a name of its own (dev.example.com) in /var/www/develop, with its
//! own emulator, database copy and Octane, sharing the hotel's gamedata. See aio_remote::develop.

use std::sync::Arc;

use aio_remote::emulator::EmulatorSource;
use aio_remote::{develop, emulator, fail, octane, web_access, Server};
use async_trait::async_trait;
use eframe::egui;
use parking_lot::Mutex;

use super::atom_cms::{field_label, hint, text_box};
use crate::gui::icons::Icon;
use crate::gui::step::{InstallStep, Intro, StepOutcome, StepUi};
use crate::gui::theme::Palette;
use crate::gui::widgets::ResultKind;
use crate::gui::wizard::Wizard;
use crate::gui::Shared;
use crate::i18n::{n, t, tf};

#[derive(Default)]
struct Form {
    /// Off: remove the development server.
    on: bool,
    address: String,
    /// Copy the hotel's database and furnidata again (the dev database is replaced).
    refresh: bool,
    /// With removing: also /var/www/develop and the dev database.
    everything: bool,
    site: Option<web_access::WebAccessSettings>,
    /// The development server was there when the page opened.
    present: bool,
    /// With a copy of the hotel's Octane CMS.
    cms: bool,
    /// The hotel runs Octane CMS, so the development server can have a copy.
    hotel_cms: bool,
    /// What the hotel lacks for a development server (the emulator, Octane, Octane-Renderer, ...): set up is refused.
    missing: Vec<String>,
    /// Where the dev emulator comes from; None until the page has read the Settings choice.
    source: Option<EmulatorSource>,
}

/// The hotel parts a development server is made from that are not installed: the step cannot run until they are.
async fn missing_parts(server: &dyn Server, web_ready: bool) -> anyhow::Result<Vec<String>> {
    let mut missing = Vec::new();
    if !web_ready {
        missing.push(t("Web access (Traefik)").to_string());
    }
    let emu = emulator::inspect(server).await?;
    if emu.needs_migration() {
        missing.push(t("Octane-Emulator: the hotel still runs Polaris, migrate it first").to_string());
    } else if !emu.program || !emu.config_present {
        missing.push(tf("Octane-Emulator, installed ({path})", &[("path", &emulator::directory())]));
    }
    let client = octane::inspect(server).await?;
    if !client.octane_present || !client.built {
        missing.push(tf("Octane UI, installed and built ({path})", &[("path", &octane::octane())]));
    }
    if !client.renderer_present {
        missing.push(tf("Octane-Renderer ({path})", &[("path", &octane::renderer())]));
    }
    Ok(missing)
}

fn missing_message(missing: &[String]) -> String {
    tf("The development server is made from the hotel's own parts. Install these first: {parts}.", &[("parts", &missing.join(", "))])
}

/// What the finish page shows.
#[derive(Default, Clone)]
pub struct Outcome {
    pub removed: bool,
    pub url: Option<String>,
    pub database: Option<String>,
    pub site_ok: bool,
    /// With its own Octane CMS.
    pub cms: bool,
}

#[derive(Default)]
pub struct DevelopStep {
    form: Mutex<Form>,
    outcome: Mutex<Outcome>,
}

impl DevelopStep {
    fn new() -> Self {
        Self { form: Mutex::new(Form { on: true, ..Form::default() }), outcome: Mutex::new(Outcome::default()) }
    }

    pub fn outcome(&self) -> Outcome {
        self.outcome.lock().clone()
    }
}

#[async_trait]
impl InstallStep for DevelopStep {
    fn title(&self) -> String {
        t("Development server").into()
    }

    fn caption(&self) -> String {
        t("A second hotel to try things out").into()
    }

    fn install_label(&self) -> String {
        t("Apply").into()
    }

    fn rerun_label(&self) -> String {
        t("Apply again").into()
    }

    fn intro(&self) -> Intro {
        Intro {
            icon: Icon::ServerPlus,
            heading: t("A development hotel next to the live one").into(),
            description: tf(
                "A second hotel on a name of its own (such as dev.example.com) in {root}, to try out emulator, client and catalogue changes without touching the live hotel. It shares the hotel's gamedata to save space; what its emulator writes goes to {root}/gamedata.",
                &[("root", develop::ROOT)],
            ),
            bullets: vec![
                tf("Emulator: its own Octane-Emulator (the release, or the dev branch built on the server), the service {service} (RCON {rcon}, websocket {ws}).", &[("service", develop::SERVICE), ("rcon", develop::RCON_PORT), ("ws", develop::WS_PORT)]),
                t("Database: a copy of the hotel's (<database>_dev); the live database is never changed.").into(),
                t("Octane UI: its own clone and build, with the hotel's configuration on the dev name and its own login screen.").into(),
                tf("Gamedata: {root}/gamedata first, then the hotel's. Camera photos, badges, profile images and the furniture editor's furnidata go to {root}/gamedata.", &[("root", develop::ROOT)]),
                t("Website: its own NGINX site and Traefik route with a certificate for the dev name; search engines are asked not to index it.").into(),
            ],
            footnote: Some(tf("Point the dev name's DNS at this server first. With the hotel's Octane CMS the development server can have its own copy ({service} on port {port}, on the development database), with Octane UI on /client/.", &[("service", develop::CMS_SERVICE), ("port", develop::CMS_PORT)])),
        }
    }

    fn checks(&self) -> Vec<String> {
        [n("Check the server"), n("Get Octane-Emulator"), n("Database"), n("Development emulator"), n("Octane UI (clone and build)"), n("Octane CMS"), n("Website and Traefik"), n("Test")]
            .iter()
            .map(|c| t(c).to_string())
            .collect()
    }

    fn options(&self, ui: &mut egui::Ui, palette: &Palette) {
        let mut form = self.form.lock();
        let form = &mut *form;
        ui.spacing_mut().item_spacing.y = 6.0;
        ui.radio_value(&mut form.on, true, t("Set up or update the development server"));
        ui.radio_value(&mut form.on, false, t("Remove the development server"));
        if form.on {
            field_label(ui, palette, t("The development server's name"));
            text_box(ui, &mut form.address, "dev.example.com", 380.0, 253);
            hint(ui, palette, t("A name of its own with a DNS record that points at this server, like the hotel's address."));
            field_label(ui, palette, t("Where the emulator comes from"));
            let mut source = form.source.unwrap_or_else(crate::views::emulator::chosen_source);
            ui.horizontal(|ui| {
                ui.radio_value(&mut source, EmulatorSource::Release, t("The newest release (recommended)"));
                ui.radio_value(&mut source, EmulatorSource::Dev, t("The dev branch, built on the server"));
            });
            form.source = Some(source);
            hint(ui, palette, t("The live hotel keeps its own emulator: this only changes the development server's."));
            ui.add_enabled_ui(form.hotel_cms, |ui| ui.checkbox(&mut form.cms, t("With Octane CMS (a copy of the hotel's, Octane UI on /client/)")));
            if !form.hotel_cms {
                hint(ui, palette, t("Only with Octane CMS on the hotel (Addons → CMS → Octane CMS)."));
            }
            if form.present {
                ui.checkbox(&mut form.refresh, t("Copy the hotel's database and furnidata again (replaces the development database)"));
            }
        } else {
            ui.checkbox(&mut form.everything, tf("Also delete {root} and the development database", &[("root", develop::ROOT)]));
        }
    }

    fn validate(&self) -> Option<String> {
        let mut form = self.form.lock();
        if !form.on {
            return None;
        }
        if !form.missing.is_empty() {
            return Some(missing_message(&form.missing));
        }
        form.address = form.address.trim().trim_end_matches('.').to_ascii_lowercase();
        let site = form.site.clone().unwrap_or_default();
        develop::address_problem(&form.address, &site).map(|problem| t(problem).into())
    }

    async fn detect(&self, server: Arc<dyn Server>, ui: StepUi) -> anyhow::Result<bool> {
        let web = web_access::inspect(server.as_ref()).await?;
        let missing = missing_parts(server.as_ref(), web.configured.is_some()).await?;
        self.form.lock().missing = missing.clone();
        let Some(site) = web.configured else {
            ui.detected(ResultKind::Warning, t("Web access is not set up yet"), &missing_message(&missing));
            return Ok(false);
        };
        let state = develop::inspect(server.as_ref()).await?;
        if !missing.is_empty() && state.address.is_none() {
            ui.detected(ResultKind::Warning, t("The development server cannot be set up yet"), &missing_message(&missing));
            self.form.lock().site = Some(site);
            return Ok(false);
        }
        {
            let mut form = self.form.lock();
            form.site = Some(site.clone());
            form.present = state.address.is_some() || state.database_present;
            form.hotel_cms = state.hotel_cms;
            // As it is now; a new development server gets the CMS when the hotel has Octane CMS.
            form.cms = state.hotel_cms && (state.cms || state.address.is_none());
            if let Some(address) = &state.address {
                form.address = address.clone();
            } else if form.address.is_empty() && !site.is_ip_address() {
                form.address = format!("dev.{}", site.address.trim_start_matches("www."));
            }
        }
        match &state.address {
            Some(address) => ui.detected(
                if state.running { ResultKind::Success } else { ResultKind::Warning },
                &tf("The development server is on {address}", &[("address", address)]),
                &if state.running {
                    tf("Its emulator ({service}) runs on the database {database}.", &[("service", develop::SERVICE), ("database", state.database.as_deref().unwrap_or("?"))])
                } else {
                    tf("Its emulator ({service}) is not running: apply again to start it.", &[("service", develop::SERVICE)])
                },
            ),
            None => ui.detected(ResultKind::Info, t("There is no development server yet"), &tf("It will be in {root}.", &[("root", develop::ROOT)])),
        }
        Ok(state.address.is_some() && state.running)
    }

    async fn run(&self, server: Arc<dyn Server>, ui: StepUi) -> anyhow::Result<StepOutcome> {
        let (on, address, refresh, everything, cms, source) = {
            let form = self.form.lock();
            let source = form.source.unwrap_or_else(crate::views::emulator::chosen_source);
            (form.on, form.address.clone(), form.refresh, form.everything, form.cms && form.hotel_cms, source)
        };
        let log = ui.logger();
        let server = server.as_ref();

        if !on {
            develop::remove(server, everything, &log).await?;
            for _ in 0..8 {
                ui.done(t("removed"));
            }
            *self.outcome.lock() = Outcome { removed: true, ..Outcome::default() };
            return Ok(ui.succeeded(
                t("The development server is removed"),
                if everything { t("Its files and database are deleted too.") } else { t("Its files and database are kept: setting it up again uses them.") },
            ));
        }

        log("> Checking the server ...");
        let web = web_access::inspect(server).await?;
        let Some(hotel) = web.configured else { fail!("{}", t("Run the Web access step first: the hotel's address and Traefik come from there.")) };
        if let Some(problem) = develop::address_problem(&address, &hotel) {
            fail!("{}", t(problem));
        }
        let missing = missing_parts(server, true).await?;
        if !missing.is_empty() {
            fail!("{}", missing_message(&missing));
        }
        let dev = develop::dev_site(&address, &hotel, cms);
        develop::check(server, &address, &hotel, &log).await?;
        ui.done(&dev.url());

        let installed = develop::install_emulator(server, source, &log).await?;
        ui.done(&crate::views::emulator::version_label(&installed.version, None));

        let (database, copied) = develop::copy_database(server, refresh, &log).await?;
        ui.done(&if copied { tf("{database} copied", &[("database", &database)]) } else { tf("{database} kept", &[("database", &database)]) });

        develop::configure_emulator(server, &dev, &hotel, &database, refresh || copied, &log).await?;
        ui.done(&tf("{service} runs", &[("service", develop::SERVICE)]));

        develop::clone_client(server, &log).await?;
        develop::configure_and_build_client(server, &dev, &hotel, &log).await?;
        ui.done(&octane::socket_url(&dev));

        if cms {
            develop::set_up_cms(server, &dev, &hotel, &database, &log).await?;
            ui.done(&tf("{service} runs", &[("service", develop::CMS_SERVICE)]));
        } else {
            develop::cms_off(server, &log).await?;
            ui.done(t("not needed"));
        }

        develop::publish(server, &dev, &database, &log).await?;
        ui.done(&develop::site_file());

        let result = develop::test(server, &dev, &log).await?;
        ui.done(if result.site && result.socket { t("OK") } else if result.socket { t("the site not yet") } else { t("the emulator does not answer") });
        *self.outcome.lock() = Outcome { removed: false, url: Some(dev.url()), database: Some(database.clone()), site_ok: result.site, cms };
        if !result.socket {
            fail!("{}", tf("The development emulator does not answer a websocket on port {port}: see {logs}/emulator.log.", &[("port", develop::WS_PORT), ("logs", &develop::log_directory())]));
        }
        if cms && !result.cms && result.site {
            return Ok(ui.succeeded_with_warning(
                &tf("The development server is set up on {url}", &[("url", &dev.url())]),
                &tf("Its Octane CMS does not answer through Traefik: see journalctl -u {service}.", &[("service", develop::CMS_SERVICE)]),
            ));
        }
        if !result.site {
            return Ok(ui.succeeded_with_warning(
                &tf("The development server is set up on {url}", &[("url", &dev.url())]),
                &tf("{address} does not answer through Traefik yet: check its DNS record; the certificate follows within a minute once it points here.", &[("address", &address)]),
            ));
        }
        Ok(ui.succeeded(&tf("The development server runs on {url}", &[("url", &dev.url())]), &tf("With its own database {database}; the live hotel is not changed.", &[("database", &database)])))
    }
}

pub fn wizard(shared: &Shared) -> Wizard {
    let step = Arc::new(DevelopStep::new());
    let finish_step = step.clone();
    let url_step = step.clone();
    let mut wizard = Wizard::new(
        shared.runtime.clone(),
        &shared.ctx,
        &shared.dialogs,
        vec![step as Arc<dyn crate::gui::step::InstallStep>],
        false,
        Arc::new(move |info| super::finished::develop(finish_step.outcome(), info.steps)),
        t("Development server"),
        t("Completed"),
    );
    // The finish page's Open button goes to the development server, not the hotel.
    wizard.open_url = Some(Arc::new(move || url_step.outcome().url));
    wizard
}
