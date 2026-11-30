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
    // Ids inside texts (a variable token like `custom:@@IDS:3@@`).
    let mut done = String::with_capacity(out.len());
    let mut rest = out.as_str();
    while let Some(start) = rest.find("@@IDS:") {
        done.push_str(&rest[..start]);
        let after = &rest[start + 6..];
        match after.find("@@") {
            Some(end) if end > 0 && after[..end].bytes().all(|b| b.is_ascii_digit()) => {
                done.push_str(&format!("{{#{}}}", &after[..end]));
                rest = &after[end + 2..];
            }
            _ => {
                done.push_str("@@IDS:");
                rest = after;
            }
        }
    }
    done.push_str(rest);
    done
}

/// Wired kinds never copied, and why: a box that pays out or takes away, or points outside the room, would run in
/// the hotel with the other hotel's values.
fn never_copied(interaction: &str) -> Option<&'static str> {
    const PAYS: &[&str] = &[
        "wf_act_give_credits",
        "wf_act_give_diamonds",
        "wf_act_give_duckets",
        "wf_act_give_pixels",
        "wf_act_give_points",
        "wf_act_give_points_highscore",
        "wf_act_give_points_type",
        "wf_act_give_respect",
        "wf_act_give_badge",
        "wf_act_give_userbadge",
        "wf_act_remove_badge",
        "wf_act_give_achievement",
        "wf_act_progress_achievement",
        "wf_act_give_experience",
        "wf_act_give_hotelview_bonus_rare_points",
        "wf_act_give_hotelview_hof_points",
        "wf_act_give_reward",
        "wf_act_give_or_take_furni",
        "wf_act_give_currency",
        "wf_act_give_furni",
        "wf_act_progress_reward_track",
        "wf_act_reset_reward_track",
    ];
    const PAY_WORDS: &[&str] = &["credit", "diamond", "ducket", "pixel", "point", "badge", "achievement", "experience", "reward", "currency", "respect"];
    let i = interaction;
    if PAYS.contains(&i) || (i.starts_with("wf_act_") && PAY_WORDS.iter().any(|w| i.contains(w))) {
        return Some("not copied: it pays out or takes away (currency, points, badges, achievements, furni)");
    }
    Some(match i {
        "wf_act_forward_user_to_room" | "wf_act_tele_room" | "wf_act_teleport_to_room" => "not copied: it points at a room of the other hotel",
        "wf_act_set_room_ad" => "not copied: it promotes the room hotel-wide",
        "wf_act_reset_highscores" => "not copied: it wipes the room's highscores",
        "wf_act_pickup_furni" => "not copied: it picks furni up into inventories",
        "wf_act_say_command" => "not copied: it runs chat commands",
        "wf_act_spawn_furni" | "wf_act_place_furni" => "not copied: it stores items_base ids of the other hotel",
        "wf_act_init_transaction" | "wf_act_cancel_transaction" | "wf_xtra_custom_contract" => "not copied: it works with contracts and chests",
        "wf_var_reference" | "wf_xtra_text_output_global" => "not copied: it reads variables of other rooms",
        _ if i.contains("web_api") || i.contains("http") => "not copied: it talks to a web address",
        _ if i.starts_with("wf_storage_") || i.contains("chest") || i.starts_with("wf_contract_") => "not copied: it works with chests or contracts",
        _ if i.starts_with("wf_conf_") => "not copied: a room switch, not a box",
        _ => return None,
    })
}

/// Boxes whose picks may be wall furni (sent as negative ids): the ones Polaris lets pick wall furni.
fn takes_wall_picks(interaction: &str) -> bool {
    matches!(interaction, "wf_trg_click_furni" | "wf_trg_double_click_furni" | "wf_trg_state_changed" | "wf_trg_stuff_state")
}

/// The first `max` UTF-16 units of a text (Java's `substring(0, max)`).
fn cut16(text: &str, max: usize) -> String {
    let mut used = 0;
    let mut out = String::new();
    for c in text.chars() {
        used += c.len_utf16();
        if used > max {
            break;
        }
        out.push(c);
    }
    out
}

/// A decimal kept to hundredths as Java's `BigDecimal.stripTrailingZeros().toPlainString()` prints it.
fn hundredths_text(hundredths: i64) -> String {
    let (whole, part) = (hundredths / 100, hundredths % 100);
    match part {
        0 => whole.to_string(),
        p if p % 10 == 0 => format!("{whole}.{}", p / 10),
        p => format!("{whole}.{p:02}"),
    }
}

/// A radius typed as text, as Polaris stores it: parsed, at least 0, rounded half up to hundredths. `None` for text
/// that is not a plain decimal (Java would read some of it differently).
fn radius_text(text: &str) -> Option<String> {
    if text.is_empty() {
        return Some("0".into());
    }
    let (negative, digits) = match text.as_bytes()[0] {
        b'-' => (true, &text[1..]),
        b'+' => (false, &text[1..]),
        _ => (false, text),
    };
    let (whole, part) = digits.split_once('.').unwrap_or((digits, ""));
    if whole.is_empty() && part.is_empty() || !whole.bytes().chain(part.bytes()).all(|b| b.is_ascii_digit()) || whole.len() > 9 {
        return None;
    }
    if negative {
        return Some("0".into());
    }
    let whole: i64 = if whole.is_empty() { 0 } else { whole.parse().ok()? };
    let mut frac = part.bytes().map(|b| i64::from(b - b'0'));
    let (a, b, c) = (frac.next().unwrap_or(0), frac.next().unwrap_or(0), frac.next().unwrap_or(0));
    Some(hundredths_text(whole * 100 + a * 10 + b + i64::from(c >= 5)))
}

/// A badge code as Polaris keeps it: trimmed, tabs and line breaks as spaces, at most 64 characters.
fn badge_code(text: &str) -> String {
    cut16(&text.trim().replace(['\t', '\r', '\n'], " "), 64)
}

/// A shown message as Polaris keeps it (line breaks as `\n`, at most 8 lines and 400 characters), or `None` when
/// Polaris would cut its lines in a way this cannot tell.
fn shown_message(text: &str) -> Option<String> {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    if text.ends_with('\n') || text.split('\n').count() > 8 {
        return None;
    }
    Some(cut16(&text, 400))
}

/// A performed action and its sign or dance filter (`selectedAction, signFilterEnabled, signId, danceFilterEnabled,
/// danceId`), as Polaris reads them.
fn performed_action(action: i32, text: &str, fallback: i32) -> std::result::Result<(i32, bool, i32, bool, i32), String> {
    let action = if matches!(action, 0..=8 | 10 | 11) { action } else { fallback };
    let (mut sign, mut sign_id, mut dance, mut dance_id) = (false, 0, false, 1);
    if action == 10 {
        if text != text.trim() {
            return Err("its sign filter text is not one Polaris reads plainly".into());
        }
        if let Ok(id) = text.parse::<i32>() {
            if (0..=17).contains(&id) {
                (sign, sign_id) = (true, id);
            }
        }
    } else if action == 11 {
        if text.ends_with(' ') {
            return Err("its dance filter text is not one Polaris reads plainly".into());
        }
        if let Some(Ok(id)) = text.split(' ').last().map(str::parse::<i32>) {
            if (1..=4).contains(&id) {
                (dance, dance_id) = (true, id);
            }
        }
    }
    Ok((action, sign, sign_id, dance, dance_id))
}

/// Polaris' GameTeamColors, by type id.
const TEAM_COLORS: [&str; 15] = ["NONE", "RED", "GREEN", "BLUE", "YELLOW", "ONE", "TWO", "THREE", "FOUR", "FIVE", "SIX", "SEVEN", "EIGHT", "NINE", "TEN"];
/// Polaris' RoomUserRotation, by value.
const ROTATIONS: [&str; 8] = ["NORTH", "NORTH_EAST", "EAST", "SOUTH_EAST", "SOUTH", "SOUTH_WEST", "WEST", "NORTH_WEST"];
/// The effects a freeze box may give, by the index the box is saved with.
const FREEZE_EFFECTS: [i32; 5] = [218, 12, 11, 53, 163];
/// The pages an "open pages" box may open without the super-wired right.
const OPEN_PAGES: &[&str] = &[
    "achievements", "avatar-editor", "avatar-effects", "badge-creator", "badge-leaderboard", "camera", "catalog", "chat-history", "customize",
    "fortune-wheel", "friends", "friends-messenger", "games", "group-members", "groupforum", "groups", "habbo", "habbopages", "help", "inventory",
    "mentions", "navigator", "soundboard", "stories", "translation-settings", "trax-editor", "user-account-settings", "user-settings", "wired-tools",
];

/// The definition box a variable id points at (`user:12`, `furni:12`, `room:12`, `ctx:12`, `custom:12` or `12`), or
/// `None` for an id that is not a box of the room (a built-in variable, another form).
fn variable_box(id: &str) -> Option<i32> {
    let digits = match id.split_once(':') {
        Some((prefix, digits)) if matches!(prefix, "user" | "furni" | "room" | "ctx" | "custom") => digits,
        Some(_) => return None,
        None => id,
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse::<i32>().ok().filter(|n| *n > 0)
}

/// A variable name as Polaris saves it (line breaks and tabs out, whitespace runs as `_`, lower case, no `_` at the
/// ends), or `None` when Polaris would refuse it (1..40 of `[a-z0-9_]`).
fn variable_name(text: &str) -> Option<String> {
    let mut out = String::new();
    let mut space = false;
    for c in text.chars().filter(|c| !matches!(c, '\t' | '\r' | '\n')) {
        if c.is_ascii_whitespace() || c == '\u{0B}' {
            if !space {
                out.push('_');
            }
            space = true;
        } else {
            out.push(c.to_ascii_lowercase());
            space = false;
        }
    }
    let out = out.trim_matches('_');
    ((1..=40).contains(&out.len()) && out.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')).then(|| out.to_string())
}

/// A text placeholder name as Polaris saves it (line breaks out, lower case), or `None` when Polaris would refuse it
/// or unwrap it in a way this does not repeat (`$(x)`).
fn placeholder_name(text: &str) -> Option<String> {
    let name: String = text.chars().filter(|c| !matches!(c, '\r' | '\n')).collect::<String>().to_ascii_lowercase();
    let valid = (1..=40).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_') && name != "trigger_text";
    valid.then_some(name)
}

/// The tiles of the neighbourhood selectors' 21x21 floor, in the order of their bits: a spiral from the centre
/// (right 1, up 1, left 2, down 2, right 3, ...).
fn neighbourhood_spiral() -> Vec<(i32, i32)> {
    let mut out = vec![(0, 0)];
    let (mut x, mut y, mut length, mut turn) = (0, 0, 1, 0);
    let directions = [(1, 0), (0, -1), (-1, 0), (0, 1)];
    while out.len() < 441 {
        for _ in 0..2 {
            let (dx, dy) = directions[turn % 4];
            for _ in 0..length {
                (x, y) = (x + dx, y + dy);
                if out.len() < 441 {
                    out.push((x, y));
                }
            }
            turn += 1;
        }
        length += 1;
    }
    out
}

/// The tiles a neighbourhood selector's bit masks (from `params[first]` on) mark, as `[x, y]` offsets.
fn neighbourhood_tiles(params: &[i32], first: usize) -> Vec<Value> {
    neighbourhood_spiral()
        .into_iter()
        .enumerate()
        .filter(|(rank, _)| params.get(first + (rank >> 5)).is_some_and(|word| (*word as u32 >> (rank & 31)) & 1 == 1))
        .map(|(_, (x, y))| json!([x, y]))
        .collect()
}

/// A text connector's mappings as Polaris keeps them (`<number>=<text>` lines by number, then `_=<fallback>`), or
/// `None` when Polaris could read them otherwise (a number written another way, a number or fallback twice).
fn text_mappings(text: &str) -> Option<String> {
    let text = text.replace('\r', "");
    let mut mappings: BTreeMap<i64, &str> = BTreeMap::new();
    let mut fallback = None;
    for line in text.split('\n') {
        let Some((key, value)) = line.split_once('=') else { continue };
        if key == "_" {
            if fallback.replace(value).is_some() {
                return None;
            }
            continue;
        }
        let Ok(number) = key.parse::<i64>() else { continue };
        if number.to_string() != key || mappings.insert(number, value).is_some() {
            return None;
        }
    }
    let mut lines: Vec<String> = mappings.into_iter().map(|(number, value)| format!("{number}={value}")).collect();
    if let Some(fallback) = fallback {
        lines.push(format!("_={fallback}"));
    }
    Some(lines.join("\n"))
}

/// Polaris' own variable holder code for an official target (0 furni, 1 user, -10 room, -20 context).
fn holder_of(official: i32) -> i32 {
    match official {
        0 => 1,
        -20 => 2,
        -10 => 3,
        _ => 0,
    }
}

/// A 64-bit value sent as a high and a low word, as Polaris joins them.
fn joined(high: i32, low: i32) -> i64 {
    (i64::from(high) << 32) | i64::from(low as u32)
}

/// Official comparisons (0 <, 1 =, 2 >, 3 <=, 4 !=, 5 >=) as Polaris' variable boxes store them (0 >, 1 >=, 2 =, 3 <=,
/// 4 <, 5 !=).
fn variable_comparison(official: i32) -> i32 {
    [4, 2, 0, 3, 5, 1].get(usize::try_from(official).unwrap_or(99)).copied().unwrap_or(2)
}

/// The default array address Polaris writes for a variable that is not an array.
fn plain_address() -> Value {
    json!({"mode": 0, "value": 0, "variableType": 1, "variableItemId": 0, "variableToken": "", "variableSource": 0, "capturePath": "", "fieldId": 1})
}

/// The wired_data of a box (Polaris' Gson JSON of the box class, `""` for a box without settings), or why it comes
/// empty. `statement_of` gives the statement of each imported furni: floor furni by id, wall furni by minus their id
/// (as a box's picks send them).
fn wired_json(interaction: &str, s: &WiredSettings, capture: &RoomCapture, statement_of: &BTreeMap<i32, usize>) -> std::result::Result<Value, String> {
    if let Some(why) = never_copied(interaction) {
        return Err(why.into());
    }
    // `{#N}` in wired_data is where the plan puts a new item id: a captured text holding it would be changed.
    if s.string_param.contains("{#") || s.variable_ids.iter().any(|v| v.contains("{#")) {
        return Err("its text holds {#, which the import uses for item ids".into());
    }
    let p = &s.int_params;
    let ip = |n: usize| p.get(n).copied().unwrap_or(0);
    let has = |n: usize| p.len() > n;
    let need = |n: usize| -> std::result::Result<(), String> {
        if p.len() < n {
            Err(format!("it has {} of the {n} settings Polaris needs", p.len()))
        } else {
            Ok(())
        }
    };
    let walls = takes_wall_picks(interaction);
    let usable = |id: &i32| *id > 0 || (walls && *id < 0);
    let markers = |ids: &[i32]| -> Vec<Value> { ids.iter().filter(|id| usable(id)).filter_map(|id| statement_of.get(id).map(|st| id_marker(*st))).collect() };
    let picks = markers(&s.stuff_ids);
    let picks2 = markers(&s.stuff_ids2);
    let sent = s.stuff_ids.iter().any(usable);
    let fsrc = |i: usize, fallback: i32| s.furni_sources.get(i).copied().unwrap_or(fallback);
    let usrc = |i: usize, fallback: i32| s.user_sources.get(i).copied().unwrap_or(fallback);
    let user_norm = |v: i32| if matches!(v, 0 | 10 | 11 | 200 | 201) { v } else { 0 };
    let furni_norm = |v: i32| if matches!(v, 0 | 100 | 200 | 201) { v } else { 0 };
    let bot_norm = |v: i32| if matches!(v, 0 | 100 | 200 | 201) { v } else { 100 };
    let promote = |v: i32| if v == 0 && sent { 100 } else { v };
    let only = |yes: bool, list: &[Value]| if yes { list.to_vec() } else { Vec::new() };
    let quantifier = i32::from(s.quantifier == 1);
    let delay = s.delay.clamp(0, 120);
    let text = s.string_param.as_str();
    let none = || Value::String(String::new());
    // A variable the box names (`variableIds[i]`): its definition box, which must come along, as its new id and as a
    // `custom:<id>` token.
    let var_ref = |i: usize| -> std::result::Result<Option<(Value, String)>, String> {
        let Some(raw) = s.variable_ids.get(i).map(|v| v.trim()).filter(|v| !v.is_empty() && !matches!(*v, "0" | "n")) else { return Ok(None) };
        let id = variable_box(raw).ok_or_else(|| format!("its variable {raw} is not a variable box of this room"))?;
        let statement = statement_of.get(&id).ok_or("the variable box it names is not imported")?;
        Ok(Some((id_marker(*statement), format!("custom:@@IDS:{statement}@@"))))
    };
    // The triggers' rule: 100 or 200 kept, else 0; nothing sent: picked if there are picks; 0 with picks is picked.
    let trigger_source = || promote(match s.furni_sources.first() {
        Some(&v) if v == 100 || v == 200 => v,
        Some(_) => 0,
        None => i32::from(sent) * 100,
    });
    let state_of = |id: i32| -> Option<String> {
        if id > 0 {
            capture.floor_items.get(&id).map(|item| item.stuff.state())
        } else {
            capture.wall_items.get(&-id).map(|item| item.data.clone())
        }
    };
    // The picked floor furni as they stand (Polaris snapshots them when the box is saved).
    let snapshot = || -> Vec<Value> {
        s.stuff_ids
            .iter()
            .filter(|id| **id > 0)
            .filter_map(|id| {
                let statement = statement_of.get(id)?;
                let item = capture.floor_items.get(id)?;
                let state = item.stuff.state();
                let state = if state == "\t\t\t" { " ".to_string() } else { state };
                Some(json!({"item_id": id_marker(*statement), "state": state, "rotation": item.dir, "x": item.x, "y": item.y, "z": item.z}))
            })
            .collect()
    };
    let units = i64::from(ip(0));
    let whisper = |message: &str| -> std::result::Result<Value, String> {
        let message = shown_message(message).ok_or("its message has more lines than Polaris keeps")?;
        Ok(json!({
            "message": message, "delay": delay, "userSource": usrc(0, 0),
            "visibilitySelection": i32::from(ip(0) == 1), "bubbleStyle": if has(1) { ip(1) } else { 34 },
            "bubbleWidthOverride": if (0..=2).contains(&ip(2)) && has(2) { ip(2) } else { -1 }
        }))
    };
    let user_message = |max: usize| json!({"message": cut16(text, max), "delay": delay, "userSource": usrc(0, 0)});
    let bot_talk = |with_user: bool| -> std::result::Result<Value, String> {
        need(1)?;
        if !matches!(ip(0), 0 | 1) {
            return Err("its talk mode is not one Polaris takes".into());
        }
        if text.ends_with('\t') {
            return Err("its bot name and message are not split the way Polaris reads them".into());
        }
        let (name, message) = match text.split_once('\t') {
            None => ("", text),
            Some((name, message)) => (name, message),
        };
        let width = if has(1) && (0..=2).contains(&ip(1)) { ip(1) } else { -1 };
        let (name, message) = (cut16(name, 100), cut16(message, 400));
        Ok(if with_user {
            json!({"bot_name": name, "mode": ip(0), "message": message, "delay": delay, "userSource": usrc(1, 0), "botSource": bot_norm(usrc(0, 100)), "bubbleWidthOverride": width, "hideBotName": ip(2) == 1})
        } else {
            json!({"bot_name": name, "mode": ip(0), "message": message, "delay": delay, "botSource": bot_norm(usrc(0, 100)), "bubbleWidthOverride": width, "hideBotName": ip(2) == 1})
        })
    };
    let team_of = |v: i32| TEAM_COLORS.get(usize::try_from(v).unwrap_or(99)).copied().unwrap_or("RED");
    let comparison6 = |v: i32| if (0..=5).contains(&v) { v } else { 5 };
    Ok(match interaction {
        // Triggers.
        "wf_trg_walks_on_furni" | "wf_trg_walks_off_furni" | "wf_trg_click_furni" | "wf_trg_double_click_furni" => {
            let src = trigger_source();
            json!({"furniSource": src, "itemIds": only(src == 100, &picks)})
        }
        "wf_trg_bot_reached_stf" => {
            let src = trigger_source();
            json!({"botName": text, "furniSource": src, "botSource": if usrc(0, 100) == 200 { 200 } else { 100 }, "itemIds": only(src == 100, &picks)})
        }
        "wf_trg_bot_reached_avtr" => json!({"botName": text, "botSource": if usrc(0, 100) == 200 { 200 } else { 100 }}),
        "wf_trg_cnd_collision" | "wf_trg_collision" | "wf_trg_other_collides_user" | "wf_trg_user_collides_bot" | "wf_trg_user_collides_other" | "wf_trg_game_ends"
        | "wf_trg_game_starts" | "wf_trg_room_initialized" | "wf_trg_game_team_lose" | "wf_trg_game_team_win" | "wf_trg_transaction_complete"
        | "wf_trg_transaction_fail" | "wf_trg_idles" | "wf_trg_starts_dancing" | "wf_trg_stops_dancing" | "wf_trg_anti_afk" | "wf_trg_unidles" => none(),
        "wf_trg_dice_rolled" => json!({"requiredValue": ip(0).max(0)}),
        "wf_trg_stuff_state" | "wf_trg_state_changed" => {
            if ip(0) == 1 {
                return Err("it waits for saved furni states, which the capture does not have".into());
            }
            let src = match s.furni_sources.first() {
                Some(&v) if v == 100 || v == 200 => v,
                Some(_) => 0,
                None => i32::from(sent) * 100,
            };
            let snapshots: Vec<Value> = s
                .stuff_ids
                .iter()
                .filter(|id| usable(id))
                .filter_map(|id| Some(json!({"itemId": id_marker(*statement_of.get(id)?), "state": state_of(*id)?})))
                .collect();
            json!({"triggerMode": 0, "furniSource": src, "snapshots": snapshots})
        }
        "wf_trg_press_keybind" => json!({"keyCode": ip(0).max(0)}),
        "wf_trg_periodically" => {
            need(1)?;
            json!({"repeatTime": if units < 1 { 500 } else { (units * 500).clamp(500, 86_400_000) }})
        }
        "wf_trg_period_long" => {
            need(1)?;
            json!({"repeatTime": if units < 1 { 5000 } else { (units * 5000).clamp(5000, 86_400_000) }})
        }
        "wf_trg_period_short" => {
            need(1)?;
            json!({"repeatTime": if units < 1 { 50 } else { (units * 50).clamp(50, 500) }})
        }
        "wf_trg_at_given_time" => {
            need(1)?;
            json!({"executeTime": if units < 1 { 0 } else { (units * 500).clamp(0, 86_400_000) }})
        }
        "wf_trg_at_time_long" => {
            need(1)?;
            json!({"executeTime": if units < 1 { 5000 } else { (units * 5000).clamp(5000, 86_400_000) }})
        }
        "wf_trg_score_achieved" => {
            need(1)?;
            json!({"score": ip(0).clamp(0, 1_000_000), "teamType": if (1..=4).contains(&ip(1)) { ip(1) } else { 0 }})
        }
        "wf_trg_click_bot" | "wf_trg_click_user" => json!({"blockMenuOpen": ip(0) == 1, "doNotRotate": ip(1) == 1}),
        "wf_trg_enter_room" | "wf_trg_leave_room" | "wf_trg_user_exits_room" => json!({"username": text}),
        "wf_trg_user_gets_handitem" => json!({"handItemId": ip(0).max(0)}),
        "wf_trg_user_performs_action" => {
            let (action, sign, sign_id, dance, dance_id) = performed_action(ip(0), text, 0)?;
            json!({"actionIds": 2, "selectedAction": action, "signFilterEnabled": sign, "signId": sign_id, "danceFilterEnabled": dance, "danceId": dance_id})
        }
        "wf_trg_exact_keyword" | "wf_trg_habbo_says_command" | "wf_trg_says_command" | "wf_trg_says_something" | "wf_trg_username_as_trigger" => {
            let mode = if (0..=2).contains(&ip(1)) { ip(1) } else { 0 };
            json!({"hideMessage": ip(2) == 1, "ownerOnly": ip(0) == 1, "key": if mode == 2 { String::new() } else { cut16(text, 100) }, "matchMode": mode})
        }

        // Conditions.
        "wf_cnd_actor_dir" => json!({"directionMask": ip(0) & 0xFF, "userSource": user_norm(usrc(0, 0)), "quantifier": quantifier}),
        "wf_cnd_battlebanzai" | "wf_cnd_not_battlebanzai" | "wf_cnd_not_battlebz" | "wf_cnd_valid_moves" => none(),
        "wf_cnd_date_rng_active" => {
            let (start, end) = (ip(0).max(0), ip(1).max(0));
            let (start, end) = if end > 0 && start > end { (0, 0) } else { (start, end) };
            json!({"startDate": start, "endDate": end})
        }
        "wf_cnd_freeze" | "wf_cnd_not_freeze" | "wf_cnd_wearing_effect" | "wf_cnd_wears_effect" | "wf_cnd_not_wearing_fx" | "wf_cnd_not_wears_effect" => {
            need(1)?;
            json!({"effectId": ip(0).clamp(0, 10_000), "userSource": user_norm(usrc(0, 0)), "quantifier": quantifier})
        }
        "wf_cnd_has_handitem" | "wf_cnd_wears_handitem" | "wf_cnd_not_has_handitem" | "wf_cnd_not_wears_handitem" => {
            need(1)?;
            json!({"handItemId": ip(0).clamp(0, 10_000), "userSource": user_norm(usrc(0, 0)), "quantifier": quantifier})
        }
        "wf_cnd_has_furni_on" | "wf_cnd_not_furni_on" => {
            need(1)?;
            let src = promote(furni_norm(fsrc(0, 0)));
            json!({"all": ip(0) == 1, "itemIds": only(src == 100, &picks), "furniSource": src})
        }
        "wf_cnd_furnis_hv_avtrs" | "wf_cnd_furnis_hv_avtrs_custom" | "wf_cnd_tgr_furni_hv_avtrs" | "wf_cnd_x_habbos_on_furni" | "wf_cnd_not_hv_avtrs"
        | "wf_cnd_not_tgr_furni_hv_avtrs" => {
            let src = promote(furni_norm(fsrc(0, 0)));
            // The "not" boxes read the flag the other way round (official: 0 = every furni is free).
            let all = has(0) && ip(0) == i32::from(!interaction.starts_with("wf_cnd_not_"));
            json!({"itemIds": only(src == 100, &picks), "furniSource": src, "all": all})
        }
        "wf_cnd_furni_in_range" | "wf_cnd_furni_not_in_range" => {
            let radius = radius_text(text).ok_or("its radius is not a plain number")?;
            let src = promote(furni_norm(ip(1)));
            json!({"comparison": if (0..=2).contains(&ip(0)) { ip(0) } else { 1 }, "radius": radius, "furniSource": src, "quantifier": quantifier, "itemIds": only(src == 100, &picks)})
        }
        "wf_cnd_furni_opacity_is" | "wf_cnd_not_furni_opacity_is" => json!({
            "opacity": if has(0) { ip(0).clamp(0, 100) } else { 100 }, "comparison": if has(1) { comparison6(ip(1)) } else { 1 },
            "furniSource": fsrc(0, 100), "furniIds": picks
        }),
        "wf_cnd_stuff_is" | "wf_cnd_trgr_stuff_matches" | "wf_cnd_not_stuff_is" => {
            if s.furni_sources.len() < 2 {
                return Err("its settings are in the old layout, which this does not read".into());
            }
            let norm = |v: i32| if matches!(v, 0 | 100 | 101 | 200 | 201) { v } else { 0 };
            let (src, compare) = (norm(fsrc(0, 0)), norm(fsrc(1, 0)));
            json!({
                "primaryItemIds": only(src == 100 || compare == 100, &picks), "secondaryItemIds": only(src == 101 || compare == 101, &picks2),
                "furniSource": src, "compareFurniSource": compare, "quantifier": quantifier
            })
        }
        "wf_cnd_actor_in_group" | "wf_cnd_habbo_in_group" | "wf_cnd_not_habbo_in_group" | "wf_cnd_not_in_group" => {
            if text.trim().parse::<i32>().is_ok_and(|id| id > 0) {
                return Err("it points at a group of the other hotel".into());
            }
            json!({"userSource": user_norm(usrc(0, 0)), "groupType": 0, "selectedGroupId": 0, "quantifier": quantifier})
        }
        "wf_cnd_has_altitude" => {
            let src = promote(furni_norm(fsrc(0, 0)));
            json!({
                "comparison": if (0..=2).contains(&ip(1)) { ip(1) } else { 1 }, "altitude": hundredths_text(i64::from(ip(0).clamp(0, 4000))),
                "furniSource": src, "quantifier": quantifier, "itemIds": only(src == 100, &picks)
            })
        }
        "wf_cnd_has_tag" | "wf_cnd_not_has_tag" => json!({"tag": cut16(text.trim(), 38), "userSource": user_norm(usrc(0, 0)), "quantifier": quantifier}),
        "wf_cnd_time_less_than" | "wf_cnd_time_more_than" => {
            need(1)?;
            json!({"cycles": (i64::from(ip(0)) - 1).clamp(0, 172_800)})
        }
        "wf_cnd_match_date" => {
            need(8)?;
            if !text.trim().is_empty() {
                return Err("it has a time zone, which this cannot check".into());
            }
            let (day_from, day_to) = (ip(3).clamp(1, 31), ip(4).clamp(1, 31));
            let year_from = ip(6).clamp(0, 9999);
            let year_to = year_from.max(ip(7).clamp(0, 9999));
            let mode = |on: bool, from: i32, to: i32| if on { if from == to { 1 } else { 2 } } else { 0 };
            json!({
                "weekdayMask": (ip(2) << 1) & 254, "dayMode": mode(ip(0) == 1, day_from, day_to), "dayFrom": day_from, "dayTo": day_to,
                "monthMask": (ip(5) << 1) & 8190, "yearMode": mode(ip(1) == 1, year_from, year_to), "yearFrom": year_from, "yearTo": year_to, "maskVersion": 2
            })
        }
        "wf_cnd_match_time" => {
            need(9)?;
            if !text.trim().is_empty() {
                return Err("it has a time zone, which this cannot check".into());
            }
            let mode = |on: bool, from: i32, to: i32| if on { if from == to { 1 } else { 2 } } else { 0 };
            let (second_from, second_to) = (ip(3).clamp(0, 59), ip(4).clamp(0, 59));
            let (minute_from, minute_to) = (ip(5).clamp(0, 59), ip(6).clamp(0, 59));
            let (hour_from, hour_to) = (ip(7).clamp(0, 23), ip(8).clamp(0, 23));
            json!({
                "hourMode": mode(ip(2) == 1, hour_from, hour_to), "hourFrom": hour_from, "hourTo": hour_to,
                "minuteMode": mode(ip(1) == 1, minute_from, minute_to), "minuteFrom": minute_from, "minuteTo": minute_to,
                "secondMode": mode(ip(0) == 1, second_from, second_to), "secondFrom": second_from, "secondTo": second_to
            })
        }
        "wf_cnd_furni_state_pattern" | "wf_cnd_is_state" | "wf_cnd_match_snapshot" | "wf_cnd_match_snapshot_new" | "wf_cnd_trg_state_is" | "wf_cnd_not_match_snap"
        | "wf_cnd_not_match_snap_new" => {
            need(3)?;
            json!({
                "state": ip(0) == 1, "position": ip(2) == 1, "direction": ip(1) == 1, "altitude": ip(3) == 1,
                "settings": snapshot(), "furniSource": promote(furni_norm(fsrc(0, 0))), "quantifier": quantifier
            })
        }
        "wf_cnd_motto_contains" => json!({"text": cut16(text.trim(), 64), "userSource": user_norm(usrc(0, 0)), "quantifier": quantifier}),
        "wf_cnd_not_in_team" | "wf_cnd_actor_in_team" | "wf_cnd_atleast_one_user_in_team" => {
            need(1)?;
            json!({"teamColor": team_of(ip(0)), "userSource": user_norm(usrc(0, 0)), "quantifier": quantifier})
        }
        "wf_cnd_has_same_height" | "wf_cnd_not_has_same_height" | "wf_cnd_habbo_owns_furni" | "wf_cnd_habbo_not_owns_furni" => {
            let src = promote(furni_norm(ip(0)));
            json!({"furniSource": src, "quantifier": quantifier, "itemIds": only(src == 100, &picks)})
        }
        "wf_cnd_trggrer_on_frn" | "wf_cnd_not_trggrer_on" => {
            let src = promote(furni_norm(fsrc(0, 0)));
            json!({"itemIds": only(src == 100, &picks), "furniSource": src, "userSource": user_norm(usrc(0, 0)), "quantifier": quantifier})
        }
        "wf_cnd_user_on_furni_with_state" => {
            let src = promote(furni_norm(fsrc(0, 0)));
            json!({"itemIds": only(src == 100, &picks), "furniSource": src, "userSource": user_norm(usrc(0, 0)), "quantifier": quantifier, "requiredState": cut16(text.trim(), 256)})
        }
        "wf_cnd_user_count_in" | "wf_cnd_not_user_count" => {
            need(2)?;
            if interaction == "wf_cnd_not_user_count" && !((0..=1000).contains(&ip(0)) && (0..=1000).contains(&ip(1))) {
                return Err("its limits are past what this knows Polaris keeps".into());
            }
            let (lower, upper) = (ip(0).clamp(0, 1000), ip(1).clamp(0, 1000));
            json!({"lowerLimit": lower.min(upper), "upperLimit": lower.max(upper), "userSource": user_norm(usrc(0, 0))})
        }
        "wf_cnd_wearing_badge" | "wf_cnd_not_wearing_b" | "wf_cnd_habbo_owns_badge" | "wf_cnd_not_habbo_owns_badge" | "wf_cnd_habbo_has_rights"
        | "wf_cnd_not_habbo_has_rights" | "wf_cnd_habbo_is_female" | "wf_cnd_habbo_is_male" => {
            json!({"badge": badge_code(text), "userSource": user_norm(usrc(0, 0)), "quantifier": quantifier})
        }
        "wf_cnd_team_has_rank" => {
            let team = if has(0) { ip(0) } else { 1 };
            let placement = ip(1).saturating_add(1);
            json!({
                "teamType": if (0..=4).contains(&team) { team } else { 1 }, "placement": if (1..=4).contains(&placement) { placement } else { 1 },
                "userSource": user_norm(if has(2) { ip(2) } else { usrc(0, 0) }), "quantifier": quantifier
            })
        }
        "wf_cnd_team_has_score" => {
            let team = if has(0) { ip(0) } else { 1 };
            json!({
                "teamType": if (0..=4).contains(&team) { team } else { 1 }, "comparison": if has(2) && matches!(ip(2), 0 | 2) { ip(2) } else { 1 },
                "score": ip(1).clamp(0, 1_000_000), "userSource": user_norm(if has(3) { ip(3) } else { usrc(0, 0) }), "quantifier": quantifier
            })
        }
        "wf_cnd_trg_frn_adjacent_state" => json!({"state": cut16(text.trim(), 256), "furni": picks}),
        "wf_cnd_user_cooldown" => json!({"seconds": if has(0) { ip(0).clamp(1, 604_800) } else { 1 }}),
        "wf_cnd_daily_trg" => json!({"days": {}}),
        "wf_cnd_first_trg" => json!({"users": []}),
        "wf_cnd_habbo_has_credits" | "wf_cnd_habbo_has_duckets" | "wf_cnd_not_habbo_has_credits" | "wf_cnd_not_habbo_has_duckets" | "wf_cnd_not_habbo_has_diamonds"
        | "wf_cnd_habbo_has_at_least_x_items" => {
            need(4)?;
            let amount_key = if interaction == "wf_cnd_not_habbo_has_diamonds" { "amount" } else { "score" };
            let mut data = serde_json::Map::new();
            data.insert("teamType".into(), json!(if (1..=4).contains(&ip(0)) { ip(0) } else { 1 }));
            data.insert("operator".into(), json!(comparison6(ip(1))));
            data.insert(amount_key.into(), json!(ip(2).clamp(0, 1_000_000)));
            data.insert("userSource".into(), json!(user_norm(ip(3))));
            data.insert("quantifier".into(), json!(quantifier));
            Value::Object(data)
        }
        "wf_cnd_x_points_leaderboard" | "wf_cnd_not_x_points_leaderboard" => json!({
            "points": ip(0).max(0), "comparison": if has(1) { comparison6(ip(1)) } else { 5 }, "userSource": usrc(0, 0), "quantifier": quantifier, "boardIds": picks
        }),
        "wf_cnd_habbo_has_rank" | "wf_cnd_not_habbo_has_rank" => json!({
            "rank": if has(0) { ip(0).clamp(1, 1000) } else { 1 }, "comparison": if has(1) { comparison6(ip(1)) } else { 5 }, "userSource": usrc(0, 0), "quantifier": quantifier
        }),
        "wf_cnd_user_in_range" | "wf_cnd_user_not_in_range" => {
            let radius = radius_text(text).ok_or("its radius is not a plain number")?;
            json!({"comparison": if (0..=2).contains(&ip(0)) && has(0) { ip(0) } else { 1 }, "radius": radius, "userSource": user_norm(ip(1)), "quantifier": quantifier})
        }
        "wf_cnd_user_level" => {
            if !text.trim().is_empty() {
                return Err("it names a variable, which this does not copy".into());
            }
            json!({
                "level": if has(0) { ip(0).clamp(1, 10_000) } else { 1 }, "comparison": if (0..=2).contains(&ip(1)) && has(1) { ip(1) } else { 1 },
                "userSource": usrc(0, 0), "quantifier": quantifier, "variableToken": "", "variableItemId": 0, "format": 2
            })
        }
        "wf_cnd_user_performs_action" | "wf_cnd_not_user_performs_action" | "wf_cnd_bot_is_dancing" | "wf_cnd_habbo_is_dancing" | "wf_cnd_not_bot_is_dancing"
        | "wf_cnd_not_habbo_is_dancing" => {
            if interaction.contains("dancing") {
                need(1)?;
            }
            let (action, sign, sign_id, dance, dance_id) = performed_action(ip(0), text, 0)?;
            json!({
                "actionIds": 2, "selectedAction": action, "signFilterEnabled": sign, "signId": sign_id, "danceFilterEnabled": dance, "danceId": dance_id,
                "userSource": user_norm(usrc(0, 0)), "quantifier": quantifier
            })
        }

        // Effects.
        "wf_act_toggle_state" | "wf_act_toggle_state_down" | "wf_act_toggle_state_trg" | "wf_act_cnd_toggle_state" | "wf_act_close_dice" | "wf_act_close_gates"
        | "wf_act_color_furni" | "wf_act_double_click" => {
            json!({"delay": delay, "itemIds": picks, "toggleType": i32::from(ip(0) == 1), "furniSource": promote(fsrc(0, 0))})
        }
        "wf_act_toggle_to_rnd" | "wf_act_call_stacks" | "wf_act_call_stacks_custom" | "wf_act_execute_for_users" | "wf_act_execute_stack_custom"
        | "wf_act_neg_call_stack" | "wf_act_neg_call_stacks" | "wf_act_dont_chase" | "wf_act_dont_chase_top" | "wf_act_flee" | "wf_act_chase" => {
            let src = promote(fsrc(0, 0));
            json!({"delay": delay, "itemIds": only(src == 100, &picks), "furniSource": src})
        }
        "wf_act_move_rotate" | "wf_act_cnd_move_rotate" | "wf_act_move_furni_from_stack" | "wf_act_move_rotate_collide" | "wf_act_move_rotate_diagonal"
        | "wf_act_move_rotate_no_under" => {
            need(2)?;
            json!({"direction": ip(0), "rotation": ip(1), "delay": delay, "itemIds": picks, "furniSource": promote(fsrc(0, 0))})
        }
        "wf_act_move_furni_to" | "wf_act_cnd_move_furni" => {
            need(2)?;
            let src = promote(fsrc(0, 0));
            json!({"direction": ip(0), "spacing": ip(1).clamp(0, 5), "delay": delay, "itemIds": only(src == 100, &picks), "furniSource": src})
        }
        "wf_act_move_group_step" => {
            need(1)?;
            let src = promote(fsrc(0, 0));
            json!({"direction": ip(0).rem_euclid(8), "delay": delay, "itemIds": only(src == 100, &picks), "furniSource": src})
        }
        "wf_act_move_to_dir" | "wf_act_allign_furni_stack" => {
            need(2)?;
            if !(0..=7).contains(&ip(0)) || !(0..=6).contains(&ip(1)) {
                return Err("its direction is not one Polaris takes".into());
            }
            let src = promote(fsrc(0, 0));
            let start = ROTATIONS[ip(0) as usize];
            let items: Vec<Value> = if src == 100 {
                s.stuff_ids
                    .iter()
                    .filter_map(|id| Some(json!({"item_id": id_marker(*statement_of.get(id)?), "rotation": capture.floor_items.get(id)?.dir, "direction": start})))
                    .collect()
            } else {
                Vec::new()
            };
            json!({"start_direction": start, "blocked_action": ip(1), "items": items, "delay": delay, "furniSource": src, "blockOnUserCollision": ip(2) == 1})
        }
        "wf_act_rel_mov" => {
            need(2)?;
            json!({
                "delay": delay, "itemIds": picks, "horizontalDirection": i32::from(ip(0) >= 0), "horizontalDistance": ip(0).saturating_abs().min(20),
                "verticalDirection": i32::from(ip(1) >= 0), "verticalDistance": ip(1).saturating_abs().min(20), "furniSource": fsrc(0, 0)
            })
        }
        "wf_act_set_altitude" | "wf_act_raise_furni" | "wf_act_lower_furni" => {
            need(2)?;
            json!({
                "delay": delay, "itemIds": picks, "operator": if (0..=2).contains(&ip(1)) { ip(1) } else { 2 },
                "altitude": hundredths_text(i64::from(ip(0).clamp(0, 8000))), "furniSource": fsrc(0, 0)
            })
        }
        "wf_act_override_height" => {
            let src = promote(furni_norm(fsrc(0, 0)));
            json!({"height": ip(0).clamp(0, 8000), "mode": i32::from(ip(1) == 1), "furniSource": src, "delay": delay, "itemIds": only(src == 100, &picks)})
        }
        "wf_act_teleport_to" | "wf_act_teleport_all" | "wf_act_teleport_blue" | "wf_act_teleport_green" | "wf_act_teleport_red" | "wf_act_teleport_yellow"
        | "wf_act_walk_to_furni" => {
            let src = promote(fsrc(0, 0));
            json!({"delay": delay, "itemIds": only(src == 100, &picks), "fastTeleport": ip(0) == 1, "furniSource": src, "userSource": usrc(0, 0)})
        }
        "wf_act_user_to_furni" => {
            let src = promote(fsrc(0, 0));
            let walk = if has(0) { ip(0) } else { 0 };
            json!({"delay": delay, "itemIds": only(src == 100, &picks), "furniSource": src, "userSource": usrc(0, 0), "walkMode": if (0..=2).contains(&walk) { walk } else { 1 }})
        }
        "wf_act_furni_to_user" | "wf_act_tp_furni_to_habbo" => {
            let src = promote(fsrc(0, 0));
            json!({"delay": delay, "itemIds": only(src == 100, &picks), "furniSource": src, "userSource": usrc(0, 0)})
        }
        "wf_act_furni_to_furni" | "wf_act_move_furni_to_furni" => {
            if s.stuff_ids2.is_empty() && !text.trim().is_empty() {
                return Err("its target furni are in the old layout, which this does not read".into());
            }
            let move_source = promote(fsrc(0, 0));
            let target_source = match fsrc(1, 0) {
                100 => 101,
                v => v,
            };
            json!({
                "delay": delay, "itemIds": only(move_source == 100, &picks), "targetItemIds": only(target_source == 101, &picks2),
                "moveSource": move_source, "targetSource": target_source
            })
        }
        "wf_act_match_to_sshot" | "wf_act_match_to_sshot_height" | "wf_act_match_to_sshot_height_instant" | "wf_act_match_to_sshot_new" | "wf_act_open_gates"
        | "wf_act_plus_match_furni_state" | "wf_act_set_state" | "wf_act_set_trg_state" => {
            need(4)?;
            json!({
                "state": ip(0) == 1, "direction": ip(1) == 1, "position": ip(2) == 1, "altitude": ip(3) == 1,
                "items": snapshot(), "delay": delay, "furniSource": promote(fsrc(0, 0))
            })
        }
        "wf_act_roll_dice" => json!({"delay": delay, "furniSource": if has(0) { ip(0) } else { 100 }, "furniIds": picks}),
        "wf_act_remove_furni" => {
            let src = match fsrc(0, 0) {
                v @ (100 | 200 | 201) => v,
                _ => 0,
            };
            json!({"items": only(src == 100, &picks), "furniSource": src, "delay": delay})
        }
        "wf_act_set_highlight" => {
            need(6)?;
            let src = promote(furni_norm(fsrc(0, 100)));
            json!({
                "audience": i32::from(ip(0) == 1), "highlightType": ip(1).clamp(0, 5), "strength": ip(2).clamp(0, 100), "color": ip(3).clamp(0, 0xFF_FFFF),
                "animation": ip(4).clamp(0, 1), "easing": ip(5).clamp(0, 4), "targetUsers": ip(6) == 1, "furniSource": src,
                "userSource": user_norm(usrc(0, 0)), "targetUserSource": user_norm(usrc(1, 0)), "delay": delay, "itemIds": picks
            })
        }
        "wf_act_change_opacity" => {
            need(4)?;
            json!({
                "visibility": i32::from(ip(0) == 1), "opacity": 100 - ip(1).clamp(0, 100), "easing": ip(3).clamp(0, 4),
                "durationSeconds": if ip(5) <= 0 { 0 } else { ip(5).clamp(1, 10) }, "furniSource": promote(furni_norm(fsrc(0, 100))),
                "userSource": user_norm(usrc(0, 0)), "clickThrough": ip(2) == 1, "delay": delay, "itemIds": picks,
                "targetUsers": ip(4) == 1, "targetUserSource": user_norm(usrc(1, 0))
            })
        }
        "wf_act_show_message" | "wf_act_show_message_room" | "wf_act_neg_show_message" | "wf_act_alert" | "wf_act_alert_habbo" | "wf_act_give_handitem" => whisper(text)?,
        "wf_act_reset_timers" | "wf_act_toggle_moodlight" => json!({"delay": delay}),
        "wf_act_give_score" | "wf_act_give_score_custom" | "wf_act_give_score_pp" | "wf_act_give_score_room" | "wf_act_give_score_tm" => {
            need(if interaction == "wf_act_give_score_tm" { 3 } else { 1 })?;
            let score = ip(0).saturating_abs();
            if !(1..=1000).contains(&score) {
                return Err("its score is not one Polaris takes".into());
            }
            let operation = i32::from(ip(0) < 0);
            let times = if ip(1) <= 0 { 0 } else { ip(1).min(10) };
            if interaction == "wf_act_give_score_tm" {
                if !(1..=4).contains(&ip(2)) {
                    return Err("its team is not one Polaris takes".into());
                }
                json!({"score": score, "operation": operation, "team": TEAM_COLORS[ip(2) as usize], "delay": delay, "timesPerGame": times})
            } else {
                json!({"score": score, "operation": operation, "delay": delay, "userSource": usrc(0, 0), "timesPerGame": times})
            }
        }
        "wf_act_kick_user" | "wf_act_lay" | "wf_act_make_fast_walk" | "wf_act_sit" => user_message(100),
        "wf_act_mute_triggerer" => {
            need(1)?;
            json!({"delay": delay, "length": ip(0).clamp(0, 1440), "message": text, "userSource": usrc(0, 0)})
        }
        "wf_act_join_team" => {
            need(1)?;
            if !(1..=4).contains(&ip(0)) {
                return Err("its team is not one Polaris takes".into());
            }
            json!({
                "team": TEAM_COLORS[ip(0) as usize], "teamType": if matches!(ip(1), 1 | 2) { ip(1) } else { 0 }, "delay": delay,
                "userSource": user_norm(usrc(0, 0)), "joinMode": if matches!(ip(2), 1 | 2) { ip(2) } else { 0 }
            })
        }
        "wf_act_leave_team" | "wf_act_all_users_leave_team" | "wf_act_unfreeze" | "wf_act_unfreeze_habbo" => json!({"delay": delay, "userSource": usrc(0, 0)}),
        "wf_act_freeze" | "wf_act_freeze_habbo" => {
            need(2)?;
            let effect = FREEZE_EFFECTS.get(usize::try_from(ip(0)).unwrap_or(99)).ok_or("its freeze effect is not one Polaris takes")?;
            json!({"effectId": effect, "cancelOnTeleport": ip(1) == 1, "delay": delay, "userSource": usrc(0, 0)})
        }
        "wf_act_move_rotate_user" | "wf_act_rotate_habbo" | "wf_act_move_user_tiles" => {
            need(2)?;
            let movement = if (0..=7).contains(&ip(0)) { ip(0) } else { -1 };
            let rotation = match ip(1) {
                9 => 8,
                10 => 9,
                r @ 0..=7 => r,
                _ => -1,
            };
            if interaction == "wf_act_move_user_tiles" {
                json!({"delay": delay, "movementDirection": movement, "rotationDirection": rotation, "userSource": usrc(0, 0), "tileCount": if has(2) { ip(2).clamp(1, 10) } else { 1 }})
            } else {
                json!({"delay": delay, "movementDirection": movement, "rotationDirection": rotation, "userSource": usrc(0, 0)})
            }
        }
        "wf_act_give_effect" | "wf_act_give_enable" => {
            need(1)?;
            json!({
                "effectId": ip(0).clamp(0, 10_000), "priority": if has(1) { ip(1).clamp(0, 2) } else { 2 }, "effectType": i32::from(ip(2) == 1),
                "userSource": user_norm(usrc(0, 0)), "delay": delay
            })
        }
        "wf_act_click_conf" => {
            need(2)?;
            json!({"delay": delay, "userOption": if (0..=2).contains(&ip(0)) { ip(0) } else { 0 }, "furniOption": if (0..=1).contains(&ip(1)) { ip(1) } else { 0 }, "userSource": usrc(0, 0)})
        }
        "wf_act_roller_speed" => json!({"delay": delay, "speed": if has(0) { ip(0).clamp(-1, 10) } else { 2 }}),
        "wf_act_play_youtube_sound" => json!({"delay": delay, "video_id": cut16(&text.replace('\t', ""), 100), "auto_start": i32::from(!has(0) || ip(0) != 0)}),
        "wf_act_quick_bopper" => json!({"delay": delay, "playOrStop": i32::from(!has(0) || ip(0) != 0), "trackIndex": ip(1).max(0)}),
        "wf_act_open_habbo_pages" => {
            let link = text.trim();
            let link = link.strip_prefix('/').unwrap_or(link);
            let space = link.split('/').next().unwrap_or("").to_ascii_lowercase();
            if link.is_empty() || !OPEN_PAGES.contains(&space.as_str()) {
                return Err("its page is not one Polaris lets any room open".into());
            }
            json!({"link": link, "delay": delay, "userSource": usrc(0, 0)})
        }
        "wf_act_bot_move" | "wf_act_bot_teleport" | "wf_act_teleport_bots_to_furni" => {
            let src = promote(fsrc(0, 0));
            json!({"bot_name": cut16(text, 100), "items": only(src == 100, &picks), "delay": delay, "furniSource": src, "botSource": bot_norm(usrc(0, 100))})
        }
        "wf_act_bot_talk" | "wf_act_bot_talk_custom" => bot_talk(false)?,
        "wf_act_bot_talk_to_avatar" | "wf_act_bot_talk_to_avatar_custom" => bot_talk(true)?,
        "wf_act_bot_follow_avatar" => {
            need(1)?;
            if !matches!(ip(0), 0 | 1) {
                return Err("its follow mode is not one Polaris takes".into());
            }
            json!({"bot_name": cut16(&text.replace('\t', ""), 100), "mode": ip(0), "delay": delay, "userSource": user_norm(usrc(1, 0)), "botSource": bot_norm(usrc(0, 100))})
        }
        "wf_act_bot_give_handitem" | "wf_act_bot_give_handitem_or_effect" => {
            need(1)?;
            json!({"bot_name": cut16(text, 100), "item_id": ip(0).max(0), "delay": delay, "userSource": user_norm(usrc(1, 0)), "botSource": bot_norm(usrc(0, 100))})
        }
        "wf_act_bot_clothes" => {
            let parts: Vec<&str> = text.split('\t').collect();
            if parts.len() != 2 {
                return Err("its bot name and look are not split the way Polaris reads them".into());
            }
            json!({"bot_name": cut16(parts[0], 100), "look": parts[1], "delay": delay, "botSource": bot_norm(usrc(0, 100))})
        }
        "wf_act_bot_start_dance" | "wf_act_bot_stop_dance" => {
            json!({"delay": delay, "bot_name": cut16(&text.replace('\t', ""), 100), "dance_type": if has(0) { ip(0).clamp(0, 4) } else { 0 }})
        }

        // Selectors.
        "wf_slc_furni_altitude" => {
            need(2)?;
            json!({
                "comparison": if (0..=2).contains(&ip(1)) { ip(1) } else { 1 }, "altitude": hundredths_text(i64::from(ip(0).clamp(0, 4000))),
                "filterExisting": s.filter, "invert": s.invert, "delay": delay
            })
        }
        "wf_slc_furni_area" | "wf_slc_users_area" => json!({
            "rootX": ip(0).clamp(0, 64), "rootY": ip(1).clamp(0, 64), "width": ip(2).clamp(0, 64), "height": ip(3).clamp(0, 64),
            "filterExisting": s.filter, "invert": s.invert, "delay": delay
        }),
        "wf_slc_furni_bytype" => {
            let source = match s.furni_sources.first() {
                Some(201) => 1,
                Some(0) => 2,
                _ => 0,
            };
            json!({"sourceType": source, "matchState": ip(0) == 1, "filterExisting": s.filter, "invert": s.invert, "pickedFurniIds": picks.clone(), "delay": delay})
        }
        "wf_slc_furni_neighborhood" | "wf_slc_users_neighborhood" => {
            need(3)?;
            let user = ip(0) == 1;
            let source = if user {
                match usrc(0, 0) {
                    201 => 1,
                    11 => 2,
                    _ => 0,
                }
            } else {
                match fsrc(0, 0) {
                    201 => 5,
                    100 => 4,
                    _ => 3,
                }
            };
            json!({
                "sourceType": source, "filterExisting": s.filter, "invert": s.invert, "targetOffsetX": ip(1).clamp(-64, 64), "targetOffsetY": ip(2).clamp(-64, 64),
                "tileOffsets": neighbourhood_tiles(p, 3), "pickedFurniIds": if source == 4 { picks.clone() } else { Vec::new() }, "delay": delay
            })
        }
        "wf_slc_furni_onfurni" => {
            let src = promote(furni_norm(fsrc(0, 0)));
            json!({
                "selectionType": if (0..=3).contains(&ip(0)) { ip(0) } else { 0 }, "furniSource": src, "filterExisting": s.filter, "invert": s.invert,
                "itemIds": only(src == 100, &picks), "delay": delay
            })
        }
        "wf_slc_furni_picks" => json!({"filterExisting": s.filter, "invert": s.invert, "pickedFurniIds": picks.clone(), "delay": delay}),
        "wf_slc_furni_signal" | "wf_slc_users_signal" => json!({"filterExisting": s.filter, "invert": s.invert, "delay": delay}),
        "wf_slc_remote" => json!({
            "intersect": ip(0) == 1, "pickCount": ip(1).clamp(0, 20), "filterExisting": s.filter, "invert": s.invert, "pickedFurniIds": picks.clone(), "delay": delay
        }),
        "wf_slc_users_byaction" => {
            let (action, sign, sign_id, dance, dance_id) = performed_action(ip(0), text, 6)?;
            json!({
                "actionIds": 2, "selectedAction": action, "signFilterEnabled": sign, "signId": sign_id, "danceFilterEnabled": dance, "danceId": dance_id,
                "filterExisting": s.filter, "invert": s.invert, "delay": delay
            })
        }
        "wf_slc_users_byname" => {
            if !text.is_ascii() {
                return Err("its names are not plain letters, which Polaris may lower-case otherwise".into());
            }
            let names = text.replace("\r\n", "\t").replace(['\r', '\n'], "\t").to_ascii_lowercase();
            let names = names.trim_end_matches('\t');
            let list: Vec<&str> = names.split('\t').collect();
            if text.len() > 1000 || list.iter().any(|n| n.len() > 30) || list.len() > 20 {
                return Err("its names are more than Polaris takes".into());
            }
            json!({"namesText": names, "filterExisting": s.filter, "invert": s.invert, "delay": delay})
        }
        "wf_slc_users_bytype" => json!({"entityType": if (1..=7).contains(&ip(0)) { ip(0) } else { 1 }, "filterExisting": s.filter, "invert": s.invert, "delay": delay}),
        "wf_slc_users_group" => {
            if text.trim().parse::<i32>().is_ok_and(|id| id > 0) {
                return Err("it points at a group of the other hotel".into());
            }
            json!({"groupType": 0, "selectedGroupId": 0, "filterExisting": s.filter, "invert": s.invert, "delay": delay})
        }
        "wf_slc_users_handitem" => json!({"handItemId": ip(0), "filterExisting": s.filter, "invert": s.invert, "delay": delay}),
        "wf_slc_users_team" => json!({"teamType": if (0..=4).contains(&ip(0)) { ip(0) } else { 0 }, "filterExisting": s.filter, "invert": s.invert, "delay": delay}),
        "wf_slc_users_onfurni" => {
            let src = promote(furni_norm(fsrc(0, 0)));
            json!({"furniSource": src, "filterExisting": s.filter, "invert": s.invert, "itemIds": only(src == 100, &picks), "delay": delay})
        }
        "wf_slc_users_with_var" | "wf_slc_furni_with_var" => {
            let (id, token) = var_ref(0)?.ok_or("it names no variable")?;
            let official = if has(0) { ip(0) } else { 2 };
            let reference = ip(1);
            let by_value = matches!(reference, 1 | 2);
            let mode = i32::from(reference == 2);
            let reference_target = holder_of(if has(4) { ip(4) } else { 1 });
            let reference_furni = match fsrc(0, 0) {
                v @ (101 | 200 | 201) => v,
                _ => 0,
            };
            let (ref_id, ref_token) = match var_ref(1)? {
                Some(reference) => reference,
                None if by_value && mode == 1 => return Err("it compares with no variable".into()),
                None => (json!(0), String::new()),
            };
            json!({
                "selectByValue": by_value, "comparison": variable_comparison(official), "referenceMode": mode, "referenceConstantValue": joined(ip(2), ip(3)).clamp(i32::MIN.into(), i32::MAX.into()),
                "referenceTargetType": reference_target, "referenceUserSource": user_norm(usrc(0, 0)), "referenceFurniSource": reference_furni,
                "filterExisting": s.filter, "sameHolder": mode == 1 && ip(5) == 1, "invert": s.invert, "variableToken": token, "variableItemId": id,
                "referenceVariableToken": ref_token, "referenceVariableItemId": ref_id,
                "selectedItemIds": only(by_value && mode == 1 && reference_target == 1 && reference_furni == 101, &picks), "delay": delay
            })
        }
        "wf_cnd_slc_quantity" => {
            if s.furni_sources.is_empty() || !s.user_sources.is_empty() {
                return Err("it may count users, which Polaris' save would turn into counting furni".into());
            }
            let source = match fsrc(0, 0) {
                v @ (100 | 200 | 201) => v,
                _ => 0,
            };
            json!({
                "comparison": if matches!(ip(2), 0 | 2) { ip(2) } else { 1 }, "quantity": ip(1).clamp(0, 100), "sourceGroup": 1, "sourceType": source,
                "itemIds": only(source == 100, &picks)
            })
        }

        // Add-ons.
        "wf_xtra_exec_in_order" | "wf_xtra_mov_no_animation" | "wf_xtra_unseen" => json!({}),
        "wf_xtra_mov_physics" => {
            let source = |v: i32| if matches!(v, 900 | 0 | 200 | 201) { v } else { 0 };
            json!({
                "keepAltitude": ip(0) == 1, "moveThroughFurni": ip(1) == 1, "moveThroughUsers": ip(2) == 1, "blockByFurni": ip(3) == 1,
                "moveThroughFurniSource": source(fsrc(0, 900)), "blockByFurniSource": source(fsrc(1, 900)), "moveThroughUsersSource": source(usrc(0, 900))
            })
        }
        "wf_xtra_mov_carry_users" => {
            let source = if has(1) { ip(1) } else { 900 };
            json!({"carryMode": i32::from(ip(0) == 1), "userSource": if matches!(source, 900 | 200 | 201 | 0) { source } else { 0 }})
        }
        "wf_xtra_anim_time" => {
            need(1)?;
            json!({"durationMs": ip(0).clamp(50, 2000)})
        }
        "wf_xtra_execution_limit" => {
            need(2)?;
            let window = (i64::from(ip(1)) * 500).clamp(500, 10_000);
            json!({"maxExecutions": ip(0).clamp(1, 100), "timeWindowMs": (window + 250) / 500 * 500})
        }
        "wf_xtra_random" => json!({"pickAmount": if has(1) { ip(1).clamp(1, 100) } else { 1 }, "skipExecutions": ip(0).clamp(0, 100)}),
        "wf_xtra_condition_change" | "wf_xtra_one_condition" | "wf_xtra_or_eval" => {
            let mode = match ip(0) {
                -1 => 4 + (if has(1) { ip(1) } else { 1 }).clamp(0, 2),
                m @ 0..=6 => m,
                _ => 0,
            };
            let src = match fsrc(0, 0) {
                v @ (100 | 200 | 201) => v,
                _ => 0,
            };
            let compare = (if has(2) { ip(2) } else { 1 }).clamp(if mode == 4 { 1 } else { 0 }, 1000);
            json!({"evaluationMode": mode, "furniSource": src, "compareValue": compare, "itemIds": only(src == 100, &picks)})
        }
        "wf_xtra_var_time_util" => json!({"timeUnit": 1, "subvariableMask": ip(0) & 0x7FF_E7FE, "mode": if matches!(ip(1), 1 | 2) { ip(1) } else { 0 }}),
        "wf_xtra_filter_furni" | "wf_xtra_filter_user" | "wf_xtra_filter_users" => {
            if p.is_empty() && !text.is_empty() {
                return Err("its amount is in the old layout, which this does not read".into());
            }
            let from_variable = ip(1) == 1;
            let target = if has(2) { ip(2) } else { 1 };
            let variable = if from_variable { var_ref(0)?.ok_or("it takes its amount from no variable")?.0 } else { json!(0) };
            json!({
                "amount": ip(0).clamp(0, 10_000), "amountFromVariable": from_variable, "amountTarget": if matches!(target, 1 | -10 | -20) { target } else { 0 },
                "amountVariableId": variable, "randomPick": ip(3) == 1
            })
        }
        "wf_xtra_var_lvlup_system" => {
            if p.is_empty() || text.starts_with('{') {
                return Err("its settings are in the JSON layout, which this does not read".into());
            }
            let subvariables: Vec<i32> = (0..8).filter(|bit| ip(0) >> bit & 1 == 1).collect();
            let max_level = |v: i32| if v <= 0 { 50 } else { v.min(10_000) };
            let (mut mode, mut step, mut max, mut first, mut factor, mut interpolation) = (1, 100, 50, 100, 20, String::new());
            match if has(1) { ip(1) } else { 1 } {
                0 => {
                    mode = 3;
                    interpolation = cut16(&text.replace('\r', ""), 4096);
                }
                2 => {
                    mode = 2;
                    first = if ip(2) <= 0 { 100 } else { ip(2) };
                    factor = if has(3) { ip(3).max(0) } else { 20 };
                    max = max_level(ip(4));
                }
                _ => {
                    step = if ip(2) <= 0 { 100 } else { ip(2) };
                    max = max_level(ip(3));
                }
            }
            json!({"mode": mode, "stepSize": step, "maxLevel": max, "firstLevelXp": first, "increaseFactor": factor, "interpolationText": interpolation, "subvariables": subvariables})
        }
        "wf_xtra_text_output_username" | "wf_xtra_text_output_furni_name" => {
            let (name, delimiter) = text.split_once('\t').unwrap_or((text, ""));
            let name = placeholder_name(name).ok_or("its placeholder name is not one Polaris takes")?;
            let delimiter = cut16(&delimiter.replace(['\t', '\r', '\n'], ""), 5);
            let multiple = ip(0) != 0;
            if multiple && delimiter.is_empty() {
                return Err("its delimiter is not one Polaris takes".into());
            }
            if interaction == "wf_xtra_text_output_username" {
                json!({"placeholderName": name, "placeholderType": if multiple { 2 } else { 1 }, "delimiter": delimiter, "userSource": user_norm(usrc(0, 0))})
            } else {
                let src = match fsrc(0, 0) {
                    v @ (100 | 200 | 201) => v,
                    _ => 0,
                };
                json!({"placeholderName": name, "placeholderType": if multiple { 2 } else { 1 }, "delimiter": delimiter, "furniSource": src, "itemIds": only(src == 100, &picks)})
            }
        }
        "wf_xtra_mov_curve" => {
            if s.variable_ids.is_empty() && !text.is_empty() {
                return Err("its variable is in the old layout, which this does not read".into());
            }
            let token = var_ref(0)?.map(|(_, token)| token).unwrap_or_default();
            let furni_source = match fsrc(0, 0) {
                100 => 101,
                v @ (101 | 200 | 201) => v,
                _ => 0,
            };
            json!({
                "curveType": (if has(3) { ip(3) } else { 7 }).clamp(0, 7), "intensity": (if has(4) { ip(4) } else { 100 }).clamp(0, 100),
                "strength": (if has(1) { ip(1) } else { 80 }).clamp(-1000, 1000), "strengthMode": i32::from(ip(0) == 1),
                "variableTarget": holder_of(if has(2) { ip(2) } else { 1 }), "variableUserSource": user_norm(usrc(0, 0)), "variableFurniSource": furni_source,
                "variableToken": token, "variableFurniIds": picks
            })
        }
        "wf_xtra_rotate_to_dir" => {
            need(24)?;
            const RANGES: [(i32, i32); 19] = [
                (0, 1), (0, 3), (0, 1), (0, 1), (1, 100_000), (0, 3), (0, 1), (0, 1), (0, 1), (0, 100_000), (0, 7), (0, 127), (0, 1), (0, 1), (0, 2), (0, 1), (-64, 64),
                (0, 3), (-1000, 1000),
            ];
            if RANGES.iter().enumerate().any(|(i, &(low, high))| !(low..=high).contains(&ip(i))) {
                return Err("a setting is out of the range Polaris keeps".into());
            }
            let mut params: Vec<i32> = p[..19].to_vec();
            for i in 19..24 {
                let furni = i == 20 || i == 22;
                params.push(if furni {
                    if matches!(ip(i), 101 | 200 | 201) { ip(i) } else { 0 }
                } else {
                    user_norm(ip(i))
                });
            }
            let (time, distance) = match s.variable_ids.len() {
                0 if text.is_empty() => (String::new(), String::new()),
                2 => (var_ref(0)?.map(|v| v.1).unwrap_or_default(), var_ref(1)?.map(|v| v.1).unwrap_or_default()),
                _ => return Err("its variables are not sent the way this reads them".into()),
            };
            json!({"version": 3, "params": params, "itemIds": picks, "timeToken": time, "distanceToken": distance})
        }
        "wf_xtra_var_text_connector" => {
            if ip(0) != 0 || text.starts_with('{') {
                return Err("it maps an array field, which this does not copy".into());
            }
            if text.len() > 1000 {
                return Err("its text is more than Polaris takes".into());
            }
            json!({"mappingsText": text_mappings(text).ok_or("its mappings are not written the way Polaris reads them plainly")?})
        }

        // Variables: the definition boxes (scalar, kept in this room).
        "wf_var_user" | "wf_var_furni" | "wf_var_room" | "wf_var_context" => {
            if text.trim_start().starts_with('{') {
                return Err("it defines an array, which this does not copy".into());
            }
            let name = variable_name(text).ok_or("its name is not one Polaris takes")?;
            let kept_elsewhere = match interaction {
                "wf_var_user" | "wf_var_room" => matches!(ip(0), 10 | 11),
                "wf_var_furni" => ip(1) == 10,
                _ => false,
            };
            if kept_elsewhere {
                return Err("it is permanent or shared with other rooms, which this does not copy".into());
            }
            match interaction {
                "wf_var_user" => json!({"variableName": name, "hasValue": ip(1) == 1, "availability": 0}),
                "wf_var_furni" => json!({"variableName": name, "hasValue": ip(0) == 1, "availability": 1}),
                "wf_var_room" => json!({"variableName": name, "availability": 1}),
                _ => json!({"variableName": name, "hasValue": ip(0) == 1}),
            }
        }
        "wf_act_give_var" => {
            if s.variable_ids.is_empty() {
                return Err("its variables are in the old layout, which this does not read".into());
            }
            let (id, _) = var_ref(0)?.ok_or("it names no variable")?;
            let target = holder_of(if has(0) { ip(0) } else { 1 });
            let from_variable = ip(4) == 1;
            let reference = if from_variable { var_ref(1)?.ok_or("it takes its value from no variable")?.0 } else { json!(0) };
            let reference_target = if has(5) { ip(5) } else { -10 };
            let furni_source = match s.furni_sources.first() {
                Some(&v @ (100 | 200 | 201)) => v,
                _ => 0,
            };
            json!({
                "fromVariable": from_variable, "referenceVariableId": reference, "referenceTarget": if matches!(reference_target, 1 | -10 | -20) { reference_target } else { 0 },
                "sameHolder": from_variable && ip(6) == 1, "variableItemId": id, "targetType": target, "overrideExisting": ip(3) == 1,
                "initialValue": joined(ip(1), ip(2)).clamp(i32::MIN.into(), i32::MAX.into()), "userSource": user_norm(usrc(0, 0)), "furniSource": furni_source, "delay": delay,
                "selectedFurniIds": only(target == 1 && furni_source == 100, &picks)
            })
        }
        "wf_act_remove_var" => {
            let (id, _) = var_ref(0)?.ok_or("it names no variable")?;
            let official = if has(0) { ip(0) } else { 1 };
            let target = if official == -10 { 3 } else { holder_of(official) };
            let furni_source = match s.furni_sources.first() {
                Some(&v @ (100 | 200 | 201)) => v,
                _ => 0,
            };
            json!({
                "variableItemId": id, "targetType": target, "userSource": user_norm(usrc(0, 0)), "furniSource": furni_source, "delay": delay,
                "selectedFurniIds": only(target == 1 && furni_source == 100, &picks)
            })
        }
        "wf_cnd_has_var" | "wf_cnd_neg_has_var" => {
            if !text.is_empty() {
                return Err("it checks an array, which this does not copy".into());
            }
            let (id, token) = var_ref(0)?.ok_or("it names no variable")?;
            let target = holder_of(if has(0) { ip(0) } else { 1 });
            let furni_source = match fsrc(0, 0) {
                v @ (100 | 200 | 201) => v,
                _ => 0,
            };
            json!({
                "itemIds": only(target == 1 && furni_source == 100, &picks), "targetType": target, "variableToken": token, "variableItemId": id,
                "userSource": user_norm(usrc(0, 0)), "furniSource": furni_source, "quantifier": quantifier, "arrayExistenceMode": 0, "arrayAddress": plain_address()
            })
        }
        "wf_cnd_var_val_match" => {
            need(7)?;
            if !text.is_empty() {
                return Err("it compares an array, which this does not copy".into());
            }
            let (id, token) = var_ref(0)?.ok_or("it names no variable")?;
            let target = holder_of(if has(0) { ip(0) } else { 1 });
            let mode = i32::from(ip(2) == 1);
            let reference_target = holder_of(ip(5));
            let (ref_id, ref_token) = match var_ref(1)? {
                Some(reference) => reference,
                None if mode == 1 => return Err("it compares with no variable".into()),
                None => (json!(0), String::new()),
            };
            let furni_source = match fsrc(0, 0) {
                v @ (100 | 200 | 201) => v,
                _ => 0,
            };
            let reference_user = user_norm(if has(7) { ip(7) } else { usrc(1, 0) });
            let reference_furni = match if has(8) { ip(8) } else { fsrc(1, 0) } {
                v @ (101 | 200 | 201) => v,
                _ => 0,
            };
            json!({
                "targetType": target, "variableItemId": id, "comparison": variable_comparison(if has(1) { ip(1) } else { 1 }), "referenceMode": mode,
                "referenceConstantValue": joined(ip(3), ip(4)).clamp(-1_000_000_000, 1_000_000_000), "referenceTargetType": reference_target, "referenceVariableItemId": ref_id,
                "userSource": user_norm(usrc(0, 0)), "furniSource": furni_source, "referenceUserSource": reference_user, "referenceFurniSource": reference_furni,
                "quantifier": quantifier, "variableToken": token, "referenceVariableToken": ref_token,
                "selectedItemIds": only(target == 1 && furni_source == 100, &picks),
                "referenceSelectedItemIds": only(mode == 1 && reference_target == 1 && reference_furni == 101, &picks2), "sameHolder": mode == 1 && ip(6) == 1
            })
        }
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
    let mut wall_statement_of: BTreeMap<i32, usize> = BTreeMap::new();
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
    // A box may name another box of the room (a variable's definition box): it converts only when that box comes
    // too, so the tiles are worked out again until none more is left out.
    let can_store_wired = has(&target.item_columns, "wired_data");
    let plan_rows = rows(&heightmap);
    let plan_width = plan_rows.iter().map(Vec::len).max().unwrap_or(0) as i32;
    let inside_plan = |x: i32, y: i32| x >= 0 && y >= 0 && (y as usize) < plan_rows.len() && x < plan_width;
    // The floor furni the import makes, but for the wired tiles left out (the same checks as below, without counting).
    let comes = |item: &FloorItem| -> bool {
        let Some(class) = item.class_name.as_ref() else { return false };
        let Some(base) = by_name.get(&(class.to_ascii_lowercase(), "s".to_string())) else { return false };
        let size = capture.source_sizes.get(&format!("s:{}", class.to_ascii_lowercase())).copied();
        let sold = target
            .catalogue
            .as_ref()
            .map(|_| sold_names.get(&(base.item_name.to_ascii_lowercase(), base.item_type.to_ascii_lowercase())).copied().unwrap_or_default());
        inside_plan(item.x, item.y)
            && target.gamedata.as_ref().is_none_or(|gamedata| breaks(gamedata, 's', base, size).is_none())
            && (valuable(item.limited, base, capture, sold, vouched(capture, &item.class_name, item.type_id)).is_none() || choice.include.contains(&('s', item.id)))
    };
    let mut unsafe_tiles: BTreeSet<(i32, i32)> = BTreeSet::new();
    let mut wired_tiles: BTreeMap<(i32, i32), Vec<(String, bool)>>;
    loop {
        let wired_class = |item: &FloorItem| {
            item.class_name.as_ref().and_then(|c| by_name.get(&(c.to_ascii_lowercase(), "s".to_string()))).is_some_and(|b| super::packets::is_wired_class(&b.interaction_type))
        };
        let made: BTreeMap<i32, usize> = capture
            .floor_items
            .values()
            .filter(|item| comes(item) && (choice.empty_wired || !wired_class(item) || !unsafe_tiles.contains(&(item.x, item.y))))
            .map(|item| (item.id, 0))
            .collect();
        wired_tiles = BTreeMap::new();
        for item in capture.floor_items.values() {
            let Some(class) = item.class_name.as_ref() else { continue };
            let Some(base) = by_name.get(&(class.to_ascii_lowercase(), "s".to_string())) else { continue };
            let interaction = base.interaction_type.to_ascii_lowercase();
            // Boxes only (trigger, effect, condition, extra, selector, variable): a floor switch or a label is no box.
            if !super::packets::is_wired_class(&interaction) {
                continue;
            }
            let ready = can_store_wired && capture.wired.get(&item.id).is_some_and(|s| wired_json(&interaction, s, capture, &made).is_ok());
            wired_tiles.entry((item.x, item.y)).or_default().push((base.item_name.clone(), ready));
        }
        let now: BTreeSet<(i32, i32)> = wired_tiles.iter().filter(|(_, boxes)| boxes.iter().any(|(_, ready)| !ready)).map(|(tile, _)| *tile).collect();
        if now == unsafe_tiles || choice.empty_wired {
            unsafe_tiles = now;
            break;
        }
        unsafe_tiles = now;
    }
    if !choice.empty_wired {
        for tile in &unsafe_tiles {
            let boxes = &wired_tiles[tile];
            let empty = boxes.iter().filter(|(_, ready)| !ready).count();
            let names: Vec<&str> = boxes.iter().map(|(n, _)| n.as_str()).collect();
            report.wired_left_out.push(format!("({}, {}): {} ({empty} without settings)", tile.0, tile.1, names.join(", ")));
            report.wired_boxes_left_out += boxes.len();
        }
    }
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
        if !choice.empty_wired && super::packets::is_wired_class(&base.interaction_type) && (item.class_name.is_none() || unsafe_tiles.contains(&(item.x, item.y))) {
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
        wall_statement_of.insert(item.id, statement);
        item_statements.push(statement);
        report.wall_items += 1;
        by_sprite_made(&item.class_name, item.type_id, 'i', base, &mut report);
    }
    report.missing = missing.into_iter().collect();
    report.broken = broken.into_iter().map(|((name, why), n)| (name, why, n)).collect();
    report.broken.sort_by(|a, b| b.2.cmp(&a.2).then(a.0.cmp(&b.0)));
    report.sprite_matches = by_sprite_found.into_iter().map(|((sprite, kind), (name, n))| (sprite, kind, name, n)).collect();
    report.sprite_matches.sort_by(|a, b| b.3.cmp(&a.3).then(a.0.cmp(&b.0)));

    // The wired, once every furni it points at has its statement. Wall furni are picked by minus their id.
    if has(&target.item_columns, "wired_data") {
        let mut picks = statement_of.clone();
        picks.extend(wall_statement_of.iter().map(|(id, statement)| (-id, *statement)));
        for (id, base) in &base_of {
            let interaction = base.interaction_type.to_ascii_lowercase();
            if !interaction.starts_with("wf_") {
                continue;
            }
            let Some(settings) = capture.wired.get(id) else {
                report.wired_empty.push(format!("{}: its settings were not read", base.item_name));
                continue;
            };
            match wired_json(&interaction, settings, capture, &picks) {
                Ok(json) => {
                    let walls = takes_wall_picks(&interaction);
                    let kept = |id: &i32| (*id > 0 || walls) && picks.contains_key(id);
                    let lost = settings.stuff_ids.iter().chain(&settings.stuff_ids2).filter(|id| **id != 0 && !kept(id)).count();
                    if lost > 0 {
                        report.notes.push(format!("{}: {lost} of its furni are not imported, so it points at fewer.", base.item_name));
                    }
                    statements.push((
                        format!("UPDATE {db}.`items` SET `wired_data` = ? WHERE `id` = ?"),
                        // A box without settings keeps an empty string (Polaris' own value for it).
                        vec![PlanValue::Template(match &json { Value::String(text) => text.clone(), _ => with_ids(&json) }), PlanValue::InsertId(statement_of[id])],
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
    fn a_wired_text_holding_the_id_placeholder_is_not_copied() {
        let s = WiredSettings { kind: Some(WiredKind::Trigger), string_param: "say {#1} now".into(), ..WiredSettings::default() };
        assert!(wired_json("wf_trg_says_something", &s, &capture(), &BTreeMap::new()).is_err_and(|e| e.contains("{#")));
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
        // A floor switch or a label on a tile is no box: it does not make the tile unsafe, nor is it left out.
        let mut c = capture();
        c.floor_items.insert(32, floor(32, "wf_floor_switch1", 2, StuffData::Empty));
        target.items_base.push(base(17, "wf_floor_switch1", "s", "wf_floor_switch"));
        let plan = plan_of(&c, &target, &safe);
        assert!(plan.report.wired_left_out.is_empty(), "{:?}", plan.report.wired_left_out);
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

    fn box_settings(params: &[i32], text: &str, picks: &[i32]) -> WiredSettings {
        WiredSettings { int_params: params.to_vec(), string_param: text.into(), stuff_ids: picks.to_vec(), ..WiredSettings::default() }
    }

    /// The wired_data a box gets, with floor furni 1 as statement 10, floor furni 3 as 13 and wall furni 7 as 17.
    fn wired(interaction: &str, s: &WiredSettings) -> std::result::Result<String, String> {
        let picks = BTreeMap::from([(1, 10), (3, 13), (-7, 17)]);
        wired_json(interaction, s, &capture(), &picks).map(|json| match &json {
            Value::String(text) => text.clone(),
            _ => with_ids(&json),
        })
    }

    fn ok(interaction: &str, s: &WiredSettings) -> String {
        wired(interaction, s).unwrap_or_else(|why| panic!("{interaction}: {why}"))
    }

    #[test]
    fn triggers_become_polaris_json_with_its_clamps() {
        // Says something: every alias alike, the mode normalised, mode 2 without a key, the key cut to 100.
        let says = box_settings(&[1, 1, 1], "hello", &[]);
        let expected = r#"{"hideMessage":true,"ownerOnly":true,"key":"hello","matchMode":1}"#;
        for alias in ["wf_trg_says_something", "wf_trg_exact_keyword", "wf_trg_says_command", "wf_trg_habbo_says_command", "wf_trg_username_as_trigger"] {
            assert_eq!(ok(alias, &says), expected, "{alias}");
        }
        assert_eq!(ok("wf_trg_says_something", &box_settings(&[0, 7, 0], "hi", &[])), r#"{"hideMessage":false,"ownerOnly":false,"key":"hi","matchMode":0}"#);
        assert_eq!(ok("wf_trg_says_something", &box_settings(&[0, 2, 0], "hi", &[])), r#"{"hideMessage":false,"ownerOnly":false,"key":"","matchMode":2}"#);
        assert_eq!(ok("wf_trg_says_something", &box_settings(&[0, 0, 0], &"x".repeat(150), &[])).matches('x').count(), 100);
        // Timers: the unit, the floor and the 24 h ceiling; no setting at all is refused.
        assert_eq!(ok("wf_trg_periodically", &box_settings(&[0], "", &[])), r#"{"repeatTime":500}"#);
        assert_eq!(ok("wf_trg_periodically", &box_settings(&[400_000], "", &[])), r#"{"repeatTime":86400000}"#);
        assert_eq!(ok("wf_trg_period_short", &box_settings(&[20], "", &[])), r#"{"repeatTime":500}"#);
        assert_eq!(ok("wf_trg_period_long", &box_settings(&[3], "", &[])), r#"{"repeatTime":15000}"#);
        assert_eq!(ok("wf_trg_at_given_time", &box_settings(&[0], "", &[])), r#"{"executeTime":0}"#);
        assert_eq!(ok("wf_trg_at_given_time", &box_settings(&[400_000], "", &[])), r#"{"executeTime":86400000}"#);
        assert_eq!(ok("wf_trg_at_time_long", &box_settings(&[2], "", &[])), r#"{"executeTime":10000}"#);
        assert!(wired("wf_trg_periodically", &box_settings(&[], "", &[])).is_err());
        assert_eq!(ok("wf_trg_score_achieved", &box_settings(&[2_000_000, 9], "", &[])), r#"{"score":1000000,"teamType":0}"#);
        assert_eq!(ok("wf_trg_dice_rolled", &box_settings(&[-3], "", &[])), r#"{"requiredValue":0}"#);
        assert_eq!(ok("wf_trg_click_user", &box_settings(&[1, 0], "", &[])), r#"{"blockMenuOpen":true,"doNotRotate":false}"#);
        assert_eq!(ok("wf_trg_leave_room", &box_settings(&[], "bob", &[])), r#"{"username":"bob"}"#);
        assert_eq!(
            ok("wf_trg_user_performs_action", &box_settings(&[11], "dance 3", &[])),
            r#"{"actionIds":2,"selectedAction":11,"signFilterEnabled":false,"signId":0,"danceFilterEnabled":true,"danceId":3}"#
        );
        // Triggers without settings keep an empty string.
        for kind in ["wf_trg_game_starts", "wf_trg_collision", "wf_trg_idles", "wf_trg_anti_afk", "wf_trg_room_initialized"] {
            assert_eq!(ok(kind, &box_settings(&[], "", &[])), "", "{kind}");
        }
        // Furni triggers: picks with source 0 are picked; a selector keeps no picks; walk-on takes no wall furni.
        assert_eq!(ok("wf_trg_walks_on_furni", &box_settings(&[], "", &[1, 3, -7])), r#"{"furniSource":100,"itemIds":[{#10},{#13}]}"#);
        let mut selector = box_settings(&[], "", &[1]);
        selector.furni_sources = vec![200];
        assert_eq!(ok("wf_trg_walks_off_furni", &selector), r#"{"furniSource":200,"itemIds":[]}"#);
        assert_eq!(ok("wf_trg_click_furni", &box_settings(&[], "", &[1, -7, -8])), r#"{"furniSource":100,"itemIds":[{#10},{#17}]}"#);
        assert_eq!(ok("wf_trg_bot_reached_stf", &box_settings(&[], "Frank", &[1])), r#"{"botName":"Frank","furniSource":100,"botSource":100,"itemIds":[{#10}]}"#);
        // A furni state trigger keeps the states the furni have (a wall furni's too), unless it waits for saved states.
        assert_eq!(
            ok("wf_trg_stuff_state", &box_settings(&[0], "", &[1, -7])),
            r#"{"triggerMode":0,"furniSource":100,"snapshots":[{"itemId":{#10},"state":"1"},{"itemId":{#17},"state":"5"}]}"#
        );
        assert!(wired("wf_trg_state_changed", &box_settings(&[1], "", &[1])).is_err());
    }

    #[test]
    fn conditions_become_polaris_json_with_its_clamps() {
        let mut furni = box_settings(&[1], "", &[1]);
        furni.quantifier = 1;
        for alias in ["wf_cnd_furnis_hv_avtrs", "wf_cnd_furnis_hv_avtrs_custom", "wf_cnd_tgr_furni_hv_avtrs", "wf_cnd_x_habbos_on_furni"] {
            assert_eq!(ok(alias, &furni), r#"{"itemIds":[{#10}],"furniSource":100,"all":true}"#, "{alias}");
        }
        // The "not" boxes read the flag the other way round.
        assert_eq!(ok("wf_cnd_not_hv_avtrs", &furni), r#"{"itemIds":[{#10}],"furniSource":100,"all":false}"#);
        assert_eq!(ok("wf_cnd_not_furni_on", &furni), r#"{"all":true,"itemIds":[{#10}],"furniSource":100}"#);
        assert_eq!(ok("wf_cnd_trggrer_on_frn", &furni), r#"{"itemIds":[{#10}],"furniSource":100,"userSource":0,"quantifier":1}"#);
        // Time elapsed stores the setting minus one, within 0..172800.
        assert_eq!(ok("wf_cnd_time_more_than", &box_settings(&[5], "", &[])), r#"{"cycles":4}"#);
        assert_eq!(ok("wf_cnd_time_less_than", &box_settings(&[0], "", &[])), r#"{"cycles":0}"#);
        assert!(wired("wf_cnd_time_less_than", &box_settings(&[], "", &[])).is_err());
        assert_eq!(ok("wf_cnd_user_count_in", &box_settings(&[20, 5000], "", &[])), r#"{"lowerLimit":20,"upperLimit":1000,"userSource":0}"#);
        assert_eq!(ok("wf_cnd_user_count_in", &box_settings(&[9, 3], "", &[])), r#"{"lowerLimit":3,"upperLimit":9,"userSource":0}"#);
        assert_eq!(ok("wf_cnd_wearing_effect", &box_settings(&[20_000], "", &[])), r#"{"effectId":10000,"userSource":0,"quantifier":0}"#);
        assert_eq!(ok("wf_cnd_not_has_handitem", &box_settings(&[7], "", &[])), r#"{"handItemId":7,"userSource":0,"quantifier":0}"#);
        assert_eq!(ok("wf_cnd_wearing_badge", &box_settings(&[], " ADM\tX ", &[])), r#"{"badge":"ADM X","userSource":0,"quantifier":0}"#);
        assert_eq!(ok("wf_cnd_actor_in_team", &box_settings(&[3], "", &[])), r#"{"teamColor":"BLUE","userSource":0,"quantifier":0}"#);
        assert_eq!(ok("wf_cnd_not_in_team", &box_settings(&[99], "", &[])), r#"{"teamColor":"RED","userSource":0,"quantifier":0}"#);
        assert_eq!(ok("wf_cnd_actor_dir", &box_settings(&[0x1FF], "", &[])), r#"{"directionMask":255,"userSource":0,"quantifier":0}"#);
        assert_eq!(ok("wf_cnd_date_rng_active", &box_settings(&[50, 10], "", &[])), r#"{"startDate":0,"endDate":0}"#);
        assert_eq!(
            ok("wf_cnd_match_date", &box_settings(&[1, 0, 127, 5, 5, 4095, 2020, 2010], "", &[])),
            r#"{"weekdayMask":254,"dayMode":1,"dayFrom":5,"dayTo":5,"monthMask":8190,"yearMode":0,"yearFrom":2020,"yearTo":2020,"maskVersion":2}"#
        );
        assert!(wired("wf_cnd_match_date", &box_settings(&[1, 0, 127, 5, 5, 4095, 2020, 2010], "Europe/Rome", &[])).is_err());
        assert_eq!(ok("wf_cnd_has_altitude", &box_settings(&[9000, 2], "", &[1])), r#"{"comparison":2,"altitude":"40","furniSource":100,"quantifier":0,"itemIds":[{#10}]}"#);
        assert_eq!(ok("wf_cnd_user_in_range", &box_settings(&[0, 11], "2.505", &[])), r#"{"comparison":0,"radius":"2.51","userSource":11,"quantifier":0}"#);
        assert_eq!(ok("wf_cnd_furni_in_range", &box_settings(&[5, 0], "-3", &[1])), r#"{"comparison":1,"radius":"0","furniSource":100,"quantifier":0,"itemIds":[{#10}]}"#);
        assert!(wired("wf_cnd_user_in_range", &box_settings(&[0], "1e2", &[])).is_err());
        assert_eq!(ok("wf_cnd_not_habbo_has_diamonds", &box_settings(&[1, 9, 50, 0], "", &[])), r#"{"teamType":1,"operator":5,"amount":50,"userSource":0,"quantifier":0}"#);
        assert_eq!(ok("wf_cnd_habbo_has_credits", &box_settings(&[1, 2, 50, 0], "", &[])), r#"{"teamType":1,"operator":2,"score":50,"userSource":0,"quantifier":0}"#);
        assert_eq!(
            ok("wf_cnd_user_level", &box_settings(&[0, 2], "", &[])),
            r#"{"level":1,"comparison":2,"userSource":0,"quantifier":0,"variableToken":"","variableItemId":0,"format":2}"#
        );
        assert_eq!(ok("wf_cnd_daily_trg", &box_settings(&[], "", &[])), r#"{"days":{}}"#);
        assert_eq!(ok("wf_cnd_not_battlebz", &box_settings(&[], "", &[])), "");
        // A group of the other hotel is not copied; the room's own group is.
        assert!(wired("wf_cnd_actor_in_group", &box_settings(&[], "123", &[])).is_err());
        assert_eq!(ok("wf_cnd_not_in_group", &box_settings(&[], "", &[])), r#"{"userSource":0,"groupType":0,"selectedGroupId":0,"quantifier":0}"#);
        // Furni type match: the official two sources, the secondary picks from the second list.
        let mut types = box_settings(&[], "", &[1]);
        types.stuff_ids2 = vec![3];
        types.furni_sources = vec![100, 101];
        assert_eq!(ok("wf_cnd_not_stuff_is", &types), r#"{"primaryItemIds":[{#10}],"secondaryItemIds":[{#13}],"furniSource":100,"compareFurniSource":101,"quantifier":0}"#);
        types.furni_sources = vec![100];
        assert!(wired("wf_cnd_stuff_is", &types).is_err());
        // Snapshots: the furni as captured; fewer than 3 settings refused.
        assert_eq!(
            ok("wf_cnd_not_match_snap", &box_settings(&[1, 0, 1], "", &[1])),
            r#"{"state":true,"position":true,"direction":false,"altitude":false,"settings":[{"item_id":{#10},"state":"1","rotation":2,"x":1,"y":1,"z":0.0}],"furniSource":100,"quantifier":0}"#
        );
        assert!(wired("wf_cnd_match_snapshot", &box_settings(&[1, 0], "", &[1])).is_err());
    }

    #[test]
    fn effects_become_polaris_json_with_its_clamps() {
        let mut toggle = box_settings(&[1], "", &[1, 3]);
        toggle.delay = 500;
        for alias in ["wf_act_toggle_state", "wf_act_toggle_state_down", "wf_act_close_dice", "wf_act_color_furni"] {
            assert_eq!(ok(alias, &toggle), r#"{"delay":120,"itemIds":[{#10},{#13}],"toggleType":1,"furniSource":100}"#, "{alias}");
        }
        for alias in ["wf_act_call_stacks", "wf_act_neg_call_stacks", "wf_act_toggle_to_rnd", "wf_act_flee", "wf_act_chase"] {
            assert_eq!(ok(alias, &box_settings(&[], "", &[1])), r#"{"delay":0,"itemIds":[{#10}],"furniSource":100}"#, "{alias}");
        }
        // A teleport whose furni come from a selector keeps no picks.
        let mut teleport = box_settings(&[1], "", &[1]);
        teleport.furni_sources = vec![200];
        assert_eq!(ok("wf_act_teleport_to", &teleport), r#"{"delay":0,"itemIds":[],"fastTeleport":true,"furniSource":200,"userSource":0}"#);
        assert_eq!(ok("wf_act_move_rotate_diagonal", &box_settings(&[4, 1], "", &[1])), r#"{"direction":4,"rotation":1,"delay":0,"itemIds":[{#10}],"furniSource":100}"#);
        assert_eq!(ok("wf_act_move_furni_to", &box_settings(&[2, 9], "", &[1])), r#"{"direction":2,"spacing":5,"delay":0,"itemIds":[{#10}],"furniSource":100}"#);
        assert_eq!(
            ok("wf_act_move_to_dir", &box_settings(&[2, 6, 1], "", &[1])),
            r#"{"start_direction":"EAST","blocked_action":6,"items":[{"item_id":{#10},"rotation":2,"direction":"EAST"}],"delay":0,"furniSource":100,"blockOnUserCollision":true}"#
        );
        assert!(wired("wf_act_move_to_dir", &box_settings(&[8, 0], "", &[1])).is_err());
        assert_eq!(ok("wf_act_set_altitude", &box_settings(&[150, 7], "", &[1])), r#"{"delay":0,"itemIds":[{#10}],"operator":2,"altitude":"1.5","furniSource":0}"#);
        // Freeze stores the effect id, not the index it is saved with.
        assert_eq!(ok("wf_act_freeze", &box_settings(&[1, 1], "", &[])), r#"{"effectId":12,"cancelOnTeleport":true,"delay":0,"userSource":0}"#);
        assert!(wired("wf_act_freeze_habbo", &box_settings(&[5, 0], "", &[])).is_err());
        assert_eq!(ok("wf_act_unfreeze", &box_settings(&[], "", &[])), r#"{"delay":0,"userSource":0}"#);
        // Show message: a width out of 0..2 is none, line breaks as \n, at most 400 characters.
        let expected = r#"{"message":"a\nb","delay":0,"userSource":0,"visibilitySelection":1,"bubbleStyle":3,"bubbleWidthOverride":-1}"#;
        for alias in ["wf_act_show_message", "wf_act_show_message_room", "wf_act_neg_show_message", "wf_act_alert"] {
            assert_eq!(ok(alias, &box_settings(&[1, 3, 5], "a\r\nb", &[])), expected, "{alias}");
        }
        assert_eq!(ok("wf_act_show_message", &box_settings(&[0], &"q".repeat(500), &[])).matches('q').count(), 400);
        assert!(ok("wf_act_show_message", &box_settings(&[0], "", &[])).contains(r#""bubbleStyle":34,"bubbleWidthOverride":-1"#));
        assert!(wired("wf_act_show_message", &box_settings(&[0, 0, 0], "1\n2\n3\n4\n5\n6\n7\n8\n9", &[])).is_err());
        // Give score: at most 10 times a game; a score past 1000 refused.
        assert_eq!(ok("wf_act_give_score_pp", &box_settings(&[-5, 25], "", &[])), r#"{"score":5,"operation":1,"delay":0,"userSource":0,"timesPerGame":10}"#);
        assert!(wired("wf_act_give_score", &box_settings(&[1001], "", &[])).is_err());
        assert_eq!(ok("wf_act_give_score_tm", &box_settings(&[10, 0, 2], "", &[])), r#"{"score":10,"operation":0,"team":"GREEN","delay":0,"timesPerGame":0}"#);
        assert_eq!(ok("wf_act_join_team", &box_settings(&[4, 2, 9], "", &[])), r#"{"team":"YELLOW","teamType":2,"delay":0,"userSource":0,"joinMode":0}"#);
        assert_eq!(ok("wf_act_mute_triggerer", &box_settings(&[5000], "shh", &[])), r#"{"delay":0,"length":1440,"message":"shh","userSource":0}"#);
        assert_eq!(ok("wf_act_kick_user", &box_settings(&[], "bye", &[])), r#"{"message":"bye","delay":0,"userSource":0}"#);
        assert_eq!(ok("wf_act_rotate_habbo", &box_settings(&[9, 10], "", &[])), r#"{"delay":0,"movementDirection":-1,"rotationDirection":9,"userSource":0}"#);
        assert_eq!(ok("wf_act_give_effect", &box_settings(&[20_000], "", &[])), r#"{"effectId":10000,"priority":2,"effectType":0,"userSource":0,"delay":0}"#);
        // Bots: name and message split at the first tab; the bot by name; picks for bot moves.
        assert_eq!(
            ok("wf_act_bot_talk", &box_settings(&[1, 7, 1], "Frank\thi\tthere", &[])),
            r#"{"bot_name":"Frank","mode":1,"message":"hi\tthere","delay":0,"botSource":100,"bubbleWidthOverride":-1,"hideBotName":true}"#
        );
        assert_eq!(
            ok("wf_act_bot_talk_to_avatar", &box_settings(&[0], "hello", &[])),
            r#"{"bot_name":"","mode":0,"message":"hello","delay":0,"userSource":0,"botSource":100,"bubbleWidthOverride":-1,"hideBotName":false}"#
        );
        assert!(wired("wf_act_bot_talk", &box_settings(&[2], "Frank\thi", &[])).is_err());
        assert_eq!(ok("wf_act_bot_move", &box_settings(&[], "Frank", &[1])), r#"{"bot_name":"Frank","items":[{#10}],"delay":0,"furniSource":100,"botSource":100}"#);
        assert_eq!(ok("wf_act_bot_follow_avatar", &box_settings(&[1], "Frank", &[])), r#"{"bot_name":"Frank","mode":1,"delay":0,"userSource":0,"botSource":100}"#);
        assert_eq!(ok("wf_act_bot_give_handitem", &box_settings(&[-1], "Frank", &[])), r#"{"bot_name":"Frank","item_id":0,"delay":0,"userSource":0,"botSource":100}"#);
        assert_eq!(ok("wf_act_bot_clothes", &box_settings(&[], "Frank\thd-180-1", &[])), r#"{"bot_name":"Frank","look":"hd-180-1","delay":0,"botSource":100}"#);
        // Match to snapshot: the furni as captured; all four settings needed.
        assert_eq!(
            ok("wf_act_set_state", &box_settings(&[1, 1, 0, 0], "", &[1])),
            r#"{"state":true,"direction":true,"position":false,"altitude":false,"items":[{"item_id":{#10},"state":"1","rotation":2,"x":1,"y":1,"z":0.0}],"delay":0,"furniSource":100}"#
        );
        assert!(wired("wf_act_match_to_sshot", &box_settings(&[1, 1, 0], "", &[1])).is_err());
        assert!(wired("wf_act_open_habbo_pages", &box_settings(&[], "http://evil", &[])).is_err());
        assert_eq!(ok("wf_act_open_habbo_pages", &box_settings(&[], "/catalog/open", &[])), r#"{"link":"catalog/open","delay":0,"userSource":0}"#);
    }

    #[test]
    fn boxes_that_pay_out_or_point_outside_the_room_are_never_copied() {
        let any = box_settings(&[1, 1, 1, 1, 1, 1], "100", &[1]);
        for kind in [
            "wf_act_give_credits", "wf_act_give_diamonds", "wf_act_give_duckets", "wf_act_give_points_type", "wf_act_give_badge", "wf_act_remove_badge",
            "wf_act_give_achievement", "wf_act_give_experience", "wf_act_give_hotelview_hof_points", "wf_act_give_reward", "wf_act_give_respect",
            "wf_act_give_or_take_furni", "wf_act_forward_user_to_room", "wf_act_teleport_to_room", "wf_act_set_room_ad", "wf_act_reset_highscores",
            "wf_act_pickup_furni", "wf_act_say_command", "wf_xtra_var_web_api", "wf_var_reference", "wf_xtra_text_output_global", "wf_storage_coins1",
            "wf_act_give_furni", "wf_cnd_chest_has_items", "wf_contract_reward", "wf_conf_wired_disable", "wf_act_spawn_furni", "wf_act_place_furni",
        ] {
            let why = wired(kind, &any).unwrap_err();
            assert!(why.starts_with("not copied"), "{kind}: {why}");
        }
        // Kinds left for later, or whose settings point at ids this cannot remap, come empty too.
        for kind in ["wf_trg_var_changed", "wf_trg_recv_signal", "wf_trg_clock_counter", "wf_trg_click_tile", "wf_act_send_signal", "wf_xtra_var_fx_boss", "wf_cnd_has_var"] {
            assert!(wired(kind, &any).is_err(), "{kind}");
        }
    }

    #[test]
    fn a_box_without_settings_writes_an_empty_string_and_wall_picks_point_at_the_new_wall_furni() {
        let mut c = capture();
        c.floor_items.insert(40, floor(40, "wf_trg_game_starts", 0, StuffData::Empty));
        c.floor_items.insert(41, floor(41, "wf_trg_click_furni", 2, StuffData::Empty));
        c.wired.insert(40, WiredSettings { kind: Some(WiredKind::Trigger), box_id: 40, ..WiredSettings::default() });
        c.wired.insert(41, WiredSettings { kind: Some(WiredKind::Trigger), box_id: 41, stuff_ids: vec![-7, 1], furni_sources: vec![100], ..WiredSettings::default() });
        let mut target = target();
        target.items_base.push(base(20, "wf_trg_game_starts", "s", "wf_trg_game_starts"));
        target.items_base.push(base(21, "wf_trg_click_furni", "s", "wf_trg_click_furni"));
        let plan = plan_of(&c, &target, &choice());
        let made = |base_id: i64| plan.statements.iter().position(|(sql, v)| sql.starts_with("INSERT INTO `habbo`.`items`") && v.contains(&PlanValue::Int(base_id))).unwrap();
        let data_of = |statement: usize| {
            plan.statements.iter().find(|(sql, v)| sql.contains("SET `wired_data`") && v[1] == PlanValue::InsertId(statement)).map(|(_, v)| v[0].clone())
        };
        assert_eq!(data_of(made(20)), Some(PlanValue::Template(String::new())));
        let (poster, chair) = (made(15), made(11));
        assert_eq!(data_of(made(21)), Some(PlanValue::Template(format!("{{\"furniSource\":100,\"itemIds\":[{{#{poster}}},{{#{chair}}}]}}"))));
        assert!(!plan.report.notes.iter().any(|n| n.starts_with("wf_trg_click_furni")), "{:?}", plan.report.notes);
    }

    #[test]
    fn selectors_keep_their_filter_and_invert_switches() {
        let mut s = box_settings(&[0, 2, -3, 0b111], "", &[1]);
        s.filter = true;
        assert_eq!(
            ok("wf_slc_furni_neighborhood", &s),
            r#"{"sourceType":3,"filterExisting":true,"invert":false,"targetOffsetX":2,"targetOffsetY":-3,"tileOffsets":[[0,0],[1,0],[1,-1]],"pickedFurniIds":[],"delay":0}"#
        );
        s.int_params = vec![1, 99, 0, 1 << 1];
        s.user_sources = vec![11];
        s.invert = true;
        assert_eq!(
            ok("wf_slc_users_neighborhood", &s),
            r#"{"sourceType":2,"filterExisting":true,"invert":true,"targetOffsetX":64,"targetOffsetY":0,"tileOffsets":[[1,0]],"pickedFurniIds":[],"delay":0}"#
        );
        // The spiral covers the 21x21 floor, each tile once.
        let spiral = neighbourhood_spiral();
        assert_eq!(spiral.iter().collect::<BTreeSet<_>>().len(), 441);
        assert!(spiral.iter().all(|(x, y)| x.abs() <= 10 && y.abs() <= 10));
        assert_eq!(&spiral[..7], &[(0, 0), (1, 0), (1, -1), (0, -1), (-1, -1), (-1, 0), (-1, 1)]);
        assert_eq!(ok("wf_slc_users_byname", &box_settings(&[], "Bob\r\nALICE\n", &[])), r#"{"namesText":"bob\talice","filterExisting":false,"invert":false,"delay":0}"#);
        assert!(wired("wf_slc_users_byname", &box_settings(&[], &"x".repeat(31), &[])).is_err());
        assert!(ok("wf_slc_users_byaction", &box_settings(&[9], "", &[])).contains(r#""actionIds":2,"selectedAction":6"#));
        assert_eq!(ok("wf_slc_furni_area", &box_settings(&[3, 70, 2, 2], "", &[])), r#"{"rootX":3,"rootY":64,"width":2,"height":2,"filterExisting":false,"invert":false,"delay":0}"#);
        assert_eq!(ok("wf_slc_furni_picks", &box_settings(&[], "", &[1, 9])), r#"{"filterExisting":false,"invert":false,"pickedFurniIds":[{#10}],"delay":0}"#);
        // Selection quantity: furni counted as Polaris saves it; a box that may count users stays out.
        let mut quantity = box_settings(&[0, 150, 7], "", &[1]);
        quantity.furni_sources = vec![100];
        assert_eq!(ok("wf_cnd_slc_quantity", &quantity), r#"{"comparison":1,"quantity":100,"sourceGroup":1,"sourceType":100,"itemIds":[{#10}]}"#);
        quantity.user_sources = vec![200];
        assert!(wired("wf_cnd_slc_quantity", &quantity).is_err());
    }

    #[test]
    fn add_ons_store_what_the_wire_sends_in_polaris_form() {
        assert_eq!(
            ok("wf_xtra_mov_physics", &box_settings(&[1, 0, 1, 0], "", &[])),
            r#"{"keepAltitude":true,"moveThroughFurni":false,"moveThroughUsers":true,"blockByFurni":false,"moveThroughFurniSource":900,"blockByFurniSource":900,"moveThroughUsersSource":900}"#
        );
        // Execution limit: the window is sent in half seconds.
        assert_eq!(ok("wf_xtra_execution_limit", &box_settings(&[200, 3], "", &[])), r#"{"maxExecutions":100,"timeWindowMs":1500}"#);
        assert_eq!(ok("wf_xtra_execution_limit", &box_settings(&[0, 99], "", &[])), r#"{"maxExecutions":1,"timeWindowMs":10000}"#);
        // OR evaluation: "-1, k" is mode 4 + k.
        let mut or = box_settings(&[-1, 2, 5], "", &[3]);
        or.furni_sources = vec![100];
        assert_eq!(ok("wf_xtra_or_eval", &or), r#"{"evaluationMode":6,"furniSource":100,"compareValue":5,"itemIds":[{#13}]}"#);
        assert_eq!(ok("wf_xtra_one_condition", &box_settings(&[-1, 0, 0], "", &[])), r#"{"evaluationMode":4,"furniSource":0,"compareValue":1,"itemIds":[]}"#);
        assert_eq!(ok("wf_xtra_random", &box_settings(&[3], "", &[])), r#"{"pickAmount":1,"skipExecutions":3}"#);
        assert_eq!(ok("wf_xtra_unseen", &box_settings(&[], "", &[])), "{}");
        assert_eq!(ok("wf_xtra_var_time_util", &box_settings(&[-1, 2], "", &[])), r#"{"timeUnit":1,"subvariableMask":134211582,"mode":2}"#);
        // Level-up: official mode 2 is exponential, the mask a list of bits.
        assert_eq!(
            ok("wf_xtra_var_lvlup_system", &box_settings(&[0b101, 2, 0, -5, 0], "", &[])),
            r#"{"mode":2,"stepSize":100,"maxLevel":50,"firstLevelXp":100,"increaseFactor":0,"interpolationText":"","subvariables":[0,2]}"#
        );
        assert_eq!(
            ok("wf_xtra_var_lvlup_system", &box_settings(&[1, 0], "1=10\r\n2=30", &[])),
            r#"{"mode":3,"stepSize":100,"maxLevel":50,"firstLevelXp":100,"increaseFactor":20,"interpolationText":"1=10\n2=30","subvariables":[0]}"#
        );
        assert_eq!(ok("wf_xtra_var_text_connector", &box_settings(&[], "_=other\r\n10=ten\nx=no\n-2=minus", &[])), r#"{"mappingsText":"-2=minus\n10=ten\n_=other"}"#);
        assert!(wired("wf_xtra_var_text_connector", &box_settings(&[], "01=one", &[])).is_err());
        assert!(wired("wf_xtra_var_text_connector", &box_settings(&[2], "1=one", &[])).is_err());
        assert_eq!(
            ok("wf_xtra_text_output_username", &box_settings(&[1], "Score\t, ", &[])),
            r#"{"placeholderName":"score","placeholderType":2,"delimiter":", ","userSource":0}"#
        );
        assert!(wired("wf_xtra_text_output_username", &box_settings(&[0], "trigger_text", &[])).is_err());
        let mut filter = box_settings(&[5, 1, -10, 1], "", &[]);
        filter.variable_ids = vec!["room:3".into()];
        assert_eq!(ok("wf_xtra_filter_furni", &filter), r#"{"amount":5,"amountFromVariable":true,"amountTarget":-10,"amountVariableId":{#13},"randomPick":true}"#);
    }

    #[test]
    fn variable_boxes_and_the_boxes_that_use_them_point_at_the_new_definition_boxes() {
        assert_eq!(ok("wf_var_user", &box_settings(&[0, 1], " My  Points ", &[])), r#"{"variableName":"my_points","hasValue":true,"availability":0}"#);
        assert_eq!(ok("wf_var_furni", &box_settings(&[0, 1], "lamp", &[])), r#"{"variableName":"lamp","hasValue":false,"availability":1}"#);
        assert_eq!(ok("wf_var_room", &box_settings(&[0], "round", &[])), r#"{"variableName":"round","availability":1}"#);
        assert_eq!(ok("wf_var_context", &box_settings(&[1], "hit", &[])), r#"{"variableName":"hit","hasValue":true}"#);
        assert!(wired("wf_var_user", &box_settings(&[10, 1], "points", &[])).is_err(), "permanent");
        assert!(wired("wf_var_room", &box_settings(&[11], "points", &[])).is_err(), "shared with other rooms");
        assert!(wired("wf_var_user", &box_settings(&[0, 1], r#"{"name":"list","valueShape":"array"}"#, &[])).is_err(), "array");
        // Give variable: the definition box by its new id; a box that is not imported keeps the tile out.
        let mut give = box_settings(&[1, -1, -5, 1, 0, -10, 0], "", &[]);
        give.variable_ids = vec!["user:3".into()];
        assert_eq!(
            ok("wf_act_give_var", &give),
            r#"{"fromVariable":false,"referenceVariableId":0,"referenceTarget":-10,"sameHolder":false,"variableItemId":{#13},"targetType":0,"overrideExisting":true,"initialValue":-5,"userSource":0,"furniSource":0,"delay":0,"selectedFurniIds":[]}"#
        );
        give.variable_ids = vec!["user:99".into()];
        assert!(wired("wf_act_give_var", &give).is_err());
        give.variable_ids = vec!["@handitem_id".into()];
        assert!(wired("wf_act_give_var", &give).is_err());
        let mut remove = box_settings(&[0], "", &[1]);
        remove.variable_ids = vec!["furni:3".into()];
        remove.furni_sources = vec![100];
        assert_eq!(ok("wf_act_remove_var", &remove), r#"{"variableItemId":{#13},"targetType":1,"userSource":0,"furniSource":100,"delay":0,"selectedFurniIds":[{#10}]}"#);
        let mut has = box_settings(&[-10], "", &[]);
        has.variable_ids = vec!["room:3".into()];
        assert_eq!(
            ok("wf_cnd_neg_has_var", &has),
            r#"{"itemIds":[],"targetType":3,"variableToken":"custom:{#13}","variableItemId":{#13},"userSource":0,"furniSource":0,"quantifier":0,"arrayExistenceMode":0,"arrayAddress":{"mode":0,"value":0,"variableType":1,"variableItemId":0,"variableToken":"","variableSource":0,"capturePath":"","fieldId":1}}"#
        );
        // Value match: official comparison 0 (<) is Polaris' 4; the reference variable by its new id too.
        let mut matches = box_settings(&[1, 0, 1, 0, 0, 1, 1], "", &[]);
        matches.variable_ids = vec!["user:3".into(), "user:1".into()];
        assert_eq!(
            ok("wf_cnd_var_val_match", &matches),
            r#"{"targetType":0,"variableItemId":{#13},"comparison":4,"referenceMode":1,"referenceConstantValue":0,"referenceTargetType":0,"referenceVariableItemId":{#10},"userSource":0,"furniSource":0,"referenceUserSource":0,"referenceFurniSource":0,"quantifier":0,"variableToken":"custom:{#13}","referenceVariableToken":"custom:{#10}","selectedItemIds":[],"referenceSelectedItemIds":[],"sameHolder":true}"#
        );
        let mut by_var = box_settings(&[5, 2, 0, 7, 1, 0], "", &[]);
        by_var.variable_ids = vec!["user:3".into(), "user:1".into()];
        by_var.filter = true;
        assert_eq!(
            ok("wf_slc_users_with_var", &by_var),
            r#"{"selectByValue":true,"comparison":1,"referenceMode":1,"referenceConstantValue":7,"referenceTargetType":0,"referenceUserSource":0,"referenceFurniSource":0,"filterExisting":true,"sameHolder":false,"invert":false,"variableToken":"custom:{#13}","variableItemId":{#13},"referenceVariableToken":"custom:{#10}","referenceVariableItemId":{#10},"selectedItemIds":[],"delay":0}"#
        );
    }

    #[test]
    fn a_variable_box_on_another_tile_is_pointed_at_and_its_tile_left_out_takes_the_users_along() {
        let mut c = capture();
        // The user variable at (2, 1), the box giving it at (1, 1) with the toggle box.
        c.floor_items.insert(50, floor(50, "wf_var_user", 2, StuffData::Empty));
        c.floor_items.insert(51, floor(51, "wf_act_give_var", 1, StuffData::Empty));
        c.wired.insert(50, WiredSettings { kind: Some(WiredKind::Variable), box_id: 50, string_param: "points".into(), int_params: vec![0, 1], ..WiredSettings::default() });
        let give = WiredSettings {
            kind: Some(WiredKind::Action),
            box_id: 51,
            int_params: vec![1, 0, 3, 0, 0, -10, 0],
            variable_ids: vec!["user:50".into()],
            ..WiredSettings::default()
        };
        c.wired.insert(51, give);
        let mut target = target();
        target.items_base.push(base(30, "wf_var_user", "s", "wf_var_user"));
        target.items_base.push(base(31, "wf_act_give_var", "s", "wf_act_give_var"));
        let safe = ImportChoice { empty_wired: false, ..choice() };
        let plan = plan_of(&c, &target, &safe);
        let made = |plan: &ImportPlan, base_id: i64| plan.statements.iter().position(|(sql, v)| sql.starts_with("INSERT INTO `habbo`.`items`") && v.contains(&PlanValue::Int(base_id)));
        let variable = made(&plan, 30).unwrap();
        let data = plan.statements.iter().find(|(sql, v)| sql.contains("SET `wired_data`") && v[1] == PlanValue::InsertId(made(&plan, 31).unwrap())).unwrap();
        let PlanValue::Template(text) = &data.1[0] else { panic!() };
        assert!(text.contains(&format!("\"variableItemId\":{{#{variable}}}")), "{text}");
        assert!(plan.report.wired_left_out.is_empty(), "{:?}", plan.report.wired_left_out);
        // The variable box's tile left out (an unread box there): the giving box's tile goes too, with the toggle.
        c.floor_items.insert(52, floor(52, "wf_act_freeze", 2, StuffData::Empty));
        target.items_base.push(base(32, "wf_act_freeze", "s", "wf_act_freeze"));
        let plan = plan_of(&c, &target, &safe);
        assert!(made(&plan, 30).is_none() && made(&plan, 31).is_none() && made(&plan, 13).is_none());
        assert_eq!(plan.report.wired_left_out.len(), 2, "{:?}", plan.report.wired_left_out);
    }
}
