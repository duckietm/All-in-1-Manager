//! `catalog_manager.sql`: the rip in the All-in-1 Manager's catalogue import format (Octane's
//! Catalog Studio restricted SQL, read by `aio_remote::catalog_transfer`).
//!
//! That import reads only `INSERT`/`UPDATE`/`DELETE` of `catalog_pages` and `catalog_items` with
//! whole numbers, `'text'` (quotes doubled) and NULL, never a subquery, and keeps the normal
//! catalogue and the Builders Club warehouse apart with a `catalog_type` column (NORMAL /
//! BUILDER, each with its own ids). So, unlike the Arcturus files:
//! * a page in both catalogues is written twice, once per `catalog_type`;
//! * `item_ids` must be literal items_base ids: an offer with a product the items_base lookup
//!   does not know is left out (listed in a comment and counted).
//!
//! Four ways to put it in the hotel ([`ManagerMode`]):
//! * `Replace`: `DELETE FROM catalog_items; DELETE FROM catalog_pages;` first, as the Studio
//!   export does: the whole catalogue (normal and Builders Club) becomes the rip;
//! * `ReplaceRipped`: only the catalogues that were ripped are replaced (one DELETE per existing
//!   page and offer of those catalogues, so it needs the hotel's ids: [`ExistingCatalogue`]);
//! * `Add`: nothing is deleted; every ripped page and offer gets an id above the hotel's
//!   highest, so the rip lands next to the existing catalogue;
//! * `Merge`: nothing is deleted or changed; the rip is fitted into the hotel's catalogue (its
//!   page tree and the furni each page sells: [`ExistingCatalogue`]). A ripped page whose path
//!   (captions from the root, trimmed, case-insensitive, per catalog_type) the hotel has is
//!   joined: only its offers are added there, and an offer whose items_base ids (bundles: the
//!   same set) that page already sells is skipped. Amounts are not compared (a ripped 5-pack of a
//!   furni the page sells singly is skipped); a single furni is compared with its extradata too
//!   (posters, wallpapers, floors and landscapes share one items_base id). The other pages go under one page "Imported
//!   from <hotel>" per catalogue, keeping the rip's shape; merging the same rip again adds
//!   nothing.
//!
//! The Manager previews every change of the file before writing anything.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;

use serde::{Deserialize, Serialize};

use crate::export::{
    arcturus_layout, comment, first_free_page_id, fit, item_ids_sql_with, map_page_content,
    numbered_pages, ItemsBase, NumberedPage, RippedCatalog,
};
use crate::furnidata::Furnidata;
use crate::packets::{IndexNode, Offer, Product};

/// How catalog_manager.sql changes the hotel's catalogue.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ManagerMode {
    /// Replace the whole catalogue, normal and Builders Club.
    #[default]
    Replace,
    /// Replace only the catalogues that were ripped (needs the hotel's ids).
    ReplaceRipped,
    /// Add the rip next to the existing catalogue, with new ids.
    Add,
    /// Merge the rip into the existing catalogue (needs its pages and offers): pages with the
    /// same path are joined (only offers added, never changed), the others go under an
    /// "Imported from <hotel>" folder, offers whose furni the page already sells are skipped.
    Merge,
}

impl ManagerMode {
    pub fn label(self) -> &'static str {
        match self {
            ManagerMode::Replace => "replace the whole catalogue",
            ManagerMode::ReplaceRipped => "replace the ripped catalogues",
            ManagerMode::Add => "add next to the existing catalogue",
            ManagerMode::Merge => "merge into the existing catalogue",
        }
    }
}

/// One page of the hotel's catalogue, as read for the merge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExistingPage {
    pub id: i64,
    /// -1 (or 0) for a page at the root.
    pub parent_id: i64,
    pub caption: String,
    /// What a separate branch's root is found again by ([`branch_marker`]): caption_save, or page_text_details in the
    /// Builders Club warehouse.
    pub marker: String,
    /// "NORMAL" or "BUILDER".
    pub catalog_type: String,
    pub order_num: i64,
}

/// One offer of the hotel's catalogue, as read for the merge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExistingOffer {
    pub id: i64,
    pub page_id: i64,
    /// "NORMAL" or "BUILDER".
    pub catalog_type: String,
    /// As in catalog_items: `12`, `12;13`, `12:2;13:1`, ...
    pub item_ids: String,
    /// catalog_items.extradata: what tells posters, wallpapers, floors and landscapes of one
    /// items_base id apart.
    pub extradata: String,
    pub order_number: i64,
}

/// What an offer sells, for the merge's "already sold" check: its items_base ids (sorted, no
/// repeats, amounts ignored) and, for a single furni, its extradata (a poster's number, a
/// wallpaper's pattern; "0" counts as empty); a bundle's extradata is not compared.
pub type SoldKey = (Vec<i64>, String);

/// The [`SoldKey`] of an offer.
pub fn sold_key(item_ids: &str, extradata: &str) -> SoldKey {
    let ids = offer_item_ids(item_ids);
    let extra = extradata.trim();
    let extra = if ids.len() == 1 && extra != "0" { extra.to_string() } else { String::new() };
    (ids, extra)
}

/// The hotel's catalogue, per `catalog_type` ("NORMAL" / "BUILDER"): the ids (for
/// `ReplaceRipped` / `Add`) and, when it was read whole, the page tree and the furni each
/// page's offers sell (for `Merge`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExistingCatalogue {
    pub pages: BTreeMap<String, BTreeSet<i64>>,
    pub offers: BTreeMap<String, BTreeSet<i64>>,
    /// Every page with its parent and caption; empty when only the ids are known.
    pub page_tree: Vec<ExistingPage>,
    /// Per catalog_type, page id → what each offer on it sells.
    pub offers_by_page: BTreeMap<String, BTreeMap<i64, Vec<SoldKey>>>,
    /// Per catalog_type, page id → the highest order_number of its offers.
    pub max_order: BTreeMap<String, BTreeMap<i64, i64>>,
    /// Per catalog_type, the emulator's next ids (`catalog_id_sequences`, Catalog Studio):
    /// (next page id, next offer id); 0 when unknown.
    pub sequences: BTreeMap<String, (i64, i64)>,
}

/// The items_base ids an offer sells, sorted, without repeats or counts (`12:2;13` → 12, 13).
pub fn offer_item_ids(item_ids: &str) -> Vec<i64> {
    let mut ids: Vec<i64> = item_ids
        .split([';', ','])
        .filter_map(|part| part.split(':').next()?.trim().parse().ok())
        .filter(|id| *id > 0)
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids
}

/// A caption as pages are matched by: trimmed, case-insensitive.
pub fn caption_key(caption: &str) -> String {
    caption.trim().to_lowercase()
}

impl ExistingCatalogue {
    /// The catalogue from the rows read: ids, page tree and offers per page, per catalog_type.
    pub fn from_rows(pages: Vec<ExistingPage>, offers: Vec<ExistingOffer>) -> Self {
        let mut existing = ExistingCatalogue::default();
        for mut page in pages {
            let kind = catalog_type(page.catalog_type.trim());
            page.catalog_type = kind.to_string();
            existing.pages.entry(kind.to_string()).or_default().insert(page.id);
            existing.page_tree.push(page);
        }
        for offer in offers {
            let kind = catalog_type(offer.catalog_type.trim());
            existing.offers.entry(kind.to_string()).or_default().insert(offer.id);
            existing
                .offers_by_page
                .entry(kind.to_string())
                .or_default()
                .entry(offer.page_id)
                .or_default()
                .push(sold_key(&offer.item_ids, &offer.extradata));
            let max = existing
                .max_order
                .entry(kind.to_string())
                .or_default()
                .entry(offer.page_id)
                .or_insert(0);
            *max = (*max).max(offer.order_number);
        }
        existing
    }

    /// With the rows of `catalog_id_sequences`: (entity_type PAGE / OFFER, catalog_type, next_id).
    pub fn with_sequences(mut self, rows: &[(String, String, i64)]) -> Self {
        for (entity, kind, next) in rows {
            let ids = self.sequences.entry(catalog_type(kind.trim()).to_string()).or_default();
            if entity.trim().eq_ignore_ascii_case("PAGE") {
                ids.0 = ids.0.max(*next);
            } else if entity.trim().eq_ignore_ascii_case("OFFER") {
                ids.1 = ids.1.max(*next);
            }
        }
        self
    }

    /// The first id a new page of `kind` may take: above the highest, and not below the
    /// emulator's sequence (as `catalog_journal::reserve_ids` does).
    pub fn first_free_page(&self, kind: &str) -> i64 {
        (self.max_page(kind) + 1).max(self.sequences.get(kind).map(|s| s.0).unwrap_or(0))
    }

    /// The first id a new offer of `kind` may take (see [`Self::first_free_page`]).
    pub fn first_free_offer(&self, kind: &str) -> i64 {
        (self.max_offer(kind) + 1).max(self.sequences.get(kind).map(|s| s.1).unwrap_or(0))
    }

    /// Whether the page tree was read (an empty catalogue counts as read).
    pub fn has_tree(&self) -> bool {
        !self.page_tree.is_empty() || self.pages.values().all(BTreeSet::is_empty)
    }

    /// The matching keys of the captions from the root down to page `id` of `kind`; None when the
    /// page is not there or does not hang from the root (a missing parent or a loop).
    pub fn page_path(&self, kind: &str, id: i64) -> Option<Vec<String>> {
        let by_id: HashMap<i64, &ExistingPage> = self
            .page_tree
            .iter()
            .filter(|p| p.catalog_type == kind)
            .map(|p| (p.id, p))
            .collect();
        let mut path = Vec::new();
        let mut current = by_id.get(&id)?;
        loop {
            path.push(caption_key(&current.caption));
            if current.parent_id <= 0 {
                break;
            }
            if path.len() > by_id.len() {
                return None;
            }
            current = by_id.get(&current.parent_id)?;
        }
        path.reverse();
        Some(path)
    }

    fn max(map: &BTreeMap<String, BTreeSet<i64>>, kind: &str) -> i64 {
        map.get(kind)
            .and_then(|ids| ids.iter().next_back().copied())
            .unwrap_or(0)
            .max(0)
    }

    pub fn max_page(&self, kind: &str) -> i64 {
        Self::max(&self.pages, kind)
    }

    pub fn max_offer(&self, kind: &str) -> i64 {
        Self::max(&self.offers, kind)
    }
}

/// What to write catalog_manager.sql with.
#[derive(Debug, Clone, Copy, Default)]
pub struct ManagerExport<'a> {
    pub items: Option<&'a ItemsBase>,
    /// The source hotel's furnidata: products matched by class name.
    pub furnidata: Option<&'a Furnidata>,
    pub mode: ManagerMode,
    pub existing: Option<&'a ExistingCatalogue>,
    /// `Merge` only: the hotel's furnidata and bundles each offer is checked against ([`MergeTarget`]). None: not
    /// checked (the class name or, without one, the sprite id picks the lowest items_base id, as the other modes do).
    pub target: Option<&'a MergeTarget>,
    /// `Merge` only: keep the rip apart in one branch of its own instead of joining pages ([`SeparateBranch`]).
    pub branch: Option<&'a SeparateBranch>,
}

/// A merge that joins no page: the rip's whole page tree goes under one new root page per catalog_type, created once
/// (found again on the next merge by its `caption_save` marker, [`branch_marker`]), so the owner can reorganise it later.
/// Offers are kept on their own page even when the hotel sells that furni elsewhere.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeparateBranch {
    /// The root page's caption (empty: the hotel's name).
    pub caption: String,
    /// The root page's min_rank: a staff rank keeps the branch from the players until it is ready (1: everyone).
    pub min_rank: i64,
}

/// The marker of a separate branch's root (`caption_save` in the normal catalogue, `page_text_details` in the
/// Builders Club warehouse, which has no caption_save): `aio_<hotel>_<hash>`, at most 25 ASCII characters (stock
/// Arcturus' caption_save is a varchar(25)); the hash of the hotel's name and host tells apart names the short ASCII
/// part cannot.
pub fn branch_marker(hotel: &str, host: &str) -> String {
    let slug: String = hotel.trim().to_lowercase().chars().filter(char::is_ascii_alphanumeric).take(12).collect();
    // FNV-1a: stable across builds and platforms.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in format!("{}\n{}", hotel.trim().to_lowercase(), host.trim().to_lowercase()).bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("aio_{slug}_{:08x}", hash as u32)
}

/// What a merge checks an offer's furni against before adding it, so nothing lands in the catalogue that the hotel's
/// client would show as another furni or not at all.
#[derive(Debug, Clone, Default)]
pub struct MergeTarget {
    /// The hotel's own FurnitureData (None: it could not be read). With it, a furni whose item_name items_base has more
    /// than once is the row whose sprite_id it lists with that class name, and a furni whose sprite_id it does not
    /// list (as that class name) is left out; without it, only furni whose item_name items_base has more than once are
    /// left out.
    pub furnidata: Option<Furnidata>,
    /// The bundle names (file names without .nitro / .hab, as on the server) in the hotel's furniture folder (None:
    /// it could not be listed, so nothing is left out for it).
    pub bundles: Option<HashSet<String>>,
    /// Match a floor or wall product the source furnidata does not name by its sprite id (right only when both hotels
    /// number their furni alike): off, such an offer is left out.
    pub sprite_fallback: bool,
}

/// Why the merge leaves an offer out although items_base has its furni.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Exclusion {
    /// The source furnidata does not name the product's class id (and matching by sprite id is off).
    NoClassName,
    /// items_base has the item_name more than once and the hotel's furnidata does not tell which row is right.
    DuplicateName,
    /// The hotel's furnidata does not list the row's sprite_id as that furni: invisible or another furni in the client.
    NotInFurnidata,
    /// No .nitro or .hab bundle of the furni in the hotel's furniture folder: invisible in the client.
    NoBundle,
}

impl Exclusion {
    pub const ALL: [Exclusion; 4] = [Exclusion::NoClassName, Exclusion::DuplicateName, Exclusion::NotInFurnidata, Exclusion::NoBundle];

    /// The key of its `-- excluded <key>:` lines.
    pub fn key(self) -> &'static str {
        match self {
            Exclusion::NoClassName => "no-class-name",
            Exclusion::DuplicateName => "duplicate-name",
            Exclusion::NotInFurnidata => "not-in-furnidata",
            Exclusion::NoBundle => "no-bundle",
        }
    }

    /// The prefix of its notes (`excluded <key>: `).
    pub fn prefix(self) -> String {
        format!("excluded {}: ", self.key())
    }
}

/// What `catalog_manager.sql` holds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ManagerStats {
    /// The mode the file was written in (a `ReplaceRipped` without the hotel's ids falls back).
    pub mode: ManagerMode,
    /// Why the mode is not the one asked for, or what to watch on import.
    pub note: String,
    pub pages: usize,
    pub offers: usize,
    /// Existing pages / offers the file deletes (`ReplaceRipped`).
    pub deleted_pages: usize,
    pub deleted_offers: usize,
    /// Offers left out: a product is not in items_base (or no items_base was given).
    pub offers_unresolved: usize,
    pub offers_without_products: usize,
    /// Offers shown on more than one page of a catalogue: new ids after the first.
    pub renumbered_offers: usize,
    /// Disabled pages (id -1 in the index) that got a new id.
    pub synthetic_page_ids: usize,
    /// Values with a backslash right before a quote or at the end, which the import's tokenizer
    /// reads as an escape: one backslash was added so the statement stays readable.
    pub adjusted_values: usize,
    pub truncated_values: usize,
    /// What the merge does (`Merge` only).
    pub merge: Option<MergeSummary>,
}

pub struct ManagerSql {
    pub text: String,
    pub stats: ManagerStats,
}

/// `'text'` for the Manager's import: quotes doubled. Its tokenizer pairs a backslash with the
/// next character, so an odd run of backslashes before a quote or at the end gets one more.
pub fn manager_str(value: &str, adjusted: &mut usize) -> String {
    let chars: Vec<char> = value.chars().collect();
    let mut out = String::with_capacity(value.len() + 2);
    out.push('\'');
    let mut i = 0;
    let mut changed = false;
    while i < chars.len() {
        if chars[i] == '\\' {
            let start = i;
            while i < chars.len() && chars[i] == '\\' {
                out.push('\\');
                i += 1;
            }
            let before_quote_or_end = i == chars.len() || chars[i] == '\'';
            if (i - start) % 2 == 1 && before_quote_or_end {
                out.push('\\');
                changed = true;
            }
            continue;
        }
        if chars[i] == '\'' {
            out.push_str("''");
        } else {
            out.push(chars[i]);
        }
        i += 1;
    }
    out.push('\'');
    if changed {
        *adjusted += 1;
    }
    out
}

/// `catalog_type` for a ripped mode.
pub fn catalog_type(mode: &str) -> &'static str {
    if mode.eq_ignore_ascii_case("NORMAL") {
        "NORMAL"
    } else {
        "BUILDER"
    }
}

const PAGE_COLUMNS: &str = "id, catalog_type, parent_id, caption_save, caption, page_layout, icon_color, icon_image, min_rank, order_num, visible, enabled, club_only, catalog_mode, vip_only, page_headline, page_teaser, page_special, page_text1, page_text2, page_text_details, page_text_teaser, room_id, includes";
const OFFER_COLUMNS: &str = "id, catalog_type, item_ids, page_id, catalog_name, cost_credits, cost_points, points_type, amount, limited_stack, order_number, offer_id, song_id, extradata, have_offer, club_only";

/// The whole rip as one file for the Manager's catalogue import, replacing the whole catalogue.
pub fn manager_sql(catalog: &RippedCatalog, items: Option<&ItemsBase>) -> ManagerSql {
    manager_sql_with(
        catalog,
        &ManagerExport {
            items,
            ..ManagerExport::default()
        },
    )
}

/// The mode actually used, and why it differs.
fn effective_mode(catalog: &RippedCatalog, export: &ManagerExport) -> (ManagerMode, String) {
    let ripped: BTreeSet<&str> = catalog.modes.iter().map(|m| catalog_type(&m.mode)).collect();
    match (export.mode, export.existing) {
        (ManagerMode::ReplaceRipped, None) if ripped.len() == 2 => (
            ManagerMode::Replace,
            "Both catalogues were ripped: the whole catalogue is replaced.".into(),
        ),
        (ManagerMode::ReplaceRipped, None) => (
            ManagerMode::Add,
            "The hotel's catalogue ids were not available, so only the ripped catalogue cannot be replaced: the rip is added with its own ids instead (the import preview shows any id that is already taken).".into(),
        ),
        (ManagerMode::Add, None) => (
            ManagerMode::Add,
            "The hotel's catalogue ids were not available: the ripped ids are kept (the import preview shows any id that is already taken).".into(),
        ),
        (ManagerMode::Merge, None) => (
            ManagerMode::Add,
            "The hotel's catalogue was not available, so the rip cannot be merged into it: it is added with its own ids instead (the import preview shows any id that is already taken).".into(),
        ),
        (ManagerMode::Merge, Some(existing)) if !existing.has_tree() => (
            ManagerMode::Add,
            "Only the hotel's catalogue ids were available, not its pages, so the rip cannot be merged into it: it is added next to the catalogue with new ids instead.".into(),
        ),
        (mode, _) => (mode, String::new()),
    }
}

/// One row of catalog_manager.sql: a page or an offer with its column values (SQL literals).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagerRow {
    pub page: bool,
    /// "NORMAL" or "BUILDER".
    pub kind: &'static str,
    pub id: i64,
    /// Every column but `id` and `catalog_type`, in the import's column order.
    pub columns: Vec<(&'static str, String)>,
    /// What the row is, for reports: the page name or the offer's localization id.
    pub label: String,
    /// A page whose content was read (false: only its place in the tree is known). Offers: true.
    pub has_content: bool,
}

impl ManagerRow {
    pub fn key(&self) -> (bool, &'static str, i64) {
        (self.page, self.kind, self.id)
    }

    /// `INSERT INTO ... VALUES (...);`
    pub fn insert(&self) -> String {
        let table = if self.page { "catalog_pages" } else { "catalog_items" };
        let columns = if self.page { PAGE_COLUMNS } else { OFFER_COLUMNS };
        let values: Vec<&str> = self.columns.iter().map(|(_, v)| v.as_str()).collect();
        format!(
            "INSERT INTO {table} ({columns}) VALUES ({}, '{}', {});",
            self.id,
            self.kind,
            values.join(", ")
        )
    }

    /// `UPDATE ... SET <only these columns> WHERE id = .. AND catalog_type = ..;`
    pub fn update(&self, changed: &[&str]) -> String {
        let table = if self.page { "catalog_pages" } else { "catalog_items" };
        let set: Vec<String> = self
            .columns
            .iter()
            .filter(|(c, _)| changed.contains(c))
            .map(|(c, v)| format!("{c} = {v}"))
            .collect();
        format!(
            "UPDATE {table} SET {} WHERE id = {} AND catalog_type = '{}';",
            set.join(", "),
            self.id,
            self.kind
        )
    }

    /// `DELETE FROM ... WHERE id = .. AND catalog_type = ..;`
    pub fn delete(&self) -> String {
        let table = if self.page { "catalog_pages" } else { "catalog_items" };
        format!(
            "DELETE FROM {table} WHERE id = {} AND catalog_type = '{}';",
            self.id, self.kind
        )
    }
}

/// The rows of catalog_manager.sql, pages before offers (catalogue by catalogue), with the stats
/// and the `-- skipped:` notes of the offers left out. The DELETE lines of the mode are not rows.
pub fn manager_rows(
    catalog: &RippedCatalog,
    export: &ManagerExport,
) -> (Vec<ManagerRow>, ManagerStats, Vec<String>) {
    let (mode, note) = effective_mode(catalog, export);
    let mut stats = ManagerStats {
        mode,
        note,
        ..ManagerStats::default()
    };
    if let (ManagerMode::Merge, Some(existing)) = (mode, export.existing) {
        return merge_rows(catalog, export, existing, stats);
    }
    let mut page_rows = Vec::new();
    let mut offer_rows = Vec::new();
    let mut notes = Vec::new();
    for ripped in &catalog.modes {
        let kind = catalog_type(&ripped.mode);
        let (page_offset, offer_offset) = match (mode, export.existing) {
            (ManagerMode::Add, Some(existing)) => {
                (existing.max_page(kind), existing.max_offer(kind))
            }
            _ => (0, 0),
        };
        let page_id = |id: i32| -> i64 {
            if id > 0 {
                id as i64 + page_offset
            } else {
                id as i64
            }
        };
        let mut next = first_free_page_id([ripped]);
        let pages = numbered_pages(ripped, &mut next, &mut stats.synthetic_page_ids);
        let mut seen_pages = HashSet::new();
        let mut seen_offers: HashSet<i32> = HashSet::new();
        let mut next_offer = pages
            .iter()
            .filter_map(|r| r.page)
            .flat_map(|p| p.offers.iter().map(|o| o.offer_id))
            .max()
            .unwrap_or(0)
            .max(0)
            + 1;
        let mut skipped: Vec<(i32, String)> = Vec::new();
        let mut skipped_seen: HashSet<i32> = HashSet::new();
        for row in pages.iter().filter(|r| seen_pages.insert(r.id)) {
            let columns = page_columns(row, kind, page_id(row.parent_id), row.order, &mut stats);
            page_rows.push(ManagerRow {
                page: true,
                kind,
                id: page_id(row.id),
                columns,
                label: page_label(row.node).to_string(),
                has_content: row.page.is_some(),
            });
            stats.pages += 1;

            let Some(page) = row.page else { continue };
            for (position, offer) in page.offers.iter().enumerate() {
                let literal = match resolve_offer(offer, export) {
                    OfferIds::Literal(literal) => literal,
                    OfferIds::NoProducts => {
                        stats.offers_without_products += 1;
                        continue;
                    }
                    OfferIds::Unresolved(products) => {
                        stats.offers_unresolved += 1;
                        if skipped_seen.insert(offer.offer_id) {
                            skipped.push((
                                offer.offer_id,
                                format!(
                                    "skipped: {kind} offer {} '{}' on page {}: {products} not in items_base",
                                    offer.offer_id, offer.localization_id, row.id,
                                ),
                            ));
                        }
                        continue;
                    }
                };
                let id = if offer.offer_id > 0 && seen_offers.insert(offer.offer_id) {
                    offer.offer_id
                } else {
                    stats.renumbered_offers += 1;
                    next_offer += 1;
                    next_offer - 1
                } as i64
                    + offer_offset;
                // Added offers keep no client offer id: it could be one the hotel already uses.
                let client_offer_id = if mode == ManagerMode::Add {
                    -1
                } else {
                    offer.offer_id
                };
                let columns = offer_columns(
                    offer,
                    &literal,
                    page_id(row.id),
                    position + 1,
                    client_offer_id,
                    &mut stats,
                );
                offer_rows.push(ManagerRow {
                    page: false,
                    kind,
                    id,
                    columns,
                    label: offer.localization_id.clone(),
                    has_content: true,
                });
                stats.offers += 1;
            }
        }
        skipped.sort();
        notes.extend(skipped.into_iter().map(|(_, n)| n));
    }
    page_rows.extend(offer_rows);
    (page_rows, stats, notes)
}

/// The name a ripped page is shown (and merged) by: its caption, else its internal name.
fn page_label(node: &IndexNode) -> &str {
    if node.localization.trim().is_empty() {
        &node.name
    } else {
        &node.localization
    }
}

/// The caption a merged page is matched by and written with: [`page_label`] as the import keeps it
/// (128 characters).
fn merge_caption(node: &IndexNode) -> String {
    fit(page_label(node), 128, &mut 0)
}

/// A ripped page's columns (all but id and catalog_type).
fn page_columns(
    row: &NumberedPage,
    kind: &str,
    parent_id: i64,
    order: usize,
    stats: &mut ManagerStats,
) -> Vec<(&'static str, String)> {
    let node = row.node;
    let layout_code = row.page.map(|p| p.layout.as_str()).unwrap_or("");
    let layout = arcturus_layout(layout_code).unwrap_or("default_3x3");
    let content = row
        .page
        .map(|p| map_page_content(&p.layout, &p.images, &p.texts))
        .unwrap_or_default();
    let a = &mut stats.adjusted_values;
    let t = &mut stats.truncated_values;
    vec![
        ("parent_id", parent_id.to_string()),
        ("caption_save", manager_str(&fit(&node.name, 128, t), a)),
        ("caption", manager_str(&fit(&node.localization, 128, t), a)),
        ("page_layout", format!("'{layout}'")),
        ("icon_color", "1".into()),
        ("icon_image", node.icon.to_string()),
        ("min_rank", "1".into()),
        ("order_num", order.to_string()),
        ("visible", if node.visible { "1" } else { "0" }.into()),
        ("enabled", if node.page_id > 0 { "1" } else { "0" }.into()),
        ("club_only", "0".into()),
        ("catalog_mode", format!("'{kind}'")),
        ("vip_only", "0".into()),
        ("page_headline", manager_str(&fit(&content.headline, 1024, t), a)),
        ("page_teaser", manager_str(&fit(&content.teaser, 64, t), a)),
        ("page_special", manager_str(&fit(&content.special, 2048, t), a)),
        ("page_text1", manager_str(&content.text1, a)),
        ("page_text2", manager_str(&content.text2, a)),
        ("page_text_details", manager_str(&content.text_details, a)),
        ("page_text_teaser", manager_str(&content.text_teaser, a)),
        ("room_id", "0".into()),
        ("includes", "''".into()),
    ]
}

/// An offer's item_ids for the import.
enum OfferIds {
    /// Every product is in items_base: `12`, `12:2;13:1`.
    Literal(String),
    NoProducts,
    /// Some product is not in items_base: the products, for the note.
    Unresolved(String),
}

/// A product for notes: `s:12 (chair_norja)`, `b:ACH1`.
fn product_text(p: &Product, furnidata: Option<&Furnidata>) -> String {
    let name = furnidata.and_then(|f| f.classname(p));
    match (p.class_id, name) {
        (Some(c), Some(name)) => format!("{}:{c} ({name})", p.product_type),
        (Some(c), None) => format!("{}:{c}", p.product_type),
        (None, _) => format!("{}:{}", p.product_type, p.extra_param),
    }
}

fn resolve_offer(offer: &Offer, export: &ManagerExport) -> OfferIds {
    if offer.products.is_empty() {
        return OfferIds::NoProducts;
    }
    let ids = item_ids_sql_with(offer, export.items, export.furnidata);
    if ids.unresolved > 0 {
        let products: Vec<String> = offer.products.iter().map(|p| product_text(p, export.furnidata)).collect();
        return OfferIds::Unresolved(products.join(", "));
    }
    // All literal: item_ids_sql wrote a MariaDB string; take its text back out.
    OfferIds::Literal(
        ids.sql
            .trim_start_matches('\'')
            .trim_end_matches('\'')
            .to_string(),
    )
}

/// [`resolve_offer`] for a merge with its [`MergeTarget`] checks: Err with why and what when the offer is left out.
fn resolve_checked(offer: &Offer, export: &ManagerExport, target: &MergeTarget, sold: &HashSet<i64>, picks: &mut Vec<(String, String)>) -> Result<OfferIds, (Exclusion, String)> {
    if offer.products.is_empty() {
        return Ok(OfferIds::NoProducts);
    }
    let single = offer.products.len() == 1;
    let mut parts = Vec::new();
    let mut unresolved = false;
    for product in &offer.products {
        match checked_item(product, export, target, sold, picks)? {
            Some(id) if single => parts.push(id.to_string()),
            Some(id) => parts.push(format!("{id}:{}", product.count.max(1))),
            None => unresolved = true,
        }
    }
    if unresolved {
        let products: Vec<String> = offer.products.iter().map(|p| product_text(p, export.furnidata)).collect();
        return Ok(OfferIds::Unresolved(products.join(", ")));
    }
    Ok(OfferIds::Literal(parts.join(";")))
}

/// The class name a furnidata gives a sprite id of this product type (`s` floor, `i` wall).
fn furnidata_name<'f>(furnidata: &'f Furnidata, kind: &str, sprite_id: i32) -> Option<&'f str> {
    match kind {
        "s" => furnidata.floor.get(&sprite_id),
        _ => furnidata.wall.get(&sprite_id),
    }
    .map(String::as_str)
}

/// One product's items_base id with the [`MergeTarget`] checks (None: items_base does not have it).
fn checked_item(product: &Product, export: &ManagerExport, target: &MergeTarget, sold: &HashSet<i64>, picks: &mut Vec<(String, String)>) -> Result<Option<u32>, (Exclusion, String)> {
    let Some(items) = export.items else { return Ok(None) };
    let kind = product.product_type.as_str();
    if kind != "s" && kind != "i" {
        // Badges and effects: no furnidata entry nor bundle to check.
        return Ok(items.lookup(product));
    }
    let id = match export.furnidata.and_then(|f| f.classname(product)) {
        Some(name) => match items.name_rows.get(&(kind.to_string(), name.to_lowercase())).map(Vec::as_slice) {
            None | Some([]) => return Ok(None),
            Some([(id, _)]) => *id,
            Some(rows) => choose_duplicate(name, kind, rows, target.furnidata.as_ref(), sold, picks)?,
        },
        None if target.sprite_fallback => match items.lookup(product) {
            Some(id) => id,
            None => return Ok(None),
        },
        None => {
            return Err((
                Exclusion::NoClassName,
                format!("{} is not in the source furnidata (matching by sprite id is off)", product_text(product, None)),
            ))
        }
    };
    let (sprite_id, name) = items.rows.get(&id).cloned().unwrap_or_default();
    let mut class = name.clone();
    if let Some(furnidata) = &target.furnidata {
        match furnidata_name(furnidata, kind, sprite_id) {
            None => return Err((Exclusion::NotInFurnidata, format!("items_base #{id} '{name}': your FurnitureData has no id {sprite_id}"))),
            Some(listed) if !listed.eq_ignore_ascii_case(&name) => {
                return Err((Exclusion::NotInFurnidata, format!("items_base #{id} '{name}': your FurnitureData's id {sprite_id} is '{listed}'")))
            }
            Some(listed) => class = listed.to_string(),
        }
    }
    if let Some(bundles) = &target.bundles {
        let bundle = class.split('*').next().unwrap_or("").trim();
        // Without the hotel's furnidata the name is items_base's, whose case may differ from the bundle's.
        let found = bundles.contains(bundle) || (target.furnidata.is_none() && bundles.contains(&bundle.to_lowercase()));
        if !found {
            return Err((Exclusion::NoBundle, format!("items_base #{id} '{name}': no {bundle}.nitro or {bundle}.hab in your furniture folder")));
        }
    }
    Ok(Some(id))
}

/// The row among items_base rows that share an item_name (`rows`: id, sprite_id) whose sprite_id the hotel's furnidata
/// lists with that class name; Err when it is none or more than one, or the furnidata could not be read.
/// Rows that are all alike (the same sprite) are no ambiguity: the one the hotel's catalogue sells (`sold`), else the
/// lowest id, is picked and said in `picks` (item name in lower case, note).
fn choose_duplicate(
    name: &str,
    kind: &str,
    rows: &[(u32, i32)],
    furnidata: Option<&Furnidata>,
    sold: &HashSet<i64>,
    picks: &mut Vec<(String, String)>,
) -> Result<u32, (Exclusion, String)> {
    let ids: Vec<String> = rows.iter().map(|(id, sprite)| format!("#{id} (sprite {sprite})")).collect();
    let listed = || format!("items_base has '{name}' {} times: {}", rows.len(), ids.join(", "));
    let Some(furnidata) = furnidata else {
        return Err((Exclusion::DuplicateName, format!("{}; your FurnitureData could not be read to tell which one is right", listed())));
    };
    let mut hits: Vec<(u32, i32)> = rows
        .iter()
        .filter(|(_, sprite)| furnidata_name(furnidata, kind, *sprite).is_some_and(|c| c.eq_ignore_ascii_case(name)))
        .copied()
        .collect();
    hits.sort_unstable();
    hits.dedup();
    match hits.as_slice() {
        [(one, _)] => Ok(*one),
        [] => Err((Exclusion::DuplicateName, format!("{}; your FurnitureData lists none of their sprites as '{name}'", listed()))),
        // Identical rows (one name, one sprite, one type): any is right. The one the catalogue sells, else the lowest.
        [(_, sprite), rest @ ..] if rest.iter().all(|(_, s)| s == sprite) => {
            let sold_one = hits.iter().map(|(id, _)| *id).find(|id| sold.contains(&i64::from(*id)));
            let id = sold_one.unwrap_or(hits[0].0);
            let ids: Vec<String> = hits.iter().map(|(id, _)| format!("#{id}")).collect();
            let why = if sold_one.is_some() { " (your catalogue sells it)" } else { " (the lowest)" };
            picks.push((name.to_lowercase(), format!("picked: items_base has '{name}' {} times with sprite {sprite} ({}): picked id {id}{why}", hits.len(), ids.join(", "))));
            Ok(id)
        }
        _ => Err((Exclusion::DuplicateName, format!("{}; your FurnitureData lists several of their sprites as '{name}'", listed()))),
    }
}

/// An offer's columns (all but id and catalog_type).
fn offer_columns(
    offer: &Offer,
    literal: &str,
    page_id: i64,
    order: usize,
    client_offer_id: i32,
    stats: &mut ManagerStats,
) -> Vec<(&'static str, String)> {
    let first = &offer.products[0];
    let amount = if offer.products.len() == 1 {
        first.count.max(1)
    } else {
        1
    };
    let stack = offer
        .products
        .iter()
        .find(|p| p.limited)
        .map(|p| p.limited_series_size)
        .unwrap_or(0);
    let a = &mut stats.adjusted_values;
    let t = &mut stats.truncated_values;
    vec![
        ("item_ids", manager_str(literal, a)),
        ("page_id", page_id.to_string()),
        ("catalog_name", manager_str(&fit(&offer.localization_id, 100, t), a)),
        ("cost_credits", offer.price_credits.to_string()),
        ("cost_points", offer.price_activity_points.to_string()),
        ("points_type", offer.activity_point_type.to_string()),
        ("amount", amount.to_string()),
        ("limited_stack", stack.to_string()),
        ("order_number", order.to_string()),
        ("offer_id", client_offer_id.to_string()),
        ("song_id", "0".into()),
        ("extradata", manager_str(&fit(&first.extra_param, 500, t), a)),
        ("have_offer", if offer.bundle_purchase_allowed { "1" } else { "0" }.into()),
        ("club_only", if offer.club_level > 0 { "1" } else { "0" }.into()),
    ]
}

// ---------------------------------------------------------------- merge

/// What a merge does, for the page and README.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MergeSummary {
    /// Ripped pages whose path the hotel has: their offers go to the hotel's page.
    pub joined_pages: usize,
    /// New pages, the "Imported from" folders and path folders included.
    pub new_pages: usize,
    /// "Imported from <hotel>" folders created (at most one per catalogue).
    pub folders: usize,
    pub offers_added: usize,
    /// Offers whose furni the target page already sells.
    pub offers_skipped: usize,
    /// The hotel has the same caption twice under one parent: the first page was joined.
    pub ambiguous: Vec<String>,
    /// The items_base ids of the offers added (not of the skipped ones).
    pub added_items: BTreeSet<i64>,
    /// Offers left out by the [`MergeTarget`] checks, by reason.
    pub excluded: BTreeMap<Exclusion, usize>,
    /// A [`SeparateBranch`] merge: `folders` counts its new root pages.
    pub separate: bool,
    /// Root pages of an earlier separate merge of this hotel found again (only what they lack is added).
    pub existing_roots: usize,
    /// Furni whose item_name items_base has several identical rows (same sprite and type): one was picked.
    pub picked: usize,
}

const ROOT: i64 = -1;

/// One ripped page's place in the hotel's catalogue.
#[derive(Clone, Copy)]
struct Placed<'a> {
    row: NumberedPage<'a>,
    /// The hotel's page at the same path (from the root).
    owner: Option<i64>,
    /// The page at the same path under an "Imported from" folder of an earlier merge.
    mirror: Option<i64>,
    /// Where its offers go.
    dest: i64,
    /// `dest` is created by this file.
    new: bool,
    /// A page created to keep the path of its new sub-pages (its offers went to the hotel's page).
    path_copy: Option<i64>,
}

/// The merge of one ripped catalogue (NORMAL or BUILDER) into the hotel's.
struct Merger<'a, 'e> {
    kind: &'static str,
    export: &'e ManagerExport<'e>,
    /// A separate branch: the root's caption_save marker and min_rank (None: pages are joined).
    branch: Option<(String, i64)>,
    /// The items_base ids the hotel's catalogue of this type sells (a duplicate row it sells is the one picked).
    sold_ids: HashSet<i64>,
    /// Item names whose duplicate rows were picked from already (noted once).
    picked_seen: HashSet<String>,
    /// The "Imported from" folder's caption, or the separate branch's root caption.
    folder_caption: String,
    /// The hotel's pages by (parent, caption key), in catalogue order.
    children: HashMap<(i64, String), Vec<i64>>,
    /// The hotel's pages: (parent, caption).
    owner_pages: HashMap<i64, (i64, String)>,
    /// The items_base sets each page sells (the hotel's and the ones this file adds), by page.
    sold: HashMap<i64, HashSet<SoldKey>>,
    /// The next order_number per page.
    next_order: HashMap<i64, usize>,
    next_page: i64,
    next_offer: i64,
    root_order: i64,
    /// The "Imported from" folder of an earlier merge.
    old_folder: Option<i64>,
    new_folder: Option<i64>,
    placed: HashMap<i32, Placed<'a>>,
    /// Pages this file creates, by (parent, caption key).
    created: HashMap<(i64, String), i64>,
    /// Display paths of the pages this file creates.
    created_paths: HashMap<i64, String>,
    ambiguous_seen: HashSet<(i64, String)>,
    pages: Vec<ManagerRow>,
    offers: Vec<ManagerRow>,
    notes: Vec<String>,
    skipped: Vec<String>,
    summary: MergeSummary,
}

impl<'a, 'e> Merger<'a, 'e> {
    fn new(
        kind: &'static str,
        (hotel, host): (&str, &str),
        existing: &ExistingCatalogue,
        export: &'e ManagerExport<'e>,
        (next_page, next_offer): (i64, i64),
    ) -> Self {
        let mut ordered: Vec<&ExistingPage> = existing
            .page_tree
            .iter()
            .filter(|p| p.catalog_type == kind)
            .collect();
        ordered.sort_by_key(|p| (p.order_num, p.id));
        let mut children: HashMap<(i64, String), Vec<i64>> = HashMap::new();
        let mut owner_pages = HashMap::new();
        let mut root_order = 0;
        for page in &ordered {
            let parent = if page.parent_id <= 0 { ROOT } else { page.parent_id };
            if parent == ROOT {
                root_order = root_order.max(page.order_num);
            }
            children
                .entry((parent, caption_key(&page.caption)))
                .or_default()
                .push(page.id);
            owner_pages.insert(page.id, (parent, page.caption.clone()));
        }
        let (folder_caption, old_folder, branch) = match export.branch {
            // A separate branch: its root is found again by its marker, whatever its caption is now.
            Some(b) => {
                let caption = if b.caption.trim().is_empty() { hotel.trim() } else { b.caption.trim() };
                let marker = branch_marker(hotel, host);
                // Wherever the owner moved it since.
                let old = ordered.iter().find(|p| p.marker.trim().eq_ignore_ascii_case(&marker)).map(|p| p.id);
                (fit(caption, 128, &mut 0), old, Some((marker, b.min_rank)))
            }
            None => {
                let caption = fit(&format!("Imported from {}", hotel.trim()), 128, &mut 0);
                let old = children.get(&(ROOT, caption_key(&caption))).and_then(|ids| ids.first().copied());
                (caption, old, None)
            }
        };
        let by_page = existing.max_order.get(kind);
        let sold_ids = existing
            .offers_by_page
            .get(kind)
            .map(|m| m.values().flatten().flat_map(|(ids, _)| ids.iter().copied()).collect())
            .unwrap_or_default();
        Merger {
            kind,
            export,
            branch,
            sold_ids,
            picked_seen: HashSet::new(),
            folder_caption,
            children,
            owner_pages,
            sold: HashMap::new(),
            next_order: by_page
                .map(|m| m.iter().map(|(page, max)| (*page, (*max).max(0) as usize + 1)).collect())
                .unwrap_or_default(),
            next_page,
            next_offer,
            root_order,
            old_folder,
            new_folder: None,
            placed: HashMap::new(),
            created: HashMap::new(),
            created_paths: HashMap::new(),
            ambiguous_seen: HashSet::new(),
            pages: Vec::new(),
            offers: Vec::new(),
            notes: Vec::new(),
            skipped: Vec::new(),
            summary: MergeSummary { separate: export.branch.is_some(), existing_roots: usize::from(export.branch.is_some() && old_folder.is_some()), ..MergeSummary::default() },
        }
    }

    /// `Furniture › Iced` for a page of the hotel or of this file.
    fn path(&self, id: i64) -> String {
        if id == ROOT {
            return String::new();
        }
        if let Some(path) = self.created_paths.get(&id) {
            return path.clone();
        }
        let mut parts = Vec::new();
        let mut current = id;
        while let Some((parent, caption)) = self.owner_pages.get(&current) {
            parts.push(caption.trim().to_string());
            if *parent == ROOT || parts.len() > self.owner_pages.len() {
                break;
            }
            current = *parent;
        }
        parts.reverse();
        parts.join(" › ")
    }

    /// The hotel's page `key` under `parent`; the first one when there are more (reported).
    fn find(&mut self, parent: i64, key: &str) -> Option<i64> {
        let ids = self.children.get(&(parent, key.to_string()))?;
        let first = *ids.first()?;
        if ids.len() > 1 && self.ambiguous_seen.insert((parent, key.to_string())) {
            let list: Vec<String> = ids.iter().map(i64::to_string).collect();
            let text = format!(
                "{} catalogue: {} pages '{}' under {} (ids {}): page {first} was joined",
                self.kind,
                ids.len(),
                self.path(first).rsplit(" › ").next().unwrap_or(key),
                if parent == ROOT { "the root".to_string() } else { format!("'{}'", self.path(parent)) },
                list.join(", ")
            );
            self.summary.ambiguous.push(text);
        }
        Some(first)
    }

    fn page_id(&mut self) -> i64 {
        self.next_page += 1;
        self.next_page - 1
    }

    /// The "Imported from <hotel>" folder: the earlier merge's, else a new one at the end of the root.
    fn folder(&mut self, stats: &mut ManagerStats) -> i64 {
        if let Some(id) = self.old_folder.or(self.new_folder) {
            return id;
        }
        let id = self.page_id();
        let a = &mut stats.adjusted_values;
        let t = &mut stats.truncated_values;
        let caption = manager_str(&fit(&self.folder_caption, 128, t), a);
        let save: String = match &self.branch {
            Some((marker, _)) => marker.clone(),
            None => self.folder_caption.to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect(),
        };
        let min_rank = self.branch.as_ref().map_or(1, |(_, rank)| (*rank).max(1));
        // The warehouse keeps no caption_save nor min_rank: its branch root carries the marker in page_text_details and
        // is hidden (visible 0) instead, until everyone may see it.
        let warehouse_branch = self.kind == "BUILDER" && self.branch.is_some();
        let details = if warehouse_branch { manager_str(&save, a) } else { "''".into() };
        let visible = if warehouse_branch && min_rank > 1 { "0" } else { "1" };
        let columns = vec![
            ("parent_id", ROOT.to_string()),
            ("caption_save", manager_str(&fit(&save, 128, t), a)),
            ("caption", caption),
            ("page_layout", "'default_3x3'".into()),
            ("icon_color", "1".into()),
            ("icon_image", "1".into()),
            ("min_rank", min_rank.to_string()),
            ("order_num", (self.root_order + 1).to_string()),
            ("visible", visible.into()),
            ("enabled", "1".into()),
            ("club_only", "0".into()),
            ("catalog_mode", format!("'{}'", self.kind)),
            ("vip_only", "0".into()),
            ("page_headline", "''".into()),
            ("page_teaser", "''".into()),
            ("page_special", "''".into()),
            ("page_text1", "''".into()),
            ("page_text2", "''".into()),
            ("page_text_details", details),
            ("page_text_teaser", "''".into()),
            ("room_id", "0".into()),
            ("includes", "''".into()),
        ];
        self.pages.push(ManagerRow {
            page: true,
            kind: self.kind,
            id,
            columns,
            label: self.folder_caption.clone(),
            has_content: false,
        });
        self.created_paths.insert(id, self.folder_caption.clone());
        let what = match &self.branch {
            Some((_, rank)) => format!("the root of the separate branch, min_rank {}", (*rank).max(1)),
            None => "the folder of the new pages".to_string(),
        };
        self.notes.push(format!("merge: new {} page {id} '{}' ({what})", self.kind, self.folder_caption));
        self.new_folder = Some(id);
        self.summary.folders += 1;
        self.summary.new_pages += 1;
        stats.pages += 1;
        id
    }

    /// Where the new sub-pages of ripped page `rip_id` go (ROOT: the rip's root).
    fn location(&mut self, rip_id: i32, stats: &mut ManagerStats) -> i64 {
        if rip_id == ROOT as i32 {
            return self.folder(stats);
        }
        let Some(placed) = self.placed.get(&rip_id).copied() else {
            return self.folder(stats);
        };
        if placed.new {
            return placed.dest;
        }
        if let Some(id) = placed.mirror.or(placed.path_copy) {
            return id;
        }
        // A joined page with new sub-pages: a page of the same name under the folder keeps their path.
        let parent = self.location(placed.row.parent_id, stats);
        let (id, created) = self.create(&placed.row, parent, true, stats);
        if created {
            self.notes.push(format!(
                "merge: new {} page {id} '{}' (keeps the path of ripped page {}, whose offers went to page {})",
                self.kind,
                self.path(id),
                placed.row.id,
                placed.dest
            ));
        }
        if let Some(p) = self.placed.get_mut(&rip_id) {
            p.path_copy = Some(id);
        }
        id
    }

    /// A new page for ripped page `row` under `parent`, or the one this file already creates there
    /// with the same caption (false). A `path_copy` (a page only there to keep the path of new
    /// sub-pages; the ripped page's offers went to the hotel's page) gets a plain layout and no texts.
    fn create(&mut self, row: &NumberedPage, parent: i64, path_copy: bool, stats: &mut ManagerStats) -> (i64, bool) {
        let label = merge_caption(row.node);
        let label = label.as_str();
        let key = (parent, caption_key(label));
        if let Some(id) = self.created.get(&key) {
            return (*id, false);
        }
        let id = self.page_id();
        let mut columns = page_columns(row, self.kind, parent, row.order, stats);
        for (column, value) in columns.iter_mut() {
            match *column {
                // Matched by this caption, so written with it (the rip's caption may be empty).
                "caption" => *value = manager_str(label, &mut stats.adjusted_values),
                "page_layout" if path_copy => *value = "'default_3x3'".into(),                // The emulator passes a page's min_rank to its children one level only: every page of a hidden branch
                // gets the root's.
                "min_rank" => {
                    if let Some((_, rank)) = &self.branch {
                        *value = (*rank).max(1).to_string();
                    }
                }

                "page_headline" | "page_teaser" | "page_special" | "page_text1" | "page_text2" | "page_text_details"
                | "page_text_teaser"
                    if path_copy =>
                {
                    *value = "''".into()
                }
                _ => {}
            }
        }
        self.pages.push(ManagerRow {
            page: true,
            kind: self.kind,
            id,
            columns,
            label: label.to_string(),
            has_content: row.page.is_some() && !path_copy,
        });
        let path = format!("{} › {}", self.path(parent), label.trim());
        self.created_paths.insert(id, path);
        self.created.insert(key, id);
        self.summary.new_pages += 1;
        stats.pages += 1;
        (id, true)
    }

    fn place(&mut self, row: NumberedPage<'a>, stats: &mut ManagerStats) {
        let key = caption_key(&merge_caption(row.node));
        let (parent_owner, parent_mirror) = match self.placed.get(&row.parent_id) {
            Some(parent) => (parent.owner, parent.mirror),
            // A separate branch joins none of the hotel's pages: only its own root's, from an earlier merge.
            None if self.branch.is_some() => (None, self.old_folder),
            None => (Some(ROOT), self.old_folder),
        };
        let owner = match parent_owner {
            Some(parent) => self.find(parent, &key),
            None => None,
        };
        let mirror = match parent_mirror {
            Some(parent) => self.find(parent, &key),
            None => None,
        };
        let (dest, new, note) = match owner.or(mirror) {
            Some(id) => {
                self.summary.joined_pages += 1;
                (id, false, format!("merge: joined {} page {id} '{}' ← ripped page {}", self.kind, self.path(id), row.id))
            }
            None => {
                let parent = self.location(row.parent_id, stats);
                let (id, created) = self.create(&row, parent, false, stats);
                let what = if created { "new" } else { "same caption, joined new" };
                (id, true, format!("merge: {what} {} page {id} '{}' ← ripped page {}", self.kind, self.path(id), row.id))
            }
        };
        self.placed.insert(
            row.id,
            Placed { row, owner, mirror, dest, new, path_copy: None },
        );
        let Some(page) = row.page else {
            self.notes.push(note);
            return;
        };
        let (mut added, mut skipped) = (0, 0);
        for offer in &page.offers {
            let mut picks = Vec::new();
            let resolved = match self.export.target {
                Some(target) => resolve_checked(offer, self.export, target, &self.sold_ids, &mut picks),
                None => Ok(resolve_offer(offer, self.export)),
            };
            for (name, note) in picks {
                if self.picked_seen.insert(name) {
                    self.summary.picked += 1;
                    self.skipped.push(note);
                }
            }
            let resolved = match resolved {
                Ok(resolved) => resolved,
                Err((why, detail)) => {
                    *self.summary.excluded.entry(why).or_default() += 1;
                    self.skipped.push(format!("{}{} offer {} '{}' on page {}: {detail}", why.prefix(), self.kind, offer.offer_id, offer.localization_id, row.id));
                    continue;
                }
            };
            let literal = match resolved {
                OfferIds::Literal(literal) => literal,
                OfferIds::NoProducts => {
                    stats.offers_without_products += 1;
                    continue;
                }
                OfferIds::Unresolved(products) => {
                    stats.offers_unresolved += 1;
                    self.skipped.push(format!(
                        "skipped: {} offer {} '{}' on page {}: {products} not in items_base",
                        self.kind, offer.offer_id, offer.localization_id, row.id
                    ));
                    continue;
                }
            };
            // The extradata as the file writes it (a poster's number, a wallpaper's pattern).
            let set = sold_key(&literal, &fit(&offer.products[0].extra_param, 500, &mut 0));
            if !new {
                let sold = self.sold.entry(dest).or_insert_with(|| {
                    self.export
                        .existing
                        .and_then(|e| e.offers_by_page.get(self.kind))
                        .and_then(|m| m.get(&dest))
                        .map(|offers| offers.iter().cloned().collect())
                        .unwrap_or_default()
                });
                if !sold.insert(set.clone()) {
                    skipped += 1;
                    self.summary.offers_skipped += 1;
                    let ids: Vec<String> = set.0.iter().map(i64::to_string).collect();
                    let extra = if set.1.is_empty() { String::new() } else { format!(" ({})", comment(&set.1)) };
                    self.skipped.push(format!(
                        "skipped: {} offer {} '{}' on page {}: page {dest} already sells items_base {}{extra}",
                        self.kind,
                        offer.offer_id,
                        offer.localization_id,
                        row.id,
                        ids.join(" + ")
                    ));
                    continue;
                }
            }
            let order = self.next_order.entry(dest).or_insert(1);
            let position = *order;
            *order += 1;
            let id = self.next_offer;
            self.next_offer += 1;
            // No client offer id: it could be one the hotel already uses.
            let columns = offer_columns(offer, &literal, dest, position, -1, stats);
            self.offers.push(ManagerRow {
                page: false,
                kind: self.kind,
                id,
                columns,
                label: offer.localization_id.clone(),
                has_content: true,
            });
            added += 1;
            self.summary.added_items.extend(set.0.iter().copied());
            self.summary.offers_added += 1;
            stats.offers += 1;
        }
        self.notes.push(format!("{note}: {added} offers added, {skipped} already sold"));
    }
}

/// [`manager_rows`] for [`ManagerMode::Merge`]: only INSERTs of new pages and offers.
fn merge_rows(
    catalog: &RippedCatalog,
    export: &ManagerExport,
    existing: &ExistingCatalogue,
    mut stats: ManagerStats,
) -> (Vec<ManagerRow>, ManagerStats, Vec<String>) {
    let hotel = if catalog.hotel.trim().is_empty() { &catalog.host } else { &catalog.hotel };
    let mut summary = MergeSummary::default();
    let (mut pages, mut offers, mut notes) = (Vec::new(), Vec::new(), Vec::new());
    // Both catalogues in one rip share nothing: each is merged into the hotel's of its type. The id
    // counters are per catalog_type, shared by every ripped mode of that type.
    let mut counters: HashMap<&'static str, (i64, i64)> = HashMap::new();
    for ripped in &catalog.modes {
        let kind = catalog_type(&ripped.mode);
        let start = *counters.entry(kind).or_insert_with(|| (existing.first_free_page(kind), existing.first_free_offer(kind)));
        let mut merger = Merger::new(kind, (hotel, &catalog.host), existing, export, start);
        let mut next = first_free_page_id([ripped]);
        let numbered = numbered_pages(ripped, &mut next, &mut stats.synthetic_page_ids);
        let mut seen = HashSet::new();
        for row in numbered.into_iter().filter(|r| seen.insert(r.id)) {
            merger.place(row, &mut stats);
        }
        counters.insert(kind, (merger.next_page, merger.next_offer));
        pages.append(&mut merger.pages);
        offers.append(&mut merger.offers);
        notes.extend(merger.summary.ambiguous.iter().map(|a| format!("merge: ambiguous: {a}")));
        notes.append(&mut merger.notes);
        notes.append(&mut merger.skipped);
        let s = merger.summary;
        summary.joined_pages += s.joined_pages;
        summary.new_pages += s.new_pages;
        summary.folders += s.folders;
        summary.offers_added += s.offers_added;
        summary.offers_skipped += s.offers_skipped;
        summary.ambiguous.extend(s.ambiguous);
        summary.separate |= s.separate;
        summary.existing_roots += s.existing_roots;
        summary.picked += s.picked;
        summary.added_items.extend(s.added_items);
        for (why, count) in s.excluded {
            *summary.excluded.entry(why).or_default() += count;
        }
    }
    stats.merge = Some(summary);
    pages.extend(offers);
    (pages, stats, notes)
}

/// The whole rip as one file for the Manager's catalogue import.
pub fn manager_sql_with(catalog: &RippedCatalog, export: &ManagerExport) -> ManagerSql {
    let (rows, mut stats, notes) = manager_rows(catalog, export);
    let mode = stats.mode;
    let mut text = String::new();
    let _ = writeln!(
        text,
        "-- Catalog Studio restricted SQL export.\n-- Catalogue ripped from {} ({}, {} client {}) on {} by All-in-1 Manager {}.\n-- Import it in the All-in-1 Manager's catalogue page ({}); the import shows every change before applying it.",
        comment(&catalog.hotel),
        comment(&catalog.host),
        comment(&catalog.client_type),
        comment(&catalog.hotel_version),
        comment(&catalog.ripped_at),
        env!("CARGO_PKG_VERSION"),
        mode.label(),
    );
    if !stats.note.is_empty() {
        let _ = writeln!(text, "-- {}", comment(&stats.note));
    }
    match mode {
        ManagerMode::Replace => {
            text.push_str("DELETE FROM catalog_items;\nDELETE FROM catalog_pages;\n")
        }
        ManagerMode::ReplaceRipped => {
            let existing = export.existing.cloned().unwrap_or_default();
            let kinds: BTreeSet<&str> =
                catalog.modes.iter().map(|m| catalog_type(&m.mode)).collect();
            for kind in &kinds {
                for id in existing.offers.get(*kind).into_iter().flatten() {
                    let _ = writeln!(
                        text,
                        "DELETE FROM catalog_items WHERE id = {id} AND catalog_type = '{kind}';"
                    );
                    stats.deleted_offers += 1;
                }
            }
            for kind in &kinds {
                for id in existing.pages.get(*kind).into_iter().flatten() {
                    let _ = writeln!(
                        text,
                        "DELETE FROM catalog_pages WHERE id = {id} AND catalog_type = '{kind}';"
                    );
                    stats.deleted_pages += 1;
                }
            }
        }
        ManagerMode::Add | ManagerMode::Merge => {}
    }
    if let Some(merge) = stats.merge.as_ref().filter(|m| m.separate) {
        let _ = writeln!(
            text,
            "-- Merge as a separate branch: no page joined; {} new pages ({} new root pages, {} found from an earlier merge), {} offers added, {} offers skipped (already on that page of the branch); the hotel's own pages and offers are not changed.",
            merge.new_pages, merge.folders, merge.existing_roots, merge.offers_added, merge.offers_skipped
        );
    } else if let Some(merge) = &stats.merge {
        let _ = writeln!(
            text,
            "-- Merge: {} ripped pages joined to the hotel's, {} new pages, {} offers added, {} offers skipped (their furni is already sold on that page); the hotel's own pages and offers are not changed.",
            merge.joined_pages, merge.new_pages, merge.offers_added, merge.offers_skipped
        );
    }
    for row in &rows {
        text.push_str(&row.insert());
        text.push('\n');
    }
    for note in notes {
        let _ = writeln!(text, "-- {}", comment(&note));
    }
    ManagerSql { text, stats }
}

/// The README paragraph about catalog_manager.sql.
pub fn readme_section(stats: &ManagerStats, with_items_base: bool) -> String {
    let what = match stats.mode {
        ManagerMode::Replace => "It starts with DELETE FROM catalog_items / catalog_pages, so it REPLACES the whole\n  catalogue (normal and Builders Club).",
        ManagerMode::ReplaceRipped => "It deletes the hotel's pages and offers of the ripped catalogues first, so those are\n  REPLACED; the other catalogue stays as it is.",
        ManagerMode::Add => "It deletes nothing: the ripped pages and offers are ADDED next to the existing\n  catalogue, with ids above the hotel's highest.",
        ManagerMode::Merge => "It deletes and changes nothing: the rip is MERGED into the existing catalogue. A ripped\n  page with the same path (captions from the root) as one of the hotel's is joined to it: only\n  offers are added there, and an offer whose furni that page already sells is skipped (amounts are\n  not compared: a 5-pack of a furni sold there singly is skipped; posters, wallpapers, floors and\n  landscapes are compared with their number too). The other pages go under a page \"Imported from\n  <hotel>\". New ids are above the hotel's highest.",
    };
    let mut text = format!(
        "\nALL-IN-1 MANAGER IMPORT (catalog_manager.sql)\n\
         \x20 The same catalogue in the Manager's import format (Catalog Studio restricted SQL, with a\n\
         \x20 catalog_type column: NORMAL / BUILDER). Import it in the Manager's catalogue page.\n\
         \x20 {what}\n\
         \x20 The Manager shows every change before it applies anything.\n\
         \x20 That format allows no subqueries: item_ids are the hotel's items_base ids, so offers whose\n\
         \x20 products items_base lacks are left out (listed at the end of the file as comments).\n"
    );
    if !stats.note.is_empty() {
        let _ = writeln!(text, "  Note: {}", stats.note);
    }
    let _ = writeln!(text, "  pages:                         {}", stats.pages);
    let _ = writeln!(text, "  offers:                        {}", stats.offers);
    if let Some(merge) = &stats.merge {
        let _ = writeln!(text, "  pages joined to the hotel's:   {}", merge.joined_pages);
        let _ = writeln!(
            text,
            "  offers skipped (already sold): {} (listed at the end of the file)",
            merge.offers_skipped
        );
        for ambiguous in &merge.ambiguous {
            let _ = writeln!(text, "  Same caption twice: {ambiguous}");
        }
    }
    if stats.deleted_pages + stats.deleted_offers > 0 {
        let _ = writeln!(
            text,
            "  deleted first:                 {} pages, {} offers",
            stats.deleted_pages, stats.deleted_offers
        );
    }
    if stats.offers_unresolved > 0 {
        let _ = writeln!(
            text,
            "  offers left out:               {}{}",
            stats.offers_unresolved,
            if with_items_base {
                " (products not in items_base)"
            } else {
                " (no items_base was available while ripping)"
            }
        );
    }
    if stats.renumbered_offers > 0 {
        let _ = writeln!(
            text,
            "  offers on more than one page:  {} (new ids)",
            stats.renumbered_offers
        );
    }
    if stats.adjusted_values > 0 {
        let _ = writeln!(
            text,
            "  values with an added '\\':      {}",
            stats.adjusted_values
        );
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings() {
        let mut n = 0;
        assert_eq!(manager_str("Shop's", &mut n), "'Shop''s'");
        assert_eq!(manager_str("a\\b", &mut n), "'a\\b'");
        assert_eq!(manager_str("a\\\\'b", &mut n), "'a\\\\''b'");
        assert_eq!(n, 0);
        assert_eq!(manager_str("end\\", &mut n), "'end\\\\'");
        assert_eq!(manager_str("x\\'y", &mut n), "'x\\\\''y'");
        assert_eq!(n, 2);
        assert_eq!(catalog_type("BUILDERS_CLUB"), "BUILDER");
    }

    #[test]
    fn existing_maxima() {
        let mut e = ExistingCatalogue::default();
        assert_eq!(e.max_page("NORMAL"), 0);
        e.pages.insert("NORMAL".into(), [3, 90, 7].into_iter().collect());
        e.offers.insert("BUILDER".into(), [5].into_iter().collect());
        assert_eq!((e.max_page("NORMAL"), e.max_offer("BUILDER"), e.max_offer("NORMAL")), (90, 5, 0));
    }

    fn page(id: i64, parent_id: i64, caption: &str, kind: &str) -> ExistingPage {
        ExistingPage { id, parent_id, caption: caption.into(), marker: String::new(), catalog_type: kind.into(), order_num: id }
    }

    fn offer(id: i64, page_id: i64, kind: &str, item_ids: &str) -> ExistingOffer {
        ExistingOffer { id, page_id, catalog_type: kind.into(), item_ids: item_ids.into(), extradata: String::new(), order_number: 1 }
    }

    #[test]
    fn page_paths_are_built_per_catalog_type() {
        let existing = ExistingCatalogue::from_rows(
            vec![
                page(1, -1, " Furniture ", "NORMAL"),
                page(2, 1, "ICED", "NORMAL"),
                page(3, 0, "Root page", "NORMAL"),
                page(9, 77, "Orphan", "NORMAL"),
                // The same ids in the Builders Club warehouse are other pages.
                page(1, -1, "Blocks", "BUILDER"),
                page(2, 1, "Walls", "BUILDERS_CLUB"),
                page(5, 6, "Loop a", "BUILDER"),
                page(6, 5, "Loop b", "BUILDER"),
            ],
            vec![
                offer(10, 2, "NORMAL", "300:2;301;300"),
                offer(11, 2, "NORMAL", "302"),
                offer(10, 2, "BUILDER", "400"),
            ],
        );
        assert!(existing.has_tree());
        assert_eq!(existing.page_path("NORMAL", 2).unwrap(), vec!["furniture", "iced"]);
        assert_eq!(existing.page_path("NORMAL", 3).unwrap(), vec!["root page"]);
        assert_eq!(existing.page_path("BUILDER", 2).unwrap(), vec!["blocks", "walls"]);
        assert_eq!(existing.page_path("NORMAL", 9), None, "a missing parent");
        assert_eq!(existing.page_path("BUILDER", 5), None, "a loop");
        assert_eq!(existing.page_path("BUILDER", 3), None);
        assert_eq!(existing.max_page("NORMAL"), 9);
        assert_eq!(existing.max_page("BUILDER"), 6);
        assert_eq!(existing.max_offer("NORMAL"), 11);
        assert_eq!(existing.offers_by_page["NORMAL"][&2], vec![(vec![300, 301], String::new()), (vec![302], String::new())]);
        assert_eq!(existing.offers_by_page["BUILDER"][&2], vec![(vec![400], String::new())]);
        assert_eq!(sold_key("12", " 7 "), (vec![12], "7".to_string()), "a poster's number");
        assert_eq!(sold_key("12", "0"), (vec![12], String::new()));
        assert_eq!(sold_key("12;13", "7"), (vec![12, 13], String::new()), "a bundle's extradata is not compared");
        assert_eq!(offer_item_ids(" 12 : 1 ; x;0;12,7"), vec![7, 12]);

        // Only ids (an older source): no tree.
        let mut ids = ExistingCatalogue::default();
        ids.pages.insert("NORMAL".into(), [1].into_iter().collect());
        assert!(!ids.has_tree());
        assert!(ExistingCatalogue::default().has_tree());
    }
}

#[cfg(test)]
mod merge_tests {
    use std::time::Instant;

    use aio_remote::catalog_journal::Entity;
    use aio_remote::catalog_transfer;
    use serde_json::{json, Value};

    use super::*;
    use crate::export::RippedMode;
    use crate::packets::{CatalogIndex, CatalogPage, Product};

    const HOTEL: &str = "Habbo.nl";
    const HOST: &str = "game-nl.habbo.com";

    /// A floor furni with class id `class`: items_base id `class + 1000`.
    fn rip_offer(id: i32, classes: &[i32]) -> Offer {
        Offer {
            offer_id: id,
            localization_id: format!("offer_{id}"),
            rent: false,
            price_credits: 3,
            price_activity_points: 0,
            activity_point_type: 0,
            extra_int: None,
            giftable: true,
            products: classes
                .iter()
                .map(|c| Product {
                    product_type: "s".into(),
                    class_id: Some(*c),
                    extra_param: String::new(),
                    count: if classes.len() > 1 { 2 } else { 1 },
                    limited: false,
                    limited_series_size: 0,
                    limited_items_left: 0,
                })
                .collect(),
            club_level: 0,
            bundle_purchase_allowed: true,
            is_pet: false,
            preview_image: String::new(),
            item_ids: None,
            have_offer: None,
        }
    }

    fn node(page_id: i32, caption: &str, children: Vec<IndexNode>) -> IndexNode {
        IndexNode {
            visible: true,
            icon: 7,
            page_id,
            parent_id: -1,
            name: caption.trim().to_lowercase().replace(' ', "_"),
            localization: caption.into(),
            offer_ids: Vec::new(),
            children,
        }
    }

    /// A ripped catalogue: its tree and the offers of its pages.
    fn mode(name: &str, tree: Vec<IndexNode>, offers: Vec<(i32, Vec<Offer>)>) -> RippedMode {
        let pages = offers
            .into_iter()
            .map(|(id, offers)| {
                (
                    id,
                    CatalogPage {
                        page_id: id,
                        mode: name.into(),
                        layout: "default_3x3".into(),
                        images: Vec::new(),
                        texts: Vec::new(),
                        offers,
                        offer_id: -1,
                        accept_season_currency_as_credits: None,
                        frontpage_items: Vec::new(),
                        packet_layout: "classic".into(),
                    },
                )
            })
            .collect();
        RippedMode {
            mode: name.into(),
            index: CatalogIndex {
                root: node(-1, "root", tree),
                new_additions_available: false,
                mode: name.into(),
                has_parent_ids: false,
                tail: "nothing".into(),
            },
            pages,
            failed: Vec::new(),
        }
    }

    fn rip(modes: Vec<RippedMode>) -> RippedCatalog {
        RippedCatalog {
            hotel: HOTEL.into(),
            host: "game-nl.habbo.com".into(),
            hotel_version: "WIN63".into(),
            client_type: "FLASH".into(),
            ripped_at: "2026-11-27".into(),
            complete: true,
            modes,
        }
    }

    fn items() -> ItemsBase {
        let mut items = ItemsBase::default();
        for class in 1..40_000 {
            items.add(class as u32 + 1000, class, "s", &format!("furni_{class}"), 0);
        }
        items
    }

    /// The hotel: its catalogue for the merge and as the import's snapshots.
    struct Hotel {
        existing: ExistingCatalogue,
        current: BTreeMap<Entity, Value>,
    }

    fn hotel(pages: &[(i64, i64, &str, &str)], offers: &[(i64, i64, &str, &str)]) -> Hotel {
        let mut current = BTreeMap::new();
        let mut page_rows = Vec::new();
        let mut offer_rows = Vec::new();
        for (order, (id, parent, caption, kind)) in pages.iter().enumerate() {
            current.insert(
                Entity { builders: *kind == "BUILDER", page: true, id: *id },
                json!({"catalogType": kind, "pageId": id, "parentId": parent, "captionSave": "mine", "caption": caption,
                       "pageLayout": "default_3x3", "iconColor": 3, "iconImage": 99, "minRank": 4, "orderNum": order + 1,
                       "visible": false, "enabled": true, "clubOnly": true, "catalogMode": kind, "vipOnly": false,
                       "pageHeadline": "my headline", "roomId": 0, "includes": ""}),
            );
            page_rows.push(ExistingPage {
                id: *id,
                parent_id: *parent,
                caption: caption.to_string(),
                marker: "mine".into(),
                catalog_type: kind.to_string(),
                order_num: order as i64 + 1,
            });
        }
        for (id, page, kind, item_ids) in offers {
            current.insert(
                Entity { builders: *kind == "BUILDER", page: false, id: *id },
                json!({"catalogType": kind, "offerId": id, "itemIds": item_ids, "pageId": page, "catalogName": "mine",
                       "costCredits": 1, "amount": 1, "orderNumber": 1, "offerIdClient": id}),
            );
            offer_rows.push(ExistingOffer {
                id: *id,
                page_id: *page,
                catalog_type: kind.to_string(),
                item_ids: item_ids.to_string(),
                extradata: String::new(),
                order_number: 1,
            });
        }
        Hotel { existing: ExistingCatalogue::from_rows(page_rows, offer_rows), current }
    }

    /// The hotel after importing `text`.
    fn imported(hotel: &Hotel, text: &str) -> Hotel {
        from_current(catalog_transfer::target(&hotel.current, text).unwrap_or_else(|e| panic!("{e}\n{text}")))
    }

    /// The hotel as its snapshots say.
    fn from_current(current: BTreeMap<Entity, Value>) -> Hotel {
        let (mut pages, mut offers) = (Vec::new(), Vec::new());
        for (entity, value) in &current {
            let kind = if entity.builders { "BUILDER" } else { "NORMAL" };
            if entity.page {
                pages.push(ExistingPage {
                    id: entity.id,
                    parent_id: value["parentId"].as_i64().unwrap(),
                    caption: value["caption"].as_str().unwrap().into(),
                    // As the emulator stores them: the warehouse has no caption_save.
                    marker: value[if entity.builders { "pageTextDetails" } else { "captionSave" }].as_str().unwrap_or("").into(),
                    catalog_type: kind.into(),
                    order_num: value["orderNum"].as_i64().unwrap(),
                });
            } else {
                offers.push(ExistingOffer {
                    id: entity.id,
                    page_id: value["pageId"].as_i64().unwrap(),
                    catalog_type: kind.into(),
                    item_ids: value["itemIds"].as_str().unwrap().into(),
                    extradata: value["extradata"].as_str().unwrap_or("").into(),
                    order_number: value["orderNumber"].as_i64().unwrap_or(0),
                });
            }
        }
        Hotel { existing: ExistingCatalogue::from_rows(pages, offers), current }
    }

    fn merge_with(catalog: &RippedCatalog, hotel: &Hotel, items: &ItemsBase) -> ManagerSql {
        manager_sql_with(
            catalog,
            &ManagerExport {
                items: Some(items),
                furnidata: None,
                mode: ManagerMode::Merge,
                existing: Some(&hotel.existing),
                target: None,
                branch: None,
            },
        )
    }

    fn merge(catalog: &RippedCatalog, hotel: &Hotel) -> ManagerSql {
        merge_with(catalog, hotel, &items())
    }

    fn summary(file: &ManagerSql) -> &MergeSummary {
        file.stats.merge.as_ref().expect("a merge")
    }

    /// The pages and offers the file creates, with the import's snapshots; nothing else changes.
    fn created(hotel: &Hotel, text: &str) -> BTreeMap<Entity, Value> {
        let target = catalog_transfer::target(&hotel.current, text).unwrap_or_else(|e| panic!("{e}\n{text}"));
        let changes = catalog_transfer::changes(&hotel.current, &target);
        assert!(changes.iter().all(|c| c.operation == "CREATE"), "{changes:?}");
        for (entity, value) in &hotel.current {
            assert_eq!(&target[entity], value, "the hotel's {entity:?} is unchanged");
        }
        target.into_iter().filter(|(e, _)| !hotel.current.contains_key(e)).collect()
    }

    fn page_of<'v>(created: &'v BTreeMap<Entity, Value>, caption: &str) -> (i64, &'v Value) {
        let found: Vec<_> = created.iter().filter(|(e, v)| e.page && v["caption"] == caption).collect();
        assert_eq!(found.len(), 1, "one page '{caption}': {created:#?}");
        (found[0].0.id, found[0].1)
    }

    fn offers_on(created: &BTreeMap<Entity, Value>, builders: bool, page: i64) -> Vec<String> {
        created
            .iter()
            .filter(|(e, v)| !e.page && e.builders == builders && v["pageId"] == page)
            .map(|(_, v)| v["itemIds"].as_str().unwrap().to_string())
            .collect()
    }

    #[test]
    fn same_path_joins_page_keeps_owner_settings() {
        let hotel = hotel(
            &[(1, -1, "Furniture", "NORMAL"), (2, 1, "Iced", "NORMAL")],
            &[(40, 2, "NORMAL", "1001")],
        );
        let catalog = rip(vec![mode(
            "NORMAL",
            vec![node(10, " FURNITURE ", vec![node(11, "iced", vec![])])],
            vec![(11, vec![rip_offer(500, &[1]), rip_offer(501, &[2])])],
        )]);
        let file = merge(&catalog, &hotel);
        let text = &file.text;
        assert!(!text.contains("UPDATE") && !text.contains("DELETE"), "{text}");
        assert_eq!(file.stats.mode, ManagerMode::Merge);
        let s = summary(&file);
        assert_eq!((s.joined_pages, s.new_pages, s.folders, s.offers_added, s.offers_skipped), (2, 0, 0, 1, 1));
        assert_eq!(file.stats.pages, 0);
        let created = created(&hotel, text);
        assert_eq!(created.len(), 1, "only the offer: {created:#?}");
        let (entity, offer) = created.iter().next().unwrap();
        assert_eq!(entity.id, 41, "above the hotel's highest offer");
        assert_eq!(offer["pageId"], 2);
        assert_eq!(offer["itemIds"], "1002");
        assert_eq!(offer["offerIdClient"], -1);
        assert_eq!(offer["orderNumber"], 2, "after the page's own offer");
        assert!(text.contains("-- merge: joined NORMAL page 2 'Furniture › Iced' ← ripped page 11: 1 offers added, 1 already sold"), "{text}");
        assert!(text.contains("-- merge: joined NORMAL page 1 'Furniture' ← ripped page 10\n"), "{text}");
    }

    #[test]
    fn same_caption_other_parent_not_joined() {
        let hotel = hotel(
            &[
                (1, -1, "A", "NORMAL"),
                (2, 1, "X", "NORMAL"),
                (3, -1, "B", "NORMAL"),
                (5, -1, "Rares", "NORMAL"),
                (6, -1, " rares", "NORMAL"),
            ],
            &[],
        );
        let catalog = rip(vec![mode(
            "NORMAL",
            vec![node(10, "B", vec![node(11, "X", vec![])]), node(12, "RARES", vec![])],
            vec![(11, vec![rip_offer(500, &[1])]), (12, vec![rip_offer(501, &[2])])],
        )]);
        let file = merge(&catalog, &hotel);
        let created = created(&hotel, &file.text);
        let (folder, folder_page) = page_of(&created, "Imported from Habbo.nl");
        let (b_copy, b) = page_of(&created, "B");
        let (x, x_page) = page_of(&created, "X");
        assert_eq!(folder_page["parentId"], -1);
        assert_eq!(b["parentId"], folder, "B keeps the path of X");
        assert_eq!(x_page["parentId"], b_copy);
        assert_ne!(x, 2, "X under A is another page");
        assert_eq!(offers_on(&created, false, x), vec!["1001"]);
        assert!(offers_on(&created, false, b_copy).is_empty(), "B's offers go to the hotel's B");
        // Rares twice at the root: the first is joined, and that is reported.
        assert_eq!(offers_on(&created, false, 5), vec!["1002"]);
        let s = summary(&file);
        assert_eq!(s.ambiguous.len(), 1, "{:?}", s.ambiguous);
        assert!(s.ambiguous[0].contains("2 pages 'Rares' under the root (ids 5, 6): page 5 was joined"), "{:?}", s.ambiguous);
        assert!(file.text.contains("-- merge: ambiguous: NORMAL catalogue: 2 pages"), "{}", file.text);
        assert_eq!((s.joined_pages, s.new_pages, s.folders), (2, 3, 1));
    }

    #[test]
    fn new_pages_under_imported_folder() {
        let hotel = hotel(
            &[(1, -1, "Furniture", "NORMAL"), (9, -1, "Pets", "NORMAL"), (4, 1, "Iced", "NORMAL")],
            &[(70, 4, "NORMAL", "1001")],
        );
        let catalog = rip(vec![mode(
            "NORMAL",
            vec![
                node(10, "Furniture", vec![]),
                node(20, "Deals", vec![node(21, "Dogs", vec![]), node(22, "Cats", vec![])]),
                node(30, "Rares", vec![]),
            ],
            vec![
                (21, vec![rip_offer(600, &[1])]),
                (22, vec![rip_offer(601, &[2]), rip_offer(602, &[3])]),
                (30, vec![rip_offer(603, &[1])]),
            ],
        )]);
        let file = merge(&catalog, &hotel);
        let created = created(&hotel, &file.text);
        let (folder, f) = page_of(&created, "Imported from Habbo.nl");
        assert_eq!(folder, 10, "above the hotel's highest page (9)");
        assert_eq!((f["parentId"].clone(), f["orderNum"].clone()), (json!(-1), json!(3)), "at the end of the root");
        assert_eq!((f["visible"].clone(), f["enabled"].clone()), (json!(true), json!(true)));
        let (deals, d) = page_of(&created, "Deals");
        let (dogs, dog) = page_of(&created, "Dogs");
        let (cats, cat) = page_of(&created, "Cats");
        let (rares, r) = page_of(&created, "Rares");
        assert_eq!((d["parentId"].clone(), d["orderNum"].clone()), (json!(folder), json!(2)));
        assert_eq!((dog["parentId"].clone(), cat["parentId"].clone()), (json!(deals), json!(deals)));
        assert_eq!((dog["orderNum"].clone(), cat["orderNum"].clone()), (json!(1), json!(2)));
        assert_eq!(r["parentId"], folder);
        assert_eq!(dog["iconImage"], 7, "the rip's page settings");
        assert_eq!(offers_on(&created, false, dogs), vec!["1001"], "not sold on that page");
        assert_eq!(offers_on(&created, false, cats).len(), 2);
        assert_eq!(offers_on(&created, false, rares), vec!["1001"]);
        assert_eq!(created.keys().filter(|e| !e.page).map(|e| e.id).min(), Some(71));
        assert_eq!(created.keys().filter(|e| e.page).count(), 5);
        assert_eq!(file.stats.pages, 5);
        assert_eq!(file.stats.offers, 4);
    }

    #[test]
    fn offers_already_sold_skipped() {
        let hotel = hotel(&[(1, -1, "Shop", "NORMAL")], &[(5, 1, "NORMAL", "1001"), (6, 1, "NORMAL", "1005:3")]);
        let catalog = rip(vec![mode(
            "NORMAL",
            vec![node(10, "Shop", vec![])],
            vec![(
                10,
                vec![
                    rip_offer(500, &[1]),
                    rip_offer(501, &[2]),
                    rip_offer(502, &[2]),
                    rip_offer(503, &[5]),
                    rip_offer(504, &[39_999]),
                    Offer { products: Vec::new(), ..rip_offer(505, &[]) },
                ],
            )],
        )]);
        let mut few = ItemsBase::default();
        for class in [1, 2, 5] {
            few.add(class as u32 + 1000, class, "s", "x", 0);
        }
        let file = merge_with(&catalog, &hotel, &few);
        let created = created(&hotel, &file.text);
        assert_eq!(offers_on(&created, false, 1), vec!["1002"]);
        let s = summary(&file);
        assert_eq!((s.offers_added, s.offers_skipped), (1, 3));
        assert_eq!(s.added_items.iter().copied().collect::<Vec<_>>(), vec![1002], "only the furni of offers added, never of the skipped ones");
        assert_eq!((file.stats.offers_unresolved, file.stats.offers_without_products), (1, 1));
        let text = &file.text;
        assert!(text.contains("-- skipped: NORMAL offer 500 'offer_500' on page 10: page 1 already sells items_base 1001"), "{text}");
        assert!(text.contains("-- skipped: NORMAL offer 502 'offer_502' on page 10: page 1 already sells items_base 1002"), "the same furni twice in the rip");
        assert!(text.contains("-- skipped: NORMAL offer 504 'offer_504' on page 10: s:39999 not in items_base"), "{text}");
    }

    #[test]
    fn bundles_need_same_set() {
        let hotel = hotel(
            &[(1, -1, "Bundles", "NORMAL")],
            &[(5, 1, "NORMAL", "1001:1;1002:4"), (6, 1, "NORMAL", "1003")],
        );
        let catalog = rip(vec![mode(
            "NORMAL",
            vec![node(10, "Bundles", vec![])],
            vec![(
                10,
                vec![
                    rip_offer(500, &[2, 1]),    // the same set (other counts): sold
                    rip_offer(501, &[1, 3]),    // another set
                    rip_offer(502, &[1]),       // sold only in a bundle
                    rip_offer(503, &[1, 2, 3]), // more
                    rip_offer(504, &[3]),       // sold
                ],
            )],
        )]);
        let file = merge(&catalog, &hotel);
        let created = created(&hotel, &file.text);
        assert_eq!(offers_on(&created, false, 1), vec!["1001:2;1003:2", "1001", "1001:2;1002:2;1003:2"]);
        assert_eq!(summary(&file).offers_skipped, 2);
    }

    #[test]
    fn merge_twice_adds_nothing() {
        let hotel = hotel(
            &[(1, -1, "Furniture", "NORMAL"), (2, 1, "Iced", "NORMAL"), (1, -1, "Blocks", "BUILDER")],
            &[(40, 2, "NORMAL", "1001")],
        );
        let catalog = rip(vec![
            mode(
                "NORMAL",
                vec![
                    node(10, "Furniture", vec![node(11, "Iced", vec![]), node(12, "Mode", vec![node(13, "Deep", vec![])])]),
                    node(20, "Rares", vec![node(-1, "Hidden", vec![])]),
                    node(30, "Rares", vec![]),
                ],
                vec![
                    (11, vec![rip_offer(500, &[1]), rip_offer(501, &[2])]),
                    (12, vec![rip_offer(502, &[3])]),
                    (13, vec![rip_offer(503, &[4]), rip_offer(504, &[4])]),
                    (20, vec![rip_offer(505, &[5, 6])]),
                    (30, vec![rip_offer(506, &[7])]),
                ],
            ),
            mode("BUILDERS_CLUB", vec![node(5, "Blocks", vec![]), node(6, "Walls", vec![])], vec![(5, vec![rip_offer(507, &[8])]), (6, vec![rip_offer(508, &[9])])]),
        ]);
        let first = merge(&catalog, &hotel);
        assert_eq!(summary(&first).folders, 2, "one per catalogue");
        assert!(first.stats.offers > 0);
        let after = imported(&hotel, &first.text);
        let second = merge(&catalog, &after);
        let s = summary(&second);
        assert_eq!((second.stats.pages, second.stats.offers, s.new_pages, s.folders, s.offers_added), (0, 0, 0, 0, 0), "{}", second.text);
        assert!(!second.text.contains("INSERT"), "{}", second.text);
        assert_eq!(s.offers_skipped, first.stats.offers + summary(&first).offers_skipped);

        // A rip that is all in the hotel already: no folder either.
        let same = rip(vec![mode("NORMAL", vec![node(10, "furniture", vec![node(11, "ICED", vec![])])], vec![(11, vec![rip_offer(1, &[1])])])]);
        let file = merge(&same, &hotel);
        assert!(!file.text.contains("INSERT"), "{}", file.text);
        assert_eq!(summary(&file).folders, 0);
    }

    #[test]
    fn bc_and_normal_kept_apart() {
        let hotel = hotel(
            &[(1, -1, "Furniture", "NORMAL"), (20, -1, "Big", "NORMAL"), (1, -1, "Blocks", "BUILDER")],
            &[(50, 1, "NORMAL", "1001"), (7, 1, "BUILDER", "1002")],
        );
        let catalog = rip(vec![
            mode("NORMAL", vec![node(10, "Furniture", vec![]), node(11, "Blocks", vec![])], vec![(10, vec![rip_offer(1, &[2])]), (11, vec![rip_offer(2, &[2])])]),
            mode("BUILDERS_CLUB", vec![node(10, "Blocks", vec![]), node(11, "Furniture", vec![])], vec![(10, vec![rip_offer(3, &[1])]), (11, vec![rip_offer(4, &[1])])]),
        ]);
        let file = merge(&catalog, &hotel);
        let created = created(&hotel, &file.text);
        // NORMAL: Furniture joined (1002 is sold there only in the warehouse), Blocks new; ids above NORMAL's.
        assert_eq!(offers_on(&created, false, 1), vec!["1002"]);
        let normal_pages: Vec<i64> = created.keys().filter(|e| e.page && !e.builders).map(|e| e.id).collect();
        assert_eq!(normal_pages, vec![21, 22], "folder and Blocks above page 20");
        assert_eq!(created[&Entity { builders: false, page: true, id: 22 }]["caption"], "Blocks");
        // BUILDER: Blocks joined, Furniture new; ids above the warehouse's.
        assert_eq!(offers_on(&created, true, 1), vec!["1001"]);
        let bc_pages: Vec<i64> = created.keys().filter(|e| e.page && e.builders).map(|e| e.id).collect();
        assert_eq!(bc_pages, vec![2, 3]);
        assert_eq!(created[&Entity { builders: true, page: true, id: 3 }]["caption"], "Furniture");
        assert_eq!(created[&Entity { builders: true, page: true, id: 2 }]["catalogMode"], "BUILDER");
        let bc_offers: Vec<i64> = created.keys().filter(|e| !e.page && e.builders).map(|e| e.id).collect();
        assert_eq!(bc_offers, vec![8, 9]);
        let normal_offers: Vec<i64> = created.keys().filter(|e| !e.page && !e.builders).map(|e| e.id).collect();
        assert_eq!(normal_offers, vec![51, 52]);
    }

    #[test]
    fn file_parses_with_catalog_transfer() {
        let hotel = hotel(
            &[(1, -1, "Furniture", "NORMAL"), (2, 1, "Iced", "NORMAL"), (3, -1, "Rares", "NORMAL")],
            &[(40, 2, "NORMAL", "1001"), (41, 3, "NORMAL", "1003;1004")],
        );
        let catalog = rip(vec![mode(
            "NORMAL",
            vec![
                node(10, "Furniture", vec![node(11, "Iced", vec![]), node(12, "Plastic", vec![])]),
                node(13, "It's \"new\"", vec![node(14, "Sub \\ x", vec![])]),
            ],
            vec![
                (11, vec![rip_offer(1, &[1]), rip_offer(2, &[2])]),
                (12, vec![rip_offer(3, &[3])]),
                (13, vec![rip_offer(4, &[4])]),
                (14, vec![rip_offer(5, &[5, 6])]),
            ],
        )]);
        let file = merge(&catalog, &hotel);
        let target = catalog_transfer::target(&hotel.current, &file.text).unwrap_or_else(|e| panic!("{e}\n{}", file.text));
        let changes = catalog_transfer::changes(&hotel.current, &target);
        let pages = changes.iter().filter(|c| c.entity.page).count();
        let offers = changes.iter().filter(|c| !c.entity.page).count();
        // Folder, Furniture (path of Plastic), Plastic, It's "new", Sub; Iced's 1002 and three more offers.
        assert_eq!((pages, offers), (5, 4), "{}", file.text);
        assert_eq!((file.stats.pages, file.stats.offers), (pages, offers));
        assert!(changes.iter().all(|c| c.operation == "CREATE" && c.before.is_none()));
        let created = created(&hotel, &file.text);
        page_of(&created, "It's \"new\"");
        page_of(&created, "Sub \\ x");
    }

    #[test]
    fn without_the_page_tree_it_adds() {
        let mut ids = ExistingCatalogue::default();
        ids.pages.insert("NORMAL".into(), [1, 30].into_iter().collect());
        let catalog = rip(vec![mode("NORMAL", vec![node(10, "Shop", vec![])], vec![])]);
        let export = ManagerExport { mode: ManagerMode::Merge, existing: Some(&ids), ..ManagerExport::default() };
        let file = manager_sql_with(&catalog, &export);
        assert_eq!(file.stats.mode, ManagerMode::Add);
        assert!(file.stats.merge.is_none());
        assert!(file.text.contains("INSERT INTO catalog_pages (id, catalog_type, parent_id, caption_save, caption, page_layout, icon_color, icon_image, min_rank, order_num, visible, enabled, club_only, catalog_mode, vip_only, page_headline, page_teaser, page_special, page_text1, page_text2, page_text_details, page_text_teaser, room_id, includes) VALUES (40, 'NORMAL'"), "{}", file.text);
        let none = ManagerExport { mode: ManagerMode::Merge, ..ManagerExport::default() };
        assert_eq!(manager_sql_with(&catalog, &none).stats.mode, ManagerMode::Add);
    }

    /// Two Habbo-size catalogues (≈3,500 pages, ≈30,000 offers each): the merge takes seconds at most.
    #[test]
    fn habbo_size_merge_is_fast() {
        // The rip: 50 categories of 70 pages of 9 offers. The hotel: the same categories; in the even
        // ones the same pages selling half of that furni and 12 more, in the odd ones other pages.
        let mut tree = Vec::new();
        let mut pages = Vec::new();
        let mut hotel_pages = Vec::new();
        let mut hotel_offers = Vec::new();
        let mut class = 0;
        for category in 0..50 {
            let category_id = 10_000 + category;
            let mut children = Vec::new();
            hotel_pages.push((category_id as i64, -1, format!("Category {category}")));
            for page in 0..70 {
                let id = category * 100 + page + 1;
                children.push(node(id, &format!("Page {page}"), vec![]));
                let offers: Vec<Offer> = (0..9)
                    .map(|i| {
                        class += 1;
                        rip_offer(id * 10 + i, &[class])
                    })
                    .collect();
                if category % 2 == 0 {
                    hotel_pages.push((id as i64 + 20_000, category_id as i64, format!("PAGE {page}")));
                    for offer in offers.iter().step_by(2) {
                        let item = offer.products[0].class_id.unwrap() + 1000;
                        hotel_offers.push((offer.offer_id as i64 + 100_000, id as i64 + 20_000, item.to_string()));
                    }
                    for i in 0..12 {
                        hotel_offers.push((offer_count(&hotel_offers), id as i64 + 20_000, (900_000 + i).to_string()));
                    }
                } else {
                    hotel_pages.push((id as i64 + 20_000, category_id as i64, format!("Other {page}")));
                    for i in 0..3 {
                        hotel_offers.push((offer_count(&hotel_offers), id as i64 + 20_000, (900_000 + i).to_string()));
                    }
                }
                pages.push((id, offers));
            }
            tree.push(node(category_id, &format!("Category {category}"), children));
        }
        fn offer_count(offers: &[(i64, i64, String)]) -> i64 {
            500_000 + offers.len() as i64
        }
        let catalog = rip(vec![mode("NORMAL", tree, pages)]);
        let page_refs: Vec<(i64, i64, &str, &str)> = hotel_pages.iter().map(|(i, p, c)| (*i, *p, c.as_str(), "NORMAL")).collect();
        let offer_refs: Vec<(i64, i64, &str, &str)> = hotel_offers.iter().map(|(i, p, ids)| (*i, *p, "NORMAL", ids.as_str())).collect();
        let hotel = hotel(&page_refs, &offer_refs);
        assert_eq!(hotel.existing.page_tree.len(), 50 + 50 * 70);
        assert_eq!(hotel.existing.offers["NORMAL"].len(), 25 * 70 * (5 + 12) + 25 * 70 * 3);
        let items = items();

        let started = Instant::now();
        let file = merge_with(&catalog, &hotel, &items);
        let took = started.elapsed();
        println!("merge of 3,550 pages / 31,500 offers into {} pages / {} offers: {took:?}", hotel.existing.page_tree.len(), hotel.existing.offers["NORMAL"].len());
        assert!(took.as_secs_f64() < 5.0, "{took:?}");

        let s = summary(&file);
        assert_eq!(s.joined_pages, 50 + 25 * 70, "every category, the even ones' pages");
        assert_eq!(s.new_pages, 1 + 25 + 25 * 70);
        assert_eq!(s.offers_skipped, 25 * 70 * 5);
        assert_eq!(s.offers_added, 50 * 70 * 9 - 25 * 70 * 5);

        // The whole file through the import (catalog_transfer::target) on the hotel's catalogue.
        let started = Instant::now();
        let target = catalog_transfer::target(&hotel.current, &file.text).unwrap_or_else(|e| panic!("{e}"));
        let took = started.elapsed();
        println!("imported by catalog_transfer::target in {took:?}");
        assert_eq!(target.len(), hotel.current.len() + s.new_pages + s.offers_added);
        assert!(took.as_secs_f64() < 20.0, "{took:?}");
    }

    /// A wall furni (poster) with class id `class` and its number.
    fn poster(id: i32, class: i32, number: &str) -> Offer {
        let mut offer = rip_offer(id, &[class]);
        offer.products[0].product_type = "i".into();
        offer.products[0].extra_param = number.into();
        offer
    }

    #[test]
    fn posters_are_told_apart_by_their_number() {
        let mut hotel = hotel(&[(1, -1, "Posters", "NORMAL")], &[(5, 1, "NORMAL", "1001")]);
        // The hotel sells poster 7 (one items_base id for every poster, the number in extradata).
        hotel.current.get_mut(&Entity { builders: false, page: false, id: 5 }).unwrap()["extradata"] = json!("7");
        hotel = from_current(hotel.current);
        let mut items = ItemsBase::default();
        items.add(1001, 1, "i", "poster", 0);
        let catalog = rip(vec![mode(
            "NORMAL",
            vec![node(10, "Posters", vec![])],
            vec![(10, vec![poster(1, 1, "7"), poster(2, 1, "8"), poster(3, 1, "8")])],
        )]);
        let file = merge_with(&catalog, &hotel, &items);
        let created = created(&hotel, &file.text);
        let added: Vec<&Value> = created.iter().filter(|(e, _)| !e.page).map(|(_, v)| v).collect();
        assert_eq!(added.len(), 1, "{}", file.text);
        assert_eq!(added[0]["extradata"], "8");
        assert_eq!(summary(&file).offers_skipped, 2);
        assert!(file.text.contains("already sells items_base 1001 (7)"), "{}", file.text);
        // Merged again: nothing.
        let again = merge_with(&catalog, &imported(&hotel, &file.text), &items);
        assert!(!again.text.contains("INSERT"), "{}", again.text);
    }

    #[test]
    fn empty_and_long_captions_merge_twice_add_nothing() {
        let hotel = hotel(&[(1, -1, "Shop", "NORMAL")], &[]);
        let long = "L".repeat(130);
        let mut unnamed = node(11, "", vec![]);
        unnamed.name = "hidden_name".into();
        let catalog = rip(vec![mode(
            "NORMAL",
            vec![node(10, &long, vec![]), unnamed],
            vec![(10, vec![rip_offer(1, &[1])]), (11, vec![rip_offer(2, &[2])])],
        )]);
        let first = merge(&catalog, &hotel);
        let created = created(&hotel, &first.text);
        page_of(&created, &"L".repeat(128));
        page_of(&created, "hidden_name");
        let second = merge(&catalog, &imported(&hotel, &first.text));
        assert!(!second.text.contains("INSERT"), "{}", second.text);
        assert_eq!(summary(&second).joined_pages, 2);
    }

    #[test]
    fn ids_and_order_follow_the_hotel() {
        let mut hotel = hotel(&[(1, -1, "Shop", "NORMAL")], &[(5, 1, "NORMAL", "1001"), (6, 1, "NORMAL", "1002")]);
        hotel.current.get_mut(&Entity { builders: false, page: false, id: 6 }).unwrap()["orderNumber"] = json!(9);
        hotel = from_current(hotel.current);
        // Catalog Studio's sequences are ahead of the tables (ids handed out, rows deleted since).
        hotel.existing = hotel.existing.clone().with_sequences(&[
            ("PAGE".into(), "NORMAL".into(), 50),
            ("OFFER".into(), "NORMAL".into(), 900),
            ("OFFER".into(), "BUILDER".into(), 3),
        ]);
        let catalog = rip(vec![mode("NORMAL", vec![node(10, "Shop", vec![]), node(20, "New", vec![])], vec![(10, vec![rip_offer(1, &[3])]), (20, vec![rip_offer(2, &[4])])])]);
        let file = merge(&catalog, &hotel);
        let created = created(&hotel, &file.text);
        let on_shop = created.iter().find(|(e, v)| !e.page && v["pageId"] == 1).unwrap();
        assert_eq!(on_shop.1["orderNumber"], 10, "after the highest order_number, not the count");
        assert_eq!(created.keys().filter(|e| !e.page).map(|e| e.id).min(), Some(900));
        assert_eq!(created.keys().filter(|e| e.page).map(|e| e.id).min(), Some(50));
    }

    #[test]
    fn two_ripped_modes_of_one_type_share_the_ids() {
        let hotel = hotel(&[(1, -1, "Blocks", "BUILDER")], &[]);
        let catalog = rip(vec![
            mode("BUILDERS_CLUB", vec![node(10, "Walls", vec![])], vec![(10, vec![rip_offer(1, &[1])])]),
            mode("BUILDER", vec![node(10, "Floors", vec![])], vec![(10, vec![rip_offer(1, &[2])])]),
        ]);
        let file = merge(&catalog, &hotel);
        created(&hotel, &file.text);
    }

    #[test]
    fn path_copies_are_plain_pages() {
        let hotel = hotel(&[(1, -1, "Furniture", "NORMAL")], &[]);
        let mut catalog = rip(vec![mode(
            "NORMAL",
            vec![node(10, "Furniture", vec![node(11, "Iced", vec![])])],
            vec![(10, vec![rip_offer(1, &[1])]), (11, vec![rip_offer(2, &[2])])],
        )]);
        for page in catalog.modes[0].pages.values_mut() {
            page.layout = "pets".into();
            page.images = vec!["header".into(), "teaser".into()];
            page.texts = vec!["Text one".into(), "Text two".into(), "Details".into(), "Teaser".into()];
        }
        let file = merge(&catalog, &hotel);
        let created = created(&hotel, &file.text);
        let (_, copy) = page_of(&created, "Furniture");
        assert_eq!(copy["pageLayout"], "default_3x3");
        for text in ["pageHeadline", "pageTeaser", "pageText1", "pageText2", "pageTextDetails", "pageTextTeaser"] {
            assert!(copy.get(text).is_none_or(|v| v == ""), "{text}: {copy}");
        }
        let (_, iced) = page_of(&created, "Iced");
        assert_ne!(iced["pageLayout"], "default_3x3", "a new page keeps the rip's layout");
    }

    // ------------------------------------------------------------ merge guards

    /// A furnidata JSON with these floor furni (id, classname).
    fn furnidata(floor: &[(i32, &str)]) -> Furnidata {
        let list: Vec<Value> = floor.iter().map(|(id, name)| json!({"id": id, "classname": name})).collect();
        Furnidata::parse(&json!({"roomitemtypes": {"furnitype": list}, "wallitemtypes": {"furnitype": []}}).to_string()).unwrap()
    }

    /// The rip sells classes 1 and 2 on "Shop"; the source furnidata calls them bc_block_1 and chair.
    fn guarded_rip() -> RippedCatalog {
        rip(vec![mode("NORMAL", vec![node(10, "Shop", vec![])], vec![(10, vec![rip_offer(500, &[1]), rip_offer(501, &[2])])])])
    }

    fn merge_guarded(items: &ItemsBase, target: &MergeTarget) -> ManagerSql {
        let hotel = hotel(&[(1, -1, "Shop", "NORMAL")], &[]);
        let source = furnidata(&[(1, "bc_block_1"), (2, "chair")]);
        manager_sql_with(
            &guarded_rip(),
            &ManagerExport { items: Some(items), furnidata: Some(&source), mode: ManagerMode::Merge, existing: Some(&hotel.existing), target: Some(target), branch: None },
        )
    }

    /// items_base with bc_block_1 twice (ids 10 and 11, sprites 900 and 901) and chair once (id 20, sprite 950).
    fn duplicated_items() -> ItemsBase {
        let mut items = ItemsBase::default();
        items.add(10, 900, "s", "bc_block_1", 0);
        items.add(11, 901, "s", "bc_block_1", 0);
        items.add(20, 950, "s", "chair", 0);
        items
    }

    fn added_ids(file: &ManagerSql) -> Vec<String> {
        let hotel = hotel(&[(1, -1, "Shop", "NORMAL")], &[]);
        offers_on(&created(&hotel, &file.text), false, 1)
    }

    #[test]
    fn duplicate_names_take_the_row_your_furnidata_shows() {
        let target = MergeTarget { furnidata: Some(furnidata(&[(901, "bc_block_1"), (950, "chair")])), ..MergeTarget::default() };
        let file = merge_guarded(&duplicated_items(), &target);
        // Not the lowest id (10, whose sprite 900 your client does not know): 11.
        assert_eq!(added_ids(&file), vec!["11", "20"], "{}", file.text);
        assert!(summary(&file).excluded.is_empty());
    }

    #[test]
    fn duplicate_names_your_furnidata_cannot_tell_apart_are_left_out() {
        // Both sprites are bc_block_1 in your furnidata: ambiguous.
        let both = MergeTarget { furnidata: Some(furnidata(&[(900, "bc_block_1"), (901, "bc_block_1"), (950, "chair")])), ..MergeTarget::default() };
        let file = merge_guarded(&duplicated_items(), &both);
        assert_eq!(added_ids(&file), vec!["20"]);
        assert_eq!(summary(&file).excluded.get(&Exclusion::DuplicateName), Some(&1));
        assert!(file.text.contains("-- excluded duplicate-name: NORMAL offer 500 'offer_500' on page 10:"), "{}", file.text);
        // Neither sprite is there as bc_block_1: left out too.
        let neither = MergeTarget { furnidata: Some(furnidata(&[(900, "other"), (950, "chair")])), ..MergeTarget::default() };
        assert_eq!(summary(&merge_guarded(&duplicated_items(), &neither)).excluded.get(&Exclusion::DuplicateName), Some(&1));
        // Your furnidata could not be read: only the duplicate-name offer is left out.
        let unread = merge_guarded(&duplicated_items(), &MergeTarget::default());
        assert_eq!(added_ids(&unread), vec!["20"]);
        assert_eq!(summary(&unread).excluded.values().sum::<usize>(), 1);
    }

    #[test]
    fn identical_duplicate_rows_are_picked_not_left_out() {
        // bc_block_1 twice with the same sprite (900): true copies, either one is right.
        let mut items = ItemsBase::default();
        items.add(10, 900, "s", "bc_block_1", 0);
        items.add(11, 900, "s", "bc_block_1", 0);
        items.add(20, 950, "s", "chair", 0);
        let target = MergeTarget { furnidata: Some(furnidata(&[(900, "bc_block_1"), (950, "chair")])), ..MergeTarget::default() };
        let file = merge_guarded(&items, &target);
        assert_eq!(added_ids(&file), vec!["10", "20"], "the lowest id: {}", file.text);
        let s = summary(&file);
        assert!(s.excluded.is_empty(), "{:?}", s.excluded);
        assert_eq!(s.picked, 1);
        assert!(file.text.contains("-- picked: items_base has 'bc_block_1' 2 times with sprite 900 (#10, #11): picked id 10"), "{}", file.text);
        // The row the hotel's catalogue sells already wins.
        let hotel = hotel(&[(1, -1, "Shop", "NORMAL"), (2, -1, "Other", "NORMAL")], &[(9, 2, "NORMAL", "11")]);
        let source = furnidata(&[(1, "bc_block_1"), (2, "chair")]);
        let sold = manager_sql_with(
            &guarded_rip(),
            &ManagerExport { items: Some(&items), furnidata: Some(&source), mode: ManagerMode::Merge, existing: Some(&hotel.existing), target: Some(&target), branch: None },
        );
        assert_eq!(offers_on(&created(&hotel, &sold.text), false, 1), vec!["11", "20"], "{}", sold.text);
        // Rows with other sprites, both listed under that name: still ambiguous, left out.
        let mut differ = ItemsBase::default();
        differ.add(10, 900, "s", "bc_block_1", 0);
        differ.add(11, 901, "s", "bc_block_1", 0);
        differ.add(20, 950, "s", "chair", 0);
        let both = MergeTarget { furnidata: Some(furnidata(&[(900, "bc_block_1"), (901, "bc_block_1"), (950, "chair")])), ..MergeTarget::default() };
        assert_eq!(summary(&merge_guarded(&differ, &both)).excluded.get(&Exclusion::DuplicateName), Some(&1));
        // Other sprites, only one listed under that name: that one.
        let one = MergeTarget { furnidata: Some(furnidata(&[(900, "bc_block_1"), (901, "other"), (950, "chair")])), ..MergeTarget::default() };
        assert_eq!(added_ids(&merge_guarded(&differ, &one)), vec!["10", "20"]);
    }

    #[test]
    fn furni_your_client_cannot_show_are_left_out() {
        let mut items = ItemsBase::default();
        items.add(10, 900, "s", "bc_block_1", 0);
        items.add(20, 950, "s", "chair", 0);
        // chair's sprite 950 is not in your furnidata.
        let target = MergeTarget { furnidata: Some(furnidata(&[(900, "bc_block_1")])), ..MergeTarget::default() };
        let file = merge_guarded(&items, &target);
        assert_eq!(added_ids(&file), vec!["10"]);
        assert_eq!(summary(&file).excluded.get(&Exclusion::NotInFurnidata), Some(&1));
        // Your furnidata has id 950 as another furni: the client would show that one.
        let other = MergeTarget { furnidata: Some(furnidata(&[(900, "bc_block_1"), (950, "sofa")])), ..MergeTarget::default() };
        assert_eq!(summary(&merge_guarded(&items, &other)).excluded.get(&Exclusion::NotInFurnidata), Some(&1));
        // No bundle on the server for chair.
        let bundles = MergeTarget { bundles: Some(["bc_block_1".to_string()].into_iter().collect()), ..MergeTarget::default() };
        let file = merge_guarded(&items, &bundles);
        assert_eq!(added_ids(&file), vec!["10"]);
        assert_eq!(summary(&file).excluded.get(&Exclusion::NoBundle), Some(&1));
        assert!(file.text.contains("-- excluded no-bundle: NORMAL offer 501"), "{}", file.text);
        // Without your furnidata the name is items_base's: "Chair" finds chair.nitro.
        let mut cased = ItemsBase::default();
        cased.add(10, 900, "s", "bc_block_1", 0);
        cased.add(20, 950, "s", "Chair", 0);
        let lower = MergeTarget { bundles: Some(["bc_block_1".to_string(), "chair".to_string()].into_iter().collect()), ..MergeTarget::default() };
        assert_eq!(added_ids(&merge_guarded(&cased, &lower)), vec!["10", "20"]);
        // The bundle list could not be read: nothing is left out on that basis.
        assert_eq!(added_ids(&merge_guarded(&items, &MergeTarget::default())), vec!["10", "20"]);
    }

    #[test]
    fn class_ids_the_source_furnidata_lacks_need_the_sprite_opt_in() {
        let hotel = hotel(&[(1, -1, "Shop", "NORMAL")], &[]);
        // The source furnidata names class 1 only; class 2 would be matched by sprite id 2.
        let source = furnidata(&[(1, "bc_block_1")]);
        let mut items = ItemsBase::default();
        items.add(10, 900, "s", "bc_block_1", 0);
        items.add(30, 2, "s", "wrong_furni", 0);
        let export = |target: &MergeTarget| {
            manager_sql_with(
                &guarded_rip(),
                &ManagerExport { items: Some(&items), furnidata: Some(&source), mode: ManagerMode::Merge, existing: Some(&hotel.existing), target: Some(target), branch: None },
            )
        };
        let off = export(&MergeTarget::default());
        assert_eq!(added_ids(&off), vec!["10"]);
        assert_eq!(summary(&off).excluded.get(&Exclusion::NoClassName), Some(&1));
        let on = export(&MergeTarget { sprite_fallback: true, ..MergeTarget::default() });
        assert_eq!(added_ids(&on), vec!["10", "30"]);
    }

    // ------------------------------------------------------------ separate branch

    fn branch(caption: &str, min_rank: i64) -> SeparateBranch {
        SeparateBranch { caption: caption.into(), min_rank }
    }

    fn separate(catalog: &RippedCatalog, hotel: &Hotel, branch: &SeparateBranch) -> ManagerSql {
        let items = items();
        manager_sql_with(
            catalog,
            &ManagerExport { items: Some(&items), furnidata: None, mode: ManagerMode::Merge, existing: Some(&hotel.existing), target: None, branch: Some(branch) },
        )
    }

    /// The created root pages (parent -1), by catalogue: (builders, id, snapshot).
    fn roots(created: &BTreeMap<Entity, Value>) -> Vec<(bool, i64, &Value)> {
        created.iter().filter(|(e, v)| e.page && v["parentId"] == -1).map(|(e, v)| (e.builders, e.id, v)).collect()
    }

    /// The hotel sells 1001 on its Furniture › Iced; the rip has Furniture › Iced (1001, 1002) and › Mode (1003), Rares
    /// (1004) and, in the warehouse, Blocks (1008).
    fn separate_case() -> (Hotel, RippedCatalog) {
        let hotel = hotel(
            &[(1, -1, "Furniture", "NORMAL"), (2, 1, "Iced", "NORMAL"), (3, -1, "LEET", "NORMAL"), (1, -1, "Blocks", "BUILDER")],
            &[(40, 2, "NORMAL", "1001"), (41, 1, "BUILDER", "1008")],
        );
        let catalog = rip(vec![
            mode(
                "NORMAL",
                vec![node(10, "Furniture", vec![node(11, "Iced", vec![]), node(12, "Mode", vec![])]), node(20, "Rares", vec![])],
                vec![(11, vec![rip_offer(500, &[1]), rip_offer(501, &[2])]), (12, vec![rip_offer(502, &[3])]), (20, vec![rip_offer(503, &[4])])],
            ),
            mode("BUILDERS_CLUB", vec![node(5, "Blocks", vec![])], vec![(5, vec![rip_offer(504, &[8])])]),
        ]);
        (hotel, catalog)
    }

    #[test]
    fn separate_branch_puts_the_whole_rip_under_one_root_per_catalogue() {
        let (hotel, catalog) = separate_case();
        let file = separate(&catalog, &hotel, &branch("LEET", 6));
        let created = created(&hotel, &file.text);
        let roots = roots(&created);
        assert_eq!(roots.len(), 2, "one root per catalogue: {roots:#?}");
        for (builders, _, root) in &roots {
            assert_eq!((root["caption"].clone(), root["enabled"].clone()), (json!("LEET"), json!(true)), "builders: {builders}");
        }
        // The normal root is hidden by its min_rank and found again by caption_save; the warehouse has neither column,
        // so its root is hidden (visible 0) and carries the marker in page_text_details.
        let normal_root = roots.iter().find(|r| !r.0).unwrap().2;
        assert_eq!((normal_root["minRank"].clone(), normal_root["visible"].clone()), (json!(6), json!(true)));
        assert_eq!(normal_root["captionSave"], branch_marker(HOTEL, HOST));
        let bc_root = roots.iter().find(|r| r.0).unwrap().2;
        assert_eq!(bc_root["visible"], false);
        assert_eq!(bc_root["pageTextDetails"], branch_marker(HOTEL, HOST));
        let normal = roots.iter().find(|r| !r.0).unwrap().1;
        let bc = roots.iter().find(|r| r.0).unwrap().1;
        assert_eq!(normal, 4, "above the hotel's pages; the owner's own page 'LEET' is not the branch");
        let normal_root = &created[&Entity { builders: false, page: true, id: normal }];
        assert_eq!(normal_root["orderNum"], 4, "at the end of the root");
        // Nothing joined: Furniture and Iced are new pages under the root, in the rip's order, with its settings.
        let pages: Vec<(&str, i64, i64)> = created
            .iter()
            .filter(|(e, v)| e.page && !e.builders && v["parentId"] != -1)
            .map(|(_, v)| (v["caption"].as_str().unwrap(), v["parentId"].as_i64().unwrap(), v["orderNum"].as_i64().unwrap()))
            .collect();
        let furniture = created.iter().find(|(e, v)| e.page && !e.builders && v["caption"] == "Furniture").unwrap().0.id;
        assert_eq!(pages, vec![("Furniture", normal, 1), ("Iced", furniture, 1), ("Mode", furniture, 2), ("Rares", normal, 2)]);
        let (iced, iced_page) = created.iter().find(|(e, v)| e.page && v["caption"] == "Iced").map(|(e, v)| (e.id, v)).unwrap();
        assert_eq!((iced_page["minRank"].clone(), iced_page["iconImage"].clone()), (json!(6), json!(7)), "the root's rank on every page (the emulator passes it one level only), the rip's other settings");
        // 1001 is sold on the hotel's Iced: kept on LEET's Iced all the same.
        assert_eq!(offers_on(&created, false, iced), vec!["1001", "1002"]);
        let bc_pages: Vec<(&str, i64)> = created.iter().filter(|(e, v)| e.page && e.builders && v["parentId"] != -1).map(|(_, v)| (v["caption"].as_str().unwrap(), v["parentId"].as_i64().unwrap())).collect();
        assert_eq!(bc_pages, vec![("Blocks", bc)], "the warehouse's Blocks too, though the hotel has one");
        assert_eq!(created.keys().filter(|e| !e.page).count(), 5);
        let s = summary(&file);
        assert!(s.separate);
        assert_eq!((s.joined_pages, s.new_pages, s.folders, s.offers_added, s.offers_skipped, s.existing_roots), (0, 7, 2, 5, 0, 0));
        assert!(file.text.contains("separate branch"), "{}", file.text);
    }

    #[test]
    fn separate_branch_caption_defaults_to_the_hotel_and_everyone_may_see_it() {
        let (hotel, catalog) = separate_case();
        let file = separate(&catalog, &hotel, &branch("  ", 1));
        let created = created(&hotel, &file.text);
        for (_, _, root) in roots(&created) {
            assert_eq!((root["caption"].clone(), root["minRank"].clone(), root["visible"].clone()), (json!(HOTEL), json!(1), json!(true)));
        }
        assert!(created.iter().filter(|(e, _)| e.page).all(|(_, v)| v["minRank"] == 1));
    }

    #[test]
    fn branch_markers_are_short_and_tell_hotels_apart() {
        let marker = branch_marker("LEET", "leet.example");
        assert!(marker.len() <= 25 && marker.is_ascii() && marker.starts_with("aio_leet_"), "{marker}");
        assert_eq!(marker, branch_marker("LEET", "leet.example"), "the same every time");
        let long = branch_marker("A very long hotel name indeed", "x");
        assert!(long.len() <= 25, "{long}");
        // Names that differ only where the slug cannot show it, or only by the host, still differ.
        assert_ne!(branch_marker("Hötel", "a"), branch_marker("Hätel", "a"));
        assert_ne!(branch_marker("LEET", "leet.example"), branch_marker("LEET", "other.example"));
    }

    #[test]
    fn separate_branch_twice_adds_nothing_and_then_only_what_it_lacks() {
        let (hotel, catalog) = separate_case();
        let first = separate(&catalog, &hotel, &branch("LEET", 6));
        let after = imported(&hotel, &first.text);
        // Found again by its marker, even under another caption.
        for caption in ["LEET", "Renamed"] {
            let second = separate(&catalog, &after, &branch(caption, 6));
            assert!(!second.text.contains("INSERT"), "{}", second.text);
            let s = summary(&second);
            assert_eq!((s.new_pages, s.folders, s.offers_added, s.existing_roots), (0, 0, 0, 2));
            assert_eq!(s.offers_skipped, 5, "already on the branch's own pages");
        }
        // The rip has one offer and one page more: only they are added, on the branch.
        let (_, mut more) = separate_case();
        more.modes[0].pages.get_mut(&11).unwrap().offers.push(rip_offer(505, &[9]));
        more.modes[0].index.root.children.push(node(30, "New", vec![]));
        let mode_page = more.modes[0].pages[&12].clone();
        more.modes[0].pages.insert(30, mode_page);
        let third = separate(&more, &after, &branch("LEET", 6));
        let created = created(&after, &third.text);
        assert_eq!(created.len(), 3, "{created:#?}");
        let root = after.existing.page_tree.iter().find(|p| p.marker == branch_marker(HOTEL, HOST) && p.catalog_type == "NORMAL").unwrap().id;
        let iced = after.existing.page_tree.iter().find(|p| p.caption == "Iced" && p.id != 2).unwrap().id;
        assert_eq!(offers_on(&created, false, iced), vec!["1009"]);
        let (new, page) = page_of(&created, "New");
        assert_eq!(page["parentId"], root);
        assert_eq!(offers_on(&created, false, new), vec!["1003"], "sold on the branch's Mode, not on this page");
    }

    #[test]
    fn separate_branch_keeps_the_guards() {
        let hotel = hotel(&[(1, -1, "Shop", "NORMAL")], &[(9, 1, "NORMAL", "10")]);
        let source = furnidata(&[(1, "bc_block_1"), (2, "chair")]);
        let mut items = ItemsBase::default();
        items.add(10, 900, "s", "bc_block_1", 0);
        items.add(20, 950, "s", "chair", 0);
        let target = MergeTarget { furnidata: Some(furnidata(&[(900, "bc_block_1")])), ..MergeTarget::default() };
        let leet = branch("LEET", 6);
        let file = manager_sql_with(
            &guarded_rip(),
            &ManagerExport { items: Some(&items), furnidata: Some(&source), mode: ManagerMode::Merge, existing: Some(&hotel.existing), target: Some(&target), branch: Some(&leet) },
        );
        let created = created(&hotel, &file.text);
        let (shop, _) = created.iter().find(|(e, v)| e.page && v["caption"] == "Shop").map(|(e, v)| (e.id, v)).unwrap();
        assert_eq!(offers_on(&created, false, shop), vec!["10"], "sold on the hotel's Shop, kept; chair is not in your FurnitureData");
        assert_eq!(summary(&file).excluded.get(&Exclusion::NotInFurnidata), Some(&1));
    }
}
