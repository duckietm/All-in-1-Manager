//! Octane CMS becomes the hotel's website, as AtomCMS does: SvelteKit on Node.js on the server itself (not Docker),
//! run by systemd, with Octane on /client/. It replaces EpicNext CMS of earlier versions.

use std::sync::Arc;

use aio_core::settings::{self as core_settings, InstallerSettings, BRANCH_CHOICES};
use aio_remote::atom_cms::AtomCmsState;
use aio_remote::git_clone::{self, CloneTargetKind};
use aio_remote::web_access::{self, WebAccessSettings};
use aio_remote::php::{self, PhpRemoval};
use aio_remote::{cms_site, fail, octane, octane_cms, Server};
use async_trait::async_trait;
use eframe::egui;
use parking_lot::Mutex;

use super::atom_cms::{field_label, hint, hotel_name_from_site, hotel_name_problem, move_aside, text_box};
use crate::gui::icons::Icon;
use crate::gui::step::{InstallStep, Intro, StepOutcome, StepUi};
use crate::gui::theme::Palette;
use crate::gui::widgets::ResultKind;
use crate::gui::wizard::Wizard;
use crate::gui::Shared;
use crate::i18n::{n, t, tf};

struct Form {
    hotel_name: String,
    /// main or dev, from Settings → Repository branches; a change here is saved back there.
    branch: &'static str,
    /// Octane CMS needs no PHP: PHP-FPM and its packages go, when no other site still uses them.
    remove_php: bool,
}

impl Default for Form {
    fn default() -> Self {
        Self { hotel_name: String::new(), branch: core_settings::choice_for(&InstallerSettings::load().branch_for(octane_cms::GITHUB)).branch, remove_php: true }
    }
}

#[derive(Default)]
pub struct OctaneCmsStep {
    form: Mutex<Form>,
}

fn missing(state: &AtomCmsState) -> Option<&'static str> {
    if state.site.is_none() {
        Some(t("Run the Web access step first: Octane CMS is set up for the address chosen there."))
    } else if state.node_version.is_none() {
        Some(t("Node.js is missing: run the Dev tools step first."))
    } else if !state.emulator_configured {
        Some(t("The emulator is not set up: run the Emulator step first."))
    } else if !state.octane_built {
        Some(t("Octane UI is not built yet: run the Octane UI step first."))
    } else {
        None
    }
}

#[async_trait]
impl InstallStep for OctaneCmsStep {
    fn title(&self) -> String {
        "Octane CMS".into()
    }

    fn caption(&self) -> String {
        t("CMS & /client").into()
    }

    fn install_label(&self) -> String {
        t("Install Octane CMS").into()
    }

    fn rerun_label(&self) -> String {
        t("Update and build again").into()
    }

    fn intro(&self) -> Intro {
        Intro {
            icon: Icon::Puzzle,
            heading: t("Install Octane CMS").into(),
            description: t("Octane CMS (SvelteKit) becomes the hotel's website, the same way as AtomCMS: visitors register and log in there, and it opens Octane UI on /client. It runs on the server itself as a service, not in Docker.").into(),
            bullets: vec![
                tf(
                    "Clones {repository} into {directory} on the branch chosen below (main or dev, the same choice as Settings → Repository branches). Later runs update it.",
                    &[("repository", octane_cms::GITHUB), ("directory", octane_cms::directory())],
                ),
                tf("Node.js {node} or newer, then npm install and npm run build.", &[("node", &octane_cms::NODE_MINIMUM.to_string())]),
                tf(
                    ".env: the hotel database with the cms login of the server installation, the site's address, an APP_KEY, RCON and the gamedata paths ({gamedata}). Website settings: the hotel name, the client on /client and the same paths as AtomCMS.",
                    &[("gamedata", &octane::gamedata())],
                ),
                tf(
                    "Runs as the systemd service {service} (user www-data, {upstream}, started at boot). A stop or shutdown never hangs: it gets {seconds} seconds, then it is ended.",
                    &[("service", octane_cms::SERVICE), ("upstream", octane_cms::UPSTREAM), ("seconds", "20")],
                ),
                tf(
                    "NGINX passes the site to it on its own port (the first free one from {first} to {last}) and serves its built files itself; Octane UI moves to /client/ with its login screen off; Traefik sends only Polaris' own /api paths to the emulator.",
                    &[("first", &cms_site::FIRST_PORT.to_string()), ("last", &cms_site::LAST_PORT.to_string())],
                ),
                t("EpicNext CMS of an earlier version is stopped and taken away (its folder /var/www/epicnext stays).").into(),
                t("No PHP: NGINX refuses every request for a PHP script on the hotel and CMS sites, and with the box below ticked, PHP-FPM and the PHP packages are removed from the server (less memory, nothing that can run a script someone slips in). PHP stays while another enabled site still uses it.").into(),
            ],
            footnote: Some(t("Run the full server installation first (at least NGINX, MariaDB, Dev tools, the clones, Emulator, Web access and Octane UI). One CMS is the website at a time: this replaces AtomCMS or your own CMS as the site (their files stay).").into()),
        }
    }

    fn checks(&self) -> Vec<String> {
        [
            n("Check the server"),
            n("Get Octane CMS"),
            n("Node.js, npm and .env"),
            n("npm install and build"),
            n("Octane UI on /client: configure and build"),
            n("Start Octane CMS, NGINX (own port) and Traefik"),
            n("Remove PHP (not needed)"),
            n("Test the CMS, /client and /api"),
        ]
        .iter()
        .map(|c| t(c).to_string())
        .collect()
    }

    fn options(&self, ui: &mut egui::Ui, palette: &Palette) {
        let mut form = self.form.lock();
        let form = &mut *form;
        ui.spacing_mut().item_spacing.y = 6.0;
        ui.add_space(2.0);
        field_label(ui, palette, t("Hotel name"));
        text_box(ui, &mut form.hotel_name, "My Hotel", 380.0, 100);
        field_label(ui, palette, t("Branch"));
        let current = core_settings::choice_for(form.branch);
        egui::ComboBox::from_id_salt("octane-cms-branch")
            .selected_text(format!("{}   ({})", current.branch, t(current.caption)))
            .width(380.0)
            .show_ui(ui, |ui| {
                for choice in BRANCH_CHOICES {
                    ui.selectable_value(&mut form.branch, choice.branch, format!("{}   ({})", choice.branch, t(choice.caption)));
                }
            });
        hint(ui, palette, &tf("github.com/{repository}: main is the stable version, dev the newest changes. The dashboard and Tools → Update Octane CMS follow this choice.", &[("repository", octane_cms::GITHUB)]));
        ui.add_space(4.0);
        ui.checkbox(&mut form.remove_php, t("Remove PHP from the server (recommended)"));
        hint(ui, palette, t("Octane CMS runs on Node.js. PHP-FPM is stopped and the PHP packages and Composer are removed. Choosing AtomCMS or a PHP CMS of your own later: run the PHP step again first."));
    }

    fn validate(&self) -> Option<String> {
        let mut form = self.form.lock();
        hotel_name_problem(&mut form.hotel_name)
    }

    async fn detect(&self, server: Arc<dyn Server>, ui: StepUi) -> anyhow::Result<bool> {
        let state = octane_cms::inspect(server.as_ref()).await?;
        {
            let mut form = self.form.lock();
            if form.hotel_name.trim().is_empty() {
                form.hotel_name = match (&state.hotel_name, &state.server.hotel_name) {
                    (Some(name), _) if !name.is_empty() => name.clone(),
                    (_, Some(atom)) if !atom.is_empty() && atom != "Atom CMS" => atom.clone(),
                    _ => hotel_name_from_site(state.site()),
                };
            }
        }
        if let Some(missing) = missing(&state.server) {
            ui.detected(ResultKind::Warning, t("The server is not ready for Octane CMS yet"), missing);
            return Ok(false);
        }
        let current = state.site().cloned().unwrap_or_default();
        if state.installed() {
            ui.detected(
                ResultKind::Success,
                &tf("Octane CMS is the website of {url}", &[("url", &current.url())]),
                &tf(
                    "Octane UI is on {client}. Run this step again to update Octane CMS (git pull, npm install and build).",
                    &[("client", &current.client_url())],
                ),
            );
        } else {
            let cms = if current.has_cms() {
                format!(
                    " {}",
                    tf("{cms} is the website now: Octane CMS takes its place (its files stay).", &[("cms", &current.cms_name().unwrap_or_default())])
                )
            } else {
                String::new()
            };
            let old = if state.old_epicnext { format!(" {}", t("EpicNext CMS of an earlier version is taken away.")) } else { String::new() };
            ui.detected(
                ResultKind::Info,
                &tf("Octane CMS will be the website of {url}", &[("url", &current.url())]),
                &format!("{}{cms}{old}", tf("Octane UI moves to {url}/client/.", &[("url", &current.url())])),
            );
        }
        Ok(state.installed())
    }

    async fn run(&self, server: Arc<dyn Server>, ui: StepUi) -> anyhow::Result<StepOutcome> {
        let (hotel_name, branch, remove_php) = {
            let form = self.form.lock();
            (form.hotel_name.trim().to_string(), form.branch, form.remove_php)
        };
        // The choice is the same as on the Settings page: the dashboard and the update tool follow it.
        let mut settings = InstallerSettings::load();
        if settings.branch_for(octane_cms::GITHUB) != branch {
            settings.set_branch(octane_cms::GITHUB, branch);
            let _ = settings.save();
        }
        let directory = octane_cms::directory();
        let log = ui.logger();
        let host = server.login().host.clone();
        let server = server.as_ref();

        log("> Checking the server ...");
        let state = octane_cms::inspect(server).await?;
        if let Some(missing) = missing(&state.server) {
            fail!("{missing}");
        }
        let mut site = WebAccessSettings { atom_cms: false, custom_cms: None, octane_cms: true, ..state.site().cloned().unwrap_or_default() };
        log(&format!("  {}: Node.js {}, Octane built", site.url(), state.server.node_version.as_deref().unwrap_or("")));
        let credentials = aio_core::config_dir::load_database_credentials(&host);
        if credentials.is_none() {
            log("  The MariaDB passwords of this server are not saved on this computer: the step looks for a database login on the server.");
        }
        ui.done(&site.url());

        let clone = git_clone::inspect(server, octane_cms::REPOSITORY, directory).await?;
        if clone.kind == CloneTargetKind::OtherContent {
            let reason = match &clone.origin {
                None => t("It is not a clone of Octane CMS.").to_string(),
                Some(origin) => tf("It is a clone of {origin}.", &[("origin", origin)]),
            };
            let description = tf("{directory} is renamed to {directory}.bak-<date>; nothing is deleted.", &[("directory", directory)]);
            if !move_aside(server, &ui, directory, &reason, &description).await? {
                return Ok(ui.aborted(&host));
            }
        }
        let commit = if clone.kind == CloneTargetKind::SameRepository {
            git_clone::update(server, directory, Some(branch), &log).await?
        } else {
            git_clone::clone(server, octane_cms::REPOSITORY, directory, Some(branch), &log).await?
        };
        ui.done(&format!("{branch} @ {commit}"));

        if state.old_epicnext || state.site().is_some_and(|s| s.custom_cms.as_deref() == Some("epicnext")) {
            octane_cms::remove_old_epicnext(server, &log).await?;
        }
        octane_cms::prepare_tools(server, &log).await?;
        octane_cms::configure_env(server, &site, credentials.as_ref(), &log).await?;
        ui.done(".env");

        octane_cms::build(server, &log).await?;
        ui.done(t("built"));

        // Octane is configured and built for /client/ before the site switches, so it is never served half-way.
        octane::configure(server, &site, &log, false).await?;
        octane::build(server, &site, &log).await?;
        ui.done(&site.client_url());

        octane_cms::start_service(server, &hotel_name, &log).await?;
        let port = cms_site::apply(server, &site, octane_cms::SITE_NAME, directory, false, &log, Some(octane_cms::UPSTREAM)).await?;
        site.cms_port = port;
        web_access::configure_routes(server, &site, &log).await?;
        octane::publish(server, &site, &log).await?;
        ui.done(&tf("Octane CMS on / (port {port}), Octane UI on /client/", &[("port", &port.to_string())]));

        // After the switch: the CMS that was the site before no longer has an enabled NGINX site.
        if remove_php {
            match php::remove(server, &log).await? {
                PhpRemoval::Removed(_) => ui.done(t("removed")),
                PhpRemoval::NotInstalled => ui.done(t("not installed")),
                PhpRemoval::Kept(sites) => ui.done(&tf("kept: {sites} still uses it", &[("sites", &sites)])),
            }
        } else {
            log("> PHP stays (the box was not ticked); NGINX refuses PHP scripts on the hotel and CMS sites all the same");
            ui.done(t("kept"));
        }

        octane_cms::test(server, &site, &log).await?;
        ui.done("OK");

        Ok(ui.succeeded(
            &tf("Octane CMS is the website of {url}", &[("url", &site.url())]),
            &tf("Register on {url}/register and make that account admin (rank 7): see the next page.", &[("url", &site.url())]),
        ))
    }
}

pub fn wizard(shared: &Shared) -> Wizard {
    let step = Arc::new(OctaneCmsStep::default());
    Wizard::new(
        shared.runtime.clone(),
        &shared.ctx,
        &shared.dialogs,
        vec![step],
        false,
        Arc::new(move |info| super::finished::octane_cms(info.site, info.steps)),
        t("First admin"),
        t("Completed"),
    )
}
