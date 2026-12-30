//! Addons → Websocket proxy: the game connection and Polaris' API through a proxy of the owner's own (ws.example.com),
//! which does the TLS and passes the connection to Polaris on port 2096. The website and gamedata stay with Traefik.

use std::sync::Arc;

use aio_remote::web_access::{self, WebAccessSettings, POLARIS_PORT};
use aio_remote::{fail, octane, ws_proxy, Server};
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
    /// Off: back to Traefik (the addon's settings and firewall rules are removed).
    on: bool,
    host: String,
    proxies: String,
    /// The site as read from the server, for the checks of the form.
    site: Option<WebAccessSettings>,
}

/// What the finish page shows.
#[derive(Default, Clone)]
pub struct Outcome {
    pub site: Option<WebAccessSettings>,
    pub server_host: String,
    pub through_proxy: bool,
}

#[derive(Default)]
pub struct WsProxyStep {
    form: Mutex<Form>,
    outcome: Mutex<Outcome>,
}

impl WsProxyStep {
    fn new() -> Self {
        Self { form: Mutex::new(Form { on: true, ..Form::default() }), outcome: Mutex::new(Outcome::default()) }
    }

    pub fn outcome(&self) -> Outcome {
        self.outcome.lock().clone()
    }
}

#[async_trait]
impl InstallStep for WsProxyStep {
    fn title(&self) -> String {
        t("Websocket proxy").into()
    }

    fn caption(&self) -> String {
        t("Your own proxy for the game").into()
    }

    fn install_label(&self) -> String {
        t("Apply").into()
    }

    fn rerun_label(&self) -> String {
        t("Apply again").into()
    }

    fn intro(&self) -> Intro {
        Intro {
            icon: Icon::Swap,
            heading: t("The game connection through your own proxy").into(),
            description: tf(
                "The website and gamedata stay with Traefik on the hotel's address; only the game connection (the websocket) and Polaris' API go to a name of their own, such as ws.example.com, that your proxy server serves with TLS. Your proxy passes them to Polaris on this server's port {port} over plain http.",
                &[("port", POLARIS_PORT)],
            ),
            bullets: vec![
                t("Octane UI: socket.url becomes wss://<name> and api.url https://<name>; served at once, no build needed.").into(),
                tf("Firewall: port {port} is opened only for your proxy's addresses. The Harden step keeps that rule.", &[("port", POLARIS_PORT)]),
                t("Polaris: it reads the visitor's address in X-Forwarded-For past your proxy (and Cloudflare when the site uses it); the hotel's own address stays in ws.whitelist, so the client may connect.").into(),
                t("Saved in hotel.env (WS_HOST, WS_PROXY): Web access, Octane UI and the Cloudflare refresh keep it.").into(),
                t("Back to Traefik: choose that below and apply; the rules and settings are removed again.").into(),
            ],
            footnote: Some(t("Run Web access and the Emulator and Octane UI steps first. Point the name's DNS at your proxy; the finish page has an NGINX example for it.").into()),
        }
    }

    fn checks(&self) -> Vec<String> {
        [n("Check the server"), n("hotel.env and the firewall"), n("Polaris"), n("Octane UI's configuration"), n("Test")].iter().map(|c| t(c).to_string()).collect()
    }

    fn options(&self, ui: &mut egui::Ui, palette: &Palette) {
        let mut form = self.form.lock();
        let form = &mut *form;
        ui.spacing_mut().item_spacing.y = 6.0;
        ui.radio_value(&mut form.on, true, t("Through my own proxy"));
        ui.radio_value(&mut form.on, false, t("Through Traefik again (remove the proxy settings)"));
        if form.on {
            field_label(ui, palette, t("The proxy's name for the game"));
            text_box(ui, &mut form.host, "ws.example.com", 380.0, 253);
            field_label(ui, palette, t("Your proxy server's IP addresses"));
            text_box(ui, &mut form.proxies, "203.0.113.10, 2001:db8::10", 460.0, 2000);
            hint(ui, palette, &tf("IPv4 or IPv6 addresses or ranges (203.0.113.0/24), separated by commas. Only these may reach port {port}.", &[("port", POLARIS_PORT)]));
        }
    }

    fn validate(&self) -> Option<String> {
        let mut form = self.form.lock();
        if !form.on {
            return None;
        }
        form.host = form.host.trim().trim_end_matches('.').to_ascii_lowercase();
        let site = form.site.clone().unwrap_or_default();
        if let Some(problem) = ws_proxy::host_problem(&form.host, &site) {
            return Some(t(problem).into());
        }
        match ws_proxy::parse_proxies(&form.proxies) {
            Err(bad) => Some(tf("\"{value}\" is not an IP address or range.", &[("value", &bad)])),
            Ok(list) if list.is_empty() => Some(t("Fill in your proxy's IP address(es): the firewall opens the port only for those.").into()),
            Ok(_) => None,
        }
    }

    async fn detect(&self, server: Arc<dyn Server>, ui: StepUi) -> anyhow::Result<bool> {
        let state = web_access::inspect(server.as_ref()).await?;
        let Some(site) = state.configured else {
            ui.detected(ResultKind::Warning, t("Web access is not set up yet"), t("Run the Web access step first: the hotel's address and Traefik come from there."));
            return Ok(false);
        };
        {
            let mut form = self.form.lock();
            form.site = Some(site.clone());
            if let Some(host) = &site.ws_host {
                form.host = host.clone();
                form.proxies = site.ws_proxies.join(", ");
            }
        }
        match &site.ws_host {
            Some(host) => ui.detected(
                ResultKind::Success,
                &tf("The game connects to wss://{host}", &[("host", host)]),
                &tf("Through your proxy ({proxies}). Apply again after a change, or choose Traefik to go back.", &[("proxies", &site.ws_proxies.join(", "))]),
            ),
            None => ui.detected(ResultKind::Info, t("The game connects through Traefik"), &tf("wss://{address}/ws now.", &[("address", &site.address)])),
        }
        Ok(site.ws_host.is_some())
    }

    async fn run(&self, server: Arc<dyn Server>, ui: StepUi) -> anyhow::Result<StepOutcome> {
        let (on, host, proxies) = {
            let form = self.form.lock();
            (form.on, form.host.clone(), ws_proxy::parse_proxies(&form.proxies).unwrap_or_default())
        };
        let log = ui.logger();
        let server_host = server.login().host.clone();
        let server = server.as_ref();

        log("> Checking the server ...");
        let state = web_access::inspect(server).await?;
        let Some(current) = state.configured else { fail!("{}", t("Run the Web access step first: the hotel's address and Traefik come from there.")) };
        let octane = octane::inspect(server).await?;
        if !octane.built {
            fail!("{}", t("Octane UI is not built yet: run the Octane UI step first."));
        }
        let site = if on {
            WebAccessSettings { ws_host: Some(host.clone()), ws_proxies: proxies.clone(), ..current }
        } else {
            WebAccessSettings { ws_host: None, ws_proxies: Vec::new(), ..current }
        };
        ui.done(&site.url());

        web_access::configure_routes(server, &site, &log).await?;
        ws_proxy::configure_firewall(server, &site.ws_proxies, &log).await?;
        ui.done(if on { t("port opened for the proxy") } else { t("proxy rules removed") });

        let emulator = web_access::configure_polaris(server, &site, &log).await?;
        ui.done(if emulator { t("trusted proxies set") } else { t("emulator not set up yet") });

        octane::configure(server, &site, &log, false).await?;
        octane::serve_configuration(server, &log).await?;
        ui.done(&octane::socket_url(&site));

        if on {
            let result = ws_proxy::test(server, &site, &host, &log).await?;
            let through_proxy = result.through_proxy;
            ui.done(if result.through_proxy { t("through the proxy: OK") } else if result.local { t("Polaris answers; the proxy not yet") } else { t("Polaris does not answer") });
            *self.outcome.lock() = Outcome { site: Some(site.clone()), server_host, through_proxy };
            if !result.local {
                fail!("{}", tf("Polaris does not answer a websocket on port {port}: is the emulator running (Tools → Restart emulator)?", &[("port", POLARIS_PORT)]));
            }
            if !result.through_proxy {
                return Ok(ui.succeeded_with_warning(
                    &tf("The client connects to wss://{host}", &[("host", &host)]),
                    &tf("Polaris answers on port {port}, but wss://{host} does not reach it yet: set up your proxy (see the next page) and point {host}'s DNS at it.", &[("port", POLARIS_PORT), ("host", &host)]),
                ));
            }
            Ok(ui.succeeded(&tf("The game connects through wss://{host}", &[("host", &host)]), t("Your proxy passes it to Polaris. Players get the new configuration when they reload the hotel.")))
        } else {
            ui.done(t("not needed"));
            *self.outcome.lock() = Outcome { site: Some(site.clone()), server_host, through_proxy: false };
            Ok(ui.succeeded(t("The game connects through Traefik again"), &tf("wss://{address}/ws. Players get it when they reload the hotel.", &[("address", &site.address)])))
        }
    }
}

pub fn wizard(shared: &Shared) -> Wizard {
    let step = Arc::new(WsProxyStep::new());
    let finish_step = step.clone();
    Wizard::new(
        shared.runtime.clone(),
        &shared.ctx,
        &shared.dialogs,
        vec![step as Arc<dyn crate::gui::step::InstallStep>],
        false,
        Arc::new(move |info| super::finished::ws_proxy(finish_step.outcome(), info.steps)),
        t("Your proxy"),
        t("Completed"),
    )
}

/// The NGINX server block for the owner's proxy, as the finish page shows it.
pub fn nginx_example(host: &str, server: &str) -> String {
    format!(
        "server {{\n    listen 443 ssl http2;\n    server_name {host};\n    # ssl_certificate ... ; ssl_certificate_key ... ;\n\n    location / {{\n        proxy_pass http://{server}:{POLARIS_PORT};\n        proxy_http_version 1.1;\n        proxy_set_header Upgrade $http_upgrade;\n        proxy_set_header Connection \"upgrade\";\n        proxy_set_header Host $host;\n        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;\n        proxy_set_header X-Forwarded-Proto https;\n        proxy_read_timeout 3600s;\n        proxy_send_timeout 3600s;\n    }}\n}}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_proxy_example_passes_the_upgrade_and_the_visitor() {
        let text = nginx_example("ws.example.com", "198.51.100.7");
        assert!(text.contains("server_name ws.example.com;"));
        assert!(text.contains("proxy_pass http://198.51.100.7:2096;"));
        assert!(text.contains("proxy_set_header Upgrade $http_upgrade;"));
        assert!(text.contains("X-Forwarded-For $proxy_add_x_forwarded_for"));
    }
}
