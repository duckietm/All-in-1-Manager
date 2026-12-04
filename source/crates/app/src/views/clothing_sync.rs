//! Sync clothing: catalog_clothing in line with the clothing furni (FurnitureData.json's customparams) and the
//! sellable sets of FigureData.json (see aio_remote::clothing_sync). The page shows what changes and what is wrong
//! first; only catalog_clothing is changed, its ids stay (users_clothing points at them).

use std::sync::Arc;

use aio_remote::clothing_sync::{self, ClothingPlan};
use aio_remote::{fail, furni_import, server_tools, Server};
use async_trait::async_trait;
use eframe::egui::{self, RichText};
use parking_lot::Mutex;

use crate::gui::icons::Icon;
use crate::gui::step::{InstallStep, Intro, StepOutcome, StepUi};
use crate::gui::theme::Palette;
use crate::gui::widgets::{self, ResultKind};
use crate::gui::wizard::Wizard;
use crate::gui::Shared;
use crate::i18n::{t, tf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum List {
    #[default]
    Changes,
    Unobtainable,
    Problems,
    Free,
}

struct Form {
    plan: Option<Arc<ClothingPlan>>,
    /// The files the check read: the sync reads them again and stops when they changed.
    figuredata: Option<Arc<serde_json::Value>>,
    furnidata: Option<Arc<serde_json::Value>>,
    database: String,
    backup: bool,
    restart: bool,
    list: List,
    filter: String,
    rows: Option<((List, String), Arc<Vec<Vec<String>>>)>,
}

impl Default for Form {
    fn default() -> Self {
        Self { plan: None, figuredata: None, furnidata: None, database: String::new(), backup: true, restart: true, list: List::Changes, filter: String::new(), rows: None }
    }
}

impl Form {
    fn rows(&mut self) -> Arc<Vec<Vec<String>>> {
        let key = (self.list, self.filter.trim().to_lowercase());
        if let Some((have, rows)) = &self.rows {
            if *have == key {
                return rows.clone();
            }
        }
        let matches = |row: &Vec<String>| key.1.is_empty() || row.iter().any(|c| c.to_lowercase().contains(&key.1));
        let mut rows: Vec<Vec<String>> = Vec::new();
        if let Some(p) = &self.plan {
            match self.list {
                List::Changes => {
                    rows.extend(p.inserts.iter().map(|(name, setid)| vec![t("add").to_string(), "".into(), name.clone(), "".into(), setid.clone()]));
                    rows.extend(p.updates.iter().map(|(id, name, from, to)| vec![t("change").to_string(), id.to_string(), name.clone(), from.clone(), to.clone()]));
                    rows.extend(p.deletes.iter().map(|(id, name, setid)| vec![t("remove (extra row)").to_string(), id.to_string(), name.clone(), setid.clone(), "".into()]));
                }
                List::Unobtainable => rows.extend(p.unobtainable.iter().map(|s| vec![s.id.to_string(), s.kind.clone(), s.gender.clone()])),
                List::Problems => {
                    rows.extend(p.missing_sets.iter().map(|(name, id)| vec![name.clone(), tf("set {id} is not in FigureData.json", &[("id", &id.to_string())])]));
                    rows.extend(p.unknown.iter().map(|name| vec![name.clone(), t("no set ids: FurnitureData.json has no customparams for it, and catalog_clothing no row").to_string()]));
                    rows.extend(p.unreadable.iter().map(|(id, name, setid)| vec![name.clone(), tf("row {id}: Polaris cannot read setid \"{setid}\"", &[("id", &id.to_string()), ("setid", setid)])]));
                    rows.extend(p.orphans.iter().map(|(id, name, setid)| vec![name.clone(), tf("row {id} ({setid}): no clothing furni of this name in items_base", &[("id", &id.to_string()), ("setid", setid)])]));
                    rows.extend(p.not_clothing.iter().map(|(name, interaction)| vec![name.clone(), tf("interaction_type is {interaction}, not clothing: it cannot be redeemed", &[("interaction", interaction)])]));
                    rows.extend(p.too_long.iter().map(|(name, setid)| vec![name.clone(), tf("{setid} is longer than the column (75): left out", &[("setid", setid)])]));
                }
                List::Free => rows.extend(p.free_sets.iter().map(|(name, id)| vec![name.clone(), id.to_string()])),
            }
        }
        rows.retain(matches);
        let rows = Arc::new(rows);
        self.rows = Some((key, rows.clone()));
        rows
    }
}

#[derive(Default, Clone)]
pub struct Output {
    pub changes: usize,
    pub safety_backup: Option<String>,
}

pub struct ClothingSyncStep {
    form: Arc<Mutex<Form>>,
    output: Mutex<Output>,
}

impl ClothingSyncStep {
    pub fn new() -> Self {
        Self { form: Arc::new(Mutex::new(Form::default())), output: Mutex::new(Output::default()) }
    }
}

impl Default for ClothingSyncStep {
    fn default() -> Self {
        Self::new()
    }
}

fn cell(ui: &mut egui::Ui, text: &str, width: f32, color: egui::Color32, strong: bool) {
    let mut text = RichText::new(text).size(12.5).color(color);
    if strong {
        text = text.strong();
    }
    ui.allocate_ui_with_layout(egui::vec2(width, 18.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.set_width(width);
        ui.add(egui::Label::new(text).truncate());
    });
}

fn table(ui: &mut egui::Ui, palette: &Palette, id: &str, widths: &[f32], header: &[&str], rows: &[Vec<String>]) {
    ui.horizontal(|ui| {
        for (title, width) in header.iter().zip(widths) {
            cell(ui, title, *width, palette.muted, true);
        }
    });
    egui::ScrollArea::vertical().id_salt(id).max_height(300.0).auto_shrink([false, true]).show_rows(ui, 18.0, rows.len(), |ui, range| {
        for row in &rows[range] {
            ui.horizontal(|ui| {
                for (text, width) in row.iter().zip(widths) {
                    cell(ui, text, *width, palette.text, false);
                }
            });
        }
    });
}

/// A JSON file of the server, downloaded into a temporary file and read.
async fn download_json(server: &dyn Server, path: &str) -> anyhow::Result<serde_json::Value> {
    let local = std::env::temp_dir().join(format!("all-in-1-json-{}-{}.json", std::process::id(), aio_core::config_dir::timestamp()));
    let downloaded = server.download(path, &local, &|_| {}).await;
    let bytes = std::fs::read(&local);
    let _ = std::fs::remove_file(&local);
    downloaded.map_err(|e| anyhow::anyhow!("{path}: {e}"))?;
    let bytes = bytes?;
    serde_json::from_slice(bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes)).map_err(|e| anyhow::anyhow!("{path}: {e}"))
}

#[async_trait]
impl InstallStep for ClothingSyncStep {
    fn title(&self) -> String {
        t("Sync clothing").into()
    }

    fn caption(&self) -> String {
        "catalog_clothing".into()
    }

    fn install_label(&self) -> String {
        t("Sync catalog_clothing").into()
    }

    fn rerun_label(&self) -> String {
        t("Sync catalog_clothing").into()
    }

    fn intro(&self) -> Intro {
        Intro {
            icon: Icon::Star,
            heading: t("Bring catalog_clothing in line").into(),
            description: tf(
                "A clothing furni (interaction clothing) gives its owner figure sets when it is redeemed: the emulator looks its name up in catalog_clothing. Which sets each furni gives is the customparams of its FurnitureData.json entry; only sets that are sellable in FigureData.json need it, the others everyone can wear. This reads {figuredata}, {furnidata} and the database, and shows what changes first.",
                &[("figuredata", &clothing_sync::figuredata_path()), ("furnidata", &aio_remote::offer_fix::furniture_data_path())],
            ),
            bullets: vec![
                t("Adds a row for every clothing furni that has none, corrects a setid that differs from FurnitureData.json (or that the emulator cannot read, such as \"3331, 3334\"), and removes extra rows of the same furni. The ids of the rows stay: players' redeemed clothing (users_clothing) points at them.").into(),
                t("Only reports: sellable sets no furni gives (nobody can get them), set ids FigureData.json does not have, furni whose sets are known nowhere, rows of furni the hotel does not have.").into(),
                tf("A backup of the database comes first ({folder}).", &[("folder", &server_tools::backup_directory())]),
            ],
            footnote: Some(t("Run it after an import of furniture or a new FigureData.json / FurnitureData.json; running it again changes nothing that is right.").into()),
        }
    }

    fn checks(&self) -> Vec<String> {
        vec![t("Check the database").into(), t("Backup and update").into(), t("Restart the emulator").into()]
    }

    fn options(&self, ui: &mut egui::Ui, palette: &Palette) {
        let mut form = self.form.lock();
        let form = &mut *form;
        let Some(plan) = form.plan.clone() else { return };
        let rows = form.rows();
        ui.add_space(8.0);
        ui.label(RichText::new(tf("What changes in {database}", &[("database", &form.database)])).size(14.0).strong());
        widgets::muted(
            ui,
            palette,
            &tf(
                "{furni} clothing furni, {rows} rows in catalog_clothing, {sets} sets in FigureData.json ({sellable} sellable): {inserts} rows added, {updates} corrected, {deletes} extra rows removed.",
                &[
                    ("furni", &plan.furni.to_string()),
                    ("rows", &plan.rows.to_string()),
                    ("sets", &plan.sets.to_string()),
                    ("sellable", &plan.sellable.to_string()),
                    ("inserts", &plan.inserts.len().to_string()),
                    ("updates", &plan.updates.len().to_string()),
                    ("deletes", &plan.deletes.len().to_string()),
                ],
            ),
            12.5,
        );
        let problems = plan.missing_sets.len() + plan.unknown.len() + plan.unreadable.len() + plan.orphans.len() + plan.not_clothing.len() + plan.too_long.len();
        ui.horizontal_wrapped(|ui| {
            for (list, label) in [
                (List::Changes, tf("Changes ({count})", &[("count", &plan.changes().to_string())])),
                (List::Unobtainable, tf("Sellable sets nobody can get ({count})", &[("count", &plan.unobtainable.len().to_string())])),
                (List::Problems, tf("To check ({count})", &[("count", &problems.to_string())])),
                (List::Free, tf("Not sellable: everyone has them ({count})", &[("count", &plan.free_sets.len().to_string())])),
            ] {
                ui.selectable_value(&mut form.list, list, RichText::new(label).size(12.5));
            }
            ui.add_space(12.0);
            ui.add(egui::TextEdit::singleline(&mut form.filter).hint_text(RichText::new(t("Search ...")).italics()).desired_width(180.0));
        });
        match form.list {
            List::Changes => table(ui, palette, "clothing_changes", &[130.0, 60.0, 220.0, 150.0, 150.0], &[t("What"), "id", "name", t("setid now"), t("New setid")], &rows),
            List::Unobtainable => table(ui, palette, "clothing_unobtainable", &[100.0, 100.0, 100.0], &[t("Set"), t("Type"), t("Gender")], &rows),
            List::Problems => table(ui, palette, "clothing_problems", &[220.0, 480.0], &["name", t("Problem")], &rows),
            List::Free => table(ui, palette, "clothing_free", &[260.0, 120.0], &["name", t("Set")], &rows),
        }
        if form.list == List::Unobtainable && !plan.unobtainable.is_empty() {
            widgets::muted(ui, palette, t("A sellable set can only be worn after redeeming a clothing furni that gives it. Give one a furni (its customparams in FurnitureData.json) or make it not sellable in FigureData.json."), 11.5);
        }
        if form.list == List::Free && !plan.free_sets.is_empty() {
            widgets::muted(ui, palette, t("These sets are not sellable in FigureData.json, so every player can wear them without the furni. The rows stay; they do no harm."), 11.5);
        }
        ui.add_space(8.0);
        ui.checkbox(&mut form.backup, t("Back up the database first"));
        widgets::muted(ui, palette, &tf("A full dump in {folder} before anything changes, to put back with Tools > Import full database. Off: faster, but nothing to go back to.", &[("folder", &server_tools::backup_directory())]), 11.5);
        ui.checkbox(&mut form.restart, t("Restart the emulator afterwards"));
        widgets::muted(ui, palette, t("The emulator reads catalog_clothing when it starts: players are disconnected for a moment. Off: restart it yourself later (Tools)."), 11.5);
    }

    fn validate(&self) -> Option<String> {
        let form = self.form.lock();
        let Some(plan) = &form.plan else { return Some(t("Nothing to sync: see the message above.").into()) };
        (plan.changes() == 0).then(|| t("catalog_clothing is in line already.").into())
    }

    async fn detect(&self, server: Arc<dyn Server>, ui: StepUi) -> anyhow::Result<bool> {
        self.form.lock().plan = None;
        super::item_fix::choose_database(server.as_ref(), &ui).await?;
        let (database, furni, rows) = clothing_sync::read(server.as_ref()).await?;
        let figuredata = Arc::new(download_json(server.as_ref(), &clothing_sync::figuredata_path()).await?);
        let furnidata = Arc::new(super::offer_fix::download_furnidata(server.as_ref()).await?);
        let plan = {
            let (figuredata, furnidata) = (figuredata.clone(), furnidata.clone());
            tokio::task::spawn_blocking(move || clothing_sync::plan(&figuredata, &furnidata, &furni, &rows)).await?
        };
        let (changes, unobtainable) = (plan.changes(), plan.unobtainable.len());
        {
            let mut form = self.form.lock();
            form.database = database.clone();
            form.plan = Some(Arc::new(plan));
            form.figuredata = Some(figuredata);
            form.furnidata = Some(furnidata);
            form.rows = None;
            form.list = if changes == 0 && unobtainable > 0 { List::Unobtainable } else { List::Changes };
        }
        if changes == 0 {
            let detail = if unobtainable == 0 {
                tf("{database}: every clothing furni gives the sets FurnitureData.json names.", &[("database", &database)])
            } else {
                tf("{count} sellable sets are given by no clothing furni: see the list below.", &[("count", &unobtainable.to_string())])
            };
            ui.detected(if unobtainable == 0 { ResultKind::Success } else { ResultKind::Warning }, t("catalog_clothing is in line already"), &detail);
            return Ok(true);
        }
        ui.detected(ResultKind::Info, &tf("{count} changes to catalog_clothing", &[("count", &changes.to_string())]), t("Check the list below first."));
        Ok(false)
    }

    async fn run(&self, server: Arc<dyn Server>, ui: StepUi) -> anyhow::Result<StepOutcome> {
        let log = ui.logger();
        let server = server.as_ref();
        let (plan, figuredata, furnidata, backup, restart) = {
            let form = self.form.lock();
            let (Some(plan), Some(figuredata), Some(furnidata)) = (form.plan.clone(), form.figuredata.clone(), form.furnidata.clone()) else { fail!("Nothing to sync.") };
            (plan, figuredata, furnidata, form.backup, form.restart)
        };
        log("> Reading FigureData.json, FurnitureData.json and the database again ...");
        let (database, furni, rows) = clothing_sync::read(server).await?;
        if download_json(server, &clothing_sync::figuredata_path()).await? != *figuredata || super::offer_fix::download_furnidata(server).await? != *furnidata {
            fail!("{}", t("FigureData.json or FurnitureData.json on the server changed since the check: go Back and open this page again."));
        }
        // The database may have changed too: the plan is worked out again, and must be the one the page showed.
        let again = clothing_sync::plan(&figuredata, &furnidata, &furni, &rows);
        if again.inserts != plan.inserts || again.updates != plan.updates || again.deletes != plan.deletes {
            fail!("{}", t("catalog_clothing or items_base changed since the check: go Back and open this page again."));
        }
        log(&format!("  {database}: {} rows, {} changes", rows.len(), plan.changes()));
        ui.done(&database);

        let folder = aio_core::InstallerSettings::load().assets_folder().join("Import_SQL");
        std::fs::create_dir_all(&folder)?;
        let stamp = aio_core::config_dir::timestamp();
        let local_sql = folder.join(format!("catalog_clothing_{stamp}.sql"));
        std::fs::write(&local_sql, clothing_sync::sql(&plan))?;
        log(&format!("  The SQL is kept in {}", local_sql.display()));
        let directory = server_tools::backup_directory();
        server.run_as_root(&format!("install -d -m 700 {directory}")).await?;
        let remote_sql = format!("{directory}/catalog-clothing-{stamp}.sql");
        server.upload(&local_sql, &remote_sql, &|_| {}).await?;
        let result = furni_import::import_with(server, &remote_sql, backup, &log).await?;
        let output = Output { changes: plan.changes(), safety_backup: Some(result.safety_backup).filter(|b| !b.is_empty()) };
        *self.output.lock() = output.clone();
        ui.done(&tf("{count} changes", &[("count", &output.changes.to_string())]));

        if restart {
            let stopped = server_tools::stop_emulator(server, &log).await?;
            if stopped {
                server_tools::start_emulator(server, &log).await?;
            }
            ui.done(if stopped { t("restarted") } else { t("not installed") });
        } else {
            ui.done(t("skipped"));
        }
        Ok(ui.succeeded(t("catalog_clothing is in line"), &tf("{count} changes. A redeemed clothing furni now gives the sets FurnitureData.json names.", &[("count", &output.changes.to_string())])))
    }
}

pub fn wizard(shared: &Shared) -> Wizard {
    let step = Arc::new(ClothingSyncStep::new());
    let finish_step = step.clone();
    Wizard::new(
        shared.runtime.clone(),
        &shared.ctx,
        &shared.dialogs,
        vec![step as Arc<dyn InstallStep>],
        false,
        Arc::new(move |info| {
            let output = finish_step.output.lock().clone();
            super::finished::clothing_sync(output.changes, output.safety_backup, info.steps)
        }),
        t("Clothing synced"),
        t("Completed"),
    )
}
