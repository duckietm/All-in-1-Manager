//! The two dialogs of the Tools page that the shared questions do not cover: the whitelist and bans of Fail2Ban
//! and CrowdSec (WhitelistBansDialog.cs) and the password of the settings backup (PasswordDialog.cs). A tool's task
//! puts one in the page's state and awaits the answer; the page draws it as a modal.

use aio_remote::fail2ban;
use aio_remote::firewall::{FirewallState, NewRule, Owner, Rule};
use eframe::egui::{self, RichText};
use tokio::sync::oneshot;

use super::SharedState;
use crate::gui::theme::Palette;
use crate::gui::widgets;
use crate::i18n::{t, tf};

/// What the whitelist dialog changes: the new whitelist (None: unchanged) and the addresses to let in again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Changes {
    pub whitelist: Option<Vec<String>>,
    pub unban: Vec<String>,
}

pub enum Modal {
    Whitelist(WhitelistModal),
    Password(PasswordModal),
    Firewall(FirewallModal),
}

/// What the firewall dialog changes: the rules to remove (indexes into the state's rules) and the rules to add.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FirewallChanges {
    pub remove: Vec<usize>,
    pub add: Vec<NewRule>,
    /// Sync Cloudflare IPs: the Cloudflare rules made equal to Cloudflare's published ranges (after the changes).
    pub sync_cloudflare: bool,
}

pub struct FirewallModal {
    state: FirewallState,
    remove: Vec<bool>,
    add: Vec<NewRule>,
    draft: NewRule,
    error: String,
    reply: Option<oneshot::Sender<Option<FirewallChanges>>>,
}

pub struct WhitelistModal {
    title: String,
    status: String,
    text: String,
    current: Vec<String>,
    configured: bool,
    banned: Vec<(String, bool)>,
    client_ip: Option<String>,
    error: String,
    reply: Option<oneshot::Sender<Option<Changes>>>,
}

pub struct PasswordModal {
    window_title: String,
    heading: String,
    message: String,
    confirm: bool,
    minimum: usize,
    password: String,
    again: String,
    error: String,
    focused: bool,
    reply: Option<oneshot::Sender<Option<String>>>,
}

/// The whitelist and bans dialog; None when cancelled or nothing changed.
pub struct WhitelistQuestion<'a> {
    pub title: &'a str,
    pub status: String,
    pub current: Vec<String>,
    pub configured: bool,
    pub banned: Vec<String>,
    pub client_ip: Option<String>,
}

pub async fn ask_whitelist(state: &SharedState, ctx: &egui::Context, question: WhitelistQuestion<'_>) -> Option<Changes> {
    let (sender, receiver) = oneshot::channel();
    state.lock().modal = Some(Modal::Whitelist(WhitelistModal {
        title: question.title.to_string(),
        status: question.status,
        text: question.current.join("\n"),
        current: question.current,
        configured: question.configured,
        banned: question.banned.into_iter().map(|b| (b, false)).collect(),
        client_ip: question.client_ip,
        error: String::new(),
        reply: Some(sender),
    }));
    ctx.request_repaint();
    receiver.await.ok().flatten()
}

/// The firewall rules dialog; None when cancelled or nothing changed.
pub async fn ask_firewall(state: &SharedState, ctx: &egui::Context, firewall: FirewallState) -> Option<FirewallChanges> {
    let (sender, receiver) = oneshot::channel();
    state.lock().modal = Some(Modal::Firewall(FirewallModal {
        remove: vec![false; firewall.rules.len()],
        state: firewall,
        add: Vec::new(),
        draft: empty_draft(),
        error: String::new(),
        reply: Some(sender),
    }));
    ctx.request_repaint();
    receiver.await.ok().flatten()
}

fn empty_draft() -> NewRule {
    NewRule { action: "allow".into(), port: String::new(), protocol: "tcp".into(), from: String::new(), comment: String::new() }
}

/// What Save does: Err(problem) keeps the dialog open, Ok(None) closes it without changes.
pub fn firewall_changes(state: &FirewallState, remove: &[bool], add: &[NewRule]) -> Result<Option<FirewallChanges>, String> {
    let remove: Vec<usize> = remove.iter().enumerate().filter(|(_, ticked)| **ticked).map(|(i, _)| i).collect();
    if remove.is_empty() && add.is_empty() {
        return Ok(None);
    }
    if let Some(problem) = state.removal_problem(&remove, add) {
        return Err(problem);
    }
    Ok(Some(FirewallChanges { remove, add: add.to_vec(), sync_cloudflare: false }))
}

/// The port column: "22/tcp", "80,443/tcp", an application profile, or every port.
pub fn rule_target(rule: &Rule) -> String {
    match (&rule.app, &rule.port, &rule.protocol) {
        (Some(app), _, _) => app.clone(),
        (None, Some(port), Some(protocol)) => format!("{port}/{protocol}"),
        (None, Some(port), None) => tf("{port} (TCP and UDP)", &[("port", port)]),
        (None, None, _) => t("every port").into(),
    }
}

fn owner_label(owner: Owner) -> &'static str {
    match owner {
        Owner::Ssh => t("SSH (Harden step)"),
        Owner::Cloudflare => t("Cloudflare (Web access)"),
        Owner::Traefik => t("Traefik (Web access)"),
        Owner::WebsocketProxy => t("Websocket proxy"),
    }
}

/// Asks for a password, twice when `confirm` is set; None when cancelled.
pub async fn ask_password(
    state: &SharedState,
    ctx: &egui::Context,
    window_title: &str,
    heading: &str,
    message: &str,
    confirm: bool,
    minimum: usize,
) -> Option<String> {
    let (sender, receiver) = oneshot::channel();
    state.lock().modal = Some(Modal::Password(PasswordModal {
        window_title: window_title.into(),
        heading: heading.into(),
        message: message.into(),
        confirm,
        minimum,
        password: String::new(),
        again: String::new(),
        error: String::new(),
        focused: false,
        reply: Some(sender),
    }));
    ctx.request_repaint();
    receiver.await.ok().flatten()
}

/// What Save does with the dialog's text: Err(problem) keeps it open, Ok(None) closes it without changes.
pub fn whitelist_changes(text: &str, current: &[String], configured: bool, picked: Vec<String>) -> Result<Option<Changes>, String> {
    let (entries, problem) = fail2ban::parse_whitelist(text);
    if let Some(problem) = problem {
        return Err(problem);
    }
    let same = entries.len() == current.len() && entries.iter().zip(current).all(|(a, b)| a.eq_ignore_ascii_case(b));
    let changed = !same || !configured;
    if !changed && picked.is_empty() {
        return Ok(None);
    }
    Ok(Some(Changes { whitelist: changed.then_some(entries), unban: picked }))
}

/// "Add my IP": the address on a new line, unless it is on the list already.
pub fn add_address(text: &str, ip: &str) -> String {
    let text = text.trim_end();
    if fail2ban::parse_whitelist(text).0.iter().any(|e| e == ip) {
        return text.to_string();
    }
    if text.is_empty() {
        ip.to_string()
    } else {
        format!("{text}\n{ip}")
    }
}

/// The problem with a password, or None. (PasswordDialog.Accept)
pub fn password_problem(password: &str, again: &str, confirm: bool, minimum: usize) -> Option<String> {
    if password.chars().count() < minimum {
        return Some(tf("Use at least {minimum} characters.", &[("minimum", &minimum.to_string())]));
    }
    if confirm && password != again {
        return Some(t("The two passwords are not the same.").into());
    }
    None
}

/// Draws the open dialog, if any.
pub fn show(ctx: &egui::Context, palette: &Palette, state: &SharedState) {
    let Some(mut modal) = state.lock().modal.take() else { return };
    let open = match &mut modal {
        Modal::Whitelist(dialog) => show_whitelist(ctx, palette, dialog),
        Modal::Password(dialog) => show_password(ctx, palette, dialog),
        Modal::Firewall(dialog) => show_firewall(ctx, palette, dialog),
    };
    if open {
        let mut s = state.lock();
        if s.modal.is_none() {
            s.modal = Some(modal);
        }
    }
}

fn frame(palette: &Palette) -> egui::Frame {
    widgets::card_frame(palette).inner_margin(egui::Margin::symmetric(26, 24))
}

/// True while it stays open.
fn show_whitelist(ctx: &egui::Context, palette: &Palette, dialog: &mut WhitelistModal) -> bool {
    let mut answer: Option<Option<Changes>> = None;
    let modal = egui::Modal::new(egui::Id::new("tools-whitelist")).frame(frame(palette)).show(ctx, |ui| {
        ui.set_width(548.0);
        ui.spacing_mut().item_spacing.y = 10.0;
        ui.label(RichText::new(&dialog.title).size(11.5).color(palette.subtle));
        ui.label(widgets::title_text(t("Whitelist and bans"), 20.0));
        widgets::text(ui, &dialog.status, 13.0);
        ui.label(RichText::new(t("Whitelist (never banned)")).size(12.0).strong().color(palette.muted));
        egui::ScrollArea::vertical().id_salt("whitelist-text").max_height(140.0).show(ui, |ui| {
            ui.add_sized(
                [ui.available_width(), 140.0],
                egui::TextEdit::multiline(&mut dialog.text)
                    .font(egui::TextStyle::Monospace)
                    .hint_text(t("One address or network per line, for example\n203.0.113.7\n192.168.1.0/24")),
            );
        });
        widgets::muted(ui, palette, t("IPv4, IPv6, or a network such as 192.168.1.0/24. Text after # is a comment."), 12.0);
        let label = match &dialog.client_ip {
            Some(ip) => tf("Add my IP ({ip})", &[("ip", ip)]),
            None => t("Add my IP").to_string(),
        };
        if widgets::button(ui, dialog.client_ip.is_some(), widgets::Look::Secondary, &label).clicked() {
            if let Some(ip) = &dialog.client_ip {
                dialog.text = add_address(&dialog.text, ip);
            }
        }
        ui.label(RichText::new(t("Banned now: tick to let in again")).size(12.0).strong().color(palette.muted));
        egui::ScrollArea::vertical().id_salt("whitelist-bans").max_height(180.0).show(ui, |ui| {
            if dialog.banned.is_empty() {
                ui.label(RichText::new(t("No address is banned right now.")).size(12.5).color(palette.subtle));
            }
            for (address, ticked) in &mut dialog.banned {
                let text = if dialog.client_ip.as_deref() == Some(address.as_str()) {
                    tf("{address} (this computer)", &[("address", address)])
                } else {
                    address.clone()
                };
                ui.checkbox(ticked, text);
            }
        });
        if !dialog.error.is_empty() {
            ui.label(RichText::new(&dialog.error).size(12.5).color(palette.error_text));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
            if ui.add(widgets::primary_button(t("Save"))).clicked() {
                let picked = dialog.banned.iter().filter(|(_, ticked)| *ticked).map(|(a, _)| a.clone()).collect();
                match whitelist_changes(&dialog.text, &dialog.current, dialog.configured, picked) {
                    Err(problem) => dialog.error = problem,
                    Ok(changes) => answer = Some(changes),
                }
            }
            if ui.add(widgets::secondary_button(t("Cancel"))).clicked() {
                answer = Some(None);
            }
        });
    });
    if answer.is_none() && modal.should_close() {
        answer = Some(None);
    }
    match answer {
        Some(changes) => {
            if let Some(reply) = dialog.reply.take() {
                let _ = reply.send(changes);
            }
            false
        }
        None => true,
    }
}

fn action_color(palette: &Palette, action: &str) -> egui::Color32 {
    match action {
        "deny" | "reject" => palette.error_text,
        "limit" => palette.warning_text,
        _ => palette.success_text,
    }
}

/// True while it stays open.
fn show_firewall(ctx: &egui::Context, palette: &Palette, dialog: &mut FirewallModal) -> bool {
    let mut answer: Option<Option<FirewallChanges>> = None;
    let modal = egui::Modal::new(egui::Id::new("tools-firewall")).frame(frame(palette)).show(ctx, |ui| {
        ui.set_width(720.0);
        ui.spacing_mut().item_spacing.y = 10.0;
        ui.label(RichText::new("ufw").size(11.5).color(palette.subtle));
        ui.label(widgets::title_text(t("Firewall rules"), 20.0));
        let mut status = if dialog.state.active { t("ufw is on.").to_string() } else { t("ufw is off: the rules take effect when Enable firewall switches it on.").to_string() };
        status += " ";
        status += t("ufw checks the rules from the top; the first one that matches decides. Deny and reject rules are put at the top.");
        widgets::text(ui, &status, 13.0);
        let client = dialog.state.client_ip.clone();
        let ssh_ports = dialog.state.ssh_ports.clone();
        egui::ScrollArea::vertical().id_salt("firewall-rules").max_height(260.0).show(ui, |ui| {
            if dialog.state.rules.is_empty() {
                ui.label(RichText::new(t("There are no rules yet.")).size(12.5).color(palette.subtle));
            }
            egui::Grid::new("firewall-grid").num_columns(5).spacing([14.0, 6.0]).striped(true).show(ui, |ui| {
                ui.label(RichText::new(t("Remove")).size(11.5).color(palette.subtle));
                ui.label(RichText::new(t("Action")).size(11.5).color(palette.subtle));
                ui.label(RichText::new(t("Port")).size(11.5).color(palette.subtle));
                ui.label(RichText::new(t("From")).size(11.5).color(palette.subtle));
                ui.label(RichText::new(t("Comment")).size(11.5).color(palette.subtle));
                ui.end_row();
                for (rule, ticked) in dialog.state.rules.iter().zip(dialog.remove.iter_mut()) {
                    let check = widgets::enabled_with(ui, rule.delete.is_some(), &mut *ticked, |ui, value| ui.add(egui::Checkbox::without_text(value)));
                    if rule.delete.is_none() {
                        check.on_disabled_hover_text(t("This rule has characters the app does not pass on: remove it in the SSH terminal (sudo ufw delete ...)."));
                    }
                    let mut action = rule.action.to_uppercase();
                    if !rule.incoming {
                        action += " OUT";
                    }
                    ui.label(RichText::new(action).size(12.0).strong().monospace().color(action_color(palette, &rule.action)));
                    let mut target = rule_target(rule);
                    if let Some(interface) = &rule.interface {
                        target += &format!(" ({interface})");
                    }
                    ui.label(RichText::new(target).size(12.5).monospace());
                    let from = match &rule.from {
                        Some(from) if client.as_deref().is_some_and(|c| aio_remote::firewall::network_contains(from, c)) => {
                            tf("{address} (this computer)", &[("address", from)])
                        }
                        Some(from) => from.clone(),
                        None => t("anywhere").into(),
                    };
                    ui.label(RichText::new(from).size(12.5).monospace());
                    let mut comment = rule.comment.clone().unwrap_or_default();
                    if let Some(owner) = rule.owner() {
                        comment = if comment.is_empty() { owner_label(owner).into() } else { format!("{comment}  ·  {}", owner_label(owner)) };
                    }
                    let ssh = ssh_ports.iter().any(|&p| rule.lets_ssh_in(p, client.as_deref()));
                    if ssh {
                        comment += &format!("  ·  {}", t("lets you in over SSH"));
                    }
                    ui.label(RichText::new(comment).size(12.0).color(palette.muted));
                    ui.end_row();
                }
                let mut drop = None;
                for (i, rule) in dialog.add.iter().enumerate() {
                    if ui.small_button("✕").on_hover_text(t("Do not add this rule")).clicked() {
                        drop = Some(i);
                    }
                    ui.label(RichText::new(rule.action.to_uppercase()).size(12.0).strong().monospace().color(action_color(palette, &rule.action)));
                    let target = match (rule.port.is_empty(), rule.protocol.is_empty()) {
                        (true, _) => t("every port").to_string(),
                        (false, false) => format!("{}/{}", rule.port, rule.protocol),
                        (false, true) => tf("{port} (TCP and UDP)", &[("port", &rule.port)]),
                    };
                    ui.label(RichText::new(target).size(12.5).monospace());
                    ui.label(RichText::new(if rule.from.is_empty() { t("anywhere").to_string() } else { rule.from.clone() }).size(12.5).monospace());
                    ui.label(RichText::new(format!("{}  ·  {}", rule.comment, t("new, added on Save"))).size(12.0).color(palette.success_text));
                    ui.end_row();
                }
                if let Some(i) = drop {
                    dialog.add.remove(i);
                }
            });
        });
        let removing = dialog.remove.iter().zip(&dialog.state.rules).filter(|(t, _)| **t).map(|(_, r)| r).collect::<Vec<_>>();
        if removing.iter().any(|r| matches!(r.owner(), Some(Owner::Cloudflare | Owner::Traefik))) {
            widgets::muted(ui, palette, t("The Web access step sets the rules for 80 and 443 again the next time it runs."), 12.0);
        }

        ui.label(RichText::new(t("Add a rule")).size(12.0).strong().color(palette.muted));
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("firewall-action").selected_text(dialog.draft.action.to_uppercase()).width(90.0).show_ui(ui, |ui| {
                for (value, label) in [("allow", "ALLOW"), ("limit", "LIMIT"), ("deny", "DENY"), ("reject", "REJECT")] {
                    ui.selectable_value(&mut dialog.draft.action, value.to_string(), label);
                }
            });
            ui.add(egui::TextEdit::singleline(&mut dialog.draft.port).hint_text(t("port, 80,443 or 27000:27015")).desired_width(170.0));
            let protocol = match dialog.draft.protocol.as_str() {
                "tcp" => "TCP",
                "udp" => "UDP",
                _ => t("TCP and UDP"),
            };
            egui::ComboBox::from_id_salt("firewall-protocol").selected_text(protocol).width(100.0).show_ui(ui, |ui| {
                ui.selectable_value(&mut dialog.draft.protocol, "tcp".to_string(), "TCP");
                ui.selectable_value(&mut dialog.draft.protocol, "udp".to_string(), "UDP");
                ui.selectable_value(&mut dialog.draft.protocol, String::new(), t("TCP and UDP"));
            });
            ui.add(egui::TextEdit::singleline(&mut dialog.draft.from).hint_text(t("from: anywhere, or an IP / network")).desired_width(200.0));
        });
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut dialog.draft.comment).hint_text(t("comment (optional)")).desired_width(300.0));
            if let Some(ip) = client.clone() {
                if ui.add(widgets::secondary_button(&tf("From my IP ({ip})", &[("ip", &ip)]))).clicked() {
                    dialog.draft.from = ip;
                }
            }
            if ui.add(widgets::secondary_button(t("Add"))).clicked() {
                let mut draft = dialog.draft.clone();
                draft.port = draft.port.trim().to_string();
                draft.from = draft.from.trim().to_string();
                draft.comment = draft.comment.trim().to_string();
                match draft.problem(&ssh_ports, client.as_deref()) {
                    Some(problem) => dialog.error = problem,
                    None => {
                        dialog.add.push(draft);
                        dialog.draft = empty_draft();
                        dialog.error.clear();
                    }
                }
            }
        });
        widgets::muted(
            ui,
            palette,
            t("ALLOW lets in, LIMIT lets in but blocks an address that tries 6 times in 30 seconds (for SSH), DENY drops, REJECT refuses. Empty port: every port (only with an address). MariaDB and the emulator's ports should stay closed."),
            12.0,
        );
        if !dialog.error.is_empty() {
            ui.label(RichText::new(&dialog.error).size(12.5).color(palette.error_text));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
            let cloudflare = dialog.state.cloudflare_rules();
            let sync = widgets::button(ui, cloudflare > 0, widgets::Look::Secondary, t("Sync Cloudflare IPs"))
                .on_hover_text(tf(
                    "Downloads Cloudflare's current IP ranges and makes the {count} Cloudflare rules for 80/443 equal to them: new ranges are added, ranges Cloudflare no longer uses are removed. Changes ticked or added here are saved first. The weekly Cloudflare refresh does the same.",
                    &[("count", &cloudflare.to_string())],
                ))
                .on_disabled_hover_text(t("The firewall has no Cloudflare rules: it lets everyone reach 80 and 443. Web access → behind Cloudflare sets up the Cloudflare rules."));
            if sync.clicked() {
                match firewall_changes(&dialog.state, &dialog.remove, &dialog.add) {
                    Err(problem) => dialog.error = problem,
                    Ok(changes) => {
                        let mut changes = changes.unwrap_or(FirewallChanges { remove: Vec::new(), add: Vec::new(), sync_cloudflare: false });
                        changes.sync_cloudflare = true;
                        answer = Some(Some(changes));
                    }
                }
            }
            if ui.add(widgets::primary_button(t("Save"))).clicked() {
                match firewall_changes(&dialog.state, &dialog.remove, &dialog.add) {
                    Err(problem) => dialog.error = problem,
                    Ok(changes) => answer = Some(changes),
                }
            }
            if ui.add(widgets::secondary_button(t("Cancel"))).clicked() {
                answer = Some(None);
            }
        });
    });
    if answer.is_none() && modal.should_close() {
        answer = Some(None);
    }
    match answer {
        Some(changes) => {
            if let Some(reply) = dialog.reply.take() {
                let _ = reply.send(changes);
            }
            false
        }
        None => true,
    }
}

fn password_field<'a>(value: &'a mut String, hint: &str) -> egui::TextEdit<'a> {
    egui::TextEdit::singleline(value)
        .password(true)
        .hint_text(hint.to_string())
        .font(egui::FontId::proportional(14.0))
        .desired_width(f32::INFINITY)
        .margin(egui::Margin::symmetric(12, 9))
}

fn show_password(ctx: &egui::Context, palette: &Palette, dialog: &mut PasswordModal) -> bool {
    let mut answer: Option<Option<String>> = None;
    let modal = egui::Modal::new(egui::Id::new("tools-password")).frame(frame(palette)).show(ctx, |ui| {
        ui.set_width(468.0);
        ui.spacing_mut().item_spacing.y = 10.0;
        ui.label(RichText::new(&dialog.window_title).size(11.5).color(palette.subtle));
        ui.label(widgets::title_text(&dialog.heading, 20.0));
        widgets::text(ui, &dialog.message, 13.0);
        let first = ui.add(password_field(&mut dialog.password, t("Password")));
        if !dialog.focused {
            first.request_focus();
            dialog.focused = true;
        }
        let mut enter = first.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        if dialog.confirm {
            let second = ui.add(password_field(&mut dialog.again, t("The same password again")));
            enter |= second.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        }
        if !dialog.error.is_empty() {
            ui.label(RichText::new(&dialog.error).size(12.5).color(palette.error_text));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
            let ok = ui.add(widgets::primary_button(t("OK"))).clicked();
            if ui.add(widgets::secondary_button(t("Cancel"))).clicked() {
                answer = Some(None);
            } else if ok || enter {
                match password_problem(&dialog.password, &dialog.again, dialog.confirm, dialog.minimum) {
                    Some(problem) => dialog.error = problem,
                    None => answer = Some(Some(dialog.password.clone())),
                }
            }
        });
    });
    if answer.is_none() && modal.should_close() {
        answer = Some(None);
    }
    match answer {
        Some(password) => {
            if let Some(reply) = dialog.reply.take() {
                let _ = reply.send(password);
            }
            false
        }
        None => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_without_changes_closes() {
        let current = vec!["203.0.113.7".to_string()];
        assert_eq!(whitelist_changes("203.0.113.7", &current, true, vec![]), Ok(None));
        // Not set up by the installer yet: the whitelist is saved even when it is the same.
        assert_eq!(
            whitelist_changes("203.0.113.7", &current, false, vec![]),
            Ok(Some(Changes { whitelist: Some(current.clone()), unban: vec![] }))
        );
        assert_eq!(
            whitelist_changes("203.0.113.7", &current, true, vec!["1.2.3.4".into()]),
            Ok(Some(Changes { whitelist: None, unban: vec!["1.2.3.4".into()] }))
        );
        let changed = whitelist_changes("203.0.113.7\n192.168.1.0/24", &current, true, vec![]).unwrap().unwrap();
        assert_eq!(changed.whitelist.unwrap().len(), 2);
        assert!(whitelist_changes("not an address", &current, true, vec![]).is_err());
    }

    #[test]
    fn add_my_ip_once() {
        assert_eq!(add_address("", "1.2.3.4"), "1.2.3.4");
        assert_eq!(add_address("10.0.0.1\n", "1.2.3.4"), "10.0.0.1\n1.2.3.4");
        assert_eq!(add_address("1.2.3.4", "1.2.3.4"), "1.2.3.4");
    }

    #[test]
    fn firewall_save() {
        let state = aio_remote::firewall::parse_state("ssh=22\nrule=limit 22/tcp\nrule=allow 8080\n");
        assert_eq!(firewall_changes(&state, &[false, false], &[]), Ok(None));
        assert!(firewall_changes(&state, &[true, false], &[]).is_err(), "the only SSH rule");
        assert_eq!(firewall_changes(&state, &[false, true], &[]), Ok(Some(FirewallChanges { remove: vec![1], add: vec![], sync_cloudflare: false })));
        assert_eq!(rule_target(&state.rules[0]), "22/tcp");
        assert_eq!(rule_target(&state.rules[1]), "8080 (TCP and UDP)");
    }

    #[test]
    fn password_checks() {
        assert_eq!(password_problem("short", "", false, 8).as_deref(), Some("Use at least 8 characters."));
        assert_eq!(password_problem("long enough", "other", true, 8).as_deref(), Some("The two passwords are not the same."));
        assert_eq!(password_problem("long enough", "long enough", true, 8), None);
        assert_eq!(password_problem("x", "", false, 1), None);
    }
}
