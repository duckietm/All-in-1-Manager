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
use aio_catalog_rip::{Exclusion, MergeTarget, RipOptions, SeparateBranch};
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
    /// Merge without checking the offers against the hotel's FurnitureData when the server's cannot be read (off: the
    /// preview stops).
    pub skip_target_check: bool,
    pub preview: Option<MergePreview>,
    /// The number of the last preview made.
    pub previews: u64,
    /// The server's FurnitureData.json as last read: (server, size and time of the file) and what it holds.
    pub server_furnidata: Option<(String, Arc<Furnidata>)>,
    /// "Separate branch": the rip's whole page tree under one new root page, nothing joined (off: "Join my pages").
    pub separate: bool,
    /// The branch's root caption (empty: the ripped hotel's name).
    pub branch_caption: String,
    /// The root's min_rank as typed (empty: the hotel's highest rank).
    pub branch_rank: String,
    /// "Visible to everyone now": the root gets min_rank 1.
    pub visible_now: bool,
}

/// The separate branch's settings, as the tab has them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct BranchSettings {
    pub caption: String,
    /// None: the hotel's highest rank.
    pub rank: Option<i64>,
    pub visible_now: bool,
}

/// The rank typed for the branch's root: empty is None (the hotel's highest), else a whole number of at least 1.
pub(super) fn parse_rank(typed: &str) -> Result<Option<i64>, String> {
    let typed = typed.trim();
    if typed.is_empty() {
        return Ok(None);
    }
    match typed.parse::<i64>() {
        Ok(rank) if rank >= 1 => Ok(Some(rank)),
        _ => Err(tf("\"{rank}\" is not a rank: type a whole number of 1 or more, or leave it empty for your highest rank.", &[("rank", typed)])),
    }
}

/// The branch root's min_rank: 1 when everyone may see it now, else the rank typed, else the hotel's highest (`highest`).
pub(super) fn min_rank(typed: Option<i64>, visible_now: bool, highest: (i64, bool)) -> i64 {
    if visible_now {
        1
    } else {
        typed.unwrap_or(highest.0)
    }
}

/// The retro download's furniture folder next to a rip saved in it: `custom/<name>/catalogue/<rip>` has
/// `custom/<name>/gamedata/furniture`.
pub(super) fn rip_furniture(rip: &Path) -> Option<PathBuf> {
    let folder = rip.parent()?.parent()?.join("gamedata").join("furniture");
    folder.is_dir().then_some(folder)
}

/// The floor and wall furni in the rip's missing_furnidata.json (0 when there is none).
pub(super) fn missing_furni(rip: &Path) -> usize {
    let Ok(text) = std::fs::read(rip.join("missing_furnidata.json")) else { return 0 };
    let Ok(json) = serde_json::from_slice::<serde_json::Value>(text.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&text)) else { return 0 };
    ["roomitemtypes", "wallitemtypes"].iter().map(|s| json[*s]["furnitype"].as_array().map_or(0, Vec::len)).sum()
}

/// What a preview was made with. Apply refuses a preview whose settings are no longer the tab's: an opt-in turned
/// off, or another FurnitureData chosen, must not write what was previewed with the old ones.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct MergeSettings {
    pub folder: PathBuf,
    pub source: Option<PathBuf>,
    pub target: Option<PathBuf>,
    pub sprite_fallback: bool,
    pub skip_target_check: bool,
    pub fix_interactions: bool,
    /// The bundled/furniture folder (only with interactions).
    pub furniture: Option<PathBuf>,
    /// "Separate branch" (None: "Join my pages").
    pub branch: Option<BranchSettings>,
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
    /// What it was made with.
    pub settings: MergeSettings,
    /// Its number ([`MergeTool::previews`]): Apply writes only the preview it asked about.
    pub id: u64,
    /// The separate branch it was made with: its root's caption and min_rank, and whether that rank is the hotel's
    /// highest as read (false: its ranks could not be read, [`catalog_merge::FALLBACK_RANK`]).
    pub branch: Option<(SeparateBranch, bool)>,
    /// The furni in the rip's missing_furnidata.json (the furni import can add them first).
    pub missing_furni: usize,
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

    /// The tab's settings as they are now.
    pub fn settings(&mut self) -> MergeSettings {
        let file = |text: &str| Some(PathBuf::from(text.trim())).filter(|f| !f.as_os_str().is_empty());
        MergeSettings {
            folder: PathBuf::from(self.folder.trim()),
            source: file(&self.source_furnidata),
            target: file(&self.target_furnidata),
            sprite_fallback: self.sprite_fallback,
            skip_target_check: self.skip_target_check,
            fix_interactions: self.fix_interactions,
            furniture: self.interaction_folder(),
            branch: self.separate.then(|| BranchSettings {
                caption: self.branch_caption.trim().to_string(),
                rank: parse_rank(&self.branch_rank).ok().flatten(),
                visible_now: self.visible_now,
            }),
        }
    }

    /// The preview was made with other settings than the tab's now.
    pub fn stale(&mut self) -> bool {
        let now = self.settings();
        self.preview.as_ref().is_some_and(|p| p.settings != now)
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
        let (settings, id, typed_rank) = {
            let mut state = self.lock();
            let furniture = state.merge.furniture().trim().to_string();
            save_furniture(&furniture);
            state.merge.folder = folder.display().to_string();
            state.merge.prefill_source(&folder);
            state.merge.previews += 1;
            (state.merge.settings(), state.merge.previews, parse_rank(&state.merge.branch_rank))
        };
        if let (Some(_), Err(problem)) = (&settings.branch, &typed_rank) {
            let problem = problem.clone();
            self.with(generation, |s| s.status = Status::error(problem));
            return;
        }
        let (furniture, source, target) = (settings.furniture.clone(), settings.source.clone(), settings.target.clone());
        if state_fix_without_folder(&furniture, settings.fix_interactions) {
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
        // A separate branch is hidden behind the hotel's highest rank unless another is typed (or everyone may see it).
        let branch = match &settings.branch {
            Some(b) => {
                let highest = match aio_remote::players_admin::ranks(&session, &database).await {
                    Ok(ranks) => catalog_merge::staff_rank(&ranks),
                    Err(_) => catalog_merge::staff_rank(&[]),
                };
                Some((SeparateBranch { caption: b.caption.clone(), min_rank: min_rank(b.rank, b.visible_now, highest) }, highest.1 || b.rank.is_some() || b.visible_now))
            }
            None => None,
        };
        let result = match self.merge_target(server.clone(), target, &settings).await {
            Ok(target) => merge(session, &database, &folder, source.as_deref(), &target, branch.as_ref().map(|b| &b.0), furniture.as_deref()).await.map(|mut preview| {
                preview.can_backup = server.is_some();
                preview.settings = settings;
                preview.id = id;
                preview.branch = branch.map(|(mut b, found)| {
                    if b.caption.is_empty() {
                        b.caption = preview.hotel.clone();
                    }
                    (b, found)
                });
                preview
            }),
            Err(problem) => Err(anyhow::anyhow!(problem)),
        };
        self.with(generation, |s| {
            s.busy = false;
            match result {
                // Settings changed while it was read: not shown, so it cannot be applied.
                Ok(preview) if s.merge.previews != preview.id || s.merge.settings() != preview.settings => {
                    s.status = Status::error(t("The settings changed while the merge was read: preview it again.").into());
                }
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
        if self.refuse_stale(generation, None) {
            return;
        }
        let Some((id, hotel, changes, interactions, history)) =
            self.lock().merge.preview.as_ref().map(|p| (p.id, p.hotel.clone(), p.result.changes.len(), p.result.interactions.len(), p.result.history))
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
        // The preview asked about, with the settings it was made with: anything else is previewed again first.
        if self.refuse_stale(generation, Some(id)) {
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
        let refused = match (catalog_merge::may_apply(history, &backup), &backup) {
            (Err(problem), _) => Some(problem),
            // The history alone can undo it: only when the owner says so.
            (Ok(()), Err(problem)) => {
                let options = vec![Choice::new(t("Cancel"), t("Change nothing."), false).primary(), Choice::new(t("Apply anyway"), t("Write the merge with only the catalogue history to undo it."), true)];
                let message = tf("The backup failed ({problem}). Apply anyway, with only the catalogue history to undo it?", &[("problem", problem)]);
                (!self.shared.dialogs.choose(t("Backup failed"), &hotel, &message, false, options).await).then(|| t("the backup failed and you chose not to apply without it.").to_string())
            }
            (Ok(()), Ok(_)) => None,
        };
        if let Some(problem) = refused {
            self.with(generation, |s| {
                s.busy = false;
                s.status = Status::error(tf("The merge was not applied: {problem}", &[("problem", &problem)]));
                s.merge.preview = Some(preview);
            });
            return;
        }
        let how = if preview.branch.is_some() { " (separate branch)" } else { "" };
        let summary = format!("Merge of {}{how}: {} pages and offers, {} furni interactions", preview.hotel, changes, interactions);
        let result = catalog_merge::apply(&session, &database, &preview.result, &summary).await;
        let backup_text = match &backup {
            Ok(b) => tf("Backup before the merge: {catalogue} and {items} on the server.", &[("catalogue", &b.catalogue), ("items", &b.items_base)]),
            Err(problem) => tf("No backup was made ({problem}): the history undoes it.", &[("problem", problem)]),
        };
        self.with(generation, |s| {
            s.busy = false;
            match result {
                Ok(in_use) => {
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
                    let mut text = format!("{} {backup_text}", s.status.text);
                    if !in_use.is_empty() {
                        text.push(' ');
                        text.push_str(&tf(
                            "{count} furni interactions were left alone: the furni was placed or put in an inventory meanwhile.",
                            &[("count", &in_use.len().to_string())],
                        ));
                    }
                    s.status = Status::ok(text);
                }
                Err(error) => {
                    s.status = Status::error(format!("{error} {backup_text}"));
                    s.merge.preview = Some(preview);
                }
            }
        });
    }
}

impl Ctl {
    /// Clears a preview whose settings are no longer the tab's (or that is not preview `id`) and says so; true then.
    fn refuse_stale(&self, generation: u64, id: Option<u64>) -> bool {
        let refused = {
            let mut state = self.lock();
            let other = id.is_some_and(|id| state.merge.preview.as_ref().map(|p| p.id) != Some(id));
            let refused = other || state.merge.stale();
            if refused {
                state.merge.preview = None;
            }
            refused
        };
        if refused {
            self.with(generation, |s| s.status = Status::error(t("The settings or the preview changed since you looked at it: nothing was written. Preview the merge again.").into()));
        }
        refused
    }

    /// What the merge checks each offer against: the hotel's FurnitureData (`local`, else the server's, kept while
    /// the file is unchanged) and the bundles in the server's furniture folder. A chosen local file that cannot be read
    /// stops the preview; the server's too, unless the settings say to go on without it.
    async fn merge_target(&self, server: Option<Arc<dyn Server>>, local: Option<PathBuf>, settings: &MergeSettings) -> Result<MergeTarget, String> {
        let furnidata = match local {
            Some(file) => {
                let shown = file.display().to_string();
                let read = tokio::task::spawn_blocking(move || read_furnidata_file(&file)).await.unwrap_or_else(|e| Err(e.to_string()));
                Some(read.map_err(|error| tf("{file} cannot be read as a FurnitureData: {error}", &[("file", &shown), ("error", &error)]))?)
            }
            None => server_outcome(self.server_furnidata(server.clone()).await, settings.skip_target_check)?,
        };
        let bundles = match &server {
            Some(server) => catalog_merge::furniture_bundles(&**server).await.ok().filter(|b| !b.is_empty()),
            None => None,
        };
        Ok(MergeTarget { furnidata, bundles, sprite_fallback: settings.sprite_fallback })
    }

    /// The server's FurnitureData.json, read again only when its size or time changed.
    async fn server_furnidata(&self, server: Option<Arc<dyn Server>>) -> Result<Furnidata, String> {
        let server = server.ok_or_else(|| t("no SSH session").to_string())?;
        let path = aio_remote::octane::furnidata();
        let stat = aio_remote::script::root_output(&*server, &format!("stat -c '%s %Y' -- {}", aio_remote::server::shell_quote(&path)), "stat").await.ok();
        let key = stat.map(|s| format!("{}|{path}|{}", server.login().host, s.trim()));
        if let (Some(key), Some((cached, data))) = (&key, &self.lock().merge.server_furnidata) {
            if key == cached {
                return Ok((**data).clone());
            }
        }
        let bytes = server.read_file(&path, 256 << 20).await.map_err(|e| format!("{e:#}"))?.ok_or_else(|| tf("{file} is larger than 256 MB", &[("file", &path)]))?;
        let data = tokio::task::spawn_blocking(move || Furnidata::parse(&String::from_utf8_lossy(&bytes)).map_err(|e| format!("{e:#}")))
            .await
            .unwrap_or_else(|e| Err(e.to_string()))?;
        if let Some(key) = key {
            self.lock().merge.server_furnidata = Some((key, Arc::new(data.clone())));
        }
        Ok(data)
    }
}

/// A FurnitureData file on this computer, read and parsed (a slow job for a big one: off the async threads).
fn read_furnidata_file(file: &Path) -> Result<Furnidata, String> {
    let text = std::fs::read_to_string(file).map_err(|e| e.to_string())?;
    Furnidata::parse(&text).map_err(|e| format!("{e:#}"))
}

/// The server's FurnitureData as read: unreadable stops the preview unless `skip` (then nothing is checked against it).
fn server_outcome(read: Result<Furnidata, String>, skip: bool) -> Result<Option<Furnidata>, String> {
    match read {
        Ok(data) => Ok(Some(data)),
        Err(_) if skip => Ok(None),
        Err(error) => Err(tf(
            "Your hotel's FurnitureData.json could not be read from the server ({error}): choose a local copy under \"Your FurnitureData.json\", or tick \"Continue without checking my FurnitureData\".",
            &[("error", &error)],
        )),
    }
}

/// "Also fix interactions" is ticked without a bundled/furniture folder.
fn state_fix_without_folder(furniture: &Option<PathBuf>, fix_interactions: bool) -> bool {
    fix_interactions && furniture.is_none()
}

/// The merge of the rip in `folder` into the hotel's catalogue, previewed. `source`: the source hotel's furnidata file
/// (None: the one the rip recorded).
async fn merge(
    session: Arc<aio_remote::sql_session::SqlSession>,
    database: &str,
    folder: &Path,
    source: Option<&Path>,
    target: &MergeTarget,
    branch: Option<&SeparateBranch>,
    furniture: Option<&Path>,
) -> anyhow::Result<MergePreview> {
    let items = SessionItems { session: session.clone(), database: database.to_string() };
    let log = |_: &str| {};
    let options = RipOptions { use_furnidata: true, furnidata_url: source.map(|f| f.display().to_string()), ..RipOptions::default() };
    let plan = aio_catalog_rip::merge_plan_with(folder, &options, &items, target, branch, &log).await?;
    let result = catalog_merge::preview(&session, database, &plan.text, &plan.items, furniture).await?;
    Ok(MergePreview {
        folder: folder.to_path_buf(),
        hotel: plan.hotel,
        stats: plan.stats,
        notes: plan.notes,
        checked_interactions: furniture.is_some(),
        result,
        can_backup: false,
        settings: MergeSettings::default(),
        id: 0,
        branch: None,
        missing_furni: missing_furni(folder),
    })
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
        ui.label(t("How"));
        ui.horizontal(|ui| {
            let hint = t("A ripped page with the same path as one of yours is joined (only offers are added to it); the other pages go under \"Imported from <hotel>\"; an offer whose furni that page already sells is skipped.");
            ui.radio_value(&mut s.merge.separate, false, t("Join my pages")).on_hover_text(hint);
            let hint = t("Nothing is joined: the rip's whole page tree goes under one new page named after the hotel (per catalogue: normal and Builders Club), with every offer on its own page, even furni you already sell elsewhere. Reorganise it later in the Catalogue explorer. Merging the same rip again adds only what that branch lacks.");
            ui.radio_value(&mut s.merge.separate, true, t("Separate branch")).on_hover_text(hint);
        });
        ui.end_row();
        if s.merge.separate {
            let hint = t("The caption of the branch's root page. Empty: the ripped hotel's name.");
            ui.label(t("Root page")).on_hover_text(hint);
            ui.add(egui::TextEdit::singleline(&mut s.merge.branch_caption).hint_text(t("Empty: the hotel's name")).desired_width(240.0)).on_hover_text(hint);
            ui.end_row();
            let hint = t("The root page's min_rank: only staff of this rank and up see the branch, so players do not see it before you have checked it. Every page of the branch gets it; in the Builders Club the root page is hidden instead. Empty: your hotel's highest rank (from its permissions; 7 when they cannot be read).");
            ui.label(t("Visible from rank")).on_hover_text(hint);
            ui.horizontal(|ui| {
                ui.add_enabled(!s.merge.visible_now, egui::TextEdit::singleline(&mut s.merge.branch_rank).hint_text(t("Empty: your highest rank")).desired_width(120.0)).on_hover_text(hint);
                if let Err(problem) = parse_rank(&s.merge.branch_rank) {
                    ui.label(RichText::new(problem).size(12.0).color(palette.error_text));
                }
            });
            ui.end_row();
            ui.label("");
            ui.checkbox(&mut s.merge.visible_now, t("Visible to everyone now")).on_hover_text(t("On: the root page gets min_rank 1, so every player sees the branch at once."));
            ui.end_row();
        }
        ui.label("");
        let hint = t("Off: when your FurnitureData.json cannot be read from the server, the preview stops. On: the merge goes on, and offers are not checked against it (only furni whose name items_base has twice are left out).");
        ui.checkbox(&mut s.merge.skip_target_check, RichText::new(t("Continue without checking my FurnitureData")).color(palette.error_text)).on_hover_text(hint);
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
    // A setting changed since the preview: it no longer says what Apply would write.
    if s.merge.stale() {
        s.merge.preview = None;
    }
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
    let excluded: usize = merge.excluded.values().sum();
    match &preview.branch {
        None => {
            ui.label(RichText::new(t("Mode: join my pages")).size(12.5).strong());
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
        }
        Some((branch, found)) => {
            ui.label(RichText::new(t("Mode: separate branch")).size(12.5).strong());
            let rank = if branch.min_rank <= 1 { t("everyone (min_rank 1)").to_string() } else { tf("rank {rank} and up (min_rank {rank})", &[("rank", &branch.min_rank.to_string())]) };
            if merge.existing_roots > 0 {
                ui.label(RichText::new(tf("The branch of {hotel} is there already ({count} root pages): only the pages and offers it lacks are added, its caption and min_rank stay as they are.", &[("hotel", &preview.hotel), ("count", &merge.existing_roots.to_string())])).size(12.5));
            }
            if merge.folders > 0 {
                ui.label(RichText::new(tf("New root page \"{caption}\" ({count}, one per catalogue), visible to {rank}.", &[("caption", &branch.caption), ("count", &merge.folders.to_string()), ("rank", &rank)])).size(12.5));
            }
            if branch.min_rank > 1 {
                widgets::muted(ui, palette, t("Every page of the branch gets that min_rank. The Builders Club warehouse has no min_rank: its root page is hidden instead (visible 0); show it in the Catalogue explorer when it is ready."), 12.0);
            }
            if !found {
                ui.label(RichText::new(tf("Your hotel's ranks could not be read (permissions): min_rank {rank} is used. Type the rank of your staff if that is not right.", &[("rank", &catalog_merge::FALLBACK_RANK.to_string())])).size(12.0).color(palette.error_text));
            }
            ui.label(
                RichText::new(tf(
                    "{pages} pages and {added} offers created, {skipped} offers skipped (already on that page of the branch), {left} offers left out (their furni is not in items_base), {excluded} left out by the checks below.",
                    &[
                        ("pages", &merge.new_pages.to_string()),
                        ("added", &merge.offers_added.to_string()),
                        ("skipped", &merge.offers_skipped.to_string()),
                        ("left", &left.to_string()),
                        ("excluded", &excluded.to_string()),
                    ],
                ))
                .size(12.5),
            );
        }
    }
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
        if preview.missing_furni > 0 {
            let hint = t("Opens the furni import with the rip's missing_furnidata.json and the retro download's furniture folder: it adds only furni items_base lacks, appends only their entries to your FurnitureData.json (a copy of it is kept), and puts them on no catalogue page. Preview the merge again afterwards.");
            let label = tf("Import the {count} missing furni first", &[("count", &preview.missing_furni.to_string())]);
            if ui.add_enabled(!busy, small(&label)).on_hover_text(hint).clicked() {
                actions.push(Action::ImportMissingFurni(crate::views::import_assets::RipSource {
                    hotel: preview.hotel.clone(),
                    furnidata: preview.folder.join("missing_furnidata.json"),
                    furniture: rip_furniture(&preview.folder),
                }));
            }
        }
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
        let picked: Vec<&String> = preview.notes.iter().filter(|n| n.starts_with("picked:")).collect();
        if !picked.is_empty() {
            egui::CollapsingHeader::new(RichText::new(tf("Identical duplicate rows in items_base, one picked ({count})", &[("count", &picked.len().to_string())])).size(12.0))
                .id_salt("merge-picked")
                .show(ui, |ui| lines(ui, palette, &picked));
        }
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

    /// A tool with a preview made with its settings as they are.
    fn previewed() -> MergeTool {
        let mut tool = MergeTool { folder: "C:/rips/hotel_1".into(), furniture: Some("C:/bundled/furniture".into()), ..MergeTool::default() };
        let settings = tool.settings();
        let result = catalog_merge::Preview {
            current: Default::default(),
            changes: Vec::new(),
            interactions: Vec::new(),
            protected: Vec::new(),
            without_bundle: 0,
            history: true,
        };
        tool.preview = Some(MergePreview {
            folder: settings.folder.clone(),
            hotel: "Habbo".into(),
            stats: ManagerStats::default(),
            notes: Vec::new(),
            checked_interactions: false,
            result,
            can_backup: true,
            settings,
            id: 1,
            branch: None,
            missing_furni: 0,
        });
        tool
    }

    #[test]
    fn a_preview_made_with_other_settings_is_stale() {
        assert!(!previewed().stale());
        let changes: [fn(&mut MergeTool); 7] = [
            |t| t.fix_interactions = true,
            |t| t.sprite_fallback = true,
            |t| t.skip_target_check = true,
            |t| t.source_furnidata = "C:/other/FurnitureData.json".into(),
            |t| t.target_furnidata = "C:/mine/FurnitureData.json".into(),
            |t| t.folder = "C:/rips/hotel_2".into(),
            |t| t.separate = true,
        ];
        for change in changes {
            let mut tool = previewed();
            change(&mut tool);
            assert!(tool.stale(), "{:?}", tool.settings());
        }
        // The branch's fields count only for a separate branch.
        let mut joined = previewed();
        joined.branch_caption = "LEET".into();
        joined.visible_now = true;
        assert!(!joined.stale());
        let branch_changes: [fn(&mut MergeTool); 3] = [|t| t.branch_caption = "Other".into(), |t| t.branch_rank = "5".into(), |t| t.visible_now = true];
        for change in branch_changes {
            let mut tool = previewed();
            tool.separate = true;
            let settings = tool.settings();
            tool.preview.as_mut().unwrap().settings = settings;
            assert!(!tool.stale());
            change(&mut tool);
            assert!(tool.stale(), "{:?}", tool.settings());
        }
    }

    #[test]
    fn join_stays_the_default_and_a_branch_hides_behind_staff() {
        let tool = MergeTool::default();
        assert!(!tool.separate && !tool.visible_now && tool.branch_rank.is_empty());
        assert_eq!(parse_rank(" "), Ok(None));
        assert_eq!(parse_rank(" 5 "), Ok(Some(5)));
        assert!(parse_rank("0").is_err() && parse_rank("admin").is_err());
        // The hotel's highest rank, else the one typed; 1 when everyone may see it now.
        assert_eq!(min_rank(None, false, (9, true)), 9);
        assert_eq!(min_rank(Some(4), false, (9, true)), 4);
        assert_eq!(min_rank(Some(4), true, (9, true)), 1);
        assert_eq!(min_rank(None, false, catalog_merge::staff_rank(&[])), 7, "no ranks read");
    }

    #[test]
    fn a_rips_missing_furni_and_furniture_folder_are_found() {
        let dir = tempfile::tempdir().unwrap();
        let rip = dir.path().join("custom").join("LEET").join("catalogue").join("hotel_2026-11-28");
        std::fs::create_dir_all(&rip).unwrap();
        assert_eq!((missing_furni(&rip), rip_furniture(&rip)), (0, None));
        std::fs::write(
            rip.join("missing_furnidata.json"),
            r#"{"roomitemtypes":{"furnitype":[{"id":1,"classname":"a"},{"id":2,"classname":"b"}]},"wallitemtypes":{"furnitype":[{"id":3,"classname":"c"}]}}"#,
        )
        .unwrap();
        let furniture = dir.path().join("custom").join("LEET").join("gamedata").join("furniture");
        std::fs::create_dir_all(&furniture).unwrap();
        assert_eq!((missing_furni(&rip), rip_furniture(&rip)), (3, Some(furniture)));
    }

    #[test]
    fn an_unreadable_furnidata_stops_the_preview() {
        let dir = tempfile::tempdir().unwrap();
        let bad = dir.path().join("FurnitureData.json");
        std::fs::write(&bad, "not json").unwrap();
        assert!(read_furnidata_file(&bad).is_err());
        assert!(read_furnidata_file(&dir.path().join("gone.json")).is_err());
        let good = dir.path().join("good.json");
        std::fs::write(&good, r#"{"roomitemtypes":{"furnitype":[{"id":1,"classname":"chair"}]}}"#).unwrap();
        assert_eq!(read_furnidata_file(&good).unwrap().len(), 1);
        // The server's: stops unless the owner said to go on without it.
        assert!(server_outcome(Err("no SSH session".into()), false).unwrap_err().contains("Continue without checking"));
        assert_eq!(server_outcome(Err("no SSH session".into()), true), Ok(None));
        assert!(server_outcome(read_furnidata_file(&good), false).unwrap().is_some());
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
