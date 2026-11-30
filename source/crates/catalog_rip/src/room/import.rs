//! The import of a captured room into a Polaris hotel: a plan (the statements of one transaction, and a report of
//! what they make and leave out) worked out from the capture and what the hotel has, so the page can show it before
//! anything is written. Pure: the caller reads the hotel and runs the statements.
//!
//! What the owner decided (November 2026):
//! * the room is always a new one; access is reset (open, no password or doorbell, the hotel's trade setting); the
//!   category is the one chosen in the preview (one a normal user may pick), the most users and the chat settings
//!   come from the capture, within what the hotel allows;
//! * furni are matched to items_base by class name (by sprite id when the class name is not known) and become
//!   normal items of the chosen owner, cleaned of what belongs to the source hotel: LTD serials, trophy
//!   engravings, group links, ads and badge displays (listed in the report);
//! * valuables (LTD and rares, see [`Valuable`]) are left out unless the user includes them one by one: Polaris has no
//!   per-item "not tradeable" mark (trade checks only items_base.allow_trade and rent), so an included one becomes a
//!   normal, tradeable copy;
//! * a floor plan that is not one of the hotel's models becomes a custom one (room_models_custom, override_model);
//! * the wired settings that were read become Polaris' wired_data, their furni pointing at the new items; boxes of
//!   a kind not converted yet, or not read, come empty (listed);
//! * the bots of the capture become new bots of the chosen owner (name, motto, look, place; their chat and skills stay
//!   the hotel's defaults), unless the user leaves them out;
//! * an [`ImportRecord`] keeps what was made, for Undo.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::capture::{rows, RoomCapture};
use super::packets::{Door, FloorItem, StuffData, WiredSettings};
#[cfg(test)]
use super::packets::{ChatSettings, RoomInfo};

/// A parameter of a planned statement: a value, or what an earlier statement of the plan inserted.
#[derive(Debug, Clone, PartialEq)]
pub enum PlanValue {
    Int(i64),
    Double(f64),
    Text(String),
    /// The id statement N inserted.
    InsertId(usize),
    /// Text in which `{#N}` becomes the id statement N inserted.
    Template(String),
}

/// One row of the hotel's items_base.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaseItem {
    pub id: u32,
    pub sprite_id: i32,
    pub item_name: String,
    /// `s` floor, `i` wall.
    pub item_type: String,
    pub interaction_type: String,
    /// It can change hands: see [`can_change_hands`].
    pub tradeable: bool,
}

/// Whether a furni of items_base can leave its owner's hands: `allow_trade`, `allow_marketplace_sell` or
/// `allow_recycle` (None: the column is missing or NULL, taken as yes).
pub fn can_change_hands(allow_trade: Option<bool>, allow_marketplace_sell: Option<bool>, allow_recycle: Option<bool>) -> bool {
    [allow_trade, allow_marketplace_sell, allow_recycle].iter().any(|v| v.unwrap_or(true))
}

/// Whether Polaris redeems a furni of this items_base name for currency (RedeemItemEvent: `CF_`, `CFC_` (where the
/// hotel allows it; counted always), `CF_diamond_`, `DF_`, `PF_`; RedeemEmeraldFurniEvent: `nft_emerald...`).
pub fn redeemable(item_name: &str) -> bool {
    ["CF_", "CFC_", "DF_", "PF_"].iter().any(|p| item_name.starts_with(p)) || item_name.starts_with("nft_emerald")
}

/// A catalog_pages row, as far as who can open the page goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogPage {
    pub id: i64,
    /// -1 under the root.
    pub parent_id: i64,
    pub enabled: bool,
    pub visible: bool,
    pub min_rank: i64,
    /// `catalog_mode` = 'BUILDER': a Builders Club page, whose furni are lent, not sold.
    pub builder: bool,
}

/// The pages a player (rank 1) reaches from the root: the page and every parent up to the root (-1) enabled, visible,
/// rank 1 and no Builders Club page. A page whose parent is missing, or in a loop, is not reached (Polaris leaves it
/// out too).
pub fn reachable_pages(pages: &[CatalogPage]) -> BTreeSet<i64> {
    let by_id: BTreeMap<i64, &CatalogPage> = pages.iter().map(|p| (p.id, p)).collect();
    let open = |p: &CatalogPage| p.enabled && p.visible && p.min_rank <= 1 && !p.builder;
    pages
        .iter()
        .filter(|page| {
            let mut current = *page;
            for _ in 0..=pages.len() {
                if !open(current) {
                    return false;
                }
                if current.parent_id == -1 {
                    return true;
                }
                match by_id.get(&current.parent_id) {
                    Some(parent) => current = parent,
                    None => return false,
                }
            }
            false
        })
        .map(|p| p.id)
        .collect()
}

/// The query of the catalogue's pages for [`CatalogPage`] (`with_mode`: the table has `catalog_mode`).
pub fn catalog_pages_query(database: &str, with_mode: bool) -> String {
    let mode = if with_mode { "`catalog_mode`" } else { "'NORMAL'" };
    format!("SELECT `id`, `parent_id`, `enabled`, `visible`, `min_rank`, {mode} FROM {}.`catalog_pages`", q(database))
}

/// Whether the pages query failed only because the table has no `catalog_mode` column (MariaDB 1054, "Unknown column
/// 'catalog_mode'"): then the query without it may run. Any other error must stop the import, or Builders Club
/// offers would count as sold.
pub fn missing_catalog_mode(error: &str) -> bool {
    let error = error.to_ascii_lowercase();
    error.contains("catalog_mode") && (error.contains("1054") || error.contains("unknown column"))
}

/// The query of the catalogue's offers for [`Catalogue::new`]: page, item_ids and limited_stack.
pub fn catalog_offers_query(database: &str) -> String {
    format!("SELECT `page_id`, `item_ids`, `limited_stack` FROM {}.`catalog_items`", q(database))
}

/// What the hotel's catalogue sells, by items_base id, counting only offers on pages players reach
/// ([`reachable_pages`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Catalogue {
    /// In an offer that is no LTD.
    pub sold: BTreeSet<u32>,
    /// In an LTD offer (`limited_stack` > 0).
    pub sold_limited: BTreeSet<u32>,
}

impl Catalogue {
    /// From the pages and the offers (page id, `catalog_items.item_ids`: `id` or `id:amount` separated by `;`, and
    /// `limited_stack`). An offer on a page players do not reach adds nothing, nor does a bundle that names other
    /// offers (`@offer`): what it hands out is not counted as sold.
    pub fn new<'a>(pages: &[CatalogPage], offers: impl IntoIterator<Item = (i64, &'a str, i64)>) -> Self {
        let reachable = reachable_pages(pages);
        let mut catalogue = Self::default();
        for (page, item_ids, limited_stack) in offers {
            if !reachable.contains(&page) {
                continue;
            }
            let set = if limited_stack > 0 { &mut catalogue.sold_limited } else { &mut catalogue.sold };
            set.extend(item_ids.split(';').filter_map(|part| part.split(':').next()?.trim().parse::<u32>().ok()));
        }
        catalogue
    }
}

/// Why a furni counts as a valuable, which the import leaves out unless the user includes it. The rule, conservative
/// (when unsure, a valuable): an LTD of the other hotel, and a furni Polaris redeems for currency, always; otherwise
/// only a furni that can change hands here ([`BaseItem::tradeable`]) and that the other hotel's furnidata marks rare,
/// or that the hotel's catalogue sells only as LTD, or does not sell at all (a name counts as sold when any items_base
/// row of that name and type is; a colour variant `name*n` is a name of its own). A furni the catalogue does not sell
/// is no valuable when the other hotel's furnidata knew it and did not mark it rare (the owner's choice, November
/// 2026): only one the capture cannot vouch for (no furnidata, or a furni it did not list) stays out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Valuable {
    /// An LTD in the capture: its serial and series size.
    Limited { serial: i32, size: i32 },
    /// Polaris redeems it for currency (credits, pixels, points, diamonds, emeralds).
    Currency,
    /// The other hotel's furnidata marks it rare.
    Rare,
    /// The hotel's catalogue sells it only as LTD.
    SoldAsLimited,
    /// The hotel's catalogue does not sell it.
    NotSold,
}

/// A valuable of the capture and whether the user included it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValuableItem {
    /// `s` floor or `i` wall and the furni's id in the capture, as [`ImportChoice::include`] names it.
    pub key: (char, i32),
    /// Its items_base item_name.
    pub name: String,
    pub why: Valuable,
    pub included: bool,
}

/// A furni of the hotel's own gamedata: its FurnitureData.json entry and whether bundled/furniture has its asset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OurFurni {
    /// Its furnidata id (the sprite id the client looks up).
    pub id: i32,
    pub size: Option<(i32, i32)>,
    /// `<class name before *>.nitro` (or `.hab`) is in bundled/furniture (None: the folder was not read).
    pub asset: Option<bool>,
}

/// The hotel's own gamedata, by `s`/`i` and class name (lower case).
pub type OurGamedata = BTreeMap<(char, String), OurFurni>;

/// Reads what the server's gamedata check prints: one furni a line, `kind \t classname \t id \t xdim \t ydim \t
/// asset` (asset `1`, `0`, or `-` when the furniture folder could not be read).
pub fn parse_our_gamedata(text: &str) -> OurGamedata {
    let mut gamedata = OurGamedata::new();
    for line in text.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        let [kind, class, id, xdim, ydim, asset] = f[..] else { continue };
        let (Some(kind @ ('s' | 'i')), Ok(id)) = (kind.chars().next(), id.trim().parse::<i32>()) else { continue };
        let size = xdim.trim().parse().ok().zip(ydim.trim().parse().ok());
        let asset = match asset.trim() {
            "1" => Some(true),
            "0" => Some(false),
            _ => None,
        };
        gamedata.entry((kind, class.trim().to_ascii_lowercase())).or_insert(OurFurni { id, size, asset });
    }
    gamedata
}

/// Why a furni would break in the hotel's client, if it would: its class name is not in the hotel's FurnitureData.json
/// (the client shows nothing), the furnidata id is not items_base's sprite id (it shows another furni), bundled/furniture
/// lacks its asset (it does not load), or the other hotel's furnidata gives it another size than yours (another furni of
/// the same name: the room would not fit together).
fn breaks(gamedata: &OurGamedata, kind: char, base: &BaseItem, source_size: Option<(i32, i32)>) -> Option<String> {
    let Some(ours) = gamedata.get(&(kind, base.item_name.to_ascii_lowercase())) else {
        return Some("not in your FurnitureData.json: the client shows nothing".into());
    };
    if ours.id != base.sprite_id {
        return Some(format!("items_base sprite_id {} but your FurnitureData.json id {}: the client shows another furni", base.sprite_id, ours.id));
    }
    if ours.asset == Some(false) {
        let asset = base.item_name.split('*').next().unwrap_or(&base.item_name);
        return Some(format!("no {asset}.nitro in your furniture folder: it does not load"));
    }
    match (source_size, ours.size) {
        (Some((x1, y1)), Some((x2, y2))) if (x1, y1) != (x2, y2) => Some(format!("{x1}×{y1} in the other hotel, {x2}×{y2} in yours: another furni with the same name")),
        _ => None,
    }
}

/// What the import needs to know of the hotel.
#[derive(Debug, Clone, Default)]
pub struct Target {
    pub database: String,
    pub items_base: Vec<BaseItem>,
    /// The columns of `rooms` and `items` (empty: take the Polaris columns as there).
    pub room_columns: BTreeSet<String>,
    pub item_columns: BTreeSet<String>,
    /// The columns of `bots` (empty: the hotel has no bots table, and no bot is copied).
    pub bot_columns: BTreeSet<String>,
    /// The longest text a column takes, by "table.column".
    pub lengths: BTreeMap<String, usize>,
    /// The character set of a text column, by "table.column" (`latin1`, `utf8mb3`, `utf8mb4`...; missing: any).
    pub charsets: BTreeMap<String, String>,
    /// The hotel's own gamedata (FurnitureData.json and assets); None: not read, and furni are not checked against it.
    pub gamedata: Option<OurGamedata>,
    /// Why the gamedata could not be read.
    pub gamedata_error: Option<String>,
    /// The hotel's model of the captured model name, when it has one: its heightmap and door.
    pub model: Option<(String, Door)>,
    /// The hotel's catalogue (None: not read; then only LTD and furnidata rares are told apart).
    pub catalogue: Option<Catalogue>,
    /// The room categories a normal user may pick ([`room_categories_query`]), in the navigator's order.
    pub categories: Vec<RoomCategory>,
    /// Why the categories could not be read (then the room gets the column's default).
    pub categories_error: Option<String>,
}

/// A room category of the navigator (`navigator_flatcats`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoomCategory {
    pub id: i64,
    pub caption: String,
    /// The most users a room of this category may take (0: no limit of its own).
    pub max_users: i64,
}

/// The categories a normal user (rank 1) may give a room, in the navigator's order: not the staff ("public") ones.
/// Without `full` (a table without `public` or `order_num`): only by rank, in id order.
pub fn room_categories_query(database: &str, full: bool) -> String {
    let (filter, order) = if full { (" AND `public` = '0'", "`order_num`, `id`") } else { ("", "`id`") };
    format!("SELECT `id`, `caption`, `max_user_count` FROM {}.`navigator_flatcats` WHERE `min_rank` <= 1{filter} ORDER BY {order}", q(database))
}

/// The most bots Polaris lets a room have by default (`hotel.max.bots.room`); checked only when one is placed.
const POLARIS_BOTS_PER_ROOM: usize = 10;

/// The most furni Polaris lets a room have by default (`hotel.room.furni.max`).
const POLARIS_FURNI_PER_ROOM: usize = 8000;

/// The most users Polaris lets a room's settings have (RoomSettingsSaveEvent).
const MAX_USERS: i64 = 200;

/// What the user chose for the new room.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportChoice {
    pub owner_id: i64,
    pub owner_name: String,
    pub room_name: String,
    pub door: Door,
    /// Seconds since 1970, for date_created.
    pub now: i64,
    /// The valuables to import all the same, by [`ValuableItem::key`].
    pub include: BTreeSet<(char, i32)>,
    /// The category chosen (None, or one the hotel does not offer: the first of [`Target::categories`]).
    pub category: Option<i64>,
    /// Copy the bots of the capture.
    pub bots: bool,
    /// Import the wired of tiles where a box's settings were not read or not converted (it comes empty, and an empty
    /// box runs with Polaris' defaults: a freeze on entering acts on everyone). Off by default.
    pub empty_wired: bool,
    /// Import the furni known only by sprite id too (the capture has no class name for them: made without the other
    /// hotel's furnidata). Off by default: another hotel's sprite id is often another furni here.
    pub sprite_matches: bool,
}

/// What the import makes and leaves out.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportReport {
    /// The furni of the capture.
    pub captured_floor: usize,
    pub captured_wall: usize,
    /// The furni the import makes.
    pub floor_items: usize,
    pub wall_items: usize,
    /// Wall furni left out because their wall position does not fit the hotel's column.
    pub wall_not_fitting: usize,
    /// Floor furni left out because they stand outside the floor plan (Polaris has no tile for them).
    pub outside_plan: usize,
    /// Furni your catalogue does not sell that come as normal furni (the other hotel's furnidata says not rare).
    pub not_sold_imported: usize,
    /// Furni left out because they would break in your client ([`breaks`]): name, why, how many.
    pub broken: Vec<(String, String, usize)>,
    /// Whether the furni were checked against your gamedata (false: it was not read; [`ImportReport::gamedata_error`]).
    pub gamedata_checked: bool,
    pub gamedata_error: Option<String>,
    /// Furni matched by sprite id: sprite id, `s` or `i`, the items_base name it became, how many.
    pub sprite_matches: Vec<(i32, char, String, usize)>,
    /// Furni known only by sprite id left out (not chosen: [`ImportChoice::sprite_matches`]).
    pub sprite_left_out: usize,
    /// The bots of the capture and the ones the import makes.
    pub captured_bots: usize,
    pub bots: usize,
    /// Furni the hotel's items_base lacks: class name (or sprite id) and how many.
    pub missing: Vec<(String, usize)>,
    /// Furni matched by sprite id because their class name is not known.
    pub matched_by_sprite: usize,
    pub wired_converted: usize,
    /// Wired boxes imported without their settings, and why.
    pub wired_empty: Vec<String>,
    /// Wired stacks left out (a box of the tile without its settings): the tile and its boxes.
    pub wired_left_out: Vec<String>,
    /// How many wired boxes they hold.
    pub wired_boxes_left_out: usize,
    /// What was cleaned off (LTD serials, engravings, group links, ads).
    pub cleaned: Vec<String>,
    /// Model used, or "custom" for a floor plan of its own.
    pub model: String,
    pub custom_model: bool,
    pub notes: Vec<String>,
    /// The valuables of the capture (LTD and rares), left out unless included.
    pub valuables: Vec<ValuableItem>,
    /// The categories to choose from, and the one the room gets (None: the hotel's default).
    pub categories: Vec<RoomCategory>,
    pub category: Option<i64>,
}

/// The statements and their report.
#[derive(Debug, Clone)]
pub struct ImportPlan {
    pub statements: Vec<(String, Vec<PlanValue>)>,
    pub report: ImportReport,
    /// The statement that inserts each source furni (floor and wall), by source id.
    pub item_statements: Vec<usize>,
    /// The statement that inserts each bot.
    pub bot_statements: Vec<usize>,
}

/// What an import made, kept for Undo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportRecord {
    /// The server (the Manager's login) and database it went to.
    pub server: String,
    pub database: String,
    pub room_id: u64,
    pub room_name: String,
    pub owner_id: i64,
    pub owner_name: String,
    pub item_ids: Vec<u64>,
    /// The bots it made (none in a record of before bots were copied).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bot_ids: Vec<u64>,
    pub custom_model: bool,
    /// Where it came from: hotel and room id.
    pub source: String,
    pub imported_at: String,
}

fn q(identifier: &str) -> String {
    format!("`{}`", identifier.replace('`', "``"))
}

fn cut(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

/// The heightmap as Polaris stores it: rows separated by `\r`, all as wide as the widest (padded with `x`).
pub fn normalized_heightmap(heightmap: &str) -> String {
    let rows = rows(heightmap);
    let width = rows.iter().map(Vec::len).max().unwrap_or(0);
    rows.iter()
        .map(|r| {
            let mut row: String = r.iter().map(|c| if c.eq_ignore_ascii_case(&'x') { 'x' } else { c.to_ascii_lowercase() }).collect();
            row.extend(std::iter::repeat_n('x', width - r.len()));
            row
        })
        .collect::<Vec<_>>()
        .join("\r")
}

/// Whether the door is an open tile of the heightmap.
pub fn door_is_open(heightmap: &str, door: Door) -> bool {
    let rows = rows(heightmap);
    usize::try_from(door.y)
        .ok()
        .and_then(|y| rows.get(y))
        .and_then(|row| usize::try_from(door.x).ok().and_then(|x| row.get(x)))
        .is_some_and(|c| c.is_ascii_alphanumeric() && !c.eq_ignore_ascii_case(&'x'))
}

/// The extra_data a furni gets, and what was cleaned off (None: nothing).
fn clean_extra(item: &FloorItem, base: &BaseItem) -> (String, Option<String>) {
    let interaction = base.interaction_type.to_ascii_lowercase();
    let class = base.item_name.to_ascii_lowercase();
    if interaction == "trophy" {
        let had = !item.stuff.state().trim().is_empty();
        return (String::new(), had.then(|| format!("{}: engraving removed", base.item_name)));
    }
    if interaction == "badge_display" || interaction.contains("roomads") || interaction.starts_with("ads_") || class.starts_with("ads_") {
        return (String::new(), Some(format!("{}: its text points at the other hotel, removed", base.item_name)));
    }
    if interaction.contains("guild") || class.starts_with("gld_") {
        let state = item.stuff.state();
        return (state, Some(format!("{}: group link removed", base.item_name)));
    }
    let data = match &item.stuff {
        // Mannequin: gender:figure:name.
        StuffData::Map { entries } if entries.iter().any(|(k, _)| k == "FIGURE") => {
            let get = |key: &str| entries.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone()).unwrap_or_default();
            format!("{}:{}:{}", get("GENDER"), get("FIGURE"), get("OUTFIT_NAME"))
        }
        // Background toner: a:b:c:d.
        StuffData::Ints { values } => values.iter().map(i32::to_string).collect::<Vec<_>>().join(":"),
        other => other.state(),
    };
    (data, None)
}

/// Why `base` (the match of a furni of the capture) is a valuable, if it is: see [`Valuable`].
/// `sold`: whether the catalogue sells the name (as a normal offer, as an LTD), None when it was not read.
/// `vouched`: the other hotel's furnidata listed this furni (and so would have said if it were rare).
fn valuable(limited: Option<super::packets::Limited>, base: &BaseItem, capture: &RoomCapture, sold: Option<(bool, bool)>, vouched: bool) -> Option<Valuable> {
    if let Some(l) = limited {
        return Some(Valuable::Limited { serial: l.serial, size: l.size });
    }
    if redeemable(&base.item_name) {
        return Some(Valuable::Currency);
    }
    if !base.tradeable {
        return None;
    }
    if capture.rare_classes.contains(&base.item_name.to_ascii_lowercase()) {
        return Some(Valuable::Rare);
    }
    match sold? {
        (true, _) => None,
        (false, true) => Some(Valuable::SoldAsLimited),
        (false, false) if vouched => None,
        (false, false) => Some(Valuable::NotSold),
    }
}

/// Whether the capture's furnidata listed a furni: it was captured with the other hotel's furnidata, and the furni's
/// class name came from it (not from the packet, as Polaris sends for a furni without a sprite id).
fn vouched(capture: &RoomCapture, class_name: &Option<String>, type_id: i32) -> bool {
    capture.rares_checked && class_name.is_some() && type_id >= 0
}

/// A placeholder for an item id in wired JSON, replaced by `{#N}` after serializing.
fn id_marker(statement: usize) -> Value {
    Value::String(format!("@@ID:{statement}@@"))
}

fn with_ids(json: &Value) -> String {
    let text = json.to_string();
    let mut out = String::with_capacity(text.len());
    let mut rest = text.as_str();
    while let Some(start) = rest.find("\"@@ID:") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 6..];
        match after.find("@@\"") {
            Some(end) => {
                out.push_str(&format!("{{#{}}}", &after[..end]));
                rest = &after[end + 3..];
            }
            None => {
                out.push_str(&rest[start..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

/// The wired_data of a box (Polaris' Gson JSON of the box class), or why it comes empty.
fn wired_json(interaction: &str, s: &WiredSettings, capture: &RoomCapture, statement_of: &BTreeMap<i32, usize>) -> std::result::Result<Value, String> {
    let ip = |n: usize| s.int_params.get(n).copied().unwrap_or(0);
    let item_ids: Vec<Value> = s.stuff_ids.iter().filter_map(|id| statement_of.get(id).map(|st| id_marker(*st))).collect();
    let furni_source = s.furni_sources.first().copied().unwrap_or(if s.stuff_ids.is_empty() { 0 } else { 100 });
    let user_source = s.user_sources.first().copied().unwrap_or(0);
    let delay = s.delay.clamp(0, 120);
    let snapshot = || -> Vec<Value> {
        s.stuff_ids
            .iter()
            .filter_map(|id| {
                let statement = statement_of.get(id)?;
                let item = capture.floor_items.get(id)?;
                Some(json!({"item_id": id_marker(*statement), "state": item.stuff.state(), "rotation": item.dir, "x": item.x, "y": item.y, "z": item.z}))
            })
            .collect()
    };
    Ok(match interaction {
        "wf_trg_walks_on_furni" | "wf_trg_walks_off_furni" => json!({"furniSource": furni_source, "itemIds": item_ids}),
        "wf_trg_enter_room" => json!({"username": s.string_param}),
        "wf_trg_says_something" => {
            let mode = ip(1);
            json!({"hideMessage": ip(2) == 1, "ownerOnly": ip(0) == 1, "key": if mode == 2 { String::new() } else { s.string_param.clone() }, "matchMode": mode})
        }
        "wf_trg_periodically" => json!({"repeatTime": (ip(0) * 500).max(500)}),
        "wf_trg_at_given_time" => json!({"executeTime": ip(0) * 500}),
        "wf_act_toggle_state" => json!({"delay": delay, "itemIds": item_ids, "toggleType": ip(0), "furniSource": furni_source}),
        "wf_act_move_rotate" => json!({"direction": ip(0), "rotation": ip(1), "delay": delay, "itemIds": item_ids, "furniSource": furni_source}),
        "wf_act_show_message" => json!({
            "message": s.string_param, "delay": delay, "userSource": user_source,
            "visibilitySelection": if ip(0) == 1 { 1 } else { 0 }, "bubbleStyle": ip(1), "bubbleWidthOverride": ip(2)
        }),
        "wf_act_teleport_to" => json!({"delay": delay, "itemIds": item_ids, "fastTeleport": ip(0) == 1, "furniSource": furni_source, "userSource": user_source}),
        "wf_act_match_to_sshot" => json!({
            "state": ip(0) == 1, "direction": ip(1) == 1, "position": ip(2) == 1, "altitude": ip(3) == 1,
            "items": snapshot(), "delay": delay, "furniSource": furni_source
        }),
        "wf_cnd_match_snapshot" => json!({
            "state": ip(0) == 1, "direction": ip(1) == 1, "position": ip(2) == 1, "altitude": ip(3) == 1,
            "settings": snapshot(), "furniSource": furni_source, "quantifier": s.quantifier
        }),
        "wf_cnd_furnis_hv_avtrs" => json!({"itemIds": item_ids, "furniSource": furni_source, "all": ip(0) == 1}),
        "wf_cnd_trggrer_on_frn" => json!({"itemIds": item_ids, "furniSource": furni_source, "userSource": user_source, "quantifier": s.quantifier}),
        "wf_act_reset_timers" => json!({"delay": delay}),
        "wf_act_give_score" => {
            let score = ip(0).abs();
            if !(1..=1000).contains(&score) {
                return Err("its score is not one Polaris takes".into());
            }
            json!({"score": score, "operation": if ip(0) < 0 { 1 } else { 0 }, "delay": delay, "userSource": user_source, "timesPerGame": ip(1).max(0)})
        }
        "wf_act_call_stacks" => json!({"delay": delay, "itemIds": item_ids, "furniSource": furni_source}),
        _ => return Err("this kind of box is not converted yet".into()),
    })
}

/// The plan of an import.
pub fn plan(capture: &RoomCapture, target: &Target, choice: &ImportChoice) -> Result<ImportPlan> {
    if capture.heightmap.trim().is_empty() {
        bail!("The capture has no floor plan: enter the room again while capturing.");
    }
    if choice.owner_id <= 0 || choice.owner_name.trim().is_empty() {
        bail!("Choose the new room's owner: a user of the hotel.");
    }
    let heightmap = normalized_heightmap(&capture.heightmap);
    if !door_is_open(&heightmap, choice.door) {
        bail!("The door ({}, {}) is not an open tile of the floor plan.", choice.door.x, choice.door.y);
    }
    let db = q(&target.database);
    let has = |columns: &BTreeSet<String>, column: &str| columns.is_empty() || columns.contains(column);
    let length = |key: &str, default: usize| target.lengths.get(key).copied().unwrap_or(default);
    let mut report = ImportReport::default();
    let mut statements: Vec<(String, Vec<PlanValue>)> = Vec::new();

    // The model: the hotel's own when it has this one with the same floor plan and door, else a custom one.
    let standard = target
        .model
        .as_ref()
        .filter(|(map, door)| normalized_heightmap(map) == heightmap && *door == choice.door && capture.model_name.chars().count() <= length("rooms.model", 20));
    report.custom_model = standard.is_none();
    report.model = if report.custom_model { "custom".into() } else { capture.model_name.clone() };

    // The room.
    let info = capture.info.clone().unwrap_or_default();
    let mut columns: Vec<(&str, PlanValue)> = vec![
        ("owner_id", PlanValue::Int(choice.owner_id)),
        ("owner_name", PlanValue::Text(cut(&choice.owner_name, length("rooms.owner_name", 25)))),
        ("name", PlanValue::Text(cut(choice.room_name.trim(), length("rooms.name", 50)))),
        ("description", PlanValue::Text(cut(&info.description, length("rooms.description", 512)))),
        ("model", PlanValue::Text(if report.custom_model { "model_a".into() } else { capture.model_name.clone() })),
        ("state", PlanValue::Text("open".into())),
        ("password", PlanValue::Text(String::new())),
        ("tags", PlanValue::Text(cut(&info.tags.join(";"), length("rooms.tags", 500)))),
        ("override_model", PlanValue::Text(if report.custom_model { "1" } else { "0" }.into())),
    ];
    for (column, value) in [("paper_floor", &capture.floor), ("paper_wall", &capture.wallpaper), ("paper_landscape", &capture.landscape)] {
        if value.chars().count() <= length(&format!("rooms.{column}"), 5) {
            columns.push((column, PlanValue::Text(value.clone())));
        } else {
            report.notes.push(format!("{column} {value} does not fit the hotel's column: the default is used."));
        }
    }
    if let Some((hide_walls, wall, floor)) = capture.visualization {
        columns.push(("allow_hidewall", PlanValue::Text(if hide_walls { "1" } else { "0" }.into())));
        columns.push(("thickness_wall", PlanValue::Int(wall.clamp(-2, 1).into())));
        columns.push(("thickness_floor", PlanValue::Int(floor.clamp(-2, 1).into())));
    }
    columns.push(("wall_height", PlanValue::Int(capture.wall_height.clamp(-1, 15).into())));
    // The category chosen, or the first one; the most users within what it and Polaris allow.
    let category = choice.category.and_then(|id| target.categories.iter().find(|c| c.id == id)).or(target.categories.first());
    report.categories = target.categories.clone();
    report.category = category.map(|c| c.id);
    match category {
        Some(category) => columns.push(("category", PlanValue::Int(category.id))),
        None => report.notes.push(match &target.categories_error {
            Some(error) => format!("The room categories could not be read ({error}): the room gets the default one."),
            None => "The hotel has no room category a user may pick: the room gets the default one.".into(),
        }),
    }
    if info.max_users > 0 {
        let most = category.map(|c| c.max_users).filter(|m| *m > 0).map_or(MAX_USERS, |m| m.min(MAX_USERS));
        columns.push(("users_max", PlanValue::Int(i64::from(info.max_users).clamp(1, most))));
    }
    // The chat settings, within the ranges Polaris accepts when a room's settings are saved.
    if let Some(chat) = info.chat {
        columns.push(("chat_mode", PlanValue::Int(chat.mode.clamp(0, 2).into())));
        columns.push(("chat_weight", PlanValue::Int(chat.weight.clamp(0, 2).into())));
        columns.push(("chat_speed", PlanValue::Int(chat.speed.clamp(0, 2).into())));
        columns.push(("chat_hearing_distance", PlanValue::Int(chat.distance.clamp(1, 99).into())));
        columns.push(("chat_protection", PlanValue::Int(chat.protection.clamp(0, 2).into())));
    }
    columns.push(("date_created", PlanValue::Int(choice.now)));
    columns.retain(|(column, _)| has(&target.room_columns, column));
    statements.push((
        format!(
            "INSERT INTO {db}.`rooms` ({}) VALUES ({})",
            columns.iter().map(|(c, _)| q(c)).collect::<Vec<_>>().join(", "),
            vec!["?"; columns.len()].join(", ")
        ),
        columns.into_iter().map(|(_, v)| v).collect(),
    ));
    if report.custom_model {
        statements.push((
            format!("INSERT INTO {db}.`room_models_custom` (`id`, `name`, `door_x`, `door_y`, `door_dir`, `heightmap`) VALUES (?, ?, ?, ?, ?, ?)"),
            vec![
                PlanValue::InsertId(0),
                PlanValue::Template("custom_{#0}".into()),
                PlanValue::Int(choice.door.x.into()),
                PlanValue::Int(choice.door.y.into()),
                PlanValue::Int(choice.door.dir.into()),
                PlanValue::Text(heightmap.clone()),
            ],
        ));
        statements.push((format!("UPDATE {db}.`rooms` SET `model` = ? WHERE `id` = ?"), vec![PlanValue::Template("custom_{#0}".into()), PlanValue::InsertId(0)]));
    }

    // items_base by class name and type, and by sprite id.
    let mut by_name: BTreeMap<(String, String), &BaseItem> = BTreeMap::new();
    let mut by_sprite: BTreeMap<(i32, String), &BaseItem> = BTreeMap::new();
    for base in &target.items_base {
        let kind = base.item_type.to_ascii_lowercase();
        by_name.entry((base.item_name.to_ascii_lowercase(), kind.clone())).or_insert(base);
        by_sprite.entry((base.sprite_id, kind)).or_insert(base);
    }
    let mut missing: BTreeMap<String, usize> = BTreeMap::new();
    // Furni matched by sprite id: the ones the import makes, or (not chosen) the ones it leaves out.
    let mut by_sprite_found: BTreeMap<(i32, char), (String, usize)> = BTreeMap::new();
    let mut by_sprite_made = |class: &Option<String>, type_id: i32, kind: char, base: &BaseItem, report: &mut ImportReport| {
        if class.is_none() {
            report.matched_by_sprite += 1;
            by_sprite_found.entry((type_id, kind)).or_insert_with(|| (base.item_name.clone(), 0)).1 += 1;
        }
    };
    let mut find = |class: &Option<String>, type_id: i32, kind: &str| -> Option<&BaseItem> {
        match class {
            Some(class) => {
                let found = by_name.get(&(class.to_ascii_lowercase(), kind.to_string())).copied();
                if found.is_none() {
                    *missing.entry(class.clone()).or_default() += 1;
                }
                found
            }
            None => {
                let found = by_sprite.get(&(type_id, kind.to_string())).copied();
                if found.is_none() {
                    *missing.entry(format!("sprite {type_id}")).or_default() += 1;
                }
                found
            }
        }
    };

    let item_columns: Vec<&str> = ["user_id", "room_id", "item_id", "wall_pos", "x", "y", "z", "rot", "extra_data", "limited_data", "guild_id"]
        .into_iter()
        .filter(|c| has(&target.item_columns, c))
        .collect();
    let insert_item = format!(
        "INSERT INTO {db}.`items` ({}) VALUES ({})",
        item_columns.iter().map(|c| q(c)).collect::<Vec<_>>().join(", "),
        vec!["?"; item_columns.len()].join(", ")
    );
    let extra_max = length("items.extra_data", 2096);
    let wall_max = length("items.wall_pos", 20);
    let mut statement_of: BTreeMap<i32, usize> = BTreeMap::new();
    let mut base_of: BTreeMap<i32, &BaseItem> = BTreeMap::new();
    let mut item_statements = Vec::new();
    let push_item = |values: BTreeMap<&str, PlanValue>, statements: &mut Vec<(String, Vec<PlanValue>)>| -> usize {
        statements.push((insert_item.clone(), item_columns.iter().map(|c| values.get(c).cloned().unwrap_or(PlanValue::Int(0))).collect()));
        statements.len() - 1
    };

    // A valuable is listed, and left out unless the user included it.
    // Sold (normal, LTD) by items_base name and type: a name is sold when any row of it is.
    let mut sold_names: BTreeMap<(String, String), (bool, bool)> = BTreeMap::new();
    if let Some(catalogue) = &target.catalogue {
        for base in &target.items_base {
            let entry = sold_names.entry((base.item_name.to_ascii_lowercase(), base.item_type.to_ascii_lowercase())).or_default();
            entry.0 |= catalogue.sold.contains(&base.id);
            entry.1 |= catalogue.sold_limited.contains(&base.id);
        }
    }
    let keep = |key: (char, i32), limited, base: &BaseItem, vouched: bool, report: &mut ImportReport| -> bool {
        let sold = target
            .catalogue
            .as_ref()
            .map(|_| sold_names.get(&(base.item_name.to_ascii_lowercase(), base.item_type.to_ascii_lowercase())).copied().unwrap_or_default());
        let Some(why) = valuable(limited, base, capture, sold, vouched) else {
            if base.tradeable && sold == Some((false, false)) {
                report.not_sold_imported += 1;
            }
            return true;
        };
        let included = choice.include.contains(&key);
        report.valuables.push(ValuableItem { key, name: base.item_name.clone(), why, included });
        included
    };
    if target.catalogue.is_none() {
        report.notes.push("The hotel's catalogue was not read: only LTD, currency furni and the furnidata's rares are told apart as valuables.".into());
    }
    if !capture.rares_checked {
        report.notes.push(
            "The capture does not say which furni the other hotel calls rare (captured without its furnidata, or before this was recorded): those are told apart only by your catalogue.".into(),
        );
    }

    report.captured_floor = capture.floor_items.len();
    report.captured_wall = capture.wall_items.len();
    report.gamedata_checked = target.gamedata.is_some();
    if target.gamedata.as_ref().is_some_and(|g| g.values().all(|f| f.asset.is_none())) {
        report.notes.push("Your furniture folder could not be read: the furni are checked against your FurnitureData.json, not for their asset files.".into());
    }
    report.gamedata_error = target.gamedata_error.clone();
    let mut broken: BTreeMap<(String, String), usize> = BTreeMap::new();
    let mut would_break = |kind: char, class: &Option<String>, base: &BaseItem| -> bool {
        let Some(gamedata) = &target.gamedata else { return false };
        let size = class.as_ref().and_then(|c| capture.source_sizes.get(&format!("{kind}:{}", c.to_ascii_lowercase())).copied());
        match breaks(gamedata, kind, base, size) {
            Some(why) => {
                *broken.entry((base.item_name.clone(), why)).or_default() += 1;
                true
            }
            None => false,
        }
    };
    // The wired, a tile at a time: Polaris runs the boxes of a tile together, so a tile comes only when every box on it
    // has its settings read and converted. One empty box would run with the defaults (a freeze on entering, a
    // teleport to nowhere): the tile is left out, unless the user wants empty boxes all the same.
    let can_store_wired = has(&target.item_columns, "wired_data");
    let mut wired_tiles: BTreeMap<(i32, i32), Vec<(String, bool)>> = BTreeMap::new();
    for item in capture.floor_items.values() {
        let Some(class) = item.class_name.as_ref() else { continue };
        let Some(base) = by_name.get(&(class.to_ascii_lowercase(), "s".to_string())) else { continue };
        let interaction = base.interaction_type.to_ascii_lowercase();
        if !interaction.starts_with("wf_") {
            continue;
        }
        let ready = can_store_wired && capture.wired.get(&item.id).is_some_and(|s| wired_json(&interaction, s, capture, &BTreeMap::new()).is_ok());
        wired_tiles.entry((item.x, item.y)).or_default().push((base.item_name.clone(), ready));
    }
    let unsafe_tiles: BTreeSet<(i32, i32)> = wired_tiles.iter().filter(|(_, boxes)| boxes.iter().any(|(_, ready)| !ready)).map(|(tile, _)| *tile).collect();
    if !choice.empty_wired {
        for tile in &unsafe_tiles {
            let boxes = &wired_tiles[tile];
            let empty = boxes.iter().filter(|(_, ready)| !ready).count();
            let names: Vec<&str> = boxes.iter().map(|(n, _)| n.as_str()).collect();
            report.wired_left_out.push(format!("({}, {}): {} ({empty} without settings)", tile.0, tile.1, names.join(", ")));
            report.wired_boxes_left_out += boxes.len();
        }
    }
    let plan_rows = rows(&heightmap);
    let plan_width = plan_rows.iter().map(Vec::len).max().unwrap_or(0) as i32;
    let inside_plan = |x: i32, y: i32| x >= 0 && y >= 0 && (y as usize) < plan_rows.len() && x < plan_width;
    for item in capture.floor_items.values() {
        if !inside_plan(item.x, item.y) {
            report.outside_plan += 1;
            continue;
        }
        let Some(base) = find(&item.class_name, item.type_id, "s") else { continue };
        if item.class_name.is_none() && !choice.sprite_matches {
            report.sprite_left_out += 1;
            by_sprite_made(&item.class_name, item.type_id, 's', base, &mut report);
            continue;
        }
        if !choice.empty_wired && base.interaction_type.to_ascii_lowercase().starts_with("wf_") && (item.class_name.is_none() || unsafe_tiles.contains(&(item.x, item.y))) {
            continue;
        }
        if would_break('s', &item.class_name, base) {
            continue;
        }
        if !keep(('s', item.id), item.limited, base, vouched(capture, &item.class_name, item.type_id), &mut report) {
            continue;
        }
        let (extra, cleaned) = clean_extra(item, base);
        if let Some(cleaned) = cleaned {
            report.cleaned.push(cleaned);
        }
        if let Some(limited) = item.limited {
            report.cleaned.push(format!("{}: LTD {} of {} becomes a normal item", base.item_name, limited.serial, limited.size));
        }
        let values = BTreeMap::from([
            ("user_id", PlanValue::Int(choice.owner_id)),
            ("room_id", PlanValue::InsertId(0)),
            ("item_id", PlanValue::Int(base.id.into())),
            ("wall_pos", PlanValue::Text(String::new())),
            ("x", PlanValue::Int(item.x.into())),
            ("y", PlanValue::Int(item.y.into())),
            ("z", PlanValue::Double(item.z)),
            ("rot", PlanValue::Int(item.dir.into())),
            ("extra_data", PlanValue::Text(cut(&extra, extra_max))),
            ("limited_data", PlanValue::Text("0:0".into())),
            ("guild_id", PlanValue::Int(0)),
        ]);
        let statement = push_item(values, &mut statements);
        statement_of.insert(item.id, statement);
        base_of.insert(item.id, base);
        item_statements.push(statement);
        report.floor_items += 1;
        by_sprite_made(&item.class_name, item.type_id, 's', base, &mut report);
    }
    for item in capture.wall_items.values() {
        let Some(base) = find(&item.class_name, item.type_id, "i") else { continue };
        if item.class_name.is_none() && !choice.sprite_matches {
            report.sprite_left_out += 1;
            by_sprite_made(&item.class_name, item.type_id, 'i', base, &mut report);
            continue;
        }
        if would_break('i', &item.class_name, base) {
            continue;
        }
        if !keep(('i', item.id), None, base, vouched(capture, &item.class_name, item.type_id), &mut report) {
            continue;
        }
        if item.location.chars().count() > wall_max {
            report.notes.push(format!("{}: its wall position {} does not fit the hotel's column, left out.", base.item_name, item.location));
            report.wall_not_fitting += 1;
            continue;
        }
        let values = BTreeMap::from([
            ("user_id", PlanValue::Int(choice.owner_id)),
            ("room_id", PlanValue::InsertId(0)),
            ("item_id", PlanValue::Int(base.id.into())),
            ("wall_pos", PlanValue::Text(item.location.clone())),
            ("extra_data", PlanValue::Text(cut(&item.data, extra_max))),
            ("limited_data", PlanValue::Text("0:0".into())),
        ]);
        let statement = push_item(values, &mut statements);
        item_statements.push(statement);
        report.wall_items += 1;
        by_sprite_made(&item.class_name, item.type_id, 'i', base, &mut report);
    }
    report.missing = missing.into_iter().collect();
    report.broken = broken.into_iter().map(|((name, why), n)| (name, why, n)).collect();
    report.broken.sort_by(|a, b| b.2.cmp(&a.2).then(a.0.cmp(&b.0)));
    report.sprite_matches = by_sprite_found.into_iter().map(|((sprite, kind), (name, n))| (sprite, kind, name, n)).collect();
    report.sprite_matches.sort_by(|a, b| b.3.cmp(&a.3).then(a.0.cmp(&b.0)));

    // The wired, once every furni it points at has its statement.
    if has(&target.item_columns, "wired_data") {
        for (id, base) in &base_of {
            let interaction = base.interaction_type.to_ascii_lowercase();
            if !interaction.starts_with("wf_") {
                continue;
            }
            let Some(settings) = capture.wired.get(id) else {
                report.wired_empty.push(format!("{}: its settings were not read", base.item_name));
                continue;
            };
            match wired_json(&interaction, settings, capture, &statement_of) {
                Ok(json) => {
                    let lost = settings.stuff_ids.iter().filter(|s| !statement_of.contains_key(s)).count();
                    if lost > 0 {
                        report.notes.push(format!("{}: {lost} of its furni are not imported, so it points at fewer.", base.item_name));
                    }
                    statements.push((
                        format!("UPDATE {db}.`items` SET `wired_data` = ? WHERE `id` = ?"),
                        vec![PlanValue::Template(with_ids(&json)), PlanValue::InsertId(statement_of[id])],
                    ));
                    report.wired_converted += 1;
                }
                Err(why) => report.wired_empty.push(format!("{}: {why}", base.item_name)),
            }
        }
    }
    if report.outside_plan > 0 {
        report.notes.push(format!("{} floor furni stand outside the floor plan: left out (Polaris has no tile for them).", report.outside_plan));
    }
    if report.floor_items + report.wall_items > POLARIS_FURNI_PER_ROOM {
        report.notes.push(format!(
            "The room gets {} furni: more than Polaris lets a room have by default ({POLARIS_FURNI_PER_ROOM}, hotel.room.furni.max). It loads, but nothing more can be placed in it.",
            report.floor_items + report.wall_items
        ));
    }
    // The bots: new bots of the owner, where the floor plan has an open tile for them.
    report.captured_bots = capture.bots.len();
    let mut bot_statements = Vec::new();
    if !capture.bots.is_empty() {
        let required = ["user_id", "room_id", "name", "figure", "x", "y"];
        let lacking: Vec<&str> = required.into_iter().filter(|c| !target.bot_columns.contains(*c)).collect();
        if !choice.bots {
            report.notes.push(format!("The {} bots of the room are left out (you chose so).", capture.bots.len()));
        } else if target.bot_columns.is_empty() {
            report.notes.push(format!("The hotel has no bots table: the {} bots of the room are left out.", capture.bots.len()));
        } else if !lacking.is_empty() {
            report.notes.push(format!("The hotel's bots table has no {}: the bots are left out.", lacking.join(", ")));
        } else {
            let columns: Vec<&str> = ["user_id", "room_id", "name", "motto", "figure", "gender", "x", "y", "z", "rot"].into_iter().filter(|c| target.bot_columns.contains(*c)).collect();
            let insert = format!(
                "INSERT INTO {db}.`bots` ({}) VALUES ({})",
                columns.iter().map(|c| q(c)).collect::<Vec<_>>().join(", "),
                vec!["?"; columns.len()].join(", ")
            );
            for bot in capture.bots.values() {
                if !door_is_open(&heightmap, Door { x: bot.x, y: bot.y, dir: 0 }) {
                    report.notes.push(format!("Bot {} stands at ({}, {}), not an open tile of the floor plan: left out.", bot.name, bot.x, bot.y));
                    continue;
                }
                let values = BTreeMap::from([
                    ("user_id", PlanValue::Int(choice.owner_id)),
                    ("room_id", PlanValue::InsertId(0)),
                    ("name", PlanValue::Text(cut(bot.name.trim(), length("bots.name", 25)))),
                    ("motto", PlanValue::Text(cut(&bot.motto, length("bots.motto", 100)))),
                    ("figure", PlanValue::Text(cut(&bot.figure, length("bots.figure", 500)))),
                    ("gender", PlanValue::Text(if bot.gender == "F" { "F" } else { "M" }.into())),
                    ("x", PlanValue::Int(bot.x.into())),
                    ("y", PlanValue::Int(bot.y.into())),
                    ("z", PlanValue::Double(bot.z)),
                    ("rot", PlanValue::Int(bot.dir.into())),
                ]);
                statements.push((insert.clone(), columns.iter().map(|c| values[c].clone()).collect()));
                bot_statements.push(statements.len() - 1);
                report.bots += 1;
            }
            if report.bots > POLARIS_BOTS_PER_ROOM {
                report.notes.push(format!(
                    "The room gets {} bots: more than Polaris lets a room have by default ({POLARIS_BOTS_PER_ROOM}, hotel.max.bots.room). They all load, but no more bot can be placed in it.",
                    report.bots
                ));
            }
        }
    }
    if !capture.door_from_hotel {
        report.notes.push("The hotel did not send the door tile: it was guessed from the floor plan; check it.".into());
    }
    fit_charsets(&mut statements, target, &mut report);
    Ok(ImportPlan { statements, report, item_statements, bot_statements })
}

/// Whether a column of this character set can store `c`: latin1 (MariaDB's is cp1252) the first 256 code points and
/// cp1252's extra signs, utf8mb3 (`utf8`) none past U+FFFF (emoji), any other set everything.
fn storable(charset: &str, c: char) -> bool {
    match charset.to_ascii_lowercase().as_str() {
        "latin1" => (c as u32) < 0x100 || "€‚ƒ„…†‡ˆ‰Š‹ŒŽ‘’“”•–—˜™š›œžŸ".contains(c),
        "utf8" | "utf8mb3" => (c as u32) <= 0xFFFF,
        "ascii" => c.is_ascii(),
        _ => true,
    }
}

/// The plain letter or digit of a styled one (𝗪 bold, 𝘃 sans-serif, 𝟯 bold digit, Ｗ fullwidth: the letters names are
/// decorated with), which any column can store; None for any other character.
fn plain(c: char) -> Option<char> {
    let n = c as u32;
    let letter = |i: u32| char::from_u32(if i < 26 { 'A' as u32 + i } else { 'a' as u32 + i - 26 });
    match n {
        // Mathematical alphanumeric symbols: 13 styles of A-Z a-z, then 5 of 0-9.
        0x1D400..=0x1D6A3 => letter((n - 0x1D400) % 52),
        0x1D7CE..=0x1D7FF => char::from_u32('0' as u32 + (n - 0x1D7CE) % 10),
        // Fullwidth ASCII.
        0xFF01..=0xFF5E => char::from_u32(n - 0xFEE0),
        _ => None,
    }
}

/// The table and columns a planned statement writes, in the order of its values (INSERT INTO `t` (...) VALUES,
/// UPDATE `t` SET `c` = ? WHERE ...: the columns before WHERE only).
fn written_columns(sql: &str) -> Option<(String, Vec<String>)> {
    let names = |text: &str| -> Vec<String> { text.split('`').skip(1).step_by(2).map(str::to_string).collect() };
    if let Some(rest) = sql.strip_prefix("INSERT INTO ") {
        let (table, columns) = rest.split_once(" (")?;
        let columns = columns.split_once(") VALUES")?.0;
        return Some((names(table).last()?.clone(), names(columns)));
    }
    if let Some(rest) = sql.strip_prefix("UPDATE ") {
        let (table, set) = rest.split_once(" SET ")?;
        let set = set.split(" WHERE ").next()?;
        return Some((names(table).last()?.clone(), names(set)));
    }
    None
}

/// Puts the plain letter for a styled one ([`plain`]) and `?` for any other character a text column cannot store (an emoji in a utf8mb3 room name, a star in a latin1 bot
/// name): with strict SQL mode one such character would fail the whole import. The report says where.
fn fit_charsets(statements: &mut [(String, Vec<PlanValue>)], target: &Target, report: &mut ImportReport) {
    let mut changed: BTreeMap<String, usize> = BTreeMap::new();
    for (sql, values) in statements.iter_mut() {
        let Some((table, columns)) = written_columns(sql) else { continue };
        for (column, value) in columns.iter().zip(values.iter_mut()) {
            let key = format!("{table}.{column}");
            let Some(charset) = target.charsets.get(&key) else { continue };
            let text = match value {
                PlanValue::Text(t) | PlanValue::Template(t) => t,
                _ => continue,
            };
            if text.chars().all(|c| storable(charset, c)) {
                continue;
            }
            *text = text
                .chars()
                .map(|c| match c {
                    c if storable(charset, c) => c,
                    c => plain(c).filter(|p| storable(charset, *p)).unwrap_or('?'),
                })
                .collect();
            *changed.entry(key).or_default() += 1;
        }
    }
    if !changed.is_empty() {
        let list: Vec<String> = changed.iter().map(|(k, n)| format!("{k} ({n})")).collect();
        report.notes.push(format!("Characters your hotel's columns cannot store (emoji, symbols) became ?: {}.", list.join(", ")));
    }
}

/// An imported room as the hotel has it now, read before Undo: `rooms.owner_id`, `rooms.users` (who is inside, kept
/// by Polaris while it runs and set to 0 when it starts), `rooms.guild_id` (a group whose home it is), and whether its
/// owner is online (`users.online` = '1'; Polaris keeps a room loaded while its owner is online).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoomNow {
    pub owner_id: i64,
    pub users: i64,
    pub guild_id: i64,
    pub owner_online: bool,
}

/// A furni of an import as the hotel has it now: its owner (`items.user_id`) and room (`items.room_id`, 0 in an
/// inventory).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemNow {
    pub id: u64,
    pub user_id: i64,
    pub room_id: i64,
}

/// The queries that read the room of `record` (owner, users, group, owner online) and its furni (id, owner, room,
/// 500 ids a query) for [`undo_problems`].
pub fn undo_check_queries(record: &ImportRecord) -> ((String, Vec<PlanValue>), Vec<(String, Vec<PlanValue>)>) {
    let db = q(&record.database);
    let room = (
        format!(
            "SELECT r.`owner_id`, r.`users`, r.`guild_id`, COALESCE(u.`online` = '1', 0) FROM {db}.`rooms` r LEFT JOIN {db}.`users` u ON u.`id` = r.`owner_id` WHERE r.`id` = ? LIMIT 1"
        ),
        vec![PlanValue::Int(record.room_id as i64)],
    );
    let items = record
        .item_ids
        .chunks(500)
        .map(|chunk| {
            let marks = vec!["?"; chunk.len()].join(", ");
            (format!("SELECT `id`, `user_id`, `room_id` FROM {db}.`items` WHERE `id` IN ({marks})"), chunk.iter().map(|id| PlanValue::Int(*id as i64)).collect())
        })
        .collect();
    (room, items)
}

/// Why Undo must not run now, one line per kind with the furni concerned (empty: it may). Undo deletes only a room
/// nobody is in, whose owner is offline, no group's home, still of the owner it was imported for, with every furni
/// that came with it still in it and still that owner's: a furni picked up, moved, traded or given since belongs to
/// someone's game now. A furni no longer in the hotel (deleted or recycled) is nobody's: it does not stop Undo
/// ([`undo_already_gone`] lists it).
pub fn undo_problems(record: &ImportRecord, room: Option<&RoomNow>, items: &[ItemNow], bots: &[ItemNow]) -> Vec<String> {
    let Some(room) = room else {
        return vec![format!("Room {} is no longer in the hotel.", record.room_id)];
    };
    let mut problems = Vec::new();
    if room.owner_id != record.owner_id {
        problems.push(format!("Room {} belongs to user {} now, not to {}.", record.room_id, room.owner_id, record.owner_name));
    }
    if room.users > 0 {
        problems.push(format!(
            "{} users are in the room now (or the emulator stopped without clearing the count: start it once): try again when it is empty.",
            room.users
        ));
    }
    if room.owner_online {
        problems.push(format!(
            "{owner} is online, and Polaris keeps the room loaded while its owner is: ask {owner} to log out, then try again.",
            owner = record.owner_name
        ));
    }
    if room.guild_id > 0 {
        problems.push(format!("Group {} has the room as its home: remove the group first.", room.guild_id));
    }
    let (mut picked_up, mut moved, mut traded) = (Vec::new(), Vec::new(), Vec::new());
    for id in &record.item_ids {
        let Some(item) = items.iter().find(|i| i.id == *id) else { continue };
        if item.user_id != record.owner_id {
            traded.push(format!("{id} (user {})", item.user_id));
        } else if item.room_id == 0 {
            picked_up.push(id.to_string());
        } else if item.room_id != record.room_id as i64 {
            moved.push(format!("{id} (room {})", item.room_id));
        }
    }
    let listed = |ids: &[String]| {
        let mut text = ids.iter().take(30).cloned().collect::<Vec<_>>().join(", ");
        if ids.len() > 30 {
            text.push_str(&format!(" and {} more", ids.len() - 30));
        }
        text
    };
    // A bot of the import picked up, moved or given since is someone's now too.
    let mut bots_used = Vec::new();
    for id in &record.bot_ids {
        let Some(bot) = bots.iter().find(|b| b.id == *id) else { continue };
        if bot.user_id != record.owner_id {
            bots_used.push(format!("{id} (user {})", bot.user_id));
        } else if bot.room_id != record.room_id as i64 {
            bots_used.push(format!("{id} ({})", if bot.room_id == 0 { "inventory".to_string() } else { format!("room {}", bot.room_id) }));
        }
    }
    for (ids, what) in [
        (&picked_up, format!("Picked up since (in {}'s inventory)", record.owner_name)),
        (&moved, "Moved to another room".to_string()),
        (&traded, "Owned by another user now (traded or given)".to_string()),
        (&bots_used, "Bots of the import picked up, moved or given since".to_string()),
    ] {
        if !ids.is_empty() {
            problems.push(format!("{what}: {}", listed(ids)));
        }
    }
    problems
}

/// The queries that read the bots of `record` (id, owner, room; 500 ids a query) for [`undo_problems`].
pub fn undo_bot_queries(record: &ImportRecord) -> Vec<(String, Vec<PlanValue>)> {
    let db = q(&record.database);
    record
        .bot_ids
        .chunks(500)
        .map(|chunk| {
            let marks = vec!["?"; chunk.len()].join(", ");
            (format!("SELECT `id`, `user_id`, `room_id` FROM {db}.`bots` WHERE `id` IN ({marks})"), chunk.iter().map(|id| PlanValue::Int(*id as i64)).collect())
        })
        .collect()
}

/// The furni of the import no longer in the hotel (deleted or recycled since): Undo skips them.
pub fn undo_already_gone(record: &ImportRecord, items: &[ItemNow]) -> Vec<u64> {
    record.item_ids.iter().copied().filter(|id| !items.iter().any(|i| i.id == *id)).collect()
}

/// The statement of [`undo_statements`] that must change a row, else the whole transaction is rolled back: the room
/// delete, which holds only while the room is still the owner's and nobody is in it.
pub const UNDO_ROOM_STATEMENT: usize = 0;

/// The statements that undo an import, once [`undo_problems`] found nothing, in one transaction. First the room goes,
/// only while it is still the owner's and empty ([`UNDO_ROOM_STATEMENT`]); then the furni that came with it are
/// deleted (only while they are in the room and the owner's); furni, bots and pets placed in the room by others go
/// back to their owners' inventories; and the room's rights, votes and word filter go, as Polaris' RoomDeleter does.
/// The room goes first because users_pets, room_rights, room_votes and room_wordfilter are MyISAM tables a rollback
/// cannot undo. The custom floor plan goes only after the commit ([`undo_model_statement`]).
pub fn undo_statements(record: &ImportRecord) -> Vec<(String, Vec<PlanValue>)> {
    let db = q(&record.database);
    let room = PlanValue::Int(record.room_id as i64);
    let mut statements = vec![(format!("DELETE FROM {db}.`rooms` WHERE `id` = ? AND `owner_id` = ? AND `users` = 0"), vec![room.clone(), PlanValue::Int(record.owner_id)])];
    for chunk in record.item_ids.chunks(500) {
        let marks = vec!["?"; chunk.len()].join(", ");
        let mut values: Vec<PlanValue> = chunk.iter().map(|id| PlanValue::Int(*id as i64)).collect();
        values.extend([room.clone(), PlanValue::Int(record.owner_id)]);
        statements.push((format!("DELETE FROM {db}.`items` WHERE `id` IN ({marks}) AND `room_id` = ? AND `user_id` = ?"), values));
    }
    // The bots that came with it, while still in the room and the owner's; then the bots of others go back.
    for chunk in record.bot_ids.chunks(500) {
        let marks = vec!["?"; chunk.len()].join(", ");
        let mut values: Vec<PlanValue> = chunk.iter().map(|id| PlanValue::Int(*id as i64)).collect();
        values.extend([room.clone(), PlanValue::Int(record.owner_id)]);
        statements.push((format!("DELETE FROM {db}.`bots` WHERE `id` IN ({marks}) AND `room_id` = ? AND `user_id` = ?"), values));
    }
    for table in ["items", "bots", "users_pets"] {
        statements.push((format!("UPDATE {db}.`{table}` SET `room_id` = 0 WHERE `room_id` = ?"), vec![room.clone()]));
    }
    for table in ["room_rights", "room_votes", "room_wordfilter"] {
        statements.push((format!("DELETE FROM {db}.`{table}` WHERE `room_id` = ?"), vec![room.clone()]));
    }
    statements
}

/// The statement that drops the room's custom floor plan (None: it had none), run only once the transaction of
/// [`undo_statements`] is committed: room_models_custom is MyISAM, so dropped inside a transaction that then fails
/// it would leave the room without its floor plan.
pub fn undo_model_statement(record: &ImportRecord) -> Option<(String, Vec<PlanValue>)> {
    record.custom_model.then(|| (format!("DELETE FROM {}.`room_models_custom` WHERE `id` = ?", q(&record.database)), vec![PlanValue::Int(record.room_id as i64)]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::room::packets::{Bot, Limited, WallItem, WiredKind};

    fn floor(id: i32, class: &str, x: i32, stuff: StuffData) -> FloorItem {
        FloorItem { id, type_id: id + 1000, class_name: Some(class.into()), x, y: 1, z: 0.0, dir: 2, stuff, limited: None, owner_id: 5 }
    }

    fn base(id: u32, name: &str, kind: &str, interaction: &str) -> BaseItem {
        BaseItem { id, sprite_id: id as i32, item_name: name.into(), item_type: kind.into(), interaction_type: interaction.into(), tradeable: true }
    }

    fn capture() -> RoomCapture {
        let mut c = RoomCapture { room_id: 9, model_name: "model_x".into(), heightmap: "xxx\r000\rx00".into(), door_from_hotel: true, ..RoomCapture::default() };
        c.floor_items.insert(1, floor(1, "chair", 1, StuffData::Legacy { data: "1".into() }));
        let mut ltd = floor(2, "rare_dragon", 2, StuffData::Legacy { data: "0".into() });
        ltd.limited = Some(Limited { serial: 3, size: 50 });
        c.floor_items.insert(2, ltd);
        c.floor_items.insert(3, floor(3, "wf_act_toggle_state", 1, StuffData::Legacy { data: "0".into() }));
        c.floor_items.insert(4, floor(4, "trophy_gold", 2, StuffData::Legacy { data: "bob\t1-1-2020\tWell done".into() }));
        c.floor_items.insert(5, floor(5, "not_in_hotel", 2, StuffData::Empty));
        c.wall_items.insert(7, WallItem { id: 7, type_id: 4000, class_name: Some("poster".into()), location: ":w=1,2 l=3,4 r".into(), data: "5".into(), owner_id: 5 });
        c.wired.insert(
            3,
            WiredSettings { kind: Some(WiredKind::Action), box_id: 3, stuff_ids: vec![1, 5], int_params: vec![0], delay: 2, ..WiredSettings::default() },
        );
        c
    }

    fn target() -> Target {
        Target {
            database: "habbo".into(),
            items_base: vec![
                base(11, "chair", "s", "default"),
                base(12, "rare_dragon", "s", "default"),
                base(13, "wf_act_toggle_state", "s", "wf_act_toggle_state"),
                base(14, "trophy_gold", "s", "trophy"),
                base(15, "poster", "i", "default"),
            ],
            ..Target::default()
        }
    }

    fn choice() -> ImportChoice {
        ImportChoice {
            owner_id: 1,
            owner_name: "admin".into(),
            room_name: "Copy".into(),
            door: Door { x: 0, y: 1, dir: 2 },
            now: 1_700_000_000,
            include: BTreeSet::from([('s', 2)]),
            category: None,
            bots: true,
            sprite_matches: true,
            empty_wired: true,
        }
    }

    /// The value the room's INSERT gives a column.
    fn room_value(plan: &ImportPlan, column: &str) -> Option<PlanValue> {
        let (sql, values) = &plan.statements[0];
        let list = &sql[sql.find('(')? + 1..sql.find(')')?];
        list.split(", ").position(|c| c == format!("`{column}`")).map(|i| values[i].clone())
    }

    fn categories() -> Vec<RoomCategory> {
        vec![RoomCategory { id: 3, caption: "Chat".into(), max_users: 50 }, RoomCategory { id: 5, caption: "Games".into(), max_users: 0 }]
    }

    #[test]
    fn the_category_is_the_chosen_one_or_the_first() {
        let target = Target { categories: categories(), ..target() };
        let plan = plan_of(&capture(), &target, &choice());
        assert_eq!(room_value(&plan, "category"), Some(PlanValue::Int(3)));
        assert_eq!((plan.report.category, plan.report.categories.len()), (Some(3), 2));
        let plan = plan_of(&capture(), &target, &ImportChoice { category: Some(5), ..choice() });
        assert_eq!(room_value(&plan, "category"), Some(PlanValue::Int(5)));
        // One the hotel does not offer (a staff category, or gone): the first.
        let plan = plan_of(&capture(), &target, &ImportChoice { category: Some(99), ..choice() });
        assert_eq!(room_value(&plan, "category"), Some(PlanValue::Int(3)));
        // None at all: the column's default, and a note.
        let plan = plan_of(&capture(), &Target { categories: Vec::new(), ..target.clone() }, &choice());
        assert_eq!((room_value(&plan, "category"), plan.report.category), (None, None));
        assert!(plan.report.notes.iter().any(|n| n.contains("category")), "{:?}", plan.report.notes);
        assert!(room_categories_query("habbo", true).contains("FROM `habbo`.`navigator_flatcats` WHERE `min_rank` <= 1 AND `public` = '0' ORDER BY `order_num`"));
        assert!(room_categories_query("habbo", false).ends_with("WHERE `min_rank` <= 1 ORDER BY `id`"));
        // Not readable: the error is in the notes.
        let unread = Target { categories: Vec::new(), categories_error: Some("Unknown column 'min_rank'".into()), ..target };
        let plan = plan_of(&capture(), &unread, &choice());
        assert!(plan.report.notes.iter().any(|n| n.contains("could not be read (Unknown column 'min_rank')")), "{:?}", plan.report.notes);
    }

    #[test]
    fn the_most_users_and_the_chat_settings_come_within_the_hotels_limits_and_access_stays_open() {
        let mut c = capture();
        c.info = Some(RoomInfo {
            max_users: 75,
            door_mode: 2,
            trade_mode: 0,
            chat: Some(ChatSettings { mode: 1, weight: 9, speed: 2, distance: 0, protection: 1 }),
            ..RoomInfo::default()
        });
        let target = Target { categories: categories(), ..target() };
        // The chat category takes 50 at most.
        let plan = plan_of(&c, &target, &choice());
        assert_eq!(room_value(&plan, "users_max"), Some(PlanValue::Int(50)));
        for (column, value) in [("chat_mode", 1), ("chat_weight", 2), ("chat_speed", 2), ("chat_hearing_distance", 1), ("chat_protection", 1)] {
            assert_eq!(room_value(&plan, column), Some(PlanValue::Int(value)), "{column}");
        }
        assert_eq!(room_value(&plan, "state"), Some(PlanValue::Text("open".into())));
        assert_eq!(room_value(&plan, "password"), Some(PlanValue::Text(String::new())));
        assert_eq!(room_value(&plan, "trade_mode"), None);
        // Games has no limit of its own: Polaris' 200.
        c.info.as_mut().unwrap().max_users = 500;
        let plan = plan_of(&c, &target, &ImportChoice { category: Some(5), ..choice() });
        assert_eq!(room_value(&plan, "users_max"), Some(PlanValue::Int(200)));
        // Nothing captured: the hotel's defaults.
        let plan = plan_of(&capture(), &target, &choice());
        assert_eq!((room_value(&plan, "users_max"), room_value(&plan, "chat_mode")), (None, None));
    }

    #[test]
    fn a_room_with_furni_wired_and_a_custom_floor_plan() {
        let plan = plan(&capture(), &target(), &choice()).unwrap();
        let r = &plan.report;
        assert!(r.custom_model);
        assert_eq!((r.floor_items, r.wall_items, r.wired_converted), (4, 1, 1));
        assert_eq!(r.missing, vec![("not_in_hotel".to_string(), 1)]);
        assert!(r.cleaned.iter().any(|c| c.contains("LTD 3 of 50")) && r.cleaned.iter().any(|c| c.contains("engraving")));
        // room, custom model, its name, 5 items, 1 wired update.
        assert_eq!(plan.statements.len(), 3 + 5 + 1);
        assert!(plan.statements[0].0.starts_with("INSERT INTO `habbo`.`rooms`"));
        let (_, values) = &plan.statements[1];
        assert_eq!(values[1], PlanValue::Template("custom_{#0}".into()));
        assert_eq!(values[5], PlanValue::Text("xxx\r000\rx00".into()));
        // The trophy comes without its engraving, the LTD as a normal item.
        let trophy = plan.statements.iter().find(|(_, v)| v.contains(&PlanValue::Int(14))).unwrap();
        assert!(trophy.1.contains(&PlanValue::Text(String::new())));
        // The toggle box points at the chair's new id; the furni that is not in the hotel is dropped.
        let (sql, values) = plan.statements.last().unwrap();
        assert!(sql.starts_with("UPDATE `habbo`.`items` SET `wired_data`"));
        let chair_statement = plan.statements.iter().position(|(_, v)| v.contains(&PlanValue::Int(11))).unwrap();
        assert_eq!(values[0], PlanValue::Template(format!("{{\"delay\":2,\"itemIds\":[{{#{chair_statement}}}],\"toggleType\":0,\"furniSource\":100}}")));
        assert!(r.notes.iter().any(|n| n.contains("1 of its furni")));
    }

    #[test]
    fn the_hotels_own_model_is_used_when_it_is_the_same() {
        let mut target = target();
        target.model = Some(("xxx\r\n000\r\nx00".into(), Door { x: 0, y: 1, dir: 2 }));
        let mut c = capture();
        c.model_name = "model_a".into();
        let plan = plan(&c, &target, &choice()).unwrap();
        assert!(!plan.report.custom_model);
        assert_eq!(plan.report.model, "model_a");
        assert!(!plan.statements.iter().any(|(sql, _)| sql.contains("room_models_custom")));
    }

    #[test]
    fn the_plan_refuses_a_door_off_the_floor_and_a_missing_owner() {
        let mut bad = choice();
        bad.door = Door { x: 0, y: 0, dir: 2 };
        assert!(plan(&capture(), &target(), &bad).unwrap_err().to_string().contains("not an open tile"));
        bad = choice();
        bad.owner_id = 0;
        assert!(plan(&capture(), &target(), &bad).is_err());
    }

    #[test]
    fn heightmaps_are_padded_and_undo_removes_what_was_made() {
        assert_eq!(normalized_heightmap("xx\r\n0\r\n000"), "xxx\r0xx\r000");
        let mut record = record();
        record.custom_model = true;
        let statements = undo_statements(&record);
        let sql: Vec<&str> = statements.iter().map(|(sql, _)| sql.as_str()).collect();
        assert_eq!(
            sql,
            [
                "DELETE FROM `habbo`.`rooms` WHERE `id` = ? AND `owner_id` = ? AND `users` = 0",
                "DELETE FROM `habbo`.`items` WHERE `id` IN (?, ?, ?) AND `room_id` = ? AND `user_id` = ?",
                "UPDATE `habbo`.`items` SET `room_id` = 0 WHERE `room_id` = ?",
                "UPDATE `habbo`.`bots` SET `room_id` = 0 WHERE `room_id` = ?",
                "UPDATE `habbo`.`users_pets` SET `room_id` = 0 WHERE `room_id` = ?",
                "DELETE FROM `habbo`.`room_rights` WHERE `room_id` = ?",
                "DELETE FROM `habbo`.`room_votes` WHERE `room_id` = ?",
                "DELETE FROM `habbo`.`room_wordfilter` WHERE `room_id` = ?",
            ]
        );
        // The custom floor plan goes on its own, after the commit.
        let (model_sql, model_values) = undo_model_statement(&record).unwrap();
        assert_eq!(model_sql, "DELETE FROM `habbo`.`room_models_custom` WHERE `id` = ?");
        assert_eq!(model_values, [PlanValue::Int(50)]);
        record.custom_model = false;
        assert!(undo_model_statement(&record).is_none());
        // The guarded statement is the room's, and holds only for its owner; bots and pets go back from this room.
        assert_eq!(statements[UNDO_ROOM_STATEMENT].1, [PlanValue::Int(50), PlanValue::Int(1)]);
        assert!(statements[3..5].iter().all(|(_, values)| values == &[PlanValue::Int(50)]));
    }

    #[test]
    fn undo_reads_and_deletes_the_furni_500_at_a_time() {
        let mut record = record();
        record.item_ids = (1..=1001).collect();
        let (room_query, item_queries) = undo_check_queries(&record);
        assert!(room_query.0.contains("u.`online` = '1'") && room_query.0.contains("r.`guild_id`"), "{}", room_query.0);
        assert_eq!(room_query.1, [PlanValue::Int(50)]);
        assert_eq!(item_queries.iter().map(|(_, v)| v.len()).collect::<Vec<_>>(), [500, 500, 1]);
        assert_eq!(item_queries[2].1, [PlanValue::Int(1001)]);
        let deletes: Vec<usize> = undo_statements(&record).iter().filter(|(sql, _)| sql.starts_with("DELETE FROM `habbo`.`items`")).map(|(_, v)| v.len()).collect();
        assert_eq!(deletes, [502, 502, 3]);
    }

    fn free() -> RoomNow {
        RoomNow { owner_id: 1, users: 0, guild_id: 0, owner_online: false }
    }

    fn record() -> ImportRecord {
        ImportRecord {
            server: "s".into(),
            database: "habbo".into(),
            room_id: 50,
            room_name: "Copy".into(),
            owner_id: 1,
            owner_name: "admin".into(),
            item_ids: vec![1, 2, 3],
            bot_ids: Vec::new(),
            custom_model: false,
            source: "habbo.nl 9".into(),
            imported_at: String::new(),
        }
    }

    fn in_room(id: u64) -> ItemNow {
        ItemNow { id, user_id: 1, room_id: 50 }
    }

    #[test]
    fn undo_goes_ahead_when_the_room_is_as_it_was_imported() {
        assert!(undo_problems(&record(), Some(&free()), &[in_room(1), in_room(2), in_room(3)], &[]).is_empty());
        // Even then a furni deletes only while it is in the room and the owner's.
        let (sql, values) = &undo_statements(&record())[1];
        assert!(sql.ends_with("WHERE `id` IN (?, ?, ?) AND `room_id` = ? AND `user_id` = ?"), "{sql}");
        assert_eq!(values[3..], [PlanValue::Int(50), PlanValue::Int(1)]);
    }

    #[test]
    fn undo_refuses_a_room_that_is_gone_in_use_or_of_someone_else() {
        let items = [in_room(1), in_room(2), in_room(3)];
        let gone = undo_problems(&record(), None, &items, &[]);
        assert_eq!(gone.len(), 1);
        assert!(gone[0].contains("Room 50 is no longer in the hotel"), "{gone:?}");
        let busy = undo_problems(&record(), Some(&RoomNow { users: 2, ..free() }), &items, &[]);
        assert_eq!(busy.len(), 1);
        assert!(busy[0].contains("2 users are in the room") && busy[0].contains("start it once"), "{busy:?}");
        let sold = undo_problems(&record(), Some(&RoomNow { owner_id: 7, ..free() }), &items, &[]);
        assert_eq!(sold.len(), 1);
        assert!(sold[0].contains("belongs to user 7"), "{sold:?}");
        let online = undo_problems(&record(), Some(&RoomNow { owner_online: true, ..free() }), &items, &[]);
        assert_eq!(online.len(), 1);
        assert!(online[0].contains("ask admin to log out, then try again"), "{online:?}");
        let group = undo_problems(&record(), Some(&RoomNow { guild_id: 4, ..free() }), &items, &[]);
        assert_eq!(group.len(), 1);
        assert!(group[0].contains("Group 4 has the room as its home"), "{group:?}");
    }

    #[test]
    fn undo_lists_every_furni_that_moved_was_picked_up_or_traded() {
        let mut record = record();
        record.item_ids = vec![1, 2, 3, 4, 5, 6];
        let room = free();
        let items = [
            in_room(1),
            ItemNow { id: 2, user_id: 1, room_id: 0 },
            ItemNow { id: 3, user_id: 1, room_id: 88 },
            ItemNow { id: 4, user_id: 9, room_id: 0 },
            ItemNow { id: 5, user_id: 9, room_id: 50 },
        ];
        let problems = undo_problems(&record, Some(&room), &items, &[]);
        assert_eq!(problems.len(), 3, "{problems:?}");
        assert!(problems.iter().any(|p| p.contains("Picked up") && p.ends_with(": 2")), "{problems:?}");
        assert!(problems.iter().any(|p| p.contains("another room") && p.ends_with(": 3 (room 88)")), "{problems:?}");
        assert!(problems.iter().any(|p| p.contains("another user") && p.ends_with(": 4 (user 9), 5 (user 9)")), "{problems:?}");
    }

    #[test]
    fn furni_already_gone_do_not_block_undo_and_are_listed() {
        let mut record = record();
        record.item_ids = vec![1, 2, 3, 6, 7];
        let items = [in_room(1), in_room(2), in_room(3)];
        assert!(undo_problems(&record, Some(&free()), &items, &[]).is_empty());
        assert_eq!(undo_already_gone(&record, &items), vec![6, 7]);
        // Gone furni mixed with one picked up: only the picked-up one is a problem, the gone ones are still listed.
        let mixed = [in_room(1), ItemNow { id: 2, user_id: 1, room_id: 0 }, in_room(3)];
        let problems = undo_problems(&record, Some(&free()), &mixed, &[]);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains("Picked up") && problems[0].ends_with(": 2"), "{problems:?}");
        assert_eq!(undo_already_gone(&record, &mixed), vec![6, 7]);
    }

    #[test]
    fn an_ltd_is_left_out_unless_it_is_included() {
        let default = ImportChoice { include: BTreeSet::new(), ..choice() };
        let plan_out = plan(&capture(), &target(), &default).unwrap();
        let r = &plan_out.report;
        assert_eq!(r.valuables, vec![ValuableItem { key: ('s', 2), name: "rare_dragon".into(), why: Valuable::Limited { serial: 3, size: 50 }, included: false }]);
        assert_eq!(r.floor_items, 3);
        assert!(!plan_out.statements.iter().any(|(_, v)| v.contains(&PlanValue::Int(12))), "no rare_dragon row");
        assert!(!r.cleaned.iter().any(|c| c.contains("LTD")));
        // Chosen: it comes as the maintainer's normal item, limited_data 0:0, and the report says so.
        let plan_in = plan(&capture(), &target(), &choice()).unwrap();
        assert_eq!(plan_in.report.valuables.len(), 1);
        assert!(plan_in.report.valuables[0].included);
        assert_eq!(plan_in.report.floor_items, 4);
        let row = plan_in.statements.iter().find(|(_, v)| v.contains(&PlanValue::Int(12))).unwrap();
        assert!(row.1.contains(&PlanValue::Text("0:0".into())));
        assert!(plan_in.report.cleaned.iter().any(|c| c.contains("LTD 3 of 50")));
    }

    fn rares() -> (RoomCapture, Target) {
        let mut c = RoomCapture { room_id: 9, model_name: "model_x".into(), heightmap: "xxx\r000\rx00".into(), door_from_hotel: true, ..RoomCapture::default() };
        for (id, class) in [(1, "chair"), (2, "ltd_only"), (3, "event_prize"), (4, "untradeable_prize"), (5, "furnidata_rare")] {
            c.floor_items.insert(id, floor(id, class, 1, StuffData::Empty));
        }
        c.wall_items.insert(7, WallItem { id: 7, type_id: 4000, class_name: Some("poster".into()), location: ":w=1,2 l=3,4 r".into(), data: String::new(), owner_id: 5 });
        c.wall_items.insert(8, WallItem { id: 8, type_id: 4001, class_name: Some("wall_prize".into()), location: ":w=1,2 l=3,4 r".into(), data: String::new(), owner_id: 5 });
        c.rare_classes.insert("furnidata_rare".into());
        let mut untradeable = base(14, "untradeable_prize", "s", "default");
        untradeable.tradeable = false;
        let target = Target {
            database: "habbo".into(),
            items_base: vec![
                base(11, "chair", "s", "default"),
                base(12, "ltd_only", "s", "default"),
                base(13, "event_prize", "s", "default"),
                untradeable,
                base(15, "furnidata_rare", "s", "default"),
                base(16, "poster", "i", "default"),
                base(17, "wall_prize", "i", "default"),
            ],
            catalogue: Some(Catalogue { sold: BTreeSet::from([11, 15, 16]), sold_limited: BTreeSet::from([12]) }),
            ..Target::default()
        };
        (c, target)
    }

    #[test]
    fn rares_are_told_by_the_catalogue_the_furnidata_and_items_base() {
        let (c, target) = rares();
        let none = ImportChoice { include: BTreeSet::new(), ..choice() };
        let plan = plan(&c, &target, &none).unwrap();
        let found: Vec<((char, i32), &str, Valuable)> = plan.report.valuables.iter().map(|v| (v.key, v.name.as_str(), v.why)).collect();
        assert_eq!(
            found,
            vec![
                (('s', 2), "ltd_only", Valuable::SoldAsLimited),
                (('s', 3), "event_prize", Valuable::NotSold),
                (('s', 5), "furnidata_rare", Valuable::Rare),
                (('i', 8), "wall_prize", Valuable::NotSold),
            ]
        );
        assert!(plan.report.valuables.iter().all(|v| !v.included));
        // The chair and the poster the hotel sells, and the prize nobody can trade or sell, come.
        assert_eq!((plan.report.floor_items, plan.report.wall_items), (2, 1));
        for id in [11, 14, 16] {
            assert!(plan.statements.iter().any(|(_, v)| v.contains(&PlanValue::Int(id))), "{id} comes");
        }
        // Included one by one.
        let some = ImportChoice { include: BTreeSet::from([('s', 3), ('i', 8)]), ..choice() };
        let plan = plan_of(&c, &target, &some);
        assert_eq!((plan.report.floor_items, plan.report.wall_items), (3, 2));
        assert_eq!(plan.report.valuables.iter().filter(|v| v.included).map(|v| v.key).collect::<Vec<_>>(), [('s', 3), ('i', 8)]);
    }

    fn bot(id: i32, x: i32) -> Bot {
        Bot { id, name: format!("Bot {id}"), motto: "hi".into(), figure: "hd-180-1".into(), gender: "F".into(), x, y: 1, z: 0.0, dir: 2, owner_name: "x".into(), index: id }
    }

    fn bot_columns() -> BTreeSet<String> {
        ["id", "user_id", "room_id", "name", "motto", "figure", "gender", "x", "y", "z", "rot", "chat_lines"].iter().map(|c| c.to_string()).collect()
    }

    #[test]
    fn the_bots_become_the_owners_on_open_tiles_or_are_left_out_with_a_note() {
        let mut c = capture();
        c.bots.insert(30, bot(30, 1));
        // (0, 0) is not an open tile of x x x.
        c.bots.insert(31, Bot { y: 0, ..bot(31, 0) });
        let with_bots = Target { bot_columns: bot_columns(), ..target() };
        let plan = plan_of(&c, &with_bots, &choice());
        assert_eq!((plan.report.captured_bots, plan.report.bots, plan.bot_statements.len()), (2, 1, 1));
        let (sql, values) = &plan.statements[plan.bot_statements[0]];
        assert_eq!(sql, "INSERT INTO `habbo`.`bots` (`user_id`, `room_id`, `name`, `motto`, `figure`, `gender`, `x`, `y`, `z`, `rot`) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)");
        assert_eq!(values[0], PlanValue::Int(1));
        assert_eq!(values[1], PlanValue::InsertId(0));
        assert_eq!(values[2], PlanValue::Text("Bot 30".into()));
        assert_eq!(values[5], PlanValue::Text("F".into()));
        assert!(plan.report.notes.iter().any(|n| n.contains("Bot 31 stands at (0, 0)")), "{:?}", plan.report.notes);
        // Left out by choice, or with no bots table.
        let plan = plan_of(&c, &with_bots, &ImportChoice { bots: false, ..choice() });
        assert!(plan.bot_statements.is_empty() && plan.report.notes.iter().any(|n| n.contains("you chose so")));
        let plan = plan_of(&c, &target(), &choice());
        assert!(plan.bot_statements.is_empty() && plan.report.notes.iter().any(|n| n.contains("no bots table")));
    }

    #[test]
    fn undo_removes_the_bots_of_the_import_only_while_they_are_in_the_room_and_the_owners() {
        let with_bots = ImportRecord { bot_ids: vec![40, 41], ..record() };
        let items = [in_room(1), in_room(2), in_room(3)];
        assert!(undo_problems(&with_bots, Some(&free()), &items, &[in_room(40), in_room(41)]).is_empty());
        // A bot deleted since does not stop Undo.
        assert!(undo_problems(&with_bots, Some(&free()), &items, &[in_room(40)]).is_empty());
        let picked = undo_problems(&with_bots, Some(&free()), &items, &[in_room(40), ItemNow { id: 41, user_id: 1, room_id: 0 }]);
        assert!(picked.iter().any(|p| p.contains("41 (inventory)")), "{picked:?}");
        let given = undo_problems(&with_bots, Some(&free()), &items, &[ItemNow { id: 40, user_id: 9, room_id: 50 }]);
        assert!(given.iter().any(|p| p.contains("40 (user 9)")), "{given:?}");
        let statements = undo_statements(&with_bots);
        let delete = statements.iter().position(|(sql, _)| sql.starts_with("DELETE FROM `habbo`.`bots` WHERE `id` IN (?, ?) AND `room_id` = ? AND `user_id` = ?")).unwrap();
        let back = statements.iter().position(|(sql, _)| sql.starts_with("UPDATE `habbo`.`bots` SET `room_id` = 0")).unwrap();
        assert!(delete < back, "the import's bots go before the others' go back to their inventories");
        assert_eq!(undo_bot_queries(&with_bots).len(), 1);
        assert!(undo_bot_queries(&record()).is_empty());
        // A record of before bots were copied reads without them.
        let old: ImportRecord = serde_json::from_str(r#"{"server":"s","database":"habbo","room_id":1,"room_name":"r","owner_id":1,"owner_name":"a","item_ids":[],"custom_model":false,"source":"x","imported_at":""}"#).unwrap();
        assert!(old.bot_ids.is_empty());
    }

    #[test]
    fn the_report_counts_what_the_capture_had_and_lists_the_sprite_matches() {
        let mut c = capture();
        // Two furni without a class name: one matched by sprite id 4000 (the poster's), one not.
        c.wall_items.insert(8, WallItem { id: 8, type_id: 15, class_name: None, location: ":w=1,2 l=3,4 r".into(), data: String::new(), owner_id: 5 });
        c.wall_items.insert(9, WallItem { id: 9, type_id: 15, class_name: None, location: ":w=1,2 l=3,5 r".into(), data: String::new(), owner_id: 5 });
        c.floor_items.insert(10, FloorItem { class_name: None, type_id: 999, ..floor(10, "x", 1, StuffData::Empty) });
        let plan = plan_of(&c, &target(), &choice());
        let r = &plan.report;
        assert_eq!((r.captured_floor, r.captured_wall), (6, 3));
        assert_eq!(r.sprite_matches, vec![(15, 'i', "poster".to_string(), 2)]);
        assert!(r.missing.iter().any(|(name, n)| name == "sprite 999" && *n == 1), "{:?}", r.missing);
    }

    #[test]
    fn characters_a_column_cannot_store_become_question_marks_and_the_report_says_where() {
        let mut c = capture();
        c.info = Some(RoomInfo { description: "fun 😀 room".into(), ..RoomInfo::default() });
        c.bots.insert(30, Bot { name: "★Star€".into(), ..bot(30, 1) });
        let mut target = Target { bot_columns: bot_columns(), ..target() };
        target.charsets.insert("rooms.description".into(), "utf8mb3".into());
        target.charsets.insert("bots.name".into(), "latin1".into());
        target.charsets.insert("rooms.name".into(), "utf8mb4".into());
        let plan = plan_of(&c, &target, &ImportChoice { room_name: "Copy 😀".into(), ..choice() });
        assert_eq!(room_value(&plan, "description"), Some(PlanValue::Text("fun ? room".into())));
        assert_eq!(room_value(&plan, "name"), Some(PlanValue::Text("Copy 😀".into())));
        assert_eq!(plan.statements[plan.bot_statements[0]].1[2], PlanValue::Text("?Star€".into()));
        assert!(plan.report.notes.iter().any(|n| n.contains("rooms.description (1)") && n.contains("bots.name (1)")), "{:?}", plan.report.notes);
        assert_eq!(written_columns("UPDATE `h`.`items` SET `wired_data` = ? WHERE `id` = ?"), Some(("items".into(), vec!["wired_data".into()])));
        // A real room name: styled letters become plain ones, the emoji a ?.
        target.charsets.insert("rooms.name".into(), "utf8mb3".into());
        let plan = plan_of(&c, &target, &ImportChoice { room_name: "🐺 𝗪𝗲𝗲𝗿𝘄𝗼𝗹𝘃𝗲𝗻 𝘃𝗮𝗻 𝗪𝗮𝗸𝗸𝗲𝗿𝗱𝗮𝗺 𝗩𝟯".into(), ..choice() });
        assert_eq!(room_value(&plan, "name"), Some(PlanValue::Text("? Weerwolven van Wakkerdam V3".into())));
        assert_eq!(plain('Ｗ'), Some('W'));
        assert_eq!(plain('é'), None);
    }

    #[test]
    fn floor_furni_outside_the_floor_plan_are_left_out() {
        let mut c = capture();
        c.floor_items.insert(40, FloorItem { y: 9, ..floor(40, "chair", 1, StuffData::Empty) });
        c.floor_items.insert(41, floor(41, "chair", -1, StuffData::Empty));
        // On a closed tile (x) inside the plan: kept, as the other hotel had it.
        c.floor_items.insert(42, FloorItem { y: 0, ..floor(42, "chair", 0, StuffData::Empty) });
        let plan = plan_of(&c, &target(), &choice());
        assert_eq!(plan.report.outside_plan, 2);
        assert!(plan.report.notes.iter().any(|n| n.starts_with("2 floor furni stand outside the floor plan")), "{:?}", plan.report.notes);
        let made: Vec<(i64, i64)> = plan.item_statements.iter().map(|s| match (&plan.statements[*s].1[4], &plan.statements[*s].1[5]) { (PlanValue::Int(x), PlanValue::Int(y)) => (*x, *y), _ => (99, 99) }).collect();
        assert!(made.contains(&(0, 0)) && !made.contains(&(1, 9)) && !made.contains(&(-1, 1)), "{made:?}");
    }

    #[test]
    fn a_wired_tile_comes_only_when_every_box_on_it_has_its_settings() {
        let mut c = capture();
        // Box 3 (toggle, read) at (1, 1); box 30 (freeze, not read) on the same tile; box 31 (read) alone at (2, 1).
        c.floor_items.insert(30, floor(30, "wf_act_freeze", 1, StuffData::Empty));
        c.floor_items.insert(31, floor(31, "wf_act_toggle_state", 2, StuffData::Empty));
        c.wired.insert(31, WiredSettings { kind: Some(WiredKind::Action), box_id: 31, int_params: vec![0], ..WiredSettings::default() });
        let mut target = target();
        target.items_base.push(base(16, "wf_act_freeze", "s", "wf_act_freeze"));
        let safe = ImportChoice { empty_wired: false, ..choice() };
        let plan = plan_of(&c, &target, &safe);
        assert_eq!(plan.report.wired_left_out, vec!["(1, 1): wf_act_toggle_state, wf_act_freeze (1 without settings)".to_string()]);
        assert_eq!((plan.report.wired_boxes_left_out, plan.report.wired_converted), (2, 1));
        // Neither box of (1, 1) is made; the chair there still is.
        let made: Vec<i64> = plan.item_statements.iter().map(|s| match plan.statements[*s].1[2] { PlanValue::Int(id) => id, _ => 0 }).collect();
        assert!(made.iter().filter(|id| **id == 13).count() == 1 && !made.contains(&16) && made.contains(&11), "{made:?}");
        // Chosen: every box comes, the empty one listed.
        let plan = plan_of(&c, &target, &choice());
        assert!(plan.report.wired_left_out.is_empty() && plan.report.wired_empty.iter().any(|w| w.contains("wf_act_freeze")));
    }

    #[test]
    fn furni_known_only_by_sprite_id_are_left_out_unless_chosen() {
        let mut c = capture();
        // Without a class name: matched to the poster by sprite id 15.
        c.wall_items.insert(8, WallItem { id: 8, type_id: 15, class_name: None, location: ":w=1,2 l=3,4 r".into(), data: String::new(), owner_id: 5 });
        let plan = plan_of(&c, &target(), &ImportChoice { sprite_matches: false, ..choice() });
        assert_eq!((plan.report.wall_items, plan.report.sprite_left_out), (1, 1));
        assert_eq!(plan.report.sprite_matches, vec![(15, 'i', "poster".to_string(), 1)]);
        let plan = plan_of(&c, &target(), &choice());
        assert_eq!((plan.report.wall_items, plan.report.sprite_left_out), (2, 0));
    }

    #[test]
    fn furni_that_would_break_in_your_client_are_left_out_with_why() {
        let gamedata = parse_our_gamedata(
            "s\tchair\t11\t1\t1\t1\ns\trare_dragon\t99\t1\t1\t1\ns\ttrophy_gold\t14\t1\t1\t0\ni\tposter\t15\t1\t1\t1\nbad line\n",
        );
        assert_eq!(gamedata.get(&('s', "chair".into())), Some(&OurFurni { id: 11, size: Some((1, 1)), asset: Some(true) }));
        let mut c = capture();
        c.source_sizes.insert("s:chair".into(), (2, 1));
        let checked = Target { gamedata: Some(gamedata), ..target() };
        let plan = plan_of(&c, &checked, &choice());
        let why = |name: &str| plan.report.broken.iter().find(|b| b.0 == name).map(|b| b.1.clone()).unwrap_or_default();
        assert!(why("chair").contains("2×1 in the other hotel, 1×1 in yours"), "{:?}", plan.report.broken);
        assert!(why("rare_dragon").contains("sprite_id 12 but your FurnitureData.json id 99"), "{:?}", plan.report.broken);
        assert!(why("trophy_gold").contains("no trophy_gold.nitro"), "{:?}", plan.report.broken);
        assert!(why("wf_act_toggle_state").contains("not in your FurnitureData.json"), "{:?}", plan.report.broken);
        // Only the poster passes; nothing of the broken ones is made.
        assert_eq!((plan.report.floor_items, plan.report.wall_items, plan.report.gamedata_checked), (0, 1, true));
        // Without the gamedata nothing is checked, and the report says so.
        let plan = plan_of(&c, &Target { gamedata_error: Some("no python3".into()), ..target() }, &choice());
        assert!(!plan.report.gamedata_checked && plan.report.broken.is_empty() && plan.report.floor_items > 0);
    }

    #[test]
    fn a_furni_not_sold_here_comes_when_the_other_hotels_furnidata_vouches_it_is_no_rare() {
        let target = Target { catalogue: Some(Catalogue::default()), ..target() };
        let none = ImportChoice { include: BTreeSet::new(), ..choice() };
        // Without the furnidata: chair (not sold, tradeable) is a valuable.
        let plan = plan_of(&capture(), &target, &none);
        assert!(plan.report.valuables.iter().any(|v| v.name == "chair" && v.why == Valuable::NotSold));
        // With it: chair comes; the LTD dragon stays out; a furni without a class name (sprite match) stays out.
        let mut c = RoomCapture { rares_checked: true, ..capture() };
        c.floor_items.insert(20, FloorItem { class_name: None, type_id: 11, ..floor(20, "x", 1, StuffData::Empty) });
        let plan = plan_of(&c, &target, &none);
        let out: Vec<(&str, Valuable)> = plan.report.valuables.iter().map(|v| (v.name.as_str(), v.why)).collect();
        assert!(!plan.report.valuables.iter().any(|v| v.key == ('s', 1)), "{out:?}");
        assert!(out.iter().any(|(n, k)| *n == "rare_dragon" && matches!(k, Valuable::Limited { .. })), "{out:?}");
        assert!(plan.report.valuables.iter().any(|v| v.key == ('s', 20) && v.why == Valuable::NotSold), "{out:?}");
        assert!(plan.report.not_sold_imported >= 1);
        // A rare of the furnidata stays out.
        let rare = RoomCapture { rare_classes: BTreeSet::from(["chair".to_string()]), ..c };
        let plan = plan_of(&rare, &target, &none);
        assert!(plan.report.valuables.iter().any(|v| v.name == "chair" && v.why == Valuable::Rare));
    }

    fn plan_of(c: &RoomCapture, target: &Target, choice: &ImportChoice) -> ImportPlan {
        plan(c, target, choice).unwrap()
    }

    #[test]
    fn without_the_catalogue_only_ltd_and_the_furnidata_rares_are_told_and_a_note_says_so() {
        let (c, mut target) = rares();
        target.catalogue = None;
        let plan = plan_of(&c, &target, &ImportChoice { include: BTreeSet::new(), ..choice() });
        assert_eq!(plan.report.valuables.iter().map(|v| v.key).collect::<Vec<_>>(), [('s', 5)]);
        assert!(plan.report.notes.iter().any(|n| n.contains("catalogue")), "{:?}", plan.report.notes);
    }

    #[test]
    fn a_wired_box_drops_the_valuables_left_out() {
        let mut c = capture();
        c.wired.get_mut(&3).unwrap().stuff_ids = vec![1, 2];
        let plan = plan_of(&c, &target(), &ImportChoice { include: BTreeSet::new(), ..choice() });
        let chair_statement = plan.statements.iter().position(|(_, v)| v.contains(&PlanValue::Int(11))).unwrap();
        let (sql, values) = plan.statements.last().unwrap();
        assert!(sql.starts_with("UPDATE `habbo`.`items` SET `wired_data`"));
        assert_eq!(values[0], PlanValue::Template(format!("{{\"delay\":2,\"itemIds\":[{{#{chair_statement}}}],\"toggleType\":0,\"furniSource\":100}}")));
        assert!(plan.report.notes.iter().any(|n| n.starts_with("wf_act_toggle_state: 1 of its furni")), "{:?}", plan.report.notes);
        // Included, the box keeps it.
        let plan = plan_of(&c, &target(), &choice());
        assert!(!plan.report.notes.iter().any(|n| n.contains("of its furni")), "{:?}", plan.report.notes);
    }

    fn page(id: i64, parent_id: i64) -> CatalogPage {
        CatalogPage { id, parent_id, enabled: true, visible: true, min_rank: 1, builder: false }
    }

    #[test]
    fn the_catalogue_counts_only_pages_a_player_reaches() {
        let pages = [
            page(1, -1),
            page(2, 1),
            CatalogPage { visible: false, ..page(3, -1) },
            page(4, 3),
            CatalogPage { min_rank: 5, ..page(5, -1) },
            page(6, 5),
            CatalogPage { builder: true, ..page(7, -1) },
            page(8, 7),
            page(9, 99),
            CatalogPage { enabled: false, ..page(10, 1) },
            page(11, 12),
            page(12, 11),
        ];
        assert_eq!(reachable_pages(&pages), BTreeSet::from([1, 2]));
        let c = Catalogue::new(
            &pages,
            [
                (1, "11", 0),
                (2, "12;13:2", 0),
                (2, "14", 100),
                (1, "11", 50),
                (1, "@20", 0),
                (2, " 15 ; x", 0),
                (4, "30", 0),
                (6, "31", 0),
                (8, "32", 0),
                (9, "33", 0),
                (10, "34", 0),
                (11, "35", 0),
            ],
        );
        assert_eq!(c.sold, BTreeSet::from([11, 12, 13, 15]));
        assert_eq!(c.sold_limited, BTreeSet::from([11, 14]));
        assert_eq!(catalog_pages_query("habbo", true), "SELECT `id`, `parent_id`, `enabled`, `visible`, `min_rank`, `catalog_mode` FROM `habbo`.`catalog_pages`");
        assert!(catalog_pages_query("habbo", false).contains(", 'NORMAL' FROM"));
        assert!(missing_catalog_mode("ERROR 42S22 (1054): Unknown column 'catalog_mode' in 'field list'"));
        assert!(!missing_catalog_mode("ERROR 42S22 (1054): Unknown column 'min_rank' in 'field list'"));
        assert!(!missing_catalog_mode("ERROR 2013 (HY000): Lost connection to MySQL server during query"));
        assert!(!missing_catalog_mode("ERROR 1142 (42000): SELECT command denied to user for table 'catalog_pages'"));
        assert_eq!(catalog_offers_query("habbo"), "SELECT `page_id`, `item_ids`, `limited_stack` FROM `habbo`.`catalog_items`");
    }

    #[test]
    fn trade_marketplace_or_recycle_lets_a_furni_change_hands() {
        assert!(!can_change_hands(Some(false), Some(false), Some(false)));
        assert!(can_change_hands(Some(false), Some(false), Some(true)));
        assert!(can_change_hands(Some(false), Some(true), Some(false)));
        assert!(can_change_hands(Some(true), Some(false), Some(false)));
        assert!(can_change_hands(Some(false), None, Some(false)), "a missing column counts as yes");
    }

    #[test]
    fn currency_furni_are_valuables_even_when_sold_and_not_tradeable() {
        for name in ["CF_50_goldbar", "CFC_200_moneybag", "CF_diamond_10", "DF_5_100", "PF_100", "nft_emerald_emerhand", "nft_emerald_5"] {
            assert!(redeemable(name), "{name}");
        }
        for name in ["chair", "rare_CF_x", "nft_ruby_5"] {
            assert!(!redeemable(name), "{name}");
        }
        let (mut c, mut target) = rares();
        c.floor_items.insert(6, floor(6, "CF_50_goldbar", 1, StuffData::Empty));
        let mut gold = base(18, "CF_50_goldbar", "s", "default");
        gold.tradeable = false;
        target.items_base.push(gold);
        target.catalogue.as_mut().unwrap().sold.insert(18);
        let plan = plan_of(&c, &target, &ImportChoice { include: BTreeSet::new(), ..choice() });
        assert!(plan.report.valuables.iter().any(|v| v.key == ('s', 6) && v.why == Valuable::Currency), "{:?}", plan.report.valuables);
        assert!(!plan.statements.iter().any(|(_, v)| v.contains(&PlanValue::Int(18))));
    }

    #[test]
    fn a_name_is_sold_when_any_row_of_it_is_and_a_colour_variant_is_its_own_name() {
        let mut c = RoomCapture { room_id: 9, model_name: "model_x".into(), heightmap: "xxx\r000\rx00".into(), door_from_hotel: true, ..RoomCapture::default() };
        c.floor_items.insert(1, floor(1, "chair", 1, StuffData::Empty));
        c.floor_items.insert(2, floor(2, "chair*2", 1, StuffData::Empty));
        let target = Target {
            database: "habbo".into(),
            // The class name matches the first row (21), which no offer sells; row 11 of the same name is sold.
            items_base: vec![base(21, "chair", "s", "default"), base(11, "chair", "s", "default"), base(22, "chair*2", "s", "default")],
            catalogue: Some(Catalogue { sold: BTreeSet::from([11]), sold_limited: BTreeSet::new() }),
            ..Target::default()
        };
        let plan = plan_of(&c, &target, &ImportChoice { include: BTreeSet::new(), ..choice() });
        assert_eq!(plan.report.valuables.iter().map(|v| (v.key, v.why)).collect::<Vec<_>>(), [(('s', 2), Valuable::NotSold)]);
        assert!(plan.statements.iter().any(|(_, v)| v.contains(&PlanValue::Int(21))));
    }

    #[test]
    fn a_note_says_when_the_furnidata_rares_could_not_be_checked() {
        let (mut c, target) = rares();
        let none = ImportChoice { include: BTreeSet::new(), ..choice() };
        assert!(plan_of(&c, &target, &none).report.notes.iter().any(|n| n.contains("calls rare")));
        c.rares_checked = true;
        assert!(!plan_of(&c, &target, &none).report.notes.iter().any(|n| n.contains("calls rare")));
    }
}
