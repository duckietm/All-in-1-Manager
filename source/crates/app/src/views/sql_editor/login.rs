//! Asks for a MariaDB account for the SQL editor (DatabaseLoginDialog.cs). The opening task waits for the answer;
//! the view draws the dialog as a modal.

use aio_core::credentials::DatabaseCredentials;
use aio_remote::sql_session::SqlSession;
use aio_remote::Server;
use eframe::egui::{self, RichText};
use tokio::sync::oneshot;

use super::text;
use crate::gui::theme::Palette;
use crate::gui::{widgets, Shared};
use crate::i18n::{t, tf};

/// The account the dialog starts from when this computer has none saved.
pub const DEFAULT_USER: &str = "root";
pub const DEFAULT_PORT: u16 = 3306;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Login {
    pub user: String,
    pub password: String,
    pub port: u16,
    /// "Remember for this server": saved in configuration/database once the login works.
    pub remember: bool,
}

/// The dialog on screen.
pub struct Prompt {
    host: String,
    user: String,
    password: String,
    port: String,
    remember: bool,
    error: String,
    focus_password: bool,
    focused: bool,
    reply: Option<oneshot::Sender<Option<Login>>>,
}

impl Prompt {
    pub fn new(host: &str, initial: &Login, problem: Option<String>) -> (Self, oneshot::Receiver<Option<Login>>) {
        let (sender, receiver) = oneshot::channel();
        let prompt = Prompt {
            host: host.to_string(),
            user: initial.user.clone(),
            password: initial.password.clone(),
            port: initial.port.to_string(),
            remember: true,
            error: problem.unwrap_or_default(),
            focus_password: initial.password.is_empty(),
            focused: false,
            reply: Some(sender),
        };
        (prompt, receiver)
    }

    /// Draws the dialog; true when it closed (answered or cancelled).
    pub fn show(&mut self, ctx: &egui::Context, palette: &Palette) -> bool {
        let mut answer: Option<Option<Login>> = None;
        let modal = egui::Modal::new(egui::Id::new("sql-mariadb-login")).frame(widgets::card_frame(palette).inner_margin(egui::Margin::symmetric(26, 24))).show(ctx, |ui| {
            ui.set_width(468.0);
            ui.label(RichText::new(t("MariaDB login")).size(11.5).color(palette.subtle));
            ui.add_space(4.0);
            ui.label(widgets::title_text(t("Log in to MariaDB"), 20.0));
            ui.add_space(6.0);
            ui.label(RichText::new(tf(
                "The SQL editor connects through the SSH session to 127.0.0.1 on {host}, like HeidiSQL with an SSH tunnel. The installer's root password is in configuration/database when this computer installed MariaDB.",
                &[("host", &self.host)],
            )).size(13.0));
            ui.add_space(10.0);
            let mut enter = false;
            let mut escape = false;
            let mut field = |ui: &mut egui::Ui, response: egui::Response| {
                if response.lost_focus() {
                    enter |= ui.input(|i| i.key_pressed(egui::Key::Enter));
                    escape |= ui.input(|i| i.key_pressed(egui::Key::Escape));
                }
                response
            };
            let (user, port) = ui
                .horizontal(|ui| {
                    let port_width = 110.0;
                    let user = ui.add(egui::TextEdit::singleline(&mut self.user).hint_text(t("User")).font(egui::FontId::proportional(14.0)).margin(egui::Margin::symmetric(12, 9)).desired_width(ui.available_width() - port_width - 8.0));
                    let user = field(ui, user);
                    let port = ui.add(egui::TextEdit::singleline(&mut self.port).hint_text("3306").font(egui::FontId::proportional(14.0)).margin(egui::Margin::symmetric(12, 9)).desired_width(port_width - 24.0));
                    let port = field(ui, port);
                    (user, port)
                })
                .inner;
            ui.add_space(6.0);
            let password = ui.add(egui::TextEdit::singleline(&mut self.password).password(true).hint_text(t("Password")).font(egui::FontId::proportional(14.0)).margin(egui::Margin::symmetric(12, 9)).desired_width(f32::INFINITY));
            let password = field(ui, password);
            let _ = port;
            ui.add_space(6.0);
            ui.checkbox(&mut self.remember, t("Remember for this server"));
            if !self.focused {
                self.focused = true;
                if self.focus_password { password.request_focus() } else { user.request_focus() }
            }
            if !self.error.is_empty() {
                ui.add_space(6.0);
                ui.label(RichText::new(&self.error).size(12.5).color(palette.error_text));
            }
            ui.add_space(10.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let ok = ui.add(widgets::primary_button(t("Connect")).min_size(egui::vec2(96.0, 34.0))).clicked();
                let cancel = ui.add(widgets::secondary_button(t("Cancel")).min_size(egui::vec2(80.0, 34.0))).clicked();
                if cancel || escape {
                    answer = Some(None);
                } else if ok || enter {
                    match check(&self.user, &self.password, &self.port, self.remember) {
                        Ok(login) => answer = Some(Some(login)),
                        Err(problem) => self.error = problem.to_string(),
                    }
                }
            });
        });
        if answer.is_none() && modal.should_close() {
            answer = Some(None);
        }
        match answer {
            Some(answer) => {
                if let Some(reply) = self.reply.take() {
                    let _ = reply.send(answer);
                }
                true
            }
            None => false,
        }
    }
}

/// Call when the session opened: keeps a login from the dialog in configuration/database/<server>/mariadb.txt when
/// "Remember for this server" was ticked. A login that failed never gets here.
pub fn remember_sql_login(shared: &Shared, host: &str, login: &Login) {
    if !login.remember {
        return;
    }
    match aio_core::config_dir::remember_sql_login(host, &login.user, &login.password, login.port) {
        Ok(path) => shared.set_status(&tf("Saved in {path}", &[("path", &path.display().to_string())])),
        Err(error) => shared.set_status(&tf("Could not save the MariaDB login: {message}", &[("message", &error.to_string())])),
    }
}

/// The checks of Accept: a user, and a port from 1 to 65535.
pub fn check(user: &str, password: &str, port: &str, remember: bool) -> Result<Login, &'static str> {
    if user.trim().is_empty() {
        return Err(t("Enter a user, such as root."));
    }
    match port.trim().parse::<u16>() {
        Ok(number) if number >= 1 => Ok(Login { user: user.trim().to_string(), password: password.to_string(), port: number, remember }),
        _ => Err(t("The port is a number from 1 to 65535.")),
    }
}

/// The account to start from, and the note to put in the dialog when there is a reason to open it: the login this
/// computer saved for the server, else root on 3306. `remember` starts false: only the dialog's own tick box turns
/// it on, so a saved login that is reused is never written back.
pub fn saved_or_default(saved: Option<&DatabaseCredentials>) -> (Login, Option<String>) {
    let login = Login {
        user: saved.map(|s| s.root_user.clone()).filter(|u| !u.is_empty()).unwrap_or_else(|| DEFAULT_USER.into()),
        password: saved.map(|s| s.root_password.clone()).unwrap_or_default(),
        port: saved.map(|s| s.port).filter(|p| *p > 0).unwrap_or(DEFAULT_PORT),
        remember: false,
    };
    let problem = saved
        .is_none()
        .then(|| t("No saved MariaDB password for this server on this computer: enter an account.").to_string());
    (login, problem)
}

/// What the dialog says after a login did not open. An account MariaDB refused is the user's to correct; anything
/// else is about reaching the server at all, so the message names the port it tried.
pub fn failure(login: &Login, message: &str) -> String {
    if text::is_access_denied(message) {
        tf("MariaDB refused {user}: {message}", &[("user", &login.user), ("message", message)])
    } else {
        tf("Could not reach MariaDB on 127.0.0.1:{port} of the server: {message}", &[("port", &login.port.to_string()), ("message", message)])
    }
}

/// How a login ended.
pub enum Outcome {
    /// Logged in; the session is the caller's.
    Open(SqlSession),
    /// The user closed the dialog. The view should offer the login again rather than show an error.
    Cancelled,
    /// The view was gone before the dialog could be shown (a newer generation, or the page was left).
    Gone,
}

/// The login every view that reads the hotel database does: the saved account first, the dialog when there is none
/// or `ask_first` asks for it, and the dialog again after each failure until a session opens or the user closes it.
///
/// The view keeps its own state through two closures, so this holds none of it: `show` puts the dialog on the view
/// and answers false when the view is no longer there, `say` writes the subtitle while it works. A `dry_run` server
/// has no database behind its port forward, so the login fails instead of connecting.
pub async fn log_in(
    server: &dyn Server,
    shared: &Shared,
    host: &str,
    ask_first: bool,
    dry_run: bool,
    mut show: impl FnMut(Prompt) -> bool,
    mut say: impl FnMut(String),
) -> Outcome {
    let saved = aio_core::config_dir::load_sql_login(host);
    let (mut login, mut problem) = saved_or_default(saved.as_ref());
    let mut ask = ask_first || saved.is_none();
    loop {
        if ask {
            let (prompt, answer) = Prompt::new(host, &login, problem.take());
            if !show(prompt) {
                return Outcome::Gone;
            }
            match answer.await.ok().flatten() {
                Some(entered) => login = entered,
                None => return Outcome::Cancelled,
            }
        }
        say(tf("Connecting to MariaDB as {user} ...", &[("user", &login.user)]));
        let opened = if dry_run {
            Err(anyhow::anyhow!(t("Dry run: there is no MariaDB to connect to.").to_string()))
        } else {
            SqlSession::open(server, &login.user, &login.password, login.port).await
        };
        match opened {
            Ok(session) => {
                remember_sql_login(shared, host, &login);
                return Outcome::Open(session);
            }
            Err(error) => {
                problem = Some(failure(&login, &error.to_string()));
                ask = true;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks() {
        assert_eq!(check(" ", "x", "3306", true), Err("Enter a user, such as root."));
        assert_eq!(check("root", "x", "0", true), Err("The port is a number from 1 to 65535."));
        assert_eq!(check("root", "x", "70000", true), Err("The port is a number from 1 to 65535."));
        assert_eq!(check("root", "x", "abc", true), Err("The port is a number from 1 to 65535."));
        assert_eq!(check(" root ", "p w", "3307", true), Ok(Login { user: "root".into(), password: "p w".into(), port: 3307, remember: true }));
        assert!(!check("root", "", "3306", false).unwrap().remember);
    }

    fn saved(root_user: &str, root_password: &str, port: u16) -> DatabaseCredentials {
        DatabaseCredentials {
            host: "h".into(),
            port,
            database: "hotel".into(),
            root_user: root_user.into(),
            root_password: root_password.into(),
            cms_user: String::new(),
            cms_password: String::new(),
            emulator_user: String::new(),
            emulator_password: String::new(),
        }
    }

    #[test]
    fn with_nothing_saved_the_dialog_opens_on_root_and_says_why() {
        let (login, problem) = saved_or_default(None);
        assert_eq!(login.user, "root");
        assert_eq!(login.port, 3306);
        assert!(login.password.is_empty());
        assert!(problem.is_some());
    }

    #[test]
    fn a_saved_login_is_used_as_it_is_and_needs_no_note() {
        let (login, problem) = saved_or_default(Some(&saved("admin", "secret", 3307)));
        assert_eq!((login.user.as_str(), login.password.as_str(), login.port), ("admin", "secret", 3307));
        assert_eq!(problem, None);
    }

    #[test]
    fn an_empty_user_or_a_zero_port_in_the_file_falls_back() {
        // mariadb.txt can hold a line that was never filled in; the dialog still opens on something that can work.
        let (login, _) = saved_or_default(Some(&saved("", "secret", 0)));
        assert_eq!((login.user.as_str(), login.port), ("root", 3306));
    }

    #[test]
    fn a_reused_login_is_never_written_back() {
        // Only the dialog's tick box turns remembering on: opening with the saved login must not rewrite the file.
        assert!(!saved_or_default(Some(&saved("admin", "secret", 3307))).0.remember);
        assert!(!saved_or_default(None).0.remember);
    }

    #[test]
    fn a_refused_account_and_an_unreachable_server_say_different_things() {
        let login = Login { user: "admin".into(), password: "x".into(), port: 3307, remember: false };
        let refused = failure(&login, "Access denied for user 'admin'@'localhost'");
        assert!(refused.contains("admin"), "{refused}");
        assert!(!refused.contains("3307"), "a refused account is not about the port: {refused}");
        let unreachable = failure(&login, "connection refused");
        assert!(unreachable.contains("3307"), "{unreachable}");
    }

    #[test]
    fn remember_is_on_by_default() {
        let initial = Login { user: "root".into(), password: String::new(), port: 3306, remember: false };
        assert!(Prompt::new("h", &initial, None).0.remember);
    }
}
