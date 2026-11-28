//! The Merge a rip tab: a folder of the Catalogue ripper fitted into the hotel's catalogue (normal and Builders Club).
//! Pages with the same path are joined (only offers are added there), the others go under "Imported from <hotel>",
//! offers whose furni the page already sells are skipped (`aio_catalog_rip::merge_plan`). In the same preview, the
//! furni interactions the rip's furni should have, from the owner's bundles (`aio_remote::catalog_merge`), only when
//! asked for and never for a furni placed or in an inventory. An offer is left out when the source furnidata does not
//! name its furni, when items_base has the name twice and the hotel's FurnitureData does not tell which row is right,
//! or when the hotel's client could not show it (not in its FurnitureData, no bundle on the server). Apply makes a
//! backup of the catalogue and items_base on the server first and writes it all in one transaction, recorded in the
//! history so it can be undone there; with neither it refuses.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use aio_catalog_rip::furnidata::Furnidata;
use aio_catalog_rip::manager::ManagerStats;
use aio_catalog_rip::{Exclusion, MergeTarget, RipOptions};
use aio_remote::catalog_merge;
use aio_remote::Server;
use eframe::egui::{self, RichText};

use super::{small, Action, Ctl, State, Status};
use crate::gui::dialogs::Choice;
use crate::gui::theme::Palette;
use crate::gui::widgets;
use crate::i18n::{t, tf};
use crate::views::catalog_rip::SessionItems;

/// The tab's fields and the merge previewed.
#[derive(Default)]
pub(super) struct MergeTool {
    /// The rip folder, as typed or chosen.
    pub folder: String,
    /// The bundled/furniture folder (the setting), read once.
    pub furniture: Option<String>,
    /// The source hotel's FurnitureData.json on this computer (empty: the one the rip recorded is downloaded).
    pub source_furnidata: String,
    /// A copy of the hotel's own FurnitureData.json on this computer (empty: the server's is read).
    pub target_furnidata: String,
    /// Match furni the source furnidata does not name by sprite id (off: they are left out).
    pub sprite_fallback: bool,
    /// Also give the merge's furni the interaction their bundle says (off: interactions are not touched).
    pub fix_interactions: bool,
    pub preview: Option<MergePreview>,
}

/// A merge read and worked out; nothing is written yet.
pub(super) struct MergePreview {
    pub folder: PathBuf,
    pub hotel: String,
    pub stats: ManagerStats,
    pub notes: Vec<String>,
    pub checked_interactions: bool,
    pub result: catalog_merge::Preview,
    /// A backup can be made on the server before Apply (there is an SSH session).
    pub can_backup: bool,
}

impl MergePreview {
    /// Apply is allowed: something undoes it (the history, or the backup made first).
    fn undoable(&self) -> bool {
        self.result.history || self.can_backup
    }
}

impl MergeTool {
    pub fn furniture(&mut self) -> &mut String {
        self.furniture.get_or_insert_with(|| aio_core::settings::InstallerSettings::load().merge_furniture.unwrap_or_default())
    }

    /// The bundled/furniture folder to read interactions from: None unless "Also fix interactions" is ticked.
    fn interaction_folder(&mut self) -> Option<PathBuf> {
        if !self.fix_interactions {
            return None;
        }
        Some(PathBuf::from(self.furniture().trim())).filter(|f| !f.as_os_str().is_empty())
    }

    /// Fills the source FurnitureData.json from the rip's place when it is empty and a retro download has one there.
    fn prefill_source(&mut self, rip: &Path) {
        if self.source_furnidata.trim().is_empty() {
            if let Some(file) = retro_furnidata(rip) {
                self.source_furnidata = file.display().to_string();
            }
        }
    }
}

/// The FurnitureData.json of a Nitro retro download next to a rip saved in it: `custom/<name>/catalogue/<rip>` has
/// `custom/<name>/gamedata/config/FurnitureData.json`.
pub(super) fn retro_furnidata(rip: &Path) -> Option<PathBuf> {
    let file = rip.parent()?.parent()?.join("gamedata").join("config").join("FurnitureData.json");
    file.is_file().then_some(file)
}

/// Saves the bundled/furniture folder setting.
fn save_furniture(folder: &str) {
    let mut settings = aio_core::settings::InstallerSettings::load();
    let value = Some(folder.trim().to_string()).filter(|f| !f.is_empty());
    if settings.merge_furniture != value {
        settings.merge_furniture = value;
        let _ = settings.save();
    }
}

impl State {
    /// Opens the tab with this rip folder, to preview as soon as the database is open (the ripper's "Import into the
    /// hotel").
    pub(super) fn open_merge(&mut self, folder: PathBuf) {
        self.tab = super::Tab::Merge;
        self.merge.folder = folder.display().to_string();
        self.merge.prefill_source(&folder);
        self.merge.preview = None;
        self.pending_merge = Some(folder);
    }
}

impl Ctl {
    pub(super) async fn pick_rip(self) {
        let Some(folder) = rfd::AsyncFileDialog::new().set_title(t("Choose the rip folder")).pick_folder().await else { return };
        let folder = folder.path().to_path_buf();
        {
            let mut state = self.lock();
            state.merge.folder = folder.display().to_string();
            state.merge.prefill_source(&folder);
        }
        self.preview_merge(folder).await;
    }

    /// Chooses the source hotel's FurnitureData.json (`source`) or a copy of the hotel's own.
    pub(super) async fn pick_merge_furnidata(self, source: bool) {
        let title = if source { t("The source hotel's FurnitureData.json") } else { t("Your hotel's FurnitureData.json") };
        let Some(file) = rfd::AsyncFileDialog::new().set_title(title).add_filter("FurnitureData", &["json", "xml"]).pick_file().await else { return };
        let file = file.path().display().to_string();
        let mut state = self.lock();
        if source {
            state.merge.source_furnidata = file;
        } else {
            state.merge.target_furnidata = file;
        }
        state.merge.preview = None;
    }

    pub(super) async fn pick_furniture(self) {
        let Some(folder) = rfd::AsyncFileDialog::new().set_title(t("Your bundled/furniture folder")).pick_folder().await else { return };
        let folder = folder.path().display().to_string();
        save_furniture(&folder);
        let mut state = self.lock();
        state.merge.furniture = Some(folder);
        state.merge.preview = None;
    }

    /// Reads the hotel's catalogue and items_base, merges the rip into it and shows what would change.
    pub(super) async fn preview_merge(self, folder: PathBuf) {
        let Some((generation, session, database)) = self.session() else { return };
        let (furniture, source, target, sprite_fallback) = {
            let mut state = self.lock();
            let furniture = state.merge.furniture().trim().to_string();
            save_furniture(&furniture);
            state.merge.prefill_source(&folder);
            let file = |text: &str| Some(PathBuf::from(text.trim())).filter(|f| !f.as_os_str().is_empty());
            let (source, target) = (file(&state.merge.source_furnidata), file(&state.merge.target_furnidata));
            (state.merge.interaction_folder(), source, target, state.merge.sprite_fallback)
        };
        if state_fix_without_folder(&furniture, self.lock().merge.fix_interactions) {
            self.with(generation, |s| s.status = Status::error(t("Choose your bundled/furniture folder to fix interactions, or untick \"Also fix interactions\".").into()));
            return;
        }
        if let Some(folder) = furniture.as_ref().filter(|f| !f.is_dir()) {
            let text = tf("{folder} is not a folder: choose your bundled/furniture folder, or untick \"Also fix interactions\".", &[("folder", &folder.display().to_string())]);
            self.with(generation, |s| s.status = Status::error(text));
            return;
        }
        if let Some(file) = [&source, &target].into_iter().flatten().find(|f| !f.is_file()) {
            self.with(generation, |s| s.status = Status::error(tf("{file} is not a file.", &[("file", &file.display().to_string())])));
            return;
        }
        self.with(generation, |s| {
            s.busy = true;
            s.merge.preview = None;
            s.status = Status::ok(t("Reading the hotel's catalogue and items_base, then merging the rip ...").into());
        });
        let server = self.shared.session();
        let target = merge_target(server.clone(), target.as_deref(), sprite_fallback).await;
        let result = merge(session, &database, &folder, source.as_deref(), &target, furniture.as_deref()).await.map(|mut preview| {
            preview.can_backup = server.is_some();
            preview
        });
        self.with(generation, |s| {
            s.busy = false;
            match result {
                Ok(preview) => {
                    s.status = Status::ok(tf(
                        "{changes} catalogue changes and {interactions} interaction changes. Check them, then Apply.",
                        &[("changes", &preview.result.changes.len().to_string()), ("interactions", &preview.result.interactions.len().to_string())],
                    ));
                    s.merge.preview = Some(preview);
                }
                Err(error) => s.status = Status::error(tf("The rip cannot be merged: {error}", &[("error", &format!("{error:#}"))])),
            }
        });
    }

    /// Asks first, then writes the previewed merge.
    pub(super) async fn apply_merge(self) {
        let Some((generation, session, database)) = self.session() else { return };
        let Some((hotel, changes, interactions, history)) =
            self.lock().merge.preview.as_ref().map(|p| (p.hotel.clone(), p.result.changes.len(), p.result.interactions.len(), p.result.history))
        else {
            return;
        };
        let server = self.shared.session();
        if !history && server.is_none() {
            self.with(generation, |s| s.status = Status::error(t("Neither the catalogue history nor a backup can undo this merge (no SSH session for the backup): nothing was written.").into()));
            return;
        }
        let options = vec![Choice::new(t("Apply"), t("Write the changes to the hotel database."), true).primary(), Choice::new(t("Cancel"), t("Change nothing."), false)];
        let mut message = tf(
            "{changes} pages and offers are created and {interactions} furni interactions changed, in one go. Your own pages and offers are not changed.",
            &[("changes", &changes.to_string()), ("interactions", &interactions.to_string())],
        );
        if interactions > 0 {
            message.push(' ');
            message.push_str(t("Publish afterwards: it also makes the emulator load the furni again, so the new interactions count."));
        }
        message.push(' ');
        message.push_str(t("A backup of the catalogue and items_base is made on the server first."));
        message.push(' ');
        message.push_str(if history { t("It is recorded in the history, so it can be undone there.") } else { t("This database has no catalogue history: only the backup can undo it.") });
        if !self.shared.dialogs.choose(t("Merge a rip"), &hotel, &message, false, options).await {
            return;
        }
        let Some(preview) = self.lock().merge.preview.take() else { return };
        self.with(generation, |s| {
            s.busy = true;
            s.status = Status::ok(t("Making a backup of the catalogue and items_base on the server ...").into());
        });
        let backup = match &server {
            Some(server) => catalog_merge::backup(&**server).await.map_err(|e| format!("{e:#}")),
            None => Err(t("no SSH session").to_string()),
        };
        if let Err(problem) = catalog_merge::may_apply(history, &backup) {
            self.with(generation, |s| {
                s.busy = false;
                s.status = Status::error(tf("The merge was not applied: {problem}", &[("problem", &problem)]));
                s.merge.preview = Some(preview);
            });
            return;
        }
        let summary = format!("Merge of {}: {} pages and offers, {} furni interactions", preview.hotel, changes, interactions);
        let result = catalog_merge::apply(&session, &database, &preview.result, &summary).await;
        let backup_text = match &backup {
            Ok(b) => tf("Backup before the merge: {catalogue} and {items} on the server.", &[("catalogue", &b.catalogue), ("items", &b.items_base)]),
            Err(problem) => tf("No backup was made ({problem}): the history undoes it.", &[("problem", problem)]),
        };
        self.with(generation, |s| {
            s.busy = false;
            match result {
                Ok(()) => {
                    s.unpublished = true;
                    s.history = None;
                    if interactions > 0 {
                        s.items_unpublished = true;
                        s.status = Status::ok(tf(
                            "The rip of {hotel} is merged. Publish to show it in the hotel: Publish also makes the emulator load the furni again, so the new interactions count (else restart the emulator).",
                            &[("hotel", &preview.hotel)],
                        ));
                    } else {
                        s.status = Status::ok(tf("The rip of {hotel} is merged. Publish to show it in the hotel.", &[("hotel", &preview.hotel)]));
                    }
                    s.status = Status::ok(format!("{} {backup_text}", s.status.text));
                }
                Err(error) => {
                    s.status = Status::error(format!("{error} {backup_text}"));
                    s.merge.preview = Some(preview);
                }
            }
        });
    }
}

/// "Also fix interactions" is ticked without a bundled/furniture folder.
fn state_fix_without_folder(furniture: &Option<PathBuf>, fix_interactions: bool) -> bool {
    fix_interactions && furniture.is_none()
}

/// What the merge checks each offer against: the hotel's FurnitureData (`local`, else the server's) and the bundles in
/// the server's furniture folder; what cannot be read is None (the preview says so).
async fn merge_target(server: Option<Arc<dyn Server>>, local: Option<&Path>, sprite_fallback: bool) -> MergeTarget {
    let furnidata = match (local, &server) {
        (Some(file), _) => std::fs::read_to_string(file).ok().and_then(|text| Furnidata::parse(&text).ok()),
        (None, Some(server)) => {
            let bytes = server.read_file(&aio_remote::octane::furnidata(), 256 << 20).await.ok().flatten();
            bytes.and_then(|b| Furnidata::parse(&String::from_utf8_lossy(&b)).ok())
        }
        (None, None) => None,
    };
    let bundles = match &server {
        Some(server) => catalog_merge::furniture_bundles(&**server).await.ok().filter(|b| !b.is_empty()),
        None => None,
    };
    MergeTarget { furnidata, bundles, sprite_fallback }
}

/// The merge of the rip in `folder` into the hotel's catalogue, previewed. `source`: the source hotel's furnidata file
/// (None: the one the rip recorded).
async fn merge(
    session: Arc<aio_remote::sql_session::SqlSession>,
    database: &str,
    folder: &Path,
    source: Option<&Path>,
    target: &MergeTarget,
    furniture: Option<&Path>,
) -> anyhow::Result<MergePreview> {
    let items = SessionItems { session: session.clone(), database: database.to_string() };
    let log = |_: &str| {};
    let options = RipOptions { use_furnidata: true, furnidata_url: source.map(|f| f.display().to_string()), ..RipOptions::default() };
    let plan = aio_catalog_rip::merge_plan_with(folder, &options, &items, target, &log).await?;
    let result = catalog_merge::preview(&session, database, &plan.text, &plan.items, furniture).await?;
    Ok(MergePreview { folder: folder.to_path_buf(), hotel: plan.hotel, stats: plan.stats, notes: plan.notes, checked_interactions: furniture.is_some(), result, can_backup: false })
}

/// What an exclusion reason says in the preview.
fn exclusion_label(why: Exclusion) -> &'static str {
    match why {
        Exclusion::NoClassName => t("not named by the source furnidata"),
        Exclusion::DuplicateName => t("name twice in items_base, the right row unknown"),
        Exclusion::NotInFurnidata => t("not in your FurnitureData (invisible in the client)"),
        Exclusion::NoBundle => t("no bundle on the server (invisible in the client)"),
    }
}

fn change_rows(ui: &mut egui::Ui, palette: &Palette, changes: &[aio_remote::catalog_journal::Change]) {
    for change in changes.iter().take(400) {
        ui.horizontal_wrapped(|ui| {
            if change.entity.builders {
                ui.label(RichText::new("BC").size(11.0).strong().color(egui::Color32::from_rgb(226, 132, 10)));
            }
            let what = if change.entity.page { t("Page") } else { t("Offer") };
            ui.label(RichText::new(format!("{what} #{} {}", change.entity.id, change.name())).size(12.0).strong());
            ui.label(RichText::new(&change.operation).size(11.0).monospace().color(palette.muted));
        });
    }
    if changes.len() > 400 {
        widgets::muted(ui, palette, &tf("... and {count} more.", &[("count", &(changes.len() - 400).to_string())]), 11.5);
    }
}

fn lines(ui: &mut egui::Ui, palette: &Palette, list: &[&String]) {
    for line in list.iter().take(400) {
        ui.label(RichText::new(line.as_str()).size(11.5).monospace().color(palette.muted));
    }
    if list.len() > 400 {
        widgets::muted(ui, palette, &tf("... and {count} more.", &[("count", &(list.len() - 400).to_string())]), 11.5);
    }
}

/// The Merge a rip tab.
pub(super) fn show(ui: &mut egui::Ui, palette: &Palette, s: &mut State, actions: &mut Vec<Action>) {
    let busy = s.busy;
    let ready = s.session.is_some() && !busy;
    ui.label(widgets::title_text(t("Merge a rip"), 17.0));
    widgets::muted(
        ui,
        palette,
        t("Fits a catalogue copied with the Catalogue ripper into this hotel's catalogue, normal and Builders Club: a ripped page with the same path as one of yours (the same captions from the root) is joined, and only offers are added to it; the other pages go under a new page \"Imported from <hotel>\"; an offer whose furni that page already sells is skipped. Your own pages and offers are never changed. Merging the same rip again adds nothing."),
        12.0,
    );
    ui.add_space(6.0);
    egui::Grid::new("catalog-merge-options").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
        ui.label(t("Rip folder"));
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut s.merge.folder).hint_text(t("The folder the ripper saved (with packets/)")).desired_width(420.0));
            if ui.add_enabled(ready, small(t("Choose ..."))).clicked() {
                actions.push(Action::PickRip);
            }
        });
        ui.end_row();
        let hint = t("The FurnitureData.json of the hotel the rip comes from (a Nitro retro download has it in gamedata/config): the rip's furni are matched by its class names. Empty: the one the rip recorded is downloaded. Without it the merge refuses.");
        ui.label(t("Source FurnitureData.json (local file)")).on_hover_text(hint);
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut s.merge.source_furnidata).hint_text(t("Empty: the one the rip recorded")).desired_width(420.0)).on_hover_text(hint);
            if ui.add_enabled(!busy, small(t("Choose ..."))).on_hover_text(hint).clicked() {
                actions.push(Action::PickMergeFurnidata(true));
            }
        });
        ui.end_row();
        let hint = t("Optional. A copy of your hotel's FurnitureData.json on this computer. Empty: the server's is read. Offers whose furni your client cannot show are left out.");
        ui.label(t("Your FurnitureData.json")).on_hover_text(hint);
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut s.merge.target_furnidata).hint_text(t("Empty: read from the server")).desired_width(420.0)).on_hover_text(hint);
            if ui.add_enabled(!busy, small(t("Choose ..."))).on_hover_text(hint).clicked() {
                actions.push(Action::PickMergeFurnidata(false));
            }
        });
        ui.end_row();
        ui.label("");
        let hint = t("Off: an offer whose furni the source furnidata does not name is left out. On: it is matched with your items_base by sprite id, which sells the wrong furni whenever the two hotels number their furni differently.");
        ui.checkbox(&mut s.merge.sprite_fallback, RichText::new(t("Match furni the source furnidata does not name by sprite id (risky)")).color(palette.error_text)).on_hover_text(hint);
        ui.end_row();
        ui.label("");
        let hint = t("Off: no furni interaction is changed. On: furni whose interaction is 'default' get the one their bundle's logic gives, never a furni that is placed in a room or in an inventory.");
        ui.checkbox(&mut s.merge.fix_interactions, t("Also fix interactions")).on_hover_text(hint);
        ui.end_row();
        if s.merge.fix_interactions {
            let hint = t("Your hotel's bundled/furniture folder on this computer (the .nitro or .hab files, as in Nitro-Files): the furni interactions are read from it.");
            ui.label(t("Furniture bundles")).on_hover_text(hint);
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(s.merge.furniture()).desired_width(420.0)).on_hover_text(hint);
                if ui.add_enabled(!busy, small(t("Choose ..."))).on_hover_text(hint).clicked() {
                    actions.push(Action::PickMergeFurniture);
                }
            });
            ui.end_row();
        }
    });
    ui.add_space(4.0);
    let folder = PathBuf::from(s.merge.folder.trim());
    ui.horizontal(|ui| {
        if ui.add_enabled(ready && !s.merge.folder.trim().is_empty(), widgets::primary_button(t("Preview the merge"))).clicked() {
            actions.push(Action::PreviewMerge(folder.clone()));
        }
        let file = folder.join("catalog_manager.sql");
        let hint = t("The catalog_manager.sql the ripper wrote, in the mode it was written with: a file made in Replace mode deletes your whole catalogue first. The import preview shows every change.");
        if ui.add_enabled(ready && file.is_file(), small(t("Import catalog_manager.sql as written ..."))).on_hover_text(hint).on_disabled_hover_text(hint).clicked() {
            actions.push(Action::ImportFile(file));
        }
    });
    if s.session.is_none() {
        widgets::muted(ui, palette, t("Log in to MariaDB first."), 12.0);
    }
    let mut cancel = false;
    if let Some(preview) = &s.merge.preview {
        ui.add_space(8.0);
        widgets::card_frame(palette).inner_margin(10).corner_radius(8).show(ui, |ui| {
            ui.set_width(ui.available_width());
            preview_card(ui, palette, preview, busy, actions, &mut cancel);
        });
    }
    if cancel {
        s.merge.preview = None;
    }
}

fn preview_card(ui: &mut egui::Ui, palette: &Palette, preview: &MergePreview, busy: bool, actions: &mut Vec<Action>, cancel: &mut bool) {
    ui.label(RichText::new(tf("The rip of {hotel}", &[("hotel", &preview.hotel)])).size(13.5).strong());
    ui.label(RichText::new(preview.folder.display().to_string()).size(11.5).color(palette.muted));
    let merge = preview.stats.merge.clone().unwrap_or_default();
    let left = preview.stats.offers_unresolved + preview.stats.offers_without_products;
    ui.label(
        RichText::new(tf(
            "{joined} ripped pages joined to yours, {new} new pages (under \"Imported from {hotel}\"), {added} offers added, {skipped} offers skipped (that page already sells their furni), {left} offers left out (their furni is not in items_base).",
            &[
                ("joined", &merge.joined_pages.to_string()),
                ("new", &merge.new_pages.to_string()),
                ("hotel", &preview.hotel),
                ("added", &merge.offers_added.to_string()),
                ("skipped", &merge.offers_skipped.to_string()),
                ("left", &left.to_string()),
            ],
        ))
        .size(12.5),
    );
    if !preview.stats.note.is_empty() {
        widgets::muted(ui, palette, &preview.stats.note, 12.0);
    }
    for note in preview.notes.iter().filter_map(|n| n.strip_prefix("note: ")) {
        ui.label(RichText::new(format!("⚠ {note}")).size(12.0).color(palette.error_text));
    }
    for ambiguous in &merge.ambiguous {
        widgets::muted(ui, palette, &tf("Same caption twice: {what}", &[("what", ambiguous)]), 12.0);
    }
    if left > 0 {
        widgets::muted(ui, palette, t("Offers left out need their furni in items_base first: the rip folder's missing_furnidata.json goes to the furni import (Import Assets), then merge again."), 12.0);
    }
    for why in Exclusion::ALL {
        let count = merge.excluded.get(&why).copied().unwrap_or(0);
        if count > 0 {
            ui.label(RichText::new(tf("{count} offers left out: {reason}", &[("count", &count.to_string()), ("reason", exclusion_label(why))])).size(12.0).color(palette.error_text));
        }
    }
    let pages: Vec<&String> = preview.notes.iter().filter(|n| n.starts_with("merge:")).collect();
    let sold: Vec<&String> = preview.notes.iter().filter(|n| n.starts_with("skipped:") && n.contains("already sells")).collect();
    let missing: Vec<&String> = preview.notes.iter().filter(|n| n.starts_with("skipped:") && !n.contains("already sells")).collect();
    let result = &preview.result;
    egui::ScrollArea::vertical().id_salt("catalog-merge-preview").max_height(320.0).show(ui, |ui| {
        egui::CollapsingHeader::new(RichText::new(tf("Pages ({count})", &[("count", &pages.len().to_string())])).size(12.0)).id_salt("merge-pages").show(ui, |ui| lines(ui, palette, &pages));
        egui::CollapsingHeader::new(RichText::new(tf("Offers skipped, already sold ({count})", &[("count", &sold.len().to_string())])).size(12.0))
            .id_salt("merge-sold")
            .show(ui, |ui| lines(ui, palette, &sold));
        egui::CollapsingHeader::new(RichText::new(tf("Offers left out, furni not in items_base ({count})", &[("count", &missing.len().to_string())])).size(12.0))
            .id_salt("merge-missing")
            .show(ui, |ui| lines(ui, palette, &missing));
        for why in Exclusion::ALL {
            let prefix = why.prefix();
            let list: Vec<&String> = preview.notes.iter().filter(|n| n.starts_with(&prefix)).collect();
            if list.is_empty() {
                continue;
            }
            egui::CollapsingHeader::new(RichText::new(tf("Offers left out, {reason} ({count})", &[("reason", exclusion_label(why)), ("count", &list.len().to_string())])).size(12.0))
                .id_salt(("merge-excluded", why.key()))
                .show(ui, |ui| lines(ui, palette, &list));
        }
        egui::CollapsingHeader::new(RichText::new(tf("Catalogue changes ({count})", &[("count", &result.changes.len().to_string())])).size(12.0))
            .id_salt("merge-changes")
            .show(ui, |ui| change_rows(ui, palette, &result.changes));
        egui::CollapsingHeader::new(RichText::new(tf("Furni interactions ({count})", &[("count", &result.interactions.len().to_string())])).size(12.0))
            .id_salt("merge-interactions")
            .default_open(!result.interactions.is_empty())
            .show(ui, |ui| {
                for change in result.interactions.iter().take(400) {
                    let before = change.before.as_deref().filter(|b| !b.is_empty()).unwrap_or("default");
                    ui.label(RichText::new(format!("#{} {}: {before} → {}", change.item_id, change.item_name, change.after)).size(12.0));
                }
                if result.interactions.len() > 400 {
                    widgets::muted(ui, palette, &tf("... and {count} more.", &[("count", &(result.interactions.len() - 400).to_string())]), 11.5);
                }
            });
        if !result.protected.is_empty() {
            egui::CollapsingHeader::new(RichText::new(tf("Interactions skipped, furni in use ({count})", &[("count", &result.protected.len().to_string())])).size(12.0))
                .id_salt("merge-protected")
                .show(ui, |ui| {
                    for change in result.protected.iter().take(400) {
                        let before = change.before.as_deref().filter(|b| !b.is_empty()).unwrap_or("default");
                        ui.label(RichText::new(format!("#{} {}: {before} (not {})", change.item_id, change.item_name, change.after)).size(12.0).color(palette.muted));
                    }
                });
        }
    });
    if !preview.checked_interactions {
        widgets::muted(ui, palette, t("Interactions are not changed (\"Also fix interactions\" is off)."), 12.0);
    } else {
        widgets::muted(
            ui,
            palette,
            &tf(
                "Interactions: only furni whose interaction is 'default' (or empty) get the one their bundle's logic gives; a furni with its own interaction is never changed, nor one placed in a room or in an inventory ({protected}). {missing} furni have no bundle in the folder.",
                &[("missing", &result.without_bundle.to_string()), ("protected", &result.protected.len().to_string())],
            ),
            12.0,
        );
    }
    let undo = if result.history { t("Undo: recorded in the catalogue history, so it can be undone there.") } else { t("Undo: this database has no catalogue history, so only the backup can undo it.") };
    widgets::muted(ui, palette, undo, 12.0);
    if preview.can_backup {
        widgets::muted(ui, palette, &tf("Backup: before Apply, the catalogue tables and items_base are saved on the server in {folder}.", &[("folder", &aio_remote::catalog_admin::backup_folder())]), 12.0);
    } else {
        ui.label(RichText::new(t("Backup: none can be made (no SSH session).")).size(12.0).color(palette.error_text));
    }
    if !preview.undoable() {
        ui.label(RichText::new(t("Apply is refused: neither a backup nor the history could undo it.")).size(12.0).color(palette.error_text));
    }
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        let count = result.changes.len() + result.interactions.len();
        let label = tf("Apply {count} changes", &[("count", &count.to_string())]);
        if ui.add_enabled(!busy && count > 0 && preview.undoable(), widgets::primary_button(&label)).clicked() {
            actions.push(Action::ApplyMerge);
        }
        if ui.add_enabled(!busy, small(t("Cancel"))).clicked() {
            *cancel = true;
        }
        if count == 0 {
            ui.label(RichText::new(t("Nothing to change: this rip is already in the catalogue.")).size(12.0).color(palette.muted));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ripper_button_opens_the_tool_with_the_folder() {
        let folder = PathBuf::from("Catalog/hotel_20261127");
        let crate::views::catalog_rip::Click::Merge(asked) = crate::views::catalog_rip::import_click(&folder);
        assert_eq!(asked, folder);
        let mut state = State::default();
        state.open_merge(asked);
        assert_eq!(state.tab, super::super::Tab::Merge);
        assert_eq!(state.merge.folder, folder.display().to_string());
        assert_eq!(state.pending_merge, Some(folder), "previewed as soon as the database is open");
    }

    #[test]
    fn interactions_are_off_until_asked_for() {
        let mut tool = MergeTool { furniture: Some("C:/Nitro-Files/bundled/furniture".into()), ..MergeTool::default() };
        assert!(!tool.fix_interactions && !tool.sprite_fallback);
        assert_eq!(tool.interaction_folder(), None, "a furniture folder alone changes no interaction");
        tool.fix_interactions = true;
        assert_eq!(tool.interaction_folder(), Some(PathBuf::from("C:/Nitro-Files/bundled/furniture")));
        assert!(state_fix_without_folder(&None, true) && !state_fix_without_folder(&None, false));
    }

    #[test]
    fn a_retro_downloads_furnidata_is_prefilled() {
        let dir = tempfile::tempdir().unwrap();
        let rip = dir.path().join("custom").join("LEET").join("catalogue").join("hotel_2026-11-28");
        std::fs::create_dir_all(&rip).unwrap();
        let mut tool = MergeTool::default();
        tool.prefill_source(&rip);
        assert_eq!(tool.source_furnidata, "", "nothing there");
        let config = dir.path().join("custom").join("LEET").join("gamedata").join("config");
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(config.join("FurnitureData.json"), "{}").unwrap();
        tool.prefill_source(&rip);
        assert_eq!(PathBuf::from(&tool.source_furnidata), config.join("FurnitureData.json"));
        // A file the owner chose is kept.
        tool.source_furnidata = "D:/mine.json".into();
        tool.prefill_source(&rip);
        assert_eq!(tool.source_furnidata, "D:/mine.json");
    }
}
