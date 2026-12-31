//! The catalogue manager: what the Catalogue explorer does not do - the front page slots, club gifts, limited series, vouchers,
//! checks (duplicate offers, merging pages) and catalogue backups - in the hotel database through the SSH session (the
//! SQL Editor's tunnel and MariaDB login). Pages and offers are edited in the Catalogue explorer.
//! **Publish** makes the running emulator load the catalogue again (RCON `updatecatalog`), which tells the players
//! online to refresh it. The data and its rules live in `aio_remote::catalog_admin`.

use std::sync::Arc;

mod bundles;
mod club_gifts;
mod front_page;
mod merge;

use aio_remote::catalog_admin::{self, CatalogBackup, Catalogue, Featured, LimitedAction, LimitedSeries, Offer, Page, Voucher, VoucherUse};
use aio_remote::catalog_health::{self, Kind};
use aio_remote::catalog_journal;
use aio_remote::catalog_merge;
use aio_remote::catalog_transfer;
use aio_remote::sql_session::SqlSession;
use aio_remote::Server;
use eframe::egui::{self, RichText};
use parking_lot::Mutex;

use super::catalog_explorer::{first_furni, opening_sort, page_layout, sorted_offers, sorted_pages, OfferSort, PageKey, PageSort, SortKey};
use super::multi_sort::{self, Sort};
use super::sql_editor::login::{self, Outcome, Prompt};
use crate::gui::dialogs::Choice;
use crate::gui::theme::Palette;
use crate::gui::{widgets, Page as AppPage, Request, Shared, View};
use crate::i18n::{t, tf};
use front_page::{FrontHeader, FrontImages, FrontState};

#[derive(Default, Clone)]
struct Status {
    text: String,
    error: bool,
}

impl Status {
    fn ok(text: String) -> Self {
        Status { text, error: false }
    }

    fn error(text: String) -> Self {
        Status { text, error: true }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Tab {
    #[default]
    FrontPage,
    ClubGifts,
    Bundles,
    Limited,
    Vouchers,
    Pages,
    Checks,
    History,
    Backups,
    Merge,
}

/// A front page slot as edited: its expiry as typed.
#[derive(Debug, Clone, PartialEq, Eq)]
struct FeaturedRow {
    slot: Featured,
    expiry: String,
}

impl FeaturedRow {
    fn new(slot: Featured) -> Self {
        let expiry = catalog_admin::expiry_text(slot.expire_timestamp);
        FeaturedRow { slot, expiry }
    }
}

/// The preview of an SQL import (Octane's Catalog Studio format).
struct Transfer {
    file: String,
    current: std::collections::BTreeMap<catalog_journal::Entity, serde_json::Value>,
    changes: Vec<catalog_journal::Change>,
}

#[derive(Default)]
struct State {
    /// A rip folder to preview as a merge once the database is open (the Catalogue ripper's "Import into the hotel").
    pending_merge: Option<std::path::PathBuf>,
    /// The Merge a rip tab.
    merge: merge::MergeTool,
    /// The furni interactions merges changed, by the history revision they were written with (for undo).
    interaction_records: std::collections::BTreeMap<i64, Vec<catalog_merge::InteractionChange>>,
    /// The history operations whose changes are being read.
    changes_loading: std::collections::HashSet<i64>,
    tab: Tab,
    /// The front page slots as loaded, and as edited (None until the tab is opened).
    featured: Option<Vec<FeaturedRow>>,
    featured_saved: Vec<FeaturedRow>,
    /// The graphical front page: the tile edited, the image picker, the server's images and the page's header.
    front: FrontState,
    /// The Club gifts tab.
    gifts_tab: club_gifts::ClubGifts,
    /// The Bundles tab.
    bundles: bundles::BundlesTab,
    /// The limited series (None until the tab is opened), the sizes typed per offer, and the search.
    limited: Option<Vec<LimitedSeries>>,
    limited_sizes: std::collections::HashMap<i64, i64>,
    limited_search: String,
    /// The order of the limited list (None: as loaded), and its sort window while open.
    limited_sort: Option<Sort<LimitedKey>>,
    limited_sort_open: Option<Sort<LimitedKey>>,
    /// The vouchers (None until the tab is opened), the one shown as loaded and as edited, its uses, the search, and
    /// the code generator's prefix, length and count.
    vouchers: Option<Vec<Voucher>>,
    voucher: Option<Voucher>,
    voucher_edit: Option<Voucher>,
    voucher_uses: Vec<VoucherUse>,
    voucher_search: String,
    generate_prefix: String,
    generate_length: usize,
    generate_count: usize,
    /// The Checks tab: every offer (None until it is run) and the duplicate offers ticked for deleting.
    all_offers: Option<Vec<Offer>>,
    /// The health check of both catalogues (None until it is run).
    health: Option<Vec<catalog_health::Problem>>,
    /// False when a furniture or icon folder could not be read: then the files were not checked, which is not the same
    /// as a hotel whose furni are all there.
    assets_read: bool,
    duplicates_ticked: std::collections::HashSet<i64>,
    /// The order of the duplicate offers (None: as found), and its sort window while open.
    duplicates_sort: Option<Sort<DuplicateKey>>,
    duplicates_sort_open: Option<Sort<DuplicateKey>>,
    /// The order of the problems in each kind of the health check (None: as found), and its sort window while open.
    health_sort: Option<Sort<ProblemKey>>,
    health_sort_open: Option<Sort<ProblemKey>>,
    /// The Backups tab: the backups on the server (None until it is opened) and the label for a new one.
    backups: Option<Vec<CatalogBackup>>,
    /// The History tab: the latest operations (None until it is opened; Some(None) when the database has no history).
    history: Option<Option<Vec<catalog_journal::Operation>>>,
    backup_label: String,
    /// An SQL file being imported: its name, the catalogue as it was at the preview, and what it changes.
    transfer: Option<Transfer>,
    /// Raised when the session closes: an older task changes nothing.
    generation: u64,
    session: Option<Arc<SqlSession>>,
    session_for: Option<usize>,
    opening: bool,
    prompt: Option<Prompt>,
    login_visible: bool,
    database: String,
    subtitle: String,
    /// Shared: the front page tab reads it every frame (thousands of pages), so a copy is only a count.
    pages: Arc<Vec<Page>>,
    /// The Pages tab: which catalogue, the Builders Club pages (None until shown), the search, the heading whose
    /// pages are being sorted (with its catalogue and keys), and the keys chosen last.
    order_cat: Catalogue,
    bc_pages: Option<Vec<Page>>,
    order_search: String,
    order_form: Option<(Catalogue, i64, PageSort)>,
    last_order: Option<PageSort>,
    /// The Page order tab's furni sort: the page search, the page whose furni are being sorted (with its catalogue and
    /// keys), and the keys chosen last.
    furni_page_search: String,
    furni_form: Option<(Catalogue, i64, OfferSort)>,
    last_furni_sort: Option<OfferSort>,
    busy: bool,
    /// Saved since the last publish: the hotel still shows the old catalogue.
    unpublished: bool,
    /// Furni interactions changed since the last publish: Publish also makes the emulator load items_base again.
    items_unpublished: bool,
    /// The record of the merges' interactions cannot be read (not just missing): no undo until it can.
    records_error: Option<String>,
    status: Status,
}

impl State {
    fn close(&mut self, shared: &Shared) {
        self.generation += 1;
        if let Some(session) = self.session.take() {
            shared.spawn(async move {
                if let Ok(session) = Arc::try_unwrap(session) {
                    session.close().await;
                }
            });
        }
        let generation = self.generation;
        *self = State { generation, ..State::default() };
    }

}

pub struct CatalogManagerView {
    state: Arc<Mutex<State>>,
    images: FrontImages,
}

#[derive(Clone)]
struct Ctl {
    state: Arc<Mutex<State>>,
    shared: Shared,
}

fn server_id(server: &Arc<dyn Server>) -> usize {
    Arc::as_ptr(server) as *const () as usize
}

impl Ctl {
    fn lock(&self) -> parking_lot::MutexGuard<'_, State> {
        self.state.lock()
    }

    fn with<R>(&self, generation: u64, change: impl FnOnce(&mut State) -> R) -> Option<R> {
        let result = {
            let mut state = self.lock();
            (state.generation == generation).then(|| change(&mut state))
        };
        self.shared.ctx.request_repaint();
        result
    }

    fn session(&self) -> Option<(u64, Arc<SqlSession>, String)> {
        let state = self.lock();
        state.session.clone().map(|s| (state.generation, s, state.database.clone()))
    }

    fn spawn<F: std::future::Future<Output = ()> + Send + 'static>(&self, task: impl FnOnce(Ctl) -> F) {
        self.shared.spawn(task(self.clone()));
    }

    /// Finds the hotel database, logs in to MariaDB like the SQL Editor (the saved root account, or asks), and
    /// loads the pages.
    async fn open(self, ask_first: bool) {
        let Some(server) = self.shared.session() else { return };
        let generation = {
            let mut state = self.lock();
            if state.opening {
                return;
            }
            state.opening = true;
            state.generation
        };
        self.open_inner(server, ask_first, generation).await;
        self.with(generation, |s| s.opening = false);
    }

    async fn open_inner(&self, server: Arc<dyn Server>, ask_first: bool, generation: u64) {
        if server.is_dry_run() {
            self.with(generation, |s| s.status = Status::error(t("Dry run: there is no MariaDB to connect to.").into()));
            return;
        }
        self.with(generation, |s| s.subtitle = t("Looking for the hotel database ...").into());
        let database = match catalog_admin::hotel_database(&*server).await {
            Ok(database) => database,
            Err(error) => {
                self.with(generation, |s| s.status = Status::error(error.to_string()));
                return;
            }
        };
        let host = server.login().host.clone();
        let session = match login::log_in(
            &*server,
            &self.shared,
            &host,
            ask_first,
            server.is_dry_run(),
            |prompt| self.with(generation, |s| s.prompt = Some(prompt)).is_some(),
            |subtitle| {
                self.with(generation, |s| s.subtitle = subtitle);
            },
        )
        .await
        {
            Outcome::Open(session) => session,
            Outcome::Cancelled => {
                self.with(generation, |s| {
                    s.login_visible = true;
                    s.subtitle = t("Not logged in to MariaDB. Click Log in to MariaDB.").into();
                });
                return;
            }
            Outcome::Gone => return,
        };
        let session = Arc::new(session);
        let subtitle = tf("The catalogue of {database} on {host}, through the SSH tunnel.", &[("database", &database), ("host", &host)]);
        let kept = self.with(generation, |s| {
            s.session = Some(session.clone());
            s.database = database.clone();
            s.login_visible = false;
            s.subtitle = subtitle;
        });
        if kept.is_none() {
            if let Ok(session) = Arc::try_unwrap(session) {
                session.close().await;
            }
            return;
        }
        drop(session);
        self.load_pages().await;
        let tab = self.lock().tab;
        match tab {
            Tab::FrontPage => self.load_featured().await,
            Tab::ClubGifts => self.load_gifts().await,
            Tab::Bundles => {}
            Tab::Limited => self.load_limited().await,
            Tab::Vouchers => self.load_vouchers(None).await,
            Tab::Pages => {
                if self.lock().order_cat == Catalogue::Builders {
                    self.load_bc_pages().await;
                }
            }
            Tab::Checks => self.load_checks().await,
            Tab::History => self.load_history().await,
            Tab::Backups => self.load_backups().await,
            Tab::Merge => {}
        }
    }

    async fn load_pages(&self) {
        let Some((generation, session, database)) = self.session() else { return };
        self.with(generation, |s| s.busy = true);
        let loaded = catalog_admin::load_pages(&session, &database, Catalogue::Normal).await;
        self.with(generation, |s| {
            s.busy = false;
            match loaded {
                Ok(pages) => {
                    s.status = Status::ok(tf("{count} pages.", &[("count", &pages.len().to_string())]));
                    s.pages = Arc::new(pages);
                }
                Err(error) => s.status = Status::error(error.to_string()),
            }
        });
    }

    async fn load_bc_pages(&self) {
        let Some((generation, session, database)) = self.session() else { return };
        self.with(generation, |s| s.busy = true);
        let loaded = catalog_admin::load_pages(&session, &database, Catalogue::Builders).await;
        self.with(generation, |s| {
            s.busy = false;
            match loaded {
                Ok(pages) => s.bc_pages = Some(pages),
                Err(error) => s.status = Status::error(error.to_string()),
            }
        });
    }

    /// Numbers the pages under a heading again in the order of the keys, in one transaction (History undoes it).
    async fn sort_pages(self, cat: Catalogue, parent: i64, sort: PageSort) {
        let Some((generation, session, database)) = self.session() else { return };
        let (order, caption) = {
            let s = self.lock();
            let pages = if cat == Catalogue::Builders { s.bc_pages.clone().unwrap_or_default() } else { s.pages.to_vec() };
            (sorted_pages(&pages, parent, &sort), heading_name(&pages, parent))
        };
        if order.len() < 2 {
            return;
        }
        self.with(generation, |s| s.busy = true);
        let result = catalog_admin::order_pages(&session, &database, cat, parent, &order).await;
        self.with(generation, |s| {
            s.busy = false;
            match result {
                Ok(_) => {
                    s.status = Status::ok(tf(
                        "The {count} pages under {page} are sorted: {sort}. Publish to show it in the hotel; History can undo it.",
                        &[("count", &order.len().to_string()), ("page", &caption), ("sort", &sort.describe())],
                    ));
                    s.unpublished = true;
                }
                Err(error) => s.status = Status::error(error.to_string()),
            }
        });
        if cat == Catalogue::Builders {
            self.load_bc_pages().await;
        } else {
            self.load_pages().await;
        }
    }

    /// Sorts the furni (offers) of a page on up to 3 keys: they are numbered 1, 2, 3 ... in one transaction.
    async fn sort_furni(self, cat: Catalogue, page: i64, sort: OfferSort) {
        let Some((generation, session, database)) = self.session() else { return };
        let caption = {
            let s = self.lock();
            let pages = if cat == Catalogue::Builders { s.bc_pages.clone().unwrap_or_default() } else { s.pages.to_vec() };
            heading_name(&pages, page)
        };
        self.with(generation, |s| s.busy = true);
        let result = async {
            let mut offers = catalog_admin::load_offers(&session, &database, cat, page).await?;
            offers.sort_by_key(|o| (o.order_number, o.id));
            let ids: Vec<i64> = offers.iter().map(|o| o.id).collect();
            let wanted: Vec<i64> = offers.iter().filter_map(first_furni).collect();
            let furni = catalog_admin::furni_by_ids(&session, &database, &wanted).await?;
            let find = |o: &Offer| first_furni(o).and_then(|id| furni.iter().find(|f| f.id == id));
            let named = |o: &Offer| find(o).map(|f| f.public_name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| o.catalog_name.clone());
            let class = |o: &Offer| find(o).map(|f| (f.item_name.clone(), f.kind.clone())).unwrap_or_default();
            let order = sorted_offers(&offers, &ids, sort, named, class);
            let numbered: Vec<(i64, i64)> = order.iter().enumerate().map(|(i, id)| (*id, i as i64 + 1)).collect();
            if numbered.len() > 1 {
                catalog_admin::set_offer_order(&session, &database, cat, &numbered).await?;
            }
            anyhow::Ok(numbered.len())
        }
        .await;
        self.with(generation, |s| {
            s.busy = false;
            match result {
                Ok(count) if count > 1 => {
                    s.status = Status::ok(tf(
                        "The {count} furni of {page} are sorted: {sort}. Publish to show it in the hotel; History can undo it.",
                        &[("count", &count.to_string()), ("page", &caption), ("sort", &sort.describe())],
                    ));
                    s.unpublished = true;
                }
                Ok(_) => s.status = Status::ok(tf("{page} has fewer than two furni: nothing to sort.", &[("page", &caption)])),
                Err(error) => s.status = Status::error(error.to_string()),
            }
        });
    }

    async fn load_featured(&self) {
        let Some((generation, session, database)) = self.session() else { return };
        self.with(generation, |s| s.busy = true);
        let loaded = catalog_admin::load_featured(&session, &database).await;
        self.with(generation, |s| {
            s.busy = false;
            match loaded {
                Ok(slots) => {
                    let mut rows: Vec<FeaturedRow> = slots.into_iter().map(FeaturedRow::new).collect();
                    rows.sort_by_key(|row| row.slot.slot_id);
                    s.featured_saved = rows.clone();
                    s.featured = Some(rows);
                    s.front.selected = None;
                }
                Err(error) => s.status = Status::error(error.to_string()),
            }
        });
        self.load_front_header(generation, &session, &database).await;
    }

    /// The front page's own row: its caption, icon, headline image and the voucher box's text (page_text1).
    async fn load_front_header(&self, generation: u64, session: &SqlSession, database: &str) {
        let page = front_page::front_page_of(&self.lock().pages).cloned();
        let Some(page) = page else {
            self.with(generation, |s| s.front.header = None);
            return;
        };
        let row = catalog_admin::load_row(session, database, "catalog_pages", page.id).await.unwrap_or_default();
        let value = |name: &str| row.iter().find(|(column, _)| column == name).and_then(|(_, v)| v.clone()).unwrap_or_default();
        let header = FrontHeader { caption: page.caption.clone(), icon: page.icon_image, headline: value("page_headline"), text1: value("page_text1") };
        self.with(generation, |s| s.front.header = Some(header));
    }

    /// The image files under the server's c_images, for the picker.
    async fn list_front_images(self) {
        let Some(server) = self.shared.session() else { return };
        let generation = self.lock().generation;
        let result = server.run_as_root(&front_page::list_command()).await;
        self.with(generation, |s| {
            s.front.listing = false;
            s.front.server_files = Some(match result {
                Ok(result) => result.output.lines().map(str::trim).filter_map(front_page::clean_path).collect(),
                Err(error) => {
                    s.status = Status::error(error.to_string());
                    Vec::new()
                }
            });
        });
    }

    /// Fetches the front page images that are on screen, a few at a time over one SFTP session, until none is
    /// wanted; what was scrolled past before its turn is left out.
    async fn fetch_front_images(self) {
        let Some(server) = self.shared.session() else {
            self.lock().front.fetching = false;
            return;
        };
        let generation = self.lock().generation;
        let folder = aio_remote::octane::gamedata_path("images");
        let temp = std::env::temp_dir().join(format!("all-in-1-front-page-{}", std::process::id()));
        loop {
            let batch: Vec<String> = {
                let mut s = self.lock();
                if s.generation != generation {
                    return;
                }
                let mut batch: Vec<String> = Vec::new();
                for file in s.front.wanted.iter() {
                    if front_page::clean_path(file).is_some() && !s.front.fetched.contains_key(file) && !batch.contains(file) && batch.len() < 12 {
                        batch.push(file.clone());
                    }
                }
                if batch.is_empty() {
                    s.front.fetching = false;
                    return;
                }
                batch
            };
            let pairs: Vec<(String, std::path::PathBuf)> = batch.iter().map(|f| (format!("{folder}/{f}"), temp.join(f))).collect();
            let together = server.download_files(&pairs, &|_| {}, tokio_util::sync::CancellationToken::new()).await.is_ok();
            let mut results = Vec::new();
            for (file, (remote, local)) in batch.iter().zip(&pairs) {
                let bytes = if together { std::fs::read(local).ok() } else { server.read_file(remote, 8 << 20).await.ok().flatten() };
                let _ = std::fs::remove_file(local);
                results.push((file.clone(), bytes.map(Arc::new)));
            }
            if self
                .with(generation, |s| {
                    for (file, bytes) in results {
                        s.front.fetched.insert(file, bytes);
                    }
                })
                .is_none()
            {
                return;
            }
        }
    }

    async fn save_featured(self) {
        let Some((generation, session, database)) = self.session() else { return };
        let slots: Option<Vec<Featured>> = self.lock().featured.as_ref().map(|rows| {
            rows.iter()
                .map(|row| Featured { expire_timestamp: catalog_admin::parse_expiry(&row.expiry).unwrap_or(-1), ..row.slot.clone() })
                .collect()
        });
        let Some(slots) = slots else { return };
        self.with(generation, |s| s.busy = true);
        let saved = catalog_admin::save_featured(&session, &database, &slots).await;
        self.with(generation, |s| {
            s.busy = false;
            match saved {
                Ok(_) => {
                    s.unpublished = true;
                    s.status = Status::ok(t("Front page saved. Publish to show it in the hotel.").into());
                }
                Err(error) => s.status = Status::error(error.to_string()),
            }
        });
        self.load_featured().await;
    }

    async fn load_limited(&self) {
        let Some((generation, session, database)) = self.session() else { return };
        self.with(generation, |s| s.busy = true);
        let loaded = catalog_admin::load_limited(&session, &database).await;
        self.with(generation, |s| {
            s.busy = false;
            match loaded {
                Ok(series) => {
                    s.limited = Some(series);
                    s.limited_sizes.clear();
                }
                Err(error) => s.status = Status::error(error.to_string()),
            }
        });
    }

    /// Grows, ends or (after asking) removes a limited series with its sales.
    async fn change_limited(self, offer_id: i64, action: LimitedAction) {
        let Some((generation, session, database)) = self.session() else { return };
        let Some(series) = self.lock().limited.as_ref().and_then(|list| list.iter().find(|l| l.offer_id == offer_id).cloned()) else { return };
        if let Some(problem) = catalog_admin::limited_problem(&series, action) {
            self.with(generation, |s| s.status = Status::error(problem));
            return;
        }
        if action == LimitedAction::RemoveWithSales {
            let message = tf(
                "The series of {name} and the record of its {sold} sales are deleted for good; this cannot be undone. Furni players already have keeps its number.",
                &[("name", &series.catalog_name), ("sold", &series.sold.to_string())],
            );
            let options = vec![Choice::new(t("Remove with its sales"), t("End the series and delete its numbers."), true).primary(), Choice::new(t("Cancel"), t("Keep the series."), false)];
            if !self.shared.dialogs.choose(t("Are you sure?"), &tf("Remove the series of {name}?", &[("name", &series.catalog_name)]), &message, false, options).await {
                return;
            }
        }
        self.with(generation, |s| s.busy = true);
        let changed = catalog_admin::change_limited(&session, &database, offer_id, action).await;
        self.with(generation, |s| {
            s.busy = false;
            match changed {
                Ok(_) => {
                    s.unpublished = true;
                    s.status = Status::ok(tf("Series of {name} changed. Publish to put it in the hotel.", &[("name", &series.catalog_name)]));
                }
                Err(error) => s.status = Status::error(error.to_string()),
            }
        });
        self.load_limited().await;
    }

    async fn load_vouchers(&self, select: Option<i64>) {
        let Some((generation, session, database)) = self.session() else { return };
        self.with(generation, |s| s.busy = true);
        let loaded = catalog_admin::load_vouchers(&session, &database).await;
        let selected = self.with(generation, |s| {
            s.busy = false;
            match loaded {
                Ok(vouchers) => {
                    let found = select.and_then(|id| vouchers.iter().find(|v| v.id == id).cloned());
                    s.vouchers = Some(vouchers);
                    s.voucher = found.clone();
                    s.voucher_edit = found.clone();
                    s.voucher_uses.clear();
                    found.map(|v| v.id)
                }
                Err(error) => {
                    s.status = Status::error(error.to_string());
                    None
                }
            }
        });
        if let Some(Some(id)) = selected {
            self.load_voucher_uses(id).await;
        }
    }

    async fn load_voucher_uses(&self, id: i64) {
        let Some((generation, session, database)) = self.session() else { return };
        let uses = catalog_admin::load_voucher_uses(&session, &database, id).await;
        self.with(generation, |s| {
            if s.voucher.as_ref().map(|v| v.id) != Some(id) {
                return;
            }
            match uses {
                Ok(uses) => s.voucher_uses = uses,
                Err(error) => s.status = Status::error(error.to_string()),
            }
        });
    }

    async fn save_voucher(self) {
        let Some((generation, session, database)) = self.session() else { return };
        let Some(voucher) = self.lock().voucher_edit.clone() else { return };
        self.with(generation, |s| s.busy = true);
        let saved = catalog_admin::save_voucher(&session, &database, &voucher).await;
        self.with(generation, |s| {
            s.busy = false;
            match saved {
                Ok(_) => {
                    s.unpublished = true;
                    s.status = Status::ok(tf("Voucher {code} saved. Publish so the hotel knows it.", &[("code", voucher.code.trim())]));
                }
                Err(error) => s.status = Status::error(error.to_string()),
            }
        });
        let id = if voucher.id > 0 { Some(voucher.id) } else { None };
        self.load_vouchers(id).await;
    }

    async fn delete_voucher(self) {
        let Some((generation, session, database)) = self.session() else { return };
        let Some(voucher) = self.lock().voucher.clone().filter(|v| v.id > 0) else { return };
        let options = vec![Choice::new(t("Delete the voucher"), t("The code stops working once you publish."), true).primary(), Choice::new(t("Cancel"), t("Keep the voucher."), false)];
        let message = tf("The voucher {code} and the record of its {used} uses are deleted. This cannot be undone.", &[("code", &voucher.code), ("used", &voucher.used.to_string())]);
        if !self.shared.dialogs.choose(t("Are you sure?"), &tf("Delete {name}?", &[("name", &voucher.code)]), &message, false, options).await {
            return;
        }
        self.with(generation, |s| s.busy = true);
        let deleted = catalog_admin::delete_voucher(&session, &database, voucher.id).await;
        self.with(generation, |s| {
            s.busy = false;
            match deleted {
                Ok(_) => {
                    s.unpublished = true;
                    s.status = Status::ok(tf("Voucher {code} deleted. Publish so the hotel forgets it.", &[("code", &voucher.code)]));
                }
                Err(error) => s.status = Status::error(error.to_string()),
            }
        });
        self.load_vouchers(None).await;
    }

    /// Adds `count` vouchers with new random codes, each giving what the form shows.
    async fn generate_vouchers(self) {
        let Some((generation, session, database)) = self.session() else { return };
        let (template, prefix, length, count, taken) = {
            let s = self.lock();
            let Some(template) = s.voucher_edit.clone() else { return };
            let taken: Vec<String> = s.vouchers.iter().flatten().map(|v| v.code.clone()).collect();
            (template, s.generate_prefix.clone(), s.generate_length, s.generate_count, taken)
        };
        let codes = catalog_admin::random_voucher_codes(&prefix, length, count, &taken);
        let Some(codes) = codes else {
            self.with(generation, |s| s.status = Status::error(t("These codes cannot be made: keep at least 4 random characters, at most 10 in all and 500 codes.").into()));
            return;
        };
        self.with(generation, |s| s.busy = true);
        let added = catalog_admin::add_vouchers(&session, &database, &template, &codes).await;
        self.with(generation, |s| {
            s.busy = false;
            match added {
                Ok(_) => {
                    s.unpublished = true;
                    s.status = Status::ok(tf("{count} vouchers made, from {first} to {last}. Publish so the hotel knows them.", &[
                        ("count", &codes.len().to_string()),
                        ("first", codes.first().map(String::as_str).unwrap_or("")),
                        ("last", codes.last().map(String::as_str).unwrap_or("")),
                    ]));
                }
                Err(error) => s.status = Status::error(error.to_string()),
            }
        });
        self.load_vouchers(None).await;
    }

    /// Fixes what the health check found wrong with the club gifts, in one transaction with one history row (so
    /// History undoes it), after asking; then checks again.
    async fn fix_club_gifts(self) {
        let Some((generation, session, database)) = self.session() else { return };
        let fix = {
            let s = self.lock();
            let Some(offers) = s.all_offers.clone() else { return };
            catalog_health::club_gift_fix(&catalog_health::Catalog { pages: s.pages.to_vec(), offers, ..Default::default() })
        };
        if fix.pages.is_empty() && fix.offers.is_empty() {
            self.with(generation, |s| s.status = Status::error(t("There is nothing the fix can change: check again.").into()));
            return;
        }
        let mut message = tf("{pages} club gift pages and {offers} club gifts change:", &[("pages", &fix.pages.len().to_string()), ("offers", &fix.offers.len().to_string())]);
        message.push_str(&format!(
            "\n- {}\n- {}\n- {}\n- {}",
            t("a page the emulator does not use becomes visible, enabled and open to every rank (only when no club gift page is in use);"),
            t("HC days that are not a number become 0, which the emulator reads already;"),
            t("a gift of several furni, or of more than one, becomes its first furni, one of it;"),
            t("a gift's price becomes 0."),
        ));
        if fix.left > 0 {
            message.push_str("\n\n");
            message.push_str(&tf("{count} problems stay: fix them in the Club gifts tab or the Catalogue explorer.", &[("count", &fix.left.to_string())]));
        }
        message.push_str("\n\n");
        message.push_str(t("History can undo it. Publish afterwards to show it in the hotel."));
        let options = vec![Choice::new(t("Fix them"), t("Write the changes in one go."), true).primary(), Choice::new(t("Cancel"), t("Leave it."), false)];
        if !self.shared.dialogs.choose(t("Fix the club gifts"), t("Fix the club gifts"), &message, false, options).await {
            return;
        }
        self.with(generation, |s| s.busy = true);
        let summary = format!("Fixed the club gifts ({} pages, {} gifts)", fix.pages.len(), fix.offers.len());
        let result = catalog_admin::update_rows(&session, &database, Catalogue::Normal, &fix.pages, &fix.offers, &summary).await;
        self.with(generation, |s| {
            s.busy = false;
            match result {
                Ok(_) => {
                    s.unpublished = true;
                    s.status = Status::ok(t("The club gifts are fixed. Publish to show it in the hotel.").into());
                }
                Err(error) => s.status = Status::error(error.to_string()),
            }
        });
        self.load_checks().await;
    }

    async fn load_checks(&self) {
        let Some((generation, session, database)) = self.session() else { return };
        self.with(generation, |s| s.busy = true);
        let offers = catalog_admin::load_all_offers(&session, &database, Catalogue::Normal).await;
        let pages = catalog_admin::load_pages(&session, &database, Catalogue::Normal).await;
        let health = catalog_health::check(&session, &database).await;
        // The files of the furni on sale: the check above reads the database only, so it cannot see them. A folder it
        // cannot read leaves assets_read false, and the view says the files were not checked.
        let mut assets_read = false;
        let mut asset_problems = Vec::new();
        if let (Ok(offers), Some(server)) = (&offers, self.shared.session()) {
            if let (Ok(files), Ok(names)) = (catalog_health::list_assets(&*server).await, catalog_health::load_item_names(&session, &database).await) {
                assets_read = files.furniture_found && files.icons_found;
                let catalog = catalog_health::Catalog { offers: offers.clone(), ..Default::default() };
                asset_problems = catalog_health::asset_problems(Catalogue::Normal, &catalog, &names, &files);
            }
        }
        self.with(generation, |s| {
            s.busy = false;
            s.assets_read = assets_read;
            match health {
                Ok(mut found) => {
                    found.extend(asset_problems);
                    s.health = Some(found);
                }
                Err(error) => s.status = Status::error(error.to_string()),
            }
            match (offers, pages) {
                (Ok(offers), Ok(pages)) => {
                    s.pages = Arc::new(pages);
                    s.all_offers = Some(offers);
                    s.duplicates_ticked.clear();
                }
                (Err(error), _) | (_, Err(error)) => s.status = Status::error(error.to_string()),
            }
        });
    }

    /// Asks first, then deletes the ticked duplicate offers (never one with limited sales).
    async fn delete_duplicates(self) {
        let Some((generation, session, database)) = self.session() else { return };
        let ids: Vec<i64> = {
            let s = self.lock();
            let offers = s.all_offers.as_deref().unwrap_or(&[]);
            offers.iter().filter(|o| s.duplicates_ticked.contains(&o.id) && catalog_admin::offer_delete_problem(o).is_none()).map(|o| o.id).collect()
        };
        if ids.is_empty() {
            return;
        }
        let options = vec![Choice::new(t("Delete them"), t("Take the ticked offers off their pages for good."), true).primary(), Choice::new(t("Cancel"), t("Keep them."), false)];
        let message = tf("{count} offers are deleted from the database. Furni players already bought stays theirs. This cannot be undone.", &[("count", &ids.len().to_string())]);
        if !self.shared.dialogs.choose(t("Are you sure?"), t("Delete the ticked offers?"), &message, false, options).await {
            return;
        }
        self.with(generation, |s| s.busy = true);
        let deleted = catalog_admin::delete_offers(&session, &database, Catalogue::Normal, &ids).await;
        self.with(generation, |s| {
            s.busy = false;
            match deleted {
                Ok(count) => {
                    s.unpublished = true;
                    s.status = Status::ok(tf("{count} offers deleted. Publish to take them out of the hotel.", &[("count", &count.to_string())]));
                }
                Err(error) => s.status = Status::error(error.to_string()),
            }
        });
        self.load_checks().await;
    }

    async fn load_backups(&self) {
        let Some(server) = self.shared.session() else { return };
        let generation = self.lock().generation;
        let listed = catalog_admin::list_backups(&*server).await;
        self.with(generation, |s| match listed {
            Ok(list) => s.backups = Some(list),
            Err(error) => s.status = Status::error(error.to_string()),
        });
    }

    async fn make_backup(self) {
        let Some(server) = self.shared.session() else { return };
        let (generation, label) = {
            let s = self.lock();
            (s.generation, s.backup_label.clone())
        };
        self.with(generation, |s| {
            s.busy = true;
            s.status = Status::ok(t("Making a backup of the catalogue ...").into());
        });
        let made = catalog_admin::make_backup(&*server, &label).await;
        self.with(generation, |s| {
            s.busy = false;
            match made {
                Ok(file) => {
                    s.backup_label.clear();
                    s.status = Status::ok(tf("Backup {file} made.", &[("file", &file)]));
                }
                Err(error) => s.status = Status::error(error.to_string()),
            }
        });
        self.load_backups().await;
    }

    /// Asks first, then puts the backup back (after a safety backup) and loads the pages again.
    async fn restore_backup(self, file: String) {
        let Some(server) = self.shared.session() else { return };
        let generation = self.lock().generation;
        let message = tf(
            "The catalogue pages, offers, front page and vouchers become what they were in {file}. A backup of the catalogue as it is now is made first, so this can be undone. Sold limited numbers and voucher uses stay as they are. Publish afterwards.",
            &[("file", &file)],
        );
        let options = vec![Choice::new(t("Roll back"), t("Put this backup back."), true).primary(), Choice::new(t("Cancel"), t("Keep the catalogue as it is."), false)];
        if !self.shared.dialogs.choose(t("Are you sure?"), t("Roll the catalogue back?"), &message, false, options).await {
            return;
        }
        self.with(generation, |s| {
            s.busy = true;
            s.status = Status::ok(t("Rolling the catalogue back ...").into());
        });
        let restored = catalog_admin::restore_backup(&*server, &file).await;
        self.with(generation, |s| {
            s.busy = false;
            match restored {
                Ok(safety) => {
                    s.unpublished = true;
                    s.featured = None;
                    s.limited = None;
                    s.vouchers = None;
                    s.all_offers = None;
                    s.status = Status::ok(tf("Rolled back to {file} (the catalogue before is in {safety}). Publish to show it in the hotel.", &[("file", &file), ("safety", &safety)]));
                }
                Err(error) => s.status = Status::error(error.to_string()),
            }
        });
        self.load_backups().await;
        self.load_pages().await;
    }

    async fn delete_backup(self, file: String) {
        let Some(server) = self.shared.session() else { return };
        let generation = self.lock().generation;
        let options = vec![Choice::new(t("Delete the backup"), t("Remove the file from the server."), true).primary(), Choice::new(t("Cancel"), t("Keep it."), false)];
        if !self.shared.dialogs.choose(t("Are you sure?"), &tf("Delete {name}?", &[("name", &file)]), t("The backup file is deleted from the server."), false, options).await {
            return;
        }
        let deleted = catalog_admin::delete_backup(&*server, &file).await;
        self.with(generation, |s| {
            if let Err(error) = deleted {
                s.status = Status::error(error.to_string());
            }
        });
        self.load_backups().await;
    }

    /// The latest operations of the catalogue's shared history (Octane's Catalog Studio and this Manager).
    async fn load_history(&self) {
        let Some((generation, session, database)) = self.session() else { return };
        self.with(generation, |s| s.busy = true);
        let history = if catalog_journal::has_history(&session, &database).await { catalog_journal::load_history(&session, &database, 150).await.map(Some) } else { Ok(None) };
        let records = catalog_merge::records(&session, &database).await;
        self.with(generation, |s| {
            s.busy = false;
            match records {
                Ok(records) => {
                    s.interaction_records = records;
                    s.records_error = None;
                }
                Err(error) => {
                    s.interaction_records.clear();
                    s.records_error = Some(format!("{error:#}"));
                }
            }
            match history {
                Ok(history) => {
                    s.history = Some(history);
                    s.changes_loading.clear();
                }
                Err(error) => s.status = Status::error(error.to_string()),
            }
        });
    }

    /// Reads the changes of one operation when it is opened: the list itself reads only how many there are.
    async fn load_changes(&self, id: i64) {
        let Some((generation, session, database)) = self.session() else { return };
        let changes = catalog_journal::load_changes(&session, &database, id).await;
        self.with(generation, |s| {
            s.changes_loading.remove(&id);
            match changes {
                Ok(changes) => {
                    if let Some(operation) = s.history.as_mut().and_then(Option::as_mut).and_then(|h| h.iter_mut().find(|o| o.id == id)) {
                        operation.entries = changes;
                        operation.loaded = true;
                    }
                }
                Err(error) => s.status = Status::error(error.to_string()),
            }
        });
    }

    /// Asks first, then undoes one operation of the history, when its pages and offers are still as it left them.
    async fn undo_operation(self, id: i64) {
        let Some((generation, session, database)) = self.session() else { return };
        let (operation, interactions) = {
            let s = self.lock();
            if let Some(error) = s.records_error.clone() {
                drop(s);
                self.with(generation, |s| s.status = Status::error(tf("Nothing can be undone while the record of the merges' furni interactions cannot be read: {error}", &[("error", &error)])));
                return;
            }
            let operation = s.history.clone().flatten().and_then(|h| h.into_iter().find(|o| o.id == id));
            let interactions = operation.as_ref().and_then(|o| s.interaction_records.get(&o.revision).cloned()).unwrap_or_default();
            (operation, interactions)
        };
        let Some(mut operation) = operation else { return };
        if !operation.loaded {
            match catalog_journal::load_changes(&session, &database, id).await {
                Ok(changes) => {
                    operation.entries = changes;
                    operation.loaded = true;
                }
                Err(error) => {
                    self.with(generation, |s| s.status = Status::error(error.to_string()));
                    return;
                }
            }
        }
        let plan = match catalog_merge::undo_plan(&session, &database, &operation, &interactions).await {
            Ok(catalog_merge::UndoPlan::Blocked(problem)) => {
                self.with(generation, |s| s.status = Status::error(tf("Operation #{id} cannot be undone: {problem}", &[("id", &id.to_string()), ("problem", &problem)])));
                return;
            }
            Ok(plan) => plan,
            Err(error) => {
                self.with(generation, |s| s.status = Status::error(error.to_string()));
                return;
            }
        };
        let only = plan == catalog_merge::UndoPlan::InteractionsOnly;
        let options = if only {
            vec![Choice::new(t("Undo the interactions only"), t("Put the furni interactions the merge changed back as they were."), true).primary(), Choice::new(t("Cancel"), t("Leave it."), false)]
        } else {
            vec![Choice::new(t("Undo it"), t("Put every page and offer it changed back as it was before."), true).primary(), Choice::new(t("Cancel"), t("Leave it."), false)]
        };
        let mut message = if only {
            tf("The pages and offers of operation #{id} are already back as they were (undone in Octane UI's Catalog Studio).", &[("id", &id.to_string())])
        } else {
            tf("{count} pages and offers go back to how they were before operation #{id}. The undo is recorded in the history too.", &[("count", &operation.entries.len().to_string()), ("id", &id.to_string())])
        };
        if !interactions.is_empty() {
            message.push(' ');
            message.push_str(&tf("The interaction of {count} furni goes back too.", &[("count", &interactions.len().to_string())]));
            message.push(' ');
            message.push_str(t("Publish afterwards: it also makes the emulator load the furni again."));
        }
        if !self.shared.dialogs.choose(t("Undo operation"), &operation.summary, &message, false, options).await {
            return;
        }
        self.with(generation, |s| s.busy = true);
        let result = catalog_merge::undo(&session, &database, &operation, &interactions, &plan).await;
        self.with(generation, |s| {
            s.busy = false;
            match result {
                Ok(()) => {
                    s.unpublished = true;
                    s.items_unpublished |= !interactions.is_empty();
                    s.status = Status::ok(tf("Operation #{id} undone. Publish to show it in the hotel.", &[("id", &id.to_string())]));
                }
                Err(error) => s.status = Status::error(error.to_string()),
            }
        });
        self.load_history().await;
    }

    /// Saves the whole catalogue (both catalogues) as an SQL file in Octane's Catalog Studio format.
    async fn export_catalogue(self) {
        let Some((generation, session, database)) = self.session() else { return };
        let Some(file) = rfd::AsyncFileDialog::new().set_title(t("Export the catalogue")).add_filter(t("SQL files"), &["sql"]).set_file_name("catalog-studio.sql").save_file().await else {
            return;
        };
        self.with(generation, |s| s.busy = true);
        let text = catalog_transfer::export(&session, &database).await;
        let written = match text {
            Ok(text) => tokio::fs::write(file.path(), text).await.map_err(|e| e.to_string()),
            Err(error) => Err(error.to_string()),
        };
        let name = file.path().display().to_string();
        self.with(generation, |s| {
            s.busy = false;
            s.status = match written {
                Ok(()) => Status::ok(tf("The catalogue is saved in {file}.", &[("file", &name)])),
                Err(error) => Status::error(error),
            };
        });
    }

    /// Reads an SQL file (Octane's Catalog Studio format) and shows what it would change; nothing is written yet.
    async fn import_catalogue(self) {
        if self.session().is_none() {
            return;
        }
        let Some(file) = rfd::AsyncFileDialog::new().set_title(t("Import a catalogue file")).add_filter(t("SQL files"), &["sql", "txt"]).add_filter(t("All files"), &["*"]).pick_file().await else {
            return;
        };
        self.import_path(file.path().to_path_buf()).await;
    }

    /// Reads the SQL file and shows what it would change; nothing is written yet.
    async fn import_path(self, path: std::path::PathBuf) {
        let Some((generation, session, database)) = self.session() else { return };
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let text = match tokio::fs::read(&path).await {
            Ok(bytes) => String::from_utf8_lossy(bytes.strip_prefix(&[0xEF, 0xBB, 0xBF][..]).unwrap_or(&bytes)).into_owned(),
            Err(error) => {
                self.with(generation, |s| s.status = Status::error(error.to_string()));
                return;
            }
        };
        self.with(generation, |s| {
            s.busy = true;
            s.transfer = None;
        });
        let preview = catalog_transfer::preview(&session, &database, &text).await;
        self.with(generation, |s| {
            s.busy = false;
            match preview {
                Ok((current, changes)) => {
                    s.status = Status::ok(tf("{file}: {count} changes. Check them, then Apply.", &[("file", &name), ("count", &changes.len().to_string())]));
                    s.transfer = Some(Transfer { file: name, current, changes });
                }
                Err(error) => s.status = Status::error(tf("{file} cannot be imported: {error}", &[("file", &name), ("error", &error.to_string())])),
            }
        });
    }

    /// Asks first, then writes the previewed import.
    async fn apply_import(self) {
        let Some((generation, session, database)) = self.session() else { return };
        let Some((count, file)) = self.lock().transfer.as_ref().map(|t| (t.changes.len(), t.file.clone())) else { return };
        let options = vec![Choice::new(t("Apply"), t("Write the changes to the hotel database."), true).primary(), Choice::new(t("Cancel"), t("Change nothing."), false)];
        let message = tf("{count} pages and offers are created, changed or deleted as {file} says, in one go. It is recorded in the history, so it can be undone there. Make a backup first if you may want the whole catalogue back.", &[("count", &count.to_string()), ("file", &file)]);
        if !self.shared.dialogs.choose(t("Import the catalogue"), &file, &message, false, options).await {
            return;
        }
        let Some(transfer) = self.lock().transfer.take() else { return };
        self.with(generation, |s| s.busy = true);
        let result = catalog_transfer::apply(&session, &database, &transfer.current, &transfer.changes).await;
        self.with(generation, |s| {
            s.busy = false;
            match result {
                Ok(()) => {
                    s.unpublished = true;
                    s.history = None;
                    s.status = Status::ok(tf("{count} changes of {file} are written. Publish to show them in the hotel.", &[("count", &count.to_string()), ("file", &file)]));
                }
                Err(error) => {
                    s.status = Status::error(error.to_string());
                    s.transfer = Some(transfer);
                }
            }
        });
    }

    /// Asks first, then merges the pages into the first one.
    async fn merge_pages(self, target: i64, sources: Vec<i64>) {
        let Some((generation, session, database)) = self.session() else { return };
        let (problem, target_name) = {
            let s = self.lock();
            (catalog_admin::merge_problem(&s.pages, target, &sources), s.pages.iter().find(|p| p.id == target).map(|p| p.caption.clone()).unwrap_or_default())
        };
        if let Some(problem) = problem {
            self.with(generation, |s| s.status = Status::error(problem));
            return;
        }
        let others: Vec<String> = sources.iter().filter(|id| **id != target).map(|id| format!("#{id}")).collect();
        let message = tf(
            "The offers, sub-pages and front page tiles of {others} move to {page} #{id}, then those pages are deleted. Make a backup first if you may want them back.",
            &[("others", &others.join(", ")), ("page", &target_name), ("id", &target.to_string())],
        );
        let options = vec![Choice::new(t("Merge"), t("Move everything and delete the copies."), true).primary(), Choice::new(t("Cancel"), t("Keep the pages."), false)];
        if !self.shared.dialogs.choose(t("Are you sure?"), &tf("Merge into {page}?", &[("page", &target_name)]), &message, false, options).await {
            return;
        }
        self.with(generation, |s| s.busy = true);
        let merged = catalog_admin::merge_pages(&session, &database, target, &sources).await;
        self.with(generation, |s| {
            s.busy = false;
            match merged {
                Ok(_) => {
                    s.unpublished = true;
                    s.status = Status::ok(tf("Merged into {page}. Publish to show it in the hotel.", &[("page", &target_name)]));
                }
                Err(error) => s.status = Status::error(error.to_string()),
            }
        });
        self.load_checks().await;
    }

    async fn publish(self) {
        let Some(server) = self.shared.session() else { return };
        let generation = self.lock().generation;
        self.with(generation, |s| {
            s.busy = true;
            s.status = Status::ok(t("Asking the emulator to load the catalogue again ...").into());
        });
        // Furni interactions changed (a merge or its undo): items_base first (RCON updateitems), the catalogue after.
        let items = if self.lock().items_unpublished { Some(catalog_admin::reload_items(&*server).await) } else { None };
        let result = catalog_admin::reload_catalog(&*server).await;
        self.with(generation, |s| {
            s.busy = false;
            match (result, items) {
                (Ok(()), Some(Err(error))) => {
                    s.unpublished = false;
                    s.status = Status::error(tf(
                        "The catalogue is published, but the emulator did not load the furni again ({error}): restart the emulator so the new furni interactions count.",
                        &[("error", &error.to_string())],
                    ));
                }
                (Ok(()), items) => {
                    s.unpublished = false;
                    s.items_unpublished = false;
                    s.status = Status::ok(if items.is_some() {
                        t("Published: the emulator loaded the furni and the catalogue again and the players online were told to refresh it.").into()
                    } else {
                        t("Published: the emulator loaded the catalogue again and the players online were told to refresh it.").into()
                    });
                }
                (Err(error), _) => s.status = Status::error(error.to_string()),
            }
        });
    }
}

impl CatalogManagerView {
    pub fn new(_shared: &Shared) -> Self {
        Self { state: Arc::new(Mutex::new(State::default())), images: FrontImages::new() }
    }

    fn ctl(&self, shared: &Shared) -> Ctl {
        Ctl { state: self.state.clone(), shared: shared.clone() }
    }

    /// Opens Merge a rip with this rip folder and previews it as soon as the hotel database is open; nothing is written
    /// until Apply.
    pub fn merge_rip(&mut self, folder: std::path::PathBuf) {
        self.state.lock().open_merge(folder);
    }

    fn connect_if_needed(&mut self, shared: &Shared) {
        let Some(server) = shared.session() else { return };
        let id = server_id(&server);
        {
            let mut state = self.state.lock();
            if state.session_for == Some(id) {
                return;
            }
            state.close(shared);
            state.session_for = Some(id);
            // The screenshot of the page shows a sample front page: the dry run has no database.
            if server.is_dry_run() && std::env::var_os("AIO_SCREENSHOT").is_some() {
                sample(&mut state);
                return;
            }
        }
        self.ctl(shared).spawn(|ctl| ctl.open(false));
    }
}

enum Action {
    Login,
    Refresh,
    LoadFeatured,
    SaveFeatured,
    ListFrontImages,
    FetchFrontImages,
    OpenBundle(i64),
    NewBundle,
    SaveBundle,
    SearchBundleAdd,
    ResolveBundle,
    LoadGifts,
    MakeGiftPage,
    FixGiftPage(i64),
    SearchGiftFurni,
    AddGifts(Vec<catalog_admin::Furni>),
    OpenGiftPicker,
    RemoveGift(i64),
    SaveGifts,
    LoadLimited,
    LoadBcPages,
    SortPages { cat: Catalogue, parent: i64, sort: PageSort },
    SortFurni { cat: Catalogue, page: i64, sort: OfferSort },
    ChangeLimited(i64, LimitedAction),
    LoadVouchers,
    VoucherUses(i64),
    SaveVoucher,
    DeleteVoucher,
    GenerateVouchers,
    LoadChecks,
    /// Asks first, then fixes the club gift problems of the health check.
    FixClubGifts,
    DeleteDuplicates,
    LoadBackups,
    LoadHistory,
    /// Reads the changes of one operation of the history (opened).
    LoadChanges(i64),
    ExportCatalogue,
    ImportCatalogue,
    ApplyImport,
    UndoOperation(i64),
    MakeBackup,
    RestoreBackup(String),
    DeleteBackup(String),
    MergePages(i64, Vec<i64>),
    PickRip,
    PickMergeFurniture,
    PreviewMerge(std::path::PathBuf),
    ApplyMerge,
    ImportFile(std::path::PathBuf),
    Publish,
}

fn frame(palette: &Palette) -> egui::Frame {
    widgets::card_frame(palette).inner_margin(10).corner_radius(10)
}

fn small(text: &str) -> egui::Button<'static> {
    widgets::small_button(text)
}

impl View for CatalogManagerView {
    fn show(&mut self, ui: &mut egui::Ui, palette: &Palette, shared: &Shared) {
        self.connect_if_needed(shared);
        let pending = {
            let mut state = self.state.lock();
            if state.session.is_some() && !state.busy && !state.opening { state.pending_merge.take() } else { None }
        };
        if let Some(folder) = pending {
            self.ctl(shared).spawn(|ctl| ctl.preview_merge(folder));
        }
        self.images.new_frame(ui.ctx());
        let ctx = ui.ctx().clone();
        let mut actions = Vec::new();
        {
            let mut guard = self.state.lock();
            let s = &mut *guard;
            if let Some(prompt) = s.prompt.as_mut() {
                if prompt.show(&ctx, palette) {
                    s.prompt = None;
                }
            }
            egui::Frame::new().inner_margin(egui::Margin { left: 0, right: 0, top: 0, bottom: 18 }).show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                header(ui, palette, s, shared, &mut actions);
                ui.add_space(10.0);
                body(ui, palette, s, &mut self.images, &mut actions);
            });
        }
        let ctl = self.ctl(shared);
        for action in actions {
            match action {
                Action::Login => ctl.spawn(|c| c.open(true)),
                Action::Refresh => ctl.spawn(|c| async move { c.load_pages().await }),
                Action::LoadFeatured => ctl.spawn(|c| async move { c.load_featured().await }),
                Action::SaveFeatured => ctl.spawn(|c| c.save_featured()),
                Action::ListFrontImages => ctl.spawn(|c| c.list_front_images()),
                Action::FetchFrontImages => ctl.spawn(|c| c.fetch_front_images()),
                Action::OpenBundle(id) => ctl.spawn(move |c| c.open_bundle(id)),
                Action::NewBundle => ctl.spawn(|c| c.new_bundle()),
                Action::SaveBundle => ctl.spawn(|c| c.save_bundle()),
                Action::SearchBundleAdd => ctl.spawn(|c| c.search_bundle_add()),
                Action::ResolveBundle => ctl.spawn(|c| async move { c.resolve_bundle().await }),
                Action::LoadGifts => ctl.spawn(|c| async move { c.load_gifts().await }),
                Action::MakeGiftPage => ctl.spawn(|c| c.make_gift_page()),
                Action::FixGiftPage(id) => ctl.spawn(move |c| c.fix_gift_page(id)),
                Action::SearchGiftFurni => ctl.spawn(|c| c.search_gift_furni()),
                Action::AddGifts(list) => ctl.spawn(move |c| c.add_gifts(list)),
                Action::OpenGiftPicker => ctl.spawn(|c| c.open_gift_picker()),
                Action::RemoveGift(id) => ctl.spawn(move |c| c.remove_gift(id)),
                Action::SaveGifts => ctl.spawn(|c| c.save_gifts()),
                Action::LoadLimited => ctl.spawn(|c| async move { c.load_limited().await }),
                Action::LoadBcPages => ctl.spawn(|c| async move { c.load_bc_pages().await }),
                Action::SortPages { cat, parent, sort } => ctl.spawn(move |c| c.sort_pages(cat, parent, sort)),
                Action::SortFurni { cat, page, sort } => ctl.spawn(move |c| c.sort_furni(cat, page, sort)),
                Action::ChangeLimited(offer_id, action) => ctl.spawn(move |c| c.change_limited(offer_id, action)),
                Action::LoadVouchers => ctl.spawn(|c| async move { c.load_vouchers(None).await }),
                Action::VoucherUses(id) => ctl.spawn(move |c| async move { c.load_voucher_uses(id).await }),
                Action::SaveVoucher => ctl.spawn(|c| c.save_voucher()),
                Action::DeleteVoucher => ctl.spawn(|c| c.delete_voucher()),
                Action::GenerateVouchers => ctl.spawn(|c| c.generate_vouchers()),
                Action::LoadChecks => ctl.spawn(|c| async move { c.load_checks().await }),
                Action::FixClubGifts => ctl.spawn(|c| c.fix_club_gifts()),
                Action::DeleteDuplicates => ctl.spawn(|c| c.delete_duplicates()),
                Action::LoadBackups => ctl.spawn(|c| async move { c.load_backups().await }),
                Action::LoadHistory => ctl.spawn(|c| async move { c.load_history().await }),
                Action::LoadChanges(id) => ctl.spawn(move |c| async move { c.load_changes(id).await }),
                Action::ExportCatalogue => ctl.spawn(|c| c.export_catalogue()),
                Action::ImportCatalogue => ctl.spawn(|c| c.import_catalogue()),
                Action::ApplyImport => ctl.spawn(|c| c.apply_import()),
                Action::UndoOperation(id) => ctl.spawn(move |c| c.undo_operation(id)),
                Action::MakeBackup => ctl.spawn(|c| c.make_backup()),
                Action::RestoreBackup(file) => ctl.spawn(move |c| c.restore_backup(file)),
                Action::DeleteBackup(file) => ctl.spawn(move |c| c.delete_backup(file)),
                Action::MergePages(target, sources) => ctl.spawn(move |c| c.merge_pages(target, sources)),
                Action::PickRip => ctl.spawn(|c| c.pick_rip()),
                Action::PickMergeFurniture => ctl.spawn(|c| c.pick_furniture()),
                Action::PreviewMerge(folder) => ctl.spawn(move |c| c.preview_merge(folder)),
                Action::ApplyMerge => ctl.spawn(|c| c.apply_merge()),
                Action::ImportFile(file) => ctl.spawn(move |c| c.import_path(file)),
                Action::Publish => ctl.spawn(|c| c.publish()),
            }
        }
    }

    fn busy(&self) -> bool {
        self.state.lock().busy
    }

    fn session_changed(&mut self, shared: &Shared) {
        self.state.lock().close(shared);
    }
}

fn header(ui: &mut egui::Ui, palette: &Palette, s: &mut State, shared: &Shared, actions: &mut Vec<Action>) {
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.add(widgets::secondary_button(t("Back"))).clicked() {
                shared.request(Request::Go(AppPage::Dashboard));
            }
            if ui.add(widgets::secondary_button(t("Pages and offers →"))).on_hover_text(t("Pages and offers are edited in the Catalogue explorer: as the game shows them, with drag and drop.")).clicked() {
                shared.request(Request::Go(AppPage::CatalogExplorer));
            }
            let ready = s.session.is_some() && !s.busy;
            let publish = if s.unpublished { t("Publish changes") } else { t("Publish") };
            let hint = if s.items_unpublished {
                t("The emulator loads the furni (items_base, for the furni interactions changed) and the catalogue again and tells the players online to refresh it.")
            } else {
                t("The emulator loads the catalogue again and tells the players online to refresh it.")
            };
            if widgets::button(ui, ready, widgets::Look::Primary, publish).on_hover_text(hint).clicked() {
                actions.push(Action::Publish);
            }
            if widgets::button(ui, ready, widgets::Look::Small, t("Refresh")).clicked() {
                actions.push(Action::Refresh);
            }
            if s.login_visible && ui.add(widgets::primary_button(t("Log in to MariaDB"))).clicked() {
                actions.push(Action::Login);
            }
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.label(RichText::new(t("Catalogue")).size(13.0).strong());
                ui.add(egui::Label::new(RichText::new(&s.subtitle).size(12.0).color(palette.muted)).wrap());
            });
        });
    });
    if !s.status.text.is_empty() {
        ui.add_space(4.0);
        let color = if s.status.error { palette.error_text } else { palette.muted };
        ui.add(egui::Label::new(RichText::new(&s.status.text).size(12.0).color(color)).wrap());
    }
}

fn body(ui: &mut egui::Ui, palette: &Palette, s: &mut State, images: &mut FrontImages, actions: &mut Vec<Action>) {
    ui.horizontal(|ui| {
        for (tab, label) in [(Tab::FrontPage, t("Front page")), (Tab::ClubGifts, t("Club gifts")), (Tab::Bundles, t("Bundles")), (Tab::Limited, t("Limited")), (Tab::Vouchers, t("Vouchers")), (Tab::Pages, t("Page order")), (Tab::Checks, t("Checks")), (Tab::History, t("History")), (Tab::Backups, t("Backups")), (Tab::Merge, t("Merge a rip"))] {
            if ui.selectable_label(s.tab == tab, RichText::new(label).size(15.0)).clicked() && s.tab != tab {
                s.tab = tab;
                if tab == Tab::FrontPage && s.featured.is_none() && s.session.is_some() {
                    actions.push(Action::LoadFeatured);
                }
                if tab == Tab::ClubGifts && s.gifts_tab.gifts.is_none() && s.session.is_some() {
                    actions.push(Action::LoadGifts);
                }
                if tab == Tab::Limited && s.limited.is_none() && s.session.is_some() {
                    actions.push(Action::LoadLimited);
                }
                if tab == Tab::Vouchers && s.vouchers.is_none() && s.session.is_some() {
                    actions.push(Action::LoadVouchers);
                }
                if tab == Tab::Pages && s.order_cat == Catalogue::Builders && s.bc_pages.is_none() && s.session.is_some() {
                    actions.push(Action::LoadBcPages);
                }
                if tab == Tab::Checks && s.all_offers.is_none() && s.session.is_some() {
                    actions.push(Action::LoadChecks);
                }
                if tab == Tab::History && s.history.is_none() && s.session.is_some() {
                    actions.push(Action::LoadHistory);
                }
                if tab == Tab::Backups && s.backups.is_none() {
                    actions.push(Action::LoadBackups);
                }
            }
        }
    });
    ui.add_space(6.0);
    if s.tab == Tab::Merge {
        egui::CentralPanel::default().frame(frame(palette)).show_inside(ui, |ui| {
            egui::ScrollArea::vertical().id_salt("catalog-merge").auto_shrink([false, false]).show(ui, |ui| merge::show(ui, palette, s, actions));
        });
        return;
    }
    if s.tab == Tab::History {
        egui::CentralPanel::default().frame(frame(palette)).show_inside(ui, |ui| {
            egui::ScrollArea::vertical().id_salt("catalog-history").auto_shrink([false, false]).show(ui, |ui| history(ui, palette, s, actions));
        });
        return;
    }
    if s.tab == Tab::Backups {
        egui::CentralPanel::default().frame(frame(palette)).show_inside(ui, |ui| {
            egui::ScrollArea::vertical().id_salt("catalog-backups").auto_shrink([false, false]).show(ui, |ui| backups(ui, palette, s, actions));
        });
        return;
    }
    if s.tab == Tab::Checks {
        egui::CentralPanel::default().frame(frame(palette)).show_inside(ui, |ui| {
            egui::ScrollArea::vertical().id_salt("catalog-checks").auto_shrink([false, false]).show(ui, |ui| checks(ui, palette, s, actions));
        });
        return;
    }
    if s.tab == Tab::Vouchers {
        egui::CentralPanel::default().frame(frame(palette)).show_inside(ui, |ui| {
            egui::ScrollArea::vertical().id_salt("catalog-vouchers").auto_shrink([false, false]).show(ui, |ui| vouchers(ui, palette, s, actions));
        });
        return;
    }
    if s.tab == Tab::Bundles {
        egui::CentralPanel::default().frame(frame(palette)).show_inside(ui, |ui| {
            egui::ScrollArea::vertical().id_salt("catalog-bundles").auto_shrink([false, false]).show(ui, |ui| bundles::show(ui, palette, s, images, actions));
        });
        return;
    }
    if s.tab == Tab::ClubGifts {
        egui::CentralPanel::default().frame(frame(palette)).show_inside(ui, |ui| {
            egui::ScrollArea::vertical().id_salt("catalog-club-gifts").auto_shrink([false, false]).show(ui, |ui| club_gifts::show(ui, palette, s, images, actions));
        });
        return;
    }
    if s.tab == Tab::Pages {
        egui::CentralPanel::default().frame(frame(palette)).show_inside(ui, |ui| {
            egui::ScrollArea::vertical().id_salt("catalog-page-order").auto_shrink([false, false]).show(ui, |ui| page_order(ui, palette, s, actions));
        });
        page_order_window(ui.ctx(), palette, s, actions);
        furni_sort_window(ui.ctx(), palette, s, actions);
        return;
    }
    if s.tab == Tab::Limited {
        egui::CentralPanel::default().frame(frame(palette)).show_inside(ui, |ui| {
            egui::ScrollArea::vertical().id_salt("catalog-limited").auto_shrink([false, false]).show(ui, |ui| limited(ui, palette, s, actions));
        });
        return;
    }
    // The front page slots (the first tab). Pages and offers are edited in the Catalogue explorer.
    egui::CentralPanel::default().frame(frame(palette)).show_inside(ui, |ui| {
        egui::ScrollArea::vertical().id_salt("catalog-front-page").auto_shrink([false, false]).show(ui, |ui| front_page::show(ui, palette, s, images, actions));
    });
}

/// A text field keeps its own width: in a grid, `desired_width` is capped at the column's width of the frame before, so
/// a field sharing a column with a small one (the slot number) stayed narrow.
const FIELD_HEIGHT: f32 = 26.0;

fn labelled(ui: &mut egui::Ui, palette: &Palette, label: &str) {
    ui.label(RichText::new(label).size(12.0).color(palette.muted));
}

fn number(ui: &mut egui::Ui, value: &mut i64, range: std::ops::RangeInclusive<i64>) {
    ui.add(egui::DragValue::new(value).range(range).speed(1));
}

/// What the limited series can be sorted on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LimitedKey {
    CatalogName,
    Page,
    Sold,
    Size,
    Left,
    Id,
}

impl LimitedKey {
    const ALL: [LimitedKey; 6] = [LimitedKey::CatalogName, LimitedKey::Page, LimitedKey::Sold, LimitedKey::Size, LimitedKey::Left, LimitedKey::Id];

    fn compare(a: &&LimitedSeries, b: &&LimitedSeries, key: LimitedKey) -> std::cmp::Ordering {
        match key {
            LimitedKey::CatalogName => multi_sort::text(&a.catalog_name, &b.catalog_name),
            LimitedKey::Page => multi_sort::text(&a.page_caption, &b.page_caption).then(a.page_id.cmp(&b.page_id)),
            LimitedKey::Sold => a.sold.cmp(&b.sold),
            LimitedKey::Size => a.stack.cmp(&b.stack),
            LimitedKey::Left => (a.stack - a.sold).cmp(&(b.stack - b.sold)),
            LimitedKey::Id => a.offer_id.cmp(&b.offer_id),
        }
    }
}

impl multi_sort::Field for LimitedKey {
    fn label(self) -> &'static str {
        match self {
            LimitedKey::CatalogName => t("Catalogue name"),
            LimitedKey::Page => t("Page"),
            LimitedKey::Sold => t("Sold"),
            LimitedKey::Size => t("Series size"),
            LimitedKey::Left => t("Left to sell"),
            LimitedKey::Id => t("Offer id"),
        }
    }

    fn directions(self) -> [&'static str; 2] {
        match self {
            LimitedKey::CatalogName | LimitedKey::Page => multi_sort::alphabetical(),
            _ => multi_sort::numeric(),
        }
    }
}

/// What the duplicate offers can be sorted on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DuplicateKey {
    CatalogName,
    Page,
    Price,
    Currency,
    Hc,
    Limited,
    Id,
}

impl DuplicateKey {
    const ALL: [DuplicateKey; 7] =
        [DuplicateKey::CatalogName, DuplicateKey::Page, DuplicateKey::Price, DuplicateKey::Currency, DuplicateKey::Hc, DuplicateKey::Limited, DuplicateKey::Id];

    fn compare(a: &Offer, b: &Offer, key: DuplicateKey, page: &impl Fn(i64) -> String) -> std::cmp::Ordering {
        match key {
            DuplicateKey::CatalogName => multi_sort::text(&a.catalog_name, &b.catalog_name),
            DuplicateKey::Page => multi_sort::text(&page(a.page_id), &page(b.page_id)),
            DuplicateKey::Price => (a.cost_credits, a.cost_points).cmp(&(b.cost_credits, b.cost_points)),
            DuplicateKey::Currency => {
                let currency = |o: &Offer| if o.cost_points > 0 { o.points_type } else { -1 };
                currency(a).cmp(&currency(b))
            }
            DuplicateKey::Hc => b.club_only.cmp(&a.club_only),
            DuplicateKey::Limited => (a.limited_stack <= 0, a.limited_stack).cmp(&(b.limited_stack <= 0, b.limited_stack)),
            DuplicateKey::Id => a.id.cmp(&b.id),
        }
    }
}

impl multi_sort::Field for DuplicateKey {
    fn label(self) -> &'static str {
        match self {
            DuplicateKey::CatalogName => t("Catalogue name"),
            DuplicateKey::Page => t("Page"),
            DuplicateKey::Price => t("Price"),
            DuplicateKey::Currency => t("Currency"),
            DuplicateKey::Hc => "HC",
            DuplicateKey::Limited => t("Limited (LTD)"),
            DuplicateKey::Id => t("Offer id"),
        }
    }

    fn directions(self) -> [&'static str; 2] {
        match self {
            DuplicateKey::CatalogName | DuplicateKey::Page => multi_sort::alphabetical(),
            DuplicateKey::Price => [t("cheapest first"), t("most expensive first")],
            DuplicateKey::Currency => [t("credits first, then by currency number"), t("highest currency number first")],
            DuplicateKey::Hc => [t("HC first"), t("HC last")],
            DuplicateKey::Limited => [t("LTD first, smallest series first"), t("LTD last")],
            DuplicateKey::Id => multi_sort::numeric(),
        }
    }
}

/// The duplicate groups with their offers in the order of `sort`, and the groups in the order of their first offer.
fn sorted_groups(offers: &[Offer], mut groups: Vec<Vec<usize>>, sort: &Sort<DuplicateKey>, page: &impl Fn(i64) -> String) -> Vec<Vec<usize>> {
    let compare = |a: &usize, b: &usize, key: DuplicateKey| DuplicateKey::compare(&offers[*a], &offers[*b], key, page);
    for group in &mut groups {
        sort.apply(group, compare);
    }
    groups.sort_by(|a, b| match (a.first(), b.first()) {
        (Some(a), Some(b)) => sort.compare(a, b, compare),
        _ => std::cmp::Ordering::Equal,
    });
    groups
}

/// A "Sort ..." button and, when the list is sorted, how; "As loaded" goes back to the order it came in.
fn sort_bar<K: multi_sort::Field>(ui: &mut egui::Ui, palette: &Palette, sort: &mut Option<Sort<K>>, open: &mut Option<Sort<K>>, first: K, enabled: bool) {
    ui.horizontal_wrapped(|ui| {
        if widgets::button(ui, enabled, widgets::Look::Small, t("Sort ...")).on_hover_text(t("Sort this list on up to 3 keys (only how it is shown).")).clicked() {
            *open = Some(sort.unwrap_or(Sort::of(&[(first, false)])));
        }
        if let Some(current) = sort {
            ui.label(RichText::new(tf("Sorted: {sort}", &[("sort", &current.describe())])).size(12.0).color(palette.muted));
            if ui.add(small(t("As loaded"))).clicked() {
                *sort = None;
            }
        }
    });
}

/// The sort window of a list that is only shown sorted: Apply keeps the keys for the list.
fn sort_list_window<K: multi_sort::Field>(ctx: &egui::Context, palette: &Palette, id: &str, title: &str, keys: &[K], sort: &mut Option<Sort<K>>, open: &mut Option<Sort<K>>) {
    let Some(mut chosen) = open.take() else { return };
    match multi_sort::window(ctx, palette, id, title, t("Sort"), keys, &mut chosen, false) {
        multi_sort::Outcome::Open => *open = Some(chosen),
        multi_sort::Outcome::Close => {}
        multi_sort::Outcome::Apply(chosen) => *sort = Some(chosen),
    }
}

/// The name of a heading: its caption, or "the top level" for the parent of the tabs (a page that is not there).
fn heading_name(pages: &[Page], parent: i64) -> String {
    pages.iter().find(|p| p.id == parent).map(|p| p.caption.clone()).unwrap_or_else(|| t("the top level (the tabs)").to_string())
}

/// The headings of a catalogue: every page (and the top level, the tabs) with two or more pages under it, in tree
/// order, with its depth and how many pages are under it.
fn headings(pages: &[Page]) -> Vec<(i64, usize, usize)> {
    // How many pages are under each page, counted once (not once per page: this runs every frame).
    let mut counts: std::collections::HashMap<i64, usize> = std::collections::HashMap::new();
    for page in pages.iter().filter(|p| p.parent_id != p.id) {
        *counts.entry(page.parent_id).or_default() += 1;
    }
    let under = |parent: i64| counts.get(&parent).copied().unwrap_or(0);
    let ids: std::collections::HashSet<i64> = pages.iter().map(|p| p.id).collect();
    let mut rows = Vec::new();
    // The tabs hang off a parent that is not a page (-1 in a usual hotel).
    let mut tops: Vec<i64> = pages.iter().map(|p| p.parent_id).filter(|parent| !ids.contains(parent)).collect();
    tops.sort_unstable();
    tops.dedup();
    for top in tops {
        if under(top) > 1 {
            rows.push((top, 0, under(top)));
        }
    }
    for row in catalog_admin::tree(pages) {
        let page = &pages[row.index];
        let count = under(page.id);
        if count > 1 {
            rows.push((page.id, row.depth + 1, count));
        }
    }
    rows
}

/// The Page order tab: every heading of the catalogue or the Builders Club, each with a Sort button for the pages
/// under it.
fn page_order(ui: &mut egui::Ui, palette: &Palette, s: &mut State, actions: &mut Vec<Action>) {
    ui.label(widgets::title_text(t("Page order"), 17.0));
    widgets::muted(ui, palette, t("Every page with two or more pages under it (and the top level, the tabs). Sort puts the pages directly under it in a new order on up to 3 keys; the pages under those keep theirs."), 12.5);
    ui.add_space(6.0);
    let ready = s.session.is_some() && !s.busy;
    ui.horizontal(|ui| {
        for (cat, label) in [(Catalogue::Normal, t("Catalogue")), (Catalogue::Builders, t("Builders Club"))] {
            if ui.selectable_label(s.order_cat == cat, RichText::new(label).size(13.5)).clicked() && s.order_cat != cat {
                s.order_cat = cat;
                if cat == Catalogue::Builders && s.bc_pages.is_none() && s.session.is_some() {
                    actions.push(Action::LoadBcPages);
                }
            }
        }
        ui.add_space(12.0);
        if widgets::button(ui, ready, widgets::Look::Small, t("Reload")).clicked() {
            actions.push(if s.order_cat == Catalogue::Builders { Action::LoadBcPages } else { Action::Refresh });
        }
        ui.add_sized([260.0, FIELD_HEIGHT], egui::TextEdit::singleline(&mut s.order_search).hint_text(t("Search by name or page id")));
    });
    ui.add_space(6.0);
    let pages = if s.order_cat == Catalogue::Builders {
        match s.bc_pages.as_ref() {
            Some(pages) => pages,
            None => {
                widgets::muted(ui, palette, t("Loading ..."), 12.5);
                return;
            }
        }
    } else {
        &s.pages
    };
    let rows = headings(pages);
    let query = s.order_search.trim().to_lowercase();
    let mut shown = 0;
    for (id, depth, count) in rows {
        let name = heading_name(pages, id);
        if !query.is_empty() && !name.to_lowercase().contains(&query) && id.to_string() != query {
            continue;
        }
        shown += 1;
        ui.horizontal(|ui| {
            ui.add_space(depth as f32 * 18.0);
            if widgets::button(ui, ready, widgets::Look::Small, t("Sort ...")).clicked() {
                let sort = s.last_order.unwrap_or(PageSort::of(&[(PageKey::Caption, false)]));
                s.order_form = Some((s.order_cat, id, sort));
            }
            ui.label(RichText::new(&name).size(13.0));
            let facts = if pages.iter().any(|p| p.id == id) {
                tf("#{id} · {count} pages under it", &[("id", &id.to_string()), ("count", &count.to_string())])
            } else {
                tf("{count} tabs", &[("count", &count.to_string())])
            };
            widgets::muted(ui, palette, &facts, 11.5);
        });
    }
    if shown == 0 {
        widgets::muted(ui, palette, t("No page has two or more pages under it."), 12.5);
    }

    // The furni of one page: find it, then sort its offers.
    ui.add_space(14.0);
    ui.label(widgets::title_text(t("Furni on a page"), 15.0));
    widgets::muted(ui, palette, t("Find a page, then Sort furni ... puts its offers in a new order on up to 3 keys (name, class name, price, currency, HC, limited ...)."), 12.5);
    ui.add_space(4.0);
    ui.add_sized([260.0, FIELD_HEIGHT], egui::TextEdit::singleline(&mut s.furni_page_search).hint_text(t("Search by name or page id")));
    ui.add_space(4.0);
    let query = s.furni_page_search.trim().to_lowercase();
    if query.is_empty() {
        widgets::muted(ui, palette, t("Type a page name or id to find the page."), 12.0);
        return;
    }
    let found: Vec<&Page> = pages.iter().filter(|p| p.caption.to_lowercase().contains(&query) || p.caption_save.to_lowercase().contains(&query) || p.id.to_string() == query).take(FURNI_PAGES_SHOWN).collect();
    if found.is_empty() {
        widgets::muted(ui, palette, t("No page found."), 12.0);
    }
    for page in found {
        ui.horizontal(|ui| {
            if widgets::button(ui, ready, widgets::Look::Small, t("Sort furni ...")).clicked() {
                let sort = opening_sort(s.last_furni_sort, &SortKey::of_page(s.order_cat, &page.layout));
                s.furni_form = Some((s.order_cat, page.id, sort));
            }
            ui.label(RichText::new(&page.caption).size(13.0));
            widgets::muted(ui, palette, &format!("#{} · {}", page.id, page.layout), 11.5);
        });
    }
}

/// The most pages the furni search lists at once.
const FURNI_PAGES_SHOWN: usize = 40;

/// The furni sort window of the Page order tab.
fn furni_sort_window(ctx: &egui::Context, palette: &Palette, s: &mut State, actions: &mut Vec<Action>) {
    let Some((cat, page, sort)) = s.furni_form.as_mut() else { return };
    let (cat, page) = (*cat, *page);
    let pages = if cat == Catalogue::Builders { s.bc_pages.as_deref().unwrap_or_default() } else { &s.pages };
    let title = tf("Sort the furni of {page}", &[("page", &heading_name(pages, page))]);
    match multi_sort::window(ctx, palette, "manager-furni", &title, t("Sort the furni"), &SortKey::of_page(cat, &page_layout(pages, page)), sort, s.busy) {
        multi_sort::Outcome::Open => {}
        multi_sort::Outcome::Close => s.furni_form = None,
        multi_sort::Outcome::Apply(sort) => {
            s.furni_form = None;
            s.last_furni_sort = Some(sort);
            actions.push(Action::SortFurni { cat, page, sort });
        }
    }
}

/// The sort window of the Page order tab.
fn page_order_window(ctx: &egui::Context, palette: &Palette, s: &mut State, actions: &mut Vec<Action>) {
    let Some((cat, parent, sort)) = s.order_form.as_mut() else { return };
    let (cat, parent) = (*cat, *parent);
    let pages = if cat == Catalogue::Builders { s.bc_pages.as_deref().unwrap_or_default() } else { &s.pages };
    let count = pages.iter().filter(|p| p.parent_id == parent && p.id != parent).count();
    let title = tf("Sort the {count} pages under {page}", &[("count", &count.to_string()), ("page", &heading_name(pages, parent))]);
    match multi_sort::window(ctx, palette, "manager-pages", &title, t("Sort the pages"), &PageKey::of(cat), sort, s.busy) {
        multi_sort::Outcome::Open => {}
        multi_sort::Outcome::Close => s.order_form = None,
        multi_sort::Outcome::Apply(sort) => {
            s.order_form = None;
            s.last_order = Some(sort);
            actions.push(Action::SortPages { cat, parent, sort });
        }
    }
}

fn limited(ui: &mut egui::Ui, palette: &Palette, s: &mut State, actions: &mut Vec<Action>) {
    ui.label(widgets::title_text(t("Limited series"), 17.0));
    widgets::muted(ui, palette, t("Every limited offer with how many are sold. A series only grows; one with no sales can end, one with sales can be removed with them (furni already bought keeps its number)."), 12.5);
    ui.add_space(6.0);
    let busy = s.busy;
    ui.horizontal(|ui| {
        if widgets::button(ui, s.session.is_some() && !busy, widgets::Look::Small, t("Reload")).clicked() {
            actions.push(Action::LoadLimited);
        }
        ui.add_sized([280.0, FIELD_HEIGHT], egui::TextEdit::singleline(&mut s.limited_search).hint_text(t("Search by name, page or offer id")));
    });
    ui.add_space(6.0);
    let Some(list) = s.limited.as_ref() else {
        widgets::muted(ui, palette, t("Loading ..."), 12.5);
        return;
    };
    let query = s.limited_search.trim().to_lowercase();
    let mut shown: Vec<&LimitedSeries> = list
        .iter()
        .filter(|l| query.is_empty() || l.catalog_name.to_lowercase().contains(&query) || l.page_caption.to_lowercase().contains(&query) || l.offer_id.to_string() == query)
        .collect();
    sort_bar(ui, palette, &mut s.limited_sort, &mut s.limited_sort_open, LimitedKey::CatalogName, list.len() > 1);
    let title = tf("Sort {count} limited series", &[("count", &list.len().to_string())]);
    sort_list_window(ui.ctx(), palette, "catalog-limited", &title, &LimitedKey::ALL, &mut s.limited_sort, &mut s.limited_sort_open);
    if let Some(sort) = &s.limited_sort {
        sort.apply(&mut shown, LimitedKey::compare);
    }
    if shown.is_empty() {
        widgets::muted(ui, palette, t("No limited series."), 12.5);
        return;
    }
    let sizes = &mut s.limited_sizes;
    egui::Grid::new("catalog-limited-grid").striped(true).num_columns(5).spacing([14.0, 6.0]).show(ui, |ui| {
        for heading in [t("Offer"), t("Page"), t("Sold"), t("Size"), ""] {
            ui.label(RichText::new(heading).size(11.5).color(palette.muted).strong());
        }
        ui.end_row();
        for series in shown {
            ui.label(RichText::new(format!("{}  #{}", series.catalog_name, series.offer_id)).size(12.5));
            ui.label(RichText::new(if series.page_caption.is_empty() { format!("#{}", series.page_id) } else { series.page_caption.clone() }).size(12.0));
            ui.label(RichText::new(format!("{} / {}", series.sold, series.stack)).size(12.0));
            let size = sizes.entry(series.offer_id).or_insert(series.stack.max(1));
            ui.add(egui::DragValue::new(size).range(1..=catalog_admin::MAX_LIMITED_STACK).speed(1));
            let size = *size;
            ui.horizontal(|ui| {
                let grow = LimitedAction::Grow(size);
                if widgets::button(ui, !busy && catalog_admin::limited_problem(series, grow).is_none(), widgets::Look::Small, t("Grow")).clicked() {
                    actions.push(Action::ChangeLimited(series.offer_id, grow));
                }
                if series.sold == 0 {
                    if widgets::button(ui, !busy && series.stack > 0, widgets::Look::Small, t("No longer limited")).clicked() {
                        actions.push(Action::ChangeLimited(series.offer_id, LimitedAction::End));
                    }
                } else if widgets::button(ui, !busy, widgets::Look::Small, t("Remove with its sales")).clicked() {
                    actions.push(Action::ChangeLimited(series.offer_id, LimitedAction::RemoveWithSales));
                }
            });
            ui.end_row();
        }
    });
}

fn vouchers(ui: &mut egui::Ui, palette: &Palette, s: &mut State, actions: &mut Vec<Action>) {
    ui.label(widgets::title_text(t("Vouchers"), 17.0));
    widgets::muted(ui, palette, t("Codes players type in the catalogue to get credits, points or an offer. Uses: how many times in all (0 without end); per player: how many times one player (-1 without end)."), 12.5);
    ui.add_space(6.0);
    let busy = s.busy;
    let ready = s.session.is_some() && !busy;
    ui.horizontal(|ui| {
        if widgets::button(ui, ready, widgets::Look::Small, t("Reload")).clicked() {
            actions.push(Action::LoadVouchers);
        }
        if widgets::button(ui, ready && s.vouchers.is_some(), widgets::Look::Small, t("New voucher")).clicked() {
            let draft = Voucher { credits: 100, amount: 1, limit: 1, ..Voucher::default() };
            s.voucher = Some(draft.clone());
            s.voucher_edit = Some(draft);
            s.voucher_uses.clear();
        }
        ui.add_sized([240.0, FIELD_HEIGHT], egui::TextEdit::singleline(&mut s.voucher_search).hint_text(t("Search codes")));
    });
    ui.add_space(6.0);
    let Some(list) = s.vouchers.clone() else {
        widgets::muted(ui, palette, t("Loading ..."), 12.5);
        return;
    };

    if s.voucher_edit.is_some() {
        voucher_form(ui, palette, s, &list, actions);
        ui.add_space(12.0);
    }

    let query = s.voucher_search.trim().to_lowercase();
    let shown: Vec<&Voucher> = list.iter().filter(|v| query.is_empty() || v.code.to_lowercase().contains(&query)).collect();
    if shown.is_empty() {
        widgets::muted(ui, palette, t("No vouchers."), 12.5);
        return;
    }
    let selected = s.voucher.as_ref().map(|v| v.id);
    let mut select = None;
    egui::Grid::new("catalog-vouchers-grid").striped(true).num_columns(5).spacing([14.0, 4.0]).show(ui, |ui| {
        for heading in [t("Code"), t("Gives"), t("Used"), t("Per player"), "#"] {
            ui.label(RichText::new(heading).size(11.5).color(palette.muted).strong());
        }
        ui.end_row();
        for voucher in shown {
            let code = if selected == Some(voucher.id) { RichText::new(&voucher.code).strong() } else { RichText::new(&voucher.code) };
            if ui.add(egui::Label::new(code.size(12.5).monospace()).sense(egui::Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                select = Some(voucher.id);
            }
            let mut gives = Vec::new();
            if voucher.credits > 0 {
                gives.push(tf("{n} credits", &[("n", &voucher.credits.to_string())]));
            }
            if voucher.points > 0 {
                gives.push(tf("{n} points ({type})", &[("n", &voucher.points.to_string()), ("type", &voucher.points_type.to_string())]));
            }
            if voucher.catalog_item_id > 0 {
                gives.push(tf("offer #{id}", &[("id", &voucher.catalog_item_id.to_string())]));
            }
            ui.label(RichText::new(gives.join(", ")).size(12.0));
            let total = if voucher.amount > 0 { voucher.amount.to_string() } else { "∞".into() };
            ui.label(RichText::new(format!("{} / {}", voucher.used, total)).size(12.0));
            ui.label(RichText::new(if voucher.limit > 0 { voucher.limit.to_string() } else { "∞".into() }).size(12.0));
            ui.label(RichText::new(voucher.id.to_string()).size(11.5).color(palette.subtle));
            ui.end_row();
        }
    });
    if let Some(id) = select {
        if let Some(voucher) = list.iter().find(|v| v.id == id).cloned() {
            s.voucher = Some(voucher.clone());
            s.voucher_edit = Some(voucher);
            s.voucher_uses.clear();
            actions.push(Action::VoucherUses(id));
        }
    }
}

fn voucher_form(ui: &mut egui::Ui, palette: &Palette, s: &mut State, list: &[Voucher], actions: &mut Vec<Action>) {
    let busy = s.busy;
    let is_new = s.voucher_edit.as_ref().is_some_and(|v| v.id <= 0);
    let changed = s.voucher_edit != s.voucher || is_new;
    let problem = s.voucher_edit.as_ref().and_then(|v| catalog_admin::voucher_problem(v, list));
    let Some(code) = s.voucher.as_ref().map(|v| v.code.clone()) else { return };
    let title = if is_new { t("New voucher").to_string() } else { tf("Voucher {code}", &[("code", &code)]) };
    widgets::card_frame(palette).inner_margin(10).corner_radius(8).show(ui, |ui| {
        ui.label(widgets::title_text(&title, 15.0));
        ui.add_space(4.0);
        let Some(voucher) = s.voucher_edit.as_mut() else { return };
        egui::Grid::new("catalog-voucher-form").num_columns(4).spacing([12.0, 6.0]).show(ui, |ui| {
            labelled(ui, palette, t("Code"));
            ui.add_sized([160.0, FIELD_HEIGHT], egui::TextEdit::singleline(&mut voucher.code).char_limit(catalog_admin::MAX_VOUCHER_CODE));
            labelled(ui, palette, t("Credits"));
            number(ui, &mut voucher.credits, 0..=1_000_000_000);
            ui.end_row();

            labelled(ui, palette, t("Points"));
            ui.horizontal(|ui| {
                number(ui, &mut voucher.points, 0..=1_000_000_000);
                ui.label(RichText::new(t("type")).size(12.0).color(palette.muted));
                number(ui, &mut voucher.points_type, 0..=1000);
            });
            labelled(ui, palette, t("Offer id"));
            number(ui, &mut voucher.catalog_item_id, 0..=i32::MAX as i64);
            ui.end_row();

            labelled(ui, palette, t("Uses"));
            number(ui, &mut voucher.amount, 0..=10_000_000);
            labelled(ui, palette, t("Per player"));
            number(ui, &mut voucher.limit, -1..=10_000);
            ui.end_row();
        });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if widgets::button(ui, changed && problem.is_none() && !busy, widgets::Look::Primary, t("Save voucher")).clicked() {
                actions.push(Action::SaveVoucher);
            }
            if widgets::button(ui, changed && !busy, widgets::Look::Small, t("Undo changes")).clicked() {
                if is_new {
                    s.voucher = None;
                    s.voucher_edit = None;
                } else {
                    s.voucher_edit = s.voucher.clone();
                }
            }
            if !is_new && widgets::button(ui, !busy, widgets::Look::Small, t("Delete voucher")).clicked() {
                actions.push(Action::DeleteVoucher);
            }
            if let Some(problem) = &problem {
                ui.label(RichText::new(problem).size(12.0).color(palette.error_text));
            } else if changed {
                ui.label(RichText::new(t("Not saved yet.")).size(12.0).color(palette.muted));
            }
        });

        ui.add_space(8.0);
        ui.label(RichText::new(t("Make many codes that give the same")).size(12.5).strong());
        if s.generate_length == 0 {
            s.generate_length = 10;
            s.generate_count = 10;
        }
        ui.horizontal(|ui| {
            labelled(ui, palette, t("Prefix"));
            ui.add_sized([90.0, FIELD_HEIGHT], egui::TextEdit::singleline(&mut s.generate_prefix).char_limit(6));
            labelled(ui, palette, t("Length"));
            ui.add(egui::DragValue::new(&mut s.generate_length).range(4..=catalog_admin::MAX_VOUCHER_CODE));
            labelled(ui, palette, t("How many"));
            ui.add(egui::DragValue::new(&mut s.generate_count).range(1..=catalog_admin::MAX_GENERATED_VOUCHERS));
            let gives = s.voucher_edit.as_ref().map(|v| Voucher { code: "X".into(), id: -1, ..v.clone() });
            let can = gives.is_some_and(|v| catalog_admin::voucher_problem(&v, &[]).is_none());
            if widgets::button(ui, can && !busy, widgets::Look::Small, t("Make codes")).on_hover_text(t("Adds new vouchers with random codes, each giving what the form above shows.")).clicked() {
                actions.push(Action::GenerateVouchers);
            }
        });

        if !is_new {
            ui.add_space(8.0);
            ui.label(RichText::new(tf("Used by ({count})", &[("count", &s.voucher_uses.len().to_string())])).size(12.5).strong());
            if s.voucher_uses.is_empty() {
                widgets::muted(ui, palette, t("Nobody used it yet."), 12.0);
            }
            for usage in s.voucher_uses.iter().take(100) {
                let name = if usage.username.is_empty() { format!("#{}", usage.user_id) } else { usage.username.clone() };
                let when = catalog_admin::expiry_text(usage.timestamp);
                ui.label(RichText::new(format!("{name}  ·  {when}")).size(12.0));
            }
        }
    });
}

fn checks(ui: &mut egui::Ui, palette: &Palette, s: &mut State, actions: &mut Vec<Action>) {
    let busy = s.busy;
    ui.horizontal(|ui| {
        ui.label(widgets::title_text(t("Checks"), 17.0));
        if widgets::button(ui, s.session.is_some() && !busy, widgets::Look::Small, t("Check again")).clicked() {
            actions.push(Action::LoadChecks);
        }
    });
    let Some(offers) = s.all_offers.clone() else {
        widgets::muted(ui, palette, t("Loading ..."), 12.5);
        return;
    };
    let page_name = |id: i64| s.pages.iter().find(|p| p.id == id).map(|p| format!("{} #{}", p.caption, p.id)).unwrap_or_else(|| format!("#{id}"));

    ui.add_space(6.0);
    let count = s.health.as_ref().map_or(0, |p| p.len());
    if count > 0 {
        sort_bar(ui, palette, &mut s.health_sort, &mut s.health_sort_open, ProblemKey::Id, count > 1);
        let title = tf("Sort {count} problems", &[("count", &count.to_string())]);
        sort_list_window(ui.ctx(), palette, "catalog-health", &title, &ProblemKey::ALL, &mut s.health_sort, &mut s.health_sort_open);
    }
    let gift_problems = s.health.as_ref().map_or(0, |p| p.iter().filter(|p| p.kind.code().starts_with("MANAGER_CLUB_GIFT")).count());
    if gift_problems > 0 {
        let label = tf("Fix the club gifts ({count}) ...", &[("count", &gift_problems.to_string())]);
        let hover = t("Makes the club gift page usable, the HC days a number, each gift one furni and free: in one go, which History can undo.");
        if widgets::button(ui, s.session.is_some() && !busy, widgets::Look::Small, &label).on_hover_text(hover).clicked() {
            actions.push(Action::FixClubGifts);
        }
    }
    health(ui, palette, s.health.as_deref().unwrap_or(&[]), s.health.is_some(), s.assets_read, s.health_sort.as_ref());
    ui.add_space(12.0);
    let page_groups = catalog_admin::duplicate_page_groups(&s.pages);
    ui.label(RichText::new(tf("Pages with the same internal name ({count})", &[("count", &page_groups.len().to_string())])).size(14.0).strong());
    widgets::muted(ui, palette, t("The client opens a page by its internal name: of these, links reach only one. Give each its own name."), 12.0);
    let mut open = None;
    for group in &page_groups {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(&s.pages[group[0]].caption_save).size(12.5).monospace());
            let target = s.pages[group[0]].id;
            let ids: Vec<i64> = group.iter().map(|i| s.pages[*i].id).collect();
            if widgets::button(ui, !busy, widgets::Look::Small, &tf("Merge into #{id}", &[("id", &target.to_string())])).on_hover_text(t("Move the offers, sub-pages and front page tiles of the others to the first, then delete the others.")).clicked() {
                actions.push(Action::MergePages(target, ids));
            }
            for index in group {
                let page = &s.pages[*index];
                if ui.link(format!("{} #{}", page.caption, page.id)).clicked() {
                    open = Some(page.id);
                }
            }
        });
    }
    if page_groups.is_empty() {
        widgets::muted(ui, palette, t("None."), 12.0);
    }

    ui.add_space(12.0);
    let mut groups = catalog_admin::duplicate_offer_groups(&offers);
    ui.label(RichText::new(tf("Offers that sell the same furni ({count})", &[("count", &groups.len().to_string())])).size(14.0).strong());
    sort_bar(ui, palette, &mut s.duplicates_sort, &mut s.duplicates_sort_open, DuplicateKey::CatalogName, !groups.is_empty());
    let title = tf("Sort {count} groups of offers", &[("count", &groups.len().to_string())]);
    sort_list_window(ui.ctx(), palette, "catalog-duplicates", &title, &DuplicateKey::ALL, &mut s.duplicates_sort, &mut s.duplicates_sort_open);
    if let Some(sort) = &s.duplicates_sort {
        groups = sorted_groups(&offers, groups, sort, &page_name);
    }
    widgets::muted(ui, palette, t("Tick the copies to delete; offers with sold limited numbers are kept. Same furni with other extra data (a poster, a trophy text) is not counted."), 12.0);
    let ticked_count = offers.iter().filter(|o| s.duplicates_ticked.contains(&o.id)).count();
    ui.horizontal(|ui| {
        if widgets::button(ui, !busy && ticked_count > 0, widgets::Look::Primary, &tf("Delete ticked ({count})", &[("count", &ticked_count.to_string())])).clicked() {
            actions.push(Action::DeleteDuplicates);
        }
        if widgets::button(ui, !busy && !groups.is_empty(), widgets::Look::Small, t("Tick all but the first of each")).clicked() {
            s.duplicates_ticked = groups
                .iter()
                .flat_map(|g| g.iter().skip(1))
                .map(|i| &offers[*i])
                .filter(|o| catalog_admin::offer_delete_problem(o).is_none())
                .map(|o| o.id)
                .collect();
        }
        if widgets::button(ui, !busy && ticked_count > 0, widgets::Look::Small, t("Untick all")).clicked() {
            s.duplicates_ticked.clear();
        }
    });
    if groups.is_empty() {
        widgets::muted(ui, palette, t("None."), 12.0);
    }
    for (number, group) in groups.iter().enumerate().take(300) {
        widgets::card_frame(palette).inner_margin(6).corner_radius(6).show(ui, |ui| {
            for index in group {
                let offer = &offers[*index];
                ui.horizontal(|ui| {
                    let mut ticked = s.duplicates_ticked.contains(&offer.id);
                    let can = catalog_admin::offer_delete_problem(offer).is_none();
                    if widgets::enabled_with(ui, can && !busy, &mut ticked, |ui, value| ui.add(egui::Checkbox::without_text(value))).changed() {
                        if ticked {
                            s.duplicates_ticked.insert(offer.id);
                        } else {
                            s.duplicates_ticked.remove(&offer.id);
                        }
                    }
                    ui.label(RichText::new(format!("{}  #{}", offer.catalog_name, offer.id)).size(12.5));
                    ui.label(RichText::new(format!("[{}]", offer.item_ids)).size(11.5).color(palette.subtle));
                    // Open it in the Catalogue explorer (its tree has a search on the name or id).
                    ui.label(RichText::new(page_name(offer.page_id)).size(11.5));
                    ui.label(RichText::new(tf("{n} credits", &[("n", &offer.cost_credits.to_string())])).size(11.5).color(palette.muted));
                    if !can {
                        ui.label(RichText::new(t("limited, sold")).size(11.5).color(palette.subtle));
                    }
                });
            }
        });
        if number + 1 == 300 {
            widgets::muted(ui, palette, t("Only the first 300 groups are shown."), 12.0);
        }
        ui.add_space(4.0);
    }
}

fn backups(ui: &mut egui::Ui, palette: &Palette, s: &mut State, actions: &mut Vec<Action>) {
    let busy = s.busy;
    transfer(ui, palette, s, actions);
    ui.add_space(14.0);
    ui.horizontal(|ui| {
        ui.label(widgets::title_text(t("Backups"), 17.0));
        if widgets::button(ui, !busy, widgets::Look::Small, t("Reload")).clicked() {
            actions.push(Action::LoadBackups);
        }
    });
    widgets::muted(
        ui,
        palette,
        &tf("Copies of the catalogue (pages, offers, front page, vouchers) on the server, in {folder}. Make one before a big change; Roll back puts one back after a backup of the catalogue as it is then. Sold limited numbers and voucher uses are never part of it.", &[("folder", &catalog_admin::backup_folder())]),
        12.5,
    );
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.add_sized([240.0, FIELD_HEIGHT], egui::TextEdit::singleline(&mut s.backup_label).hint_text(t("Name (optional), e.g. before-summer-sale")).char_limit(40));
        if widgets::button(ui, !busy, widgets::Look::Primary, t("Make backup")).clicked() {
            actions.push(Action::MakeBackup);
        }
    });
    ui.add_space(8.0);
    let Some(list) = s.backups.as_ref() else {
        widgets::muted(ui, palette, t("Loading ..."), 12.5);
        return;
    };
    if list.is_empty() {
        widgets::muted(ui, palette, t("No catalogue backups yet."), 12.5);
        return;
    }
    egui::Grid::new("catalog-backups-grid").striped(true).num_columns(4).spacing([14.0, 6.0]).show(ui, |ui| {
        for heading in [t("Backup"), t("Made"), t("Size"), ""] {
            ui.label(RichText::new(heading).size(11.5).color(palette.muted).strong());
        }
        ui.end_row();
        for backup in list {
            ui.label(RichText::new(&backup.file).size(12.0).monospace());
            ui.label(RichText::new(catalog_admin::expiry_text(backup.made)).size(12.0));
            ui.label(RichText::new(format!("{:.1} KB", backup.bytes as f64 / 1024.0)).size(12.0));
            ui.horizontal(|ui| {
                if widgets::button(ui, !busy, widgets::Look::Small, t("Roll back")).clicked() {
                    actions.push(Action::RestoreBackup(backup.file.clone()));
                }
                if widgets::button(ui, !busy, widgets::Look::Small, t("Delete")).clicked() {
                    actions.push(Action::DeleteBackup(backup.file.clone()));
                }
            });
            ui.end_row();
        }
    });
}

/// The screenshot's front page (`AIO_SCREENSHOT_PAGE=catalogmanager`): four tiles, the second selected.
fn sample(s: &mut State) {
    let page = |id: i64, caption: &str, save: &str, layout: &str| Page { id, parent_id: -1, caption: caption.into(), caption_save: save.into(), layout: layout.into(), icon_image: 1, visible: true, enabled: true, ..Page::default() };
    s.pages = Arc::new(vec![page(1, "Front page", "frontpage", "frontpage4"), page(2, "Furni", "furni", "default_3x3"), page(3, "HC", "hc_membership", "vip_buy"), page(4, "Clothes", "clothes", "default_3x3")]);
    let slot = |slot_id: i64, caption: &str, image: &str, page_name: &str, expire_timestamp: i64| {
        FeaturedRow::new(Featured { slot_id, caption: caption.into(), image: image.into(), kind: "page_name".into(), expire_timestamp, page_name: page_name.into(), ..Featured::default() })
    };
    let rows = vec![
        slot(1, "New clothes", "catalogue/feature_cata_vert_rainbow.png", "clothes", -1),
        slot(2, "Become a member!", "catalogue/feature_cata_hort_hc.png", "hc_membership", -1),
        slot(3, "Give HC as a gift", "catalogue/feature_cata_hort_gift.png", "hc_membership", 1_600_000_000),
        slot(4, "Hotel furni", "catalogue/feature_cata_hort_furni.png", "furni", -1),
    ];
    s.featured_saved = rows.clone();
    s.featured = Some(rows);
    s.front.sample = true;
    s.front.header = Some(FrontHeader { caption: "Front page".into(), icon: 1, headline: "catalog_frontpage_headline_shop_EN".into(), text1: "Redeem a <b>voucher</b> code here:".into() });
    if std::env::var_os("AIO_SCREENSHOT_EDITOR").is_some() {
        s.front.selected = Some(2);
    }
    if std::env::var_os("AIO_SCREENSHOT_PICKER").is_some() {
        s.front.selected = Some(1);
        s.front.picker = Some(String::new());
    }
    s.subtitle = "The catalogue of hotel on example.org, through the SSH tunnel.".into();
    // AIO_SCREENSHOT_TAB=gifts: the Club gifts tab with three gifts, one changed and a search.
    let tab = std::env::var("AIO_SCREENSHOT_TAB").unwrap_or_default();
    // The other tabs as they open (their data is not in the sample).
    match tab.as_str() {
        "limited" => s.tab = Tab::Limited,
        "vouchers" => s.tab = Tab::Vouchers,
        "pages" => s.tab = Tab::Pages,
        "checks" => s.tab = Tab::Checks,
        "history" => s.tab = Tab::History,
        "backups" => s.tab = Tab::Backups,
        "merge" => s.tab = Tab::Merge,
        _ => {}
    }
    // AIO_SCREENSHOT_TAB=bundles: a bundle with furni and an offer it follows.
    if tab == "bundles" {
        s.tab = Tab::Bundles;
        let bundle = Page { id: 300, parent_id: 2, caption: "Sunny Café".into(), caption_save: "bundle_sunny_cafe".into(), layout: "single_bundle".into(), visible: true, enabled: true, min_rank: 1, ..Page::default() };
        Arc::make_mut(&mut s.pages).push(bundle.clone());
        Arc::make_mut(&mut s.pages).push(Page { id: 301, parent_id: 2, caption: "Dragon Lair".into(), layout: "single_bundle".into(), enabled: true, ..Page::default() });
        let furni = |id: i64, item: &str, name: &str| catalog_admin::Furni { id, item_name: item.into(), public_name: name.into(), kind: "s".into(), sprite_id: id };
        let offer = Offer { id: 9100, page_id: 300, catalog_name: "bundle_sunny_cafe".into(), item_ids: "@1234:2;230;5001:4".into(), cost_credits: 45, cost_points: 10, points_type: 5, amount: 1, ..Offer::default() };
        let texts = aio_remote::bundle_admin::PageTexts {
            headline: "catalog_bundle_header".into(),
            teaser: "room_bundle_cafe".into(),
            text1: "Everything for a sunny café".into(),
            details: "Open your own <b>café</b> in one go: tables, lamps and a throne for the boss.".into(),
            teaser_text: "In this bundle:".into(),
            text2: "The furni go to your inventory.".into(),
        };
        let mut furni_map = std::collections::HashMap::new();
        for f in [furni(230, "throne", "Throne"), furni(5001, "pillow*2", "Pillow"), furni(4501, "rare_dragonlamp*4", "Dragon Lamp")] {
            furni_map.insert(f.id, f);
        }
        let mut offers = std::collections::HashMap::new();
        offers.insert(1234, aio_remote::bundle_admin::OfferInfo { id: 1234, name: "rare_dragonlamp_4".into(), page: "Rares".into(), item_ids: "4501".into(), amount: 1 });
        match std::env::var("AIO_SCREENSHOT_BUNDLE").as_deref() {
            Ok("picture") => s.bundles.picture = Some((bundles::Picture::Teaser, String::new())),
            Ok("add") => {
                s.bundles.add = Some(bundles::AddWindow {
                    kind: bundles::AddKind::Offer,
                    search: "dragon".into(),
                    furni: None,
                    offers: Some(vec![
                        aio_remote::bundle_admin::OfferInfo { id: 1234, name: "rare_dragonlamp_4".into(), page: "Rares".into(), item_ids: "4501".into(), amount: 1 },
                        aio_remote::bundle_admin::OfferInfo { id: 1235, name: "rare_dragonlamp_set".into(), page: "Rares".into(), item_ids: "4501;4502;4503".into(), amount: 1 },
                    ]),
                })
            }
            _ => {}
        }
        s.bundles.selected = Some(300);
        s.bundles.editor = Some(bundles::Editor {
            page_saved: bundle.clone(),
            page: bundle,
            texts_saved: texts.clone(),
            texts,
            offer_saved: offer.clone(),
            offer,
            offers,
            furni: furni_map,
            extra_offers: 0,
        });
    }
    if tab == "gifts" || tab == "giftpicker" {
        s.tab = Tab::ClubGifts;
        Arc::make_mut(&mut s.pages).push(Page { id: 212, parent_id: 3, caption: "Clubcadeaus".into(), caption_save: "club_gifts".into(), layout: "club_gift".into(), visible: true, enabled: true, min_rank: 1, ..Page::default() });
        let furni = |id: i64, item: &str, name: &str| catalog_admin::Furni { id, item_name: item.into(), public_name: name.into(), kind: "s".into(), sprite_id: id };
        let gift = |id: i64, f: catalog_admin::Furni, days: &str, order: i64| {
            let offer = Offer { id, page_id: 212, catalog_name: format!("club_gift_{}", f.item_name), item_ids: f.id.to_string(), amount: 1, order_number: order, club_only: true, extradata: days.into(), ..Offer::default() };
            club_gifts::Gift { saved: offer.clone(), offer, furni: vec![f] }
        };
        let mut gifts = vec![
            gift(9001, furni(4501, "hc_chr", "HC Chair"), "0", 1),
            gift(9002, furni(4502, "hc_tbl", "HC Table"), "31", 2),
            gift(9003, furni(4503, "hc_lmp", "HC Lamp"), "365", 3),
        ];
        gifts[2].offer.extradata = "186".into();
        s.gifts_tab.page = Some(212);
        s.gifts_tab.gifts = Some(gifts);
        s.gifts_tab.search = "throne".into();
        s.gifts_tab.results = Some(vec![furni(230, "throne", "Throne"), furni(4501, "hc_chr", "HC Chair")]);
        // AIO_SCREENSHOT_TAB=giftpicker: the club furni window open, two ticked.
        if tab == "giftpicker" {
            let names = [("hc_bkshlf", "Medieval Bookcase"), ("hc_chr", "HC Chair"), ("hc_crtn", "Purple Curtain"), ("hc_dsk", "Study Desk"), ("hc_frplc", "Heavy Fireplace"), ("hc_lmp", "HC Lamp"), ("hc_machine", "Weird Science Machine"), ("hc_rntgn", "X-Ray Divider"), ("hc_tbl", "HC Table"), ("hc_trll", "Drinks Trolley"), ("hc_tv", "Mega TV Set"), ("hc_wall_lamp", "Bubble Lamp")];
            let list: Vec<catalog_admin::Furni> = names.iter().enumerate().map(|(i, (item, name))| furni(4490 + i as i64, item, name)).collect();
            let mut ticked = std::collections::BTreeSet::new();
            ticked.insert(4492);
            ticked.insert(4494);
            s.gifts_tab.picker = Some(club_gifts::Picker { furni: Some(list), filter: String::new(), ticked });
        }
    }
}

/// What a health problem is, as a heading.
fn kind_title(kind: Kind) -> &'static str {
    match kind {
        Kind::OfferPageMissing => t("Offers on a page that does not exist"),
        Kind::OfferItemInvalid => t("Offers with wrong furni ids"),
        Kind::OfferItemMissing => t("Offers with furni that is not in items_base"),
        Kind::OfferSongMissing => t("Song offers without their song"),
        Kind::OfferPriceInvalid => t("Offers with a negative price or no amount"),
        Kind::OfferCurrencyUnknown => t("Offers in a currency the hotel does not use"),
        Kind::OfferLimitedBelowSales => t("Limited series smaller than what is sold"),
        Kind::PageParentMissing => t("Pages under a page that does not exist"),
        Kind::PageCycle => t("Pages in a loop"),
        Kind::PageLayoutUnknown => t("Pages with a layout the emulator does not know"),
        Kind::PageOrderTwice => t("Pages that share their order number"),
        Kind::PageIncludeInvalid => t("Pages with wrong includes"),
        Kind::PageIncludeMissing => t("Pages that include a page that does not exist"),
        Kind::PageUnreachable => t("Visible pages players never reach"),
        Kind::OfferBundleMissing => t("Offers whose furni has no bundle on the server"),
        Kind::OfferIconMissing => t("Offers whose furni has no icon on the server"),
        Kind::ClubGiftPageIgnored => t("Club gift pages the emulator does not use"),
        Kind::ClubGiftDaysInvalid => t("Club gifts whose HC days are not a number"),
        Kind::ClubGiftNotOneFurni => t("Club gifts that are not one furni"),
        Kind::ClubGiftPriced => t("Club gifts with a price"),
    }
}

/// What is wrong with this one, in words.
fn problem_text(problem: &catalog_health::Problem) -> String {
    let v = problem.value.as_str();
    match problem.kind {
        Kind::OfferPageMissing => tf("Its page {page} does not exist.", &[("page", v)]),
        Kind::OfferItemInvalid if v.is_empty() => t("It has no furni ids.").into(),
        Kind::OfferItemInvalid => tf("\"{token}\" is not a furni id: write 123 or 123:2, separated by ;.", &[("token", v)]),
        Kind::OfferItemMissing => tf("Furni {id} is not in items_base.", &[("id", v)]),
        Kind::OfferSongMissing => t("A song offer needs a song id and the soundtrack code in its extra data.").into(),
        Kind::OfferPriceInvalid => t("Credits and points cannot be negative, and the amount is at least 1.").into(),
        Kind::OfferCurrencyUnknown => tf("Points type {type} is not a currency of this hotel.", &[("type", v)]),
        Kind::OfferLimitedBelowSales => {
            let (size, sold) = v.split_once('/').unwrap_or((v, ""));
            tf("Limited size {size}, but {sold} are sold.", &[("size", size), ("sold", sold)])
        }
        Kind::PageParentMissing => tf("Its parent page {page} does not exist.", &[("page", v)]),
        Kind::PageCycle => t("The page tree goes round in a loop here: give one of these pages another parent.").into(),
        Kind::PageLayoutUnknown => tf("Layout {layout}: the emulator skips the page.", &[("layout", v)]),
        Kind::PageOrderTwice => tf("Order number {order} is used more than once under the same parent.", &[("order", v)]),
        Kind::PageIncludeInvalid => tf("\"{token}\" in includes is not a page id.", &[("token", v)]),
        Kind::PageIncludeMissing => tf("It includes page {page}, which does not exist.", &[("page", v)]),
        Kind::PageUnreachable => tf("Page {page} above it is hidden.", &[("page", v)]),
        Kind::OfferBundleMissing => tf("The furniture folder has no {file}: the furni stays invisible in the client.", &[("file", v)]),
        Kind::OfferIconMissing => tf("The icons folder has no {file}: the offer shows an empty square.", &[("file", v)]),
        Kind::ClubGiftPageIgnored => format!("{} {}", club_gifts::problem_text(v), t("The emulator only takes a club gift page that is visible, enabled and open to every rank.")),
        Kind::ClubGiftDaysInvalid => tf("HC days \"{days}\" is not a whole number of 0 or more: the emulator reads 0, so members can take it at once.", &[("days", v)]),
        Kind::ClubGiftNotOneFurni => tf("It holds {items}: a club gift is one furni, as the Club gifts tab makes them.", &[("items", v)]),
        Kind::ClubGiftPriced => {
            let (credits, points) = v.split_once('/').unwrap_or((v, "0"));
            tf("It costs {credits} credits and {points} points, but members take a gift for free: set the price to 0.", &[("credits", credits), ("points", points)])
        }
    }
}

/// The health check: the problems the emulator's own catalogue check finds, in both catalogues.
/// What the health check's problems can be sorted on, inside each kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProblemKey {
    Catalogue,
    Id,
    Name,
    Value,
    /// The club gift page and its gifts first (or last).
    ClubGift,
    /// The HC days a club gift asks for.
    GiftDays,
}

impl ProblemKey {
    const ALL: [ProblemKey; 6] = [ProblemKey::Catalogue, ProblemKey::Id, ProblemKey::Name, ProblemKey::Value, ProblemKey::ClubGift, ProblemKey::GiftDays];

    fn compare(a: &&catalog_health::Problem, b: &&catalog_health::Problem, key: ProblemKey) -> std::cmp::Ordering {
        match key {
            ProblemKey::Catalogue => (a.cat == Catalogue::Builders).cmp(&(b.cat == Catalogue::Builders)),
            ProblemKey::Id => a.id.cmp(&b.id),
            ProblemKey::Name => multi_sort::text(&a.name, &b.name),
            ProblemKey::Value => multi_sort::text(&a.value, &b.value),
            ProblemKey::ClubGift => b.club_gift.cmp(&a.club_gift),
            ProblemKey::GiftDays => a.gift_days.cmp(&b.gift_days),
        }
    }
}

impl multi_sort::Field for ProblemKey {
    fn label(self) -> &'static str {
        match self {
            ProblemKey::Catalogue => t("Catalogue or Builders Club"),
            ProblemKey::Id => t("Page or offer id"),
            ProblemKey::Name => t("Name"),
            ProblemKey::Value => t("What is wrong (the value)"),
            ProblemKey::ClubGift => t("Club gifts"),
            ProblemKey::GiftDays => t("HC days needed"),
        }
    }

    fn directions(self) -> [&'static str; 2] {
        match self {
            ProblemKey::Catalogue => [t("catalogue first"), t("Builders Club first")],
            ProblemKey::Id => multi_sort::numeric(),
            ProblemKey::Name | ProblemKey::Value => multi_sort::alphabetical(),
            ProblemKey::ClubGift => [t("club gifts first"), t("club gifts last")],
            ProblemKey::GiftDays => [t("fewest days first"), t("most days first")],
        }
    }
}

/// `sort`: the order of the problems inside each kind (None: as found).
fn health(ui: &mut egui::Ui, palette: &Palette, problems: &[catalog_health::Problem], ran: bool, assets_read: bool, sort: Option<&Sort<ProblemKey>>) {
    ui.label(RichText::new(tf("Health check ({count})", &[("count", &problems.len().to_string())])).size(14.0).strong());
    widgets::muted(
        ui,
        palette,
        t("What the emulator's catalogue check (Catalog Studio in Octane UI) finds, in the catalogue and the Builders Club warehouse. Fix them in the Catalogue explorer or the Builders Club explorer (right-click, Edit)."),
        12.0,
    );
    if !ran {
        widgets::muted(ui, palette, t("Loading ..."), 12.0);
        return;
    }
    if ran && !assets_read {
        widgets::muted(ui, palette, t("The furniture or icon folder of this server could not be read, so the files of the furni on sale were not checked."), 12.0);
    }
    if problems.is_empty() {
        ui.label(RichText::new(t("No problems found.")).size(12.5).color(palette.success_text));
        return;
    }
    let mut kinds: Vec<Kind> = problems.iter().map(|p| p.kind).collect();
    kinds.sort();
    kinds.dedup();
    for kind in kinds {
        let mut these: Vec<&catalog_health::Problem> = problems.iter().filter(|p| p.kind == kind).collect();
        if let Some(sort) = sort {
            sort.apply(&mut these, ProblemKey::compare);
        }
        egui::CollapsingHeader::new(RichText::new(format!("{} ({})", kind_title(kind), these.len())).size(13.0).strong())
            .id_salt(("catalog-health", kind.code()))
            .default_open(these.len() <= 8)
            .show(ui, |ui| {
                ui.label(RichText::new(kind.code()).size(11.0).monospace().color(palette.muted));
                for problem in these.iter().take(200) {
                    ui.horizontal_wrapped(|ui| {
                        if problem.cat == Catalogue::Builders {
                            ui.label(RichText::new("BC").size(11.0).strong().color(egui::Color32::from_rgb(226, 132, 10)));
                        }
                        if problem.club_gift {
                            ui.label(RichText::new(t("Club gift")).size(11.0).strong().color(palette.warning_text));
                        }
                        let what = if kind.is_page() { t("Page") } else { t("Offer") };
                        ui.label(RichText::new(format!("{what} #{} {}", problem.id, problem.name)).size(12.5).strong());
                        ui.label(RichText::new(problem_text(problem)).size(12.5));
                    });
                }
                if these.len() > 200 {
                    widgets::muted(ui, palette, &tf("... and {count} more.", &[("count", &(these.len() - 200).to_string())]), 12.0);
                }
            });
    }
}

/// The History tab: every operation on pages and offers, by Octane's Catalog Studio and this Manager, with undo.
fn history(ui: &mut egui::Ui, palette: &Palette, s: &mut State, actions: &mut Vec<Action>) {
    let busy = s.busy;
    ui.horizontal(|ui| {
        ui.label(widgets::title_text(t("History"), 17.0));
        if widgets::button(ui, s.session.is_some() && !busy, widgets::Look::Small, t("Reload")).clicked() {
            actions.push(Action::LoadHistory);
        }
    });
    widgets::muted(
        ui,
        palette,
        t("Every change to pages and offers, made in Octane UI's Catalog Studio or here (the explorers, Checks, Limited), newest first: the same history Octane UI shows. Undo puts what one operation changed back, when nothing changed those pages and offers since. Front page tiles, vouchers and rolled back backups are not part of it."),
        12.0,
    );
    ui.add_space(6.0);
    let Some(history) = &s.history else {
        widgets::muted(ui, palette, t("Loading ..."), 12.5);
        return;
    };
    let Some(history) = history else {
        widgets::muted(ui, palette, t("This hotel's database has no catalogue history (catalog_manager_history): the emulator is older than Catalog Studio."), 12.5);
        return;
    };
    if history.is_empty() {
        widgets::muted(ui, palette, t("No changes recorded yet."), 12.5);
        return;
    }
    if let Some(error) = &s.records_error {
        let text = tf("The record of the merges' furni interactions cannot be read, so nothing can be undone here until it can: {error}", &[("error", error)]);
        ui.label(RichText::new(text).size(12.0).color(palette.error_text));
        ui.add_space(4.0);
    }
    let blocked = s.records_error.is_some();
    // The operations opened whose changes are not read yet.
    let mut opened = Vec::new();
    for operation in history {
        let interactions = s.interaction_records.get(&operation.revision).map(Vec::len).unwrap_or(0);
        widgets::card_frame(palette).inner_margin(8).corner_radius(8).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("#{}", operation.revision)).size(12.5).monospace().color(palette.muted));
                ui.label(RichText::new(&operation.summary).size(13.0).strong());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if widgets::button(ui, !busy && !blocked && (operation.count > 0 || interactions > 0), widgets::Look::Small, t("Undo ...")).clicked() {
                        actions.push(Action::UndoOperation(operation.id));
                    }
                });
            });
            let who = if operation.actor.is_empty() { t("no player (All-in-1 Manager or a script)").to_string() } else { operation.actor.clone() };
            ui.label(RichText::new(format!("{} · {} · {}", operation.created_at, who, operation.source)).size(11.5).color(palette.muted));
            if interactions > 0 {
                ui.label(RichText::new(tf("and the interaction of {count} furni (undone with it here)", &[("count", &interactions.to_string())])).size(11.5).color(palette.muted));
            }
            egui::CollapsingHeader::new(RichText::new(tf("{count} pages and offers", &[("count", &operation.count.to_string())])).size(12.0))
                .id_salt(("catalog-history-op", operation.id))
                .show(ui, |ui| {
                    if !operation.loaded {
                        opened.push(operation.id);
                        widgets::muted(ui, palette, t("Loading ..."), 11.5);
                        return;
                    }
                    for change in operation.entries.iter().take(100) {
                        ui.horizontal_wrapped(|ui| {
                            if change.entity.builders {
                                ui.label(RichText::new("BC").size(11.0).strong().color(egui::Color32::from_rgb(226, 132, 10)));
                            }
                            let what = if change.entity.page { t("Page") } else { t("Offer") };
                            ui.label(RichText::new(format!("{what} #{} {}", change.entity.id, change.name())).size(12.0).strong());
                            ui.label(RichText::new(&change.operation).size(11.0).monospace().color(palette.muted));
                            if change.operation == "UPDATE" || change.operation == "MOVE" {
                                ui.label(RichText::new(change.fields().join(", ")).size(11.5).color(palette.muted));
                            }
                        });
                    }
                    if operation.entries.len() > 100 {
                        widgets::muted(ui, palette, &tf("... and {count} more.", &[("count", &(operation.entries.len() - 100).to_string())]), 11.5);
                    }
                });
        });
        ui.add_space(4.0);
    }
    for id in opened {
        if s.changes_loading.insert(id) {
            actions.push(Action::LoadChanges(id));
        }
    }
}

/// Export and import of the whole catalogue as one SQL file, in the format of Octane's Catalog Studio.
fn transfer(ui: &mut egui::Ui, palette: &Palette, s: &mut State, actions: &mut Vec<Action>) {
    let busy = s.busy;
    let ready = s.session.is_some() && !busy;
    ui.horizontal(|ui| {
        ui.label(widgets::title_text(t("Export and import"), 17.0));
        if widgets::button(ui, ready, widgets::Look::Small, t("Export to a file ...")).clicked() {
            actions.push(Action::ExportCatalogue);
        }
        if widgets::button(ui, ready, widgets::Look::Small, t("Import a file ...")).clicked() {
            actions.push(Action::ImportCatalogue);
        }
    });
    widgets::muted(
        ui,
        palette,
        t("The pages and offers of the catalogue and the Builders Club warehouse as one SQL file, in the format of Octane UI's Catalog Studio: a file exported there can be imported here and the other way round. An import is never run as SQL: only INSERT, UPDATE and DELETE of catalog_pages and catalog_items with plain values are read, and you first see what would change."),
        12.0,
    );
    let mut cancel = false;
    if let Some(preview) = &s.transfer {
        ui.add_space(6.0);
        widgets::card_frame(palette).inner_margin(10).corner_radius(8).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let count = |op: &str| preview.changes.iter().filter(|c| c.operation == op).count();
            ui.label(RichText::new(&preview.file).size(13.5).strong());
            ui.label(
                RichText::new(tf(
                    "{created} new, {changed} changed, {moved} moved, {deleted} deleted.",
                    &[("created", &count("CREATE").to_string()), ("changed", &count("UPDATE").to_string()), ("moved", &count("MOVE").to_string()), ("deleted", &count("DELETE").to_string())],
                ))
                .size(12.5),
            );
            egui::ScrollArea::vertical().id_salt("catalog-import-preview").max_height(260.0).show(ui, |ui| {
                for change in preview.changes.iter().take(400) {
                    ui.horizontal_wrapped(|ui| {
                        if change.entity.builders {
                            ui.label(RichText::new("BC").size(11.0).strong().color(egui::Color32::from_rgb(226, 132, 10)));
                        }
                        let what = if change.entity.page { t("Page") } else { t("Offer") };
                        ui.label(RichText::new(format!("{what} #{} {}", change.entity.id, change.name())).size(12.0).strong());
                        ui.label(RichText::new(&change.operation).size(11.0).monospace().color(palette.muted));
                        if change.operation == "UPDATE" || change.operation == "MOVE" {
                            ui.label(RichText::new(change.fields().join(", ")).size(11.5).color(palette.muted));
                        }
                    });
                }
                if preview.changes.len() > 400 {
                    widgets::muted(ui, palette, &tf("... and {count} more.", &[("count", &(preview.changes.len() - 400).to_string())]), 11.5);
                }
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let label = tf("Apply {count} changes", &[("count", &preview.changes.len().to_string())]);
                if widgets::button(ui, !busy && !preview.changes.is_empty(), widgets::Look::Primary, &label).clicked() {
                    actions.push(Action::ApplyImport);
                }
                if widgets::button(ui, !busy, widgets::Look::Small, t("Cancel")).clicked() {
                    cancel = true;
                }
                if preview.changes.is_empty() {
                    ui.label(RichText::new(t("The file changes nothing: the catalogue is already like this.")).size(12.0).color(palette.muted));
                }
            });
        });
    }
    if cancel {
        s.transfer = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_groups_sort_inside_and_by_their_first_offer() {
        let offer = |id: i64, name: &str, credits: i64, club: bool| Offer { id, catalog_name: name.into(), cost_credits: credits, club_only: club, ..Offer::default() };
        let offers = [offer(1, "chair", 5, false), offer(2, "Chair", 3, true), offer(3, "bed", 9, false), offer(4, "bed", 9, true)];
        let groups = vec![vec![0, 1], vec![2, 3]];
        let page = |id: i64| format!("#{id}");
        // HC first, then cheapest: in each group, then the groups by their first offer.
        let sort = Sort::of(&[(DuplicateKey::Hc, false), (DuplicateKey::Price, false)]);
        assert_eq!(sorted_groups(&offers, groups.clone(), &sort, &page), [vec![1, 0], vec![3, 2]]);
        let sort = Sort::of(&[(DuplicateKey::CatalogName, false), (DuplicateKey::Id, true)]);
        assert_eq!(sorted_groups(&offers, groups, &sort, &page), [vec![3, 2], vec![1, 0]]);
    }

    #[test]
    fn health_problems_sort_inside_their_kind() {
        let problem = |cat: Catalogue, id: i64, value: &str| catalog_health::Problem { kind: Kind::OfferIconMissing, cat, id, name: String::new(), value: value.into(), club_gift: false, gift_days: 0 };
        let list = [problem(Catalogue::Builders, 1, "b"), problem(Catalogue::Normal, 9, "b"), problem(Catalogue::Normal, 4, "a")];
        let mut shown: Vec<&catalog_health::Problem> = list.iter().collect();
        Sort::of(&[(ProblemKey::Catalogue, false), (ProblemKey::Value, true), (ProblemKey::Id, false)]).apply(&mut shown, ProblemKey::compare);
        assert_eq!(shown.iter().map(|p| p.id).collect::<Vec<_>>(), [9, 4, 1]);
    }

    #[test]
    fn health_problems_put_the_club_gifts_together_by_their_days() {
        let problem = |id: i64, club_gift: bool, gift_days: i64| catalog_health::Problem { kind: Kind::OfferIconMissing, cat: Catalogue::Normal, id, name: String::new(), value: String::new(), club_gift, gift_days };
        let list = [problem(1, false, 0), problem(2, true, 62), problem(3, true, 31), problem(4, false, 0), problem(5, true, 0)];
        let mut shown: Vec<&catalog_health::Problem> = list.iter().collect();
        Sort::of(&[(ProblemKey::ClubGift, false), (ProblemKey::GiftDays, false), (ProblemKey::Id, false)]).apply(&mut shown, ProblemKey::compare);
        assert_eq!(shown.iter().map(|p| p.id).collect::<Vec<_>>(), [5, 3, 2, 1, 4]);
        Sort::of(&[(ProblemKey::ClubGift, true), (ProblemKey::GiftDays, true)]).apply(&mut shown, ProblemKey::compare);
        assert_eq!(shown.iter().map(|p| p.id).collect::<Vec<_>>(), [1, 4, 2, 3, 5]);
    }

    #[test]
    fn the_club_gift_problems_read_as_words() {
        for (kind, value, words) in [
            (Kind::ClubGiftPageIgnored, "hidden", "visible, enabled"),
            (Kind::ClubGiftDaysInvalid, "a month", "a month"),
            (Kind::ClubGiftNotOneFurni, "5;6", "5;6"),
            (Kind::ClubGiftPriced, "25/3", "25 credits and 3 points"),
        ] {
            let problem = catalog_health::Problem { kind, cat: Catalogue::Normal, id: 1, name: String::new(), value: value.into(), club_gift: true, gift_days: 0 };
            let text = problem_text(&problem);
            assert!(text.contains(words), "{kind:?}: {text}");
            assert!(!kind_title(kind).is_empty());
        }
    }

    #[test]
    fn headings_are_the_pages_with_two_or_more_under_them() {
        let page = |id: i64, parent: i64, order: i64| Page { id, parent_id: parent, caption: format!("p{id}"), order_num: order, ..Page::default() };
        let pages = [page(1, -1, 1), page(2, -1, 2), page(3, 1, 1), page(4, 1, 2), page(5, 2, 1), page(6, 4, 1), page(7, 4, 2)];
        assert_eq!(headings(&pages), [(-1, 0, 2), (1, 1, 2), (4, 2, 2)]);
        assert_eq!(heading_name(&pages, 4), "p4");
    }

    #[test]
    fn limited_series_sort_on_what_is_left() {
        let series = |offer_id: i64, stack: i64, sold: i64| LimitedSeries { offer_id, stack, sold, ..LimitedSeries::default() };
        let list = [series(1, 100, 90), series(2, 10, 5), series(3, 50, 40)];
        let mut shown: Vec<&LimitedSeries> = list.iter().collect();
        Sort::of(&[(LimitedKey::Left, false), (LimitedKey::Id, true)]).apply(&mut shown, LimitedKey::compare);
        assert_eq!(shown.iter().map(|s| s.offer_id).collect::<Vec<_>>(), [2, 3, 1]);
    }

    #[test]
    fn every_manager_problem_reads_as_words() {
        for kind in [Kind::OfferBundleMissing, Kind::OfferIconMissing] {
            let problem = catalog_health::Problem { kind, cat: Catalogue::Normal, id: 1, name: "offer".into(), value: "chair.hab".into(), club_gift: false, gift_days: 0 };
            let text = problem_text(&problem);
            assert!(text.contains("chair.hab"), "{kind:?}: {text}");
            assert!(!kind_title(kind).is_empty(), "{kind:?} has no title");
        }
    }
}

