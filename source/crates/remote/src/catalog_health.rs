//! The catalogue's health check: the problems the emulator's own check (Catalog Studio's `CatalogValidator`) finds,
//! for the normal catalogue and the Builders Club warehouse: offers on missing pages, furni ids that are wrong or not
//! in `items_base`, prices, currencies, song offers, limited sizes, missing parents, loops, layouts the emulator does
//! not know, sibling order numbers used twice, `includes` and visible pages under hidden ones.

use std::collections::{HashMap, HashSet};

use crate::catalog_admin::{self, Catalogue, Offer, Page};
use crate::server::{shell_quote, Result, Server};
use crate::sql_session::{quote, SqlSession, SqlValue};

/// The page layouts the emulator knows (`CatalogPageLayouts`); a page with another layout is not loaded.
pub const EMULATOR_LAYOUTS: &[&str] = &[
    "default_3x3",
    "guild_furni",
    "guilds",
    "guild_forum",
    "info_duckets",
    "info_rentables",
    "info_loyalty",
    "loyalty_vip_buy",
    "bots",
    "pets",
    "pets2",
    "pets3",
    "club_gift",
    "frontpage",
    "badge_display",
    "spaces_new",
    "spaces",
    "soundmachine",
    "info_pets",
    "club_buy",
    "roomads",
    "trophies",
    "single_bundle",
    "marketplace",
    "marketplace_own_items",
    "recycler",
    "recycler_info",
    "recycler_prizes",
    "sold_ltd_items",
    "plasto",
    "default_3x3_color_grouping",
    "recolorable_furniture",
    "recent_purchases",
    "room_bundle",
    "petcustomization",
    "root",
    "vip_buy",
    "frontpage_featured",
    "productpage1",
    "collectibles",
    "builders_club_addons",
    "builders_club_frontpage",
    "builders_club_loyalty",
    "monkey",
    "niko",
    "mad_money",
    "custom_prefix",
];

/// What a problem is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    OfferPageMissing,
    OfferItemInvalid,
    OfferItemMissing,
    OfferSongMissing,
    OfferPriceInvalid,
    OfferCurrencyUnknown,
    OfferLimitedBelowSales,
    PageParentMissing,
    PageCycle,
    PageLayoutUnknown,
    PageOrderTwice,
    PageIncludeInvalid,
    PageIncludeMissing,
    PageUnreachable,
    // The Manager's own, below: what the emulator's check does not look at, because it reads the database only. Their
    // codes start with MANAGER_ so that a log never suggests Polaris reported them.
    OfferBundleMissing,
    OfferIconMissing,
    /// A club gift page the emulator does not use (hidden, disabled or staff only): `value` says which.
    ClubGiftPageIgnored,
    /// A club gift whose HC days (extradata) are not a whole number of 0 or more: the emulator reads 0.
    ClubGiftDaysInvalid,
    /// A club gift that is not one furni (several, an amount, or another offer's furni): `value` is its item_ids.
    ClubGiftNotOneFurni,
    /// A club gift with a price: members take gifts for free, so the price only misleads.
    ClubGiftPriced,
}

impl Kind {
    /// The emulator's code for it.
    pub fn code(self) -> &'static str {
        match self {
            Kind::OfferPageMissing => "OFFER_PAGE_MISSING",
            Kind::OfferItemInvalid => "OFFER_ITEM_INVALID",
            Kind::OfferItemMissing => "OFFER_ITEM_MISSING",
            Kind::OfferSongMissing => "OFFER_SOUND_REFERENCE_MISSING",
            Kind::OfferPriceInvalid => "OFFER_PRICE_INVALID",
            Kind::OfferCurrencyUnknown => "OFFER_CURRENCY_UNSUPPORTED",
            Kind::OfferLimitedBelowSales => "OFFER_LIMITED_STACK_BELOW_SALES",
            Kind::PageParentMissing => "PAGE_PARENT_MISSING",
            Kind::PageCycle => "PAGE_CYCLE",
            Kind::PageLayoutUnknown => "PAGE_LAYOUT_UNSUPPORTED",
            Kind::PageOrderTwice => "PAGE_SIBLING_ORDER_DUPLICATE",
            Kind::PageIncludeInvalid => "PAGE_INCLUDE_INVALID",
            Kind::PageIncludeMissing => "PAGE_INCLUDE_MISSING",
            Kind::PageUnreachable => "PAGE_ANCESTOR_NOT_AVAILABLE",
            Kind::OfferBundleMissing => "MANAGER_OFFER_BUNDLE_MISSING",
            Kind::OfferIconMissing => "MANAGER_OFFER_ICON_MISSING",
            Kind::ClubGiftPageIgnored => "MANAGER_CLUB_GIFT_PAGE_IGNORED",
            Kind::ClubGiftDaysInvalid => "MANAGER_CLUB_GIFT_DAYS_INVALID",
            Kind::ClubGiftNotOneFurni => "MANAGER_CLUB_GIFT_NOT_ONE_FURNI",
            Kind::ClubGiftPriced => "MANAGER_CLUB_GIFT_PRICED",
        }
    }

    /// The Manager's own problems, which Polaris' catalogue check does not report: the files of the furni an offer
    /// sells. Told apart from the emulator's so that neither is read as the other.
    pub fn is_manager(self) -> bool {
        matches!(self, Kind::OfferBundleMissing | Kind::OfferIconMissing | Kind::ClubGiftPageIgnored | Kind::ClubGiftDaysInvalid | Kind::ClubGiftNotOneFurni | Kind::ClubGiftPriced)
    }

    pub fn is_page(self) -> bool {
        matches!(
            self,
            Kind::PageParentMissing
                | Kind::PageCycle
                | Kind::PageLayoutUnknown
                | Kind::PageOrderTwice
                | Kind::PageIncludeInvalid
                | Kind::PageIncludeMissing
                | Kind::PageUnreachable
                | Kind::ClubGiftPageIgnored
        )
    }
}

/// One problem: in which catalogue, on which page or offer (by id), and the value that is wrong (a parent id, a
/// layout, a furni id, a points type ...), which the view puts in its own words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub kind: Kind,
    pub cat: Catalogue,
    pub id: i64,
    /// The page's caption or the offer's name.
    pub name: String,
    pub value: String,
    /// On the club gift page, or the page itself (set by [`mark_club_gifts`], so the list can put them together).
    pub club_gift: bool,
    /// The HC days the gift asks for, as the emulator reads them (0 for the page and every other problem).
    pub gift_days: i64,
}

/// What the check reads besides the pages and offers.
#[derive(Debug, Clone, Default)]
pub struct Reference {
    /// Every items_base id.
    pub furni: HashSet<i64>,
    /// The points types the hotel uses (0 duckets always).
    pub currencies: HashSet<i64>,
}

/// One catalogue as the check reads it: its pages with their `includes`, its offers with their song id.
#[derive(Debug, Clone, Default)]
pub struct Catalog {
    pub pages: Vec<Page>,
    pub offers: Vec<Offer>,
    pub includes: HashMap<i64, String>,
    pub songs: HashMap<i64, i64>,
}

/// The problems of one catalogue, pages first, as the emulator's check finds them.
pub fn problems(cat: Catalogue, catalog: &Catalog, reference: &Reference) -> Vec<Problem> {
    let mut found = Vec::new();
    let pages: HashMap<i64, &Page> = catalog.pages.iter().map(|p| (p.id, p)).collect();
    let offer_ids: HashSet<i64> = catalog.offers.iter().map(|o| o.id).collect();
    let page_problem = |found: &mut Vec<Problem>, kind: Kind, page: &Page, value: String| {
        found.push(Problem { kind, cat, id: page.id, name: page.caption.clone(), value, club_gift: false, gift_days: 0 });
    };
    let mut orders: HashMap<(i64, i64), Vec<&Page>> = HashMap::new();
    for page in &catalog.pages {
        if page.parent_id > 0 && !pages.contains_key(&page.parent_id) {
            page_problem(&mut found, Kind::PageParentMissing, page, page.parent_id.to_string());
        }
        if !EMULATOR_LAYOUTS.contains(&page.layout.as_str()) {
            page_problem(&mut found, Kind::PageLayoutUnknown, page, page.layout.clone());
        }
        orders.entry((page.parent_id, page.order_num)).or_default().push(page);
        if let Some(includes) = catalog.includes.get(&page.id).filter(|i| !i.trim().is_empty()) {
            for raw in includes.split(';') {
                match raw.trim().parse::<i64>() {
                    Ok(id) if id > 0 => {
                        if !pages.contains_key(&id) {
                            page_problem(&mut found, Kind::PageIncludeMissing, page, id.to_string());
                        }
                    }
                    _ => page_problem(&mut found, Kind::PageIncludeInvalid, page, raw.trim().to_string()),
                }
            }
        }
        // Only reachable when every page above it is visible.
        if page.visible {
            let mut seen = HashSet::new();
            let mut parent = page.parent_id;
            while parent > 0 && seen.insert(parent) {
                let Some(above) = pages.get(&parent) else { break };
                if !above.visible {
                    page_problem(&mut found, Kind::PageUnreachable, page, above.id.to_string());
                    break;
                }
                parent = above.parent_id;
            }
        }
    }
    let mut twice: Vec<&Page> = orders.values().filter(|g| g.len() > 1).flatten().copied().collect();
    twice.sort_by_key(|p| p.id);
    for page in twice {
        page_problem(&mut found, Kind::PageOrderTwice, page, page.order_num.to_string());
    }
    // Loops in the tree: each page of a loop once.
    let mut in_loop = HashSet::new();
    for page in &catalog.pages {
        let mut path: Vec<i64> = Vec::new();
        let mut current = page.id;
        while current > 0 {
            let Some(at) = pages.get(&current) else { break };
            if let Some(start) = path.iter().position(|id| *id == current) {
                for id in &path[start..] {
                    if in_loop.insert(*id) {
                        if let Some(p) = pages.get(id) {
                            page_problem(&mut found, Kind::PageCycle, p, String::new());
                        }
                    }
                }
                break;
            }
            path.push(current);
            current = at.parent_id;
        }
    }

    for offer in &catalog.offers {
        let mut problem = |kind: Kind, value: String| found.push(Problem { kind, cat, id: offer.id, name: offer.catalog_name.clone(), value, club_gift: false, gift_days: 0 });
        if !pages.contains_key(&offer.page_id) {
            problem(Kind::OfferPageMissing, offer.page_id.to_string());
        }
        if offer.item_ids.trim().is_empty() {
            problem(Kind::OfferItemInvalid, String::new());
        } else {
            for token in offer.item_ids.split(';').filter(|t| !t.trim().is_empty()) {
                // `@1234`: what offer 1234 sells (Polaris' bundle references); it must be an offer of this catalogue.
                if let Some(reference) = token.trim().strip_prefix('@') {
                    match crate::bundle_admin::parse(token.trim()).and_then(|e| e.first().copied()) {
                        Some(entry) => {
                            if !offer_ids.contains(&entry.id()) {
                                problem(Kind::OfferItemMissing, format!("@{}", entry.id()));
                            }
                        }
                        None => problem(Kind::OfferItemInvalid, format!("@{reference}")),
                    }
                    continue;
                }
                let parts: Vec<&str> = token.trim().split(':').collect();
                let id = parts.first().and_then(|p| p.trim().parse::<i64>().ok()).filter(|id| *id > 0);
                let amount_ok = parts.len() == 1 || (parts.len() == 2 && parts[1].trim().parse::<i64>().is_ok_and(|a| a > 0));
                match id {
                    Some(id) if amount_ok => {
                        if !reference.furni.is_empty() && !reference.furni.contains(&id) {
                            problem(Kind::OfferItemMissing, id.to_string());
                        }
                    }
                    _ => problem(Kind::OfferItemInvalid, token.trim().to_string()),
                }
            }
        }
        if offer.catalog_name.starts_with("SONG ") && (catalog.songs.get(&offer.id).copied().unwrap_or(0) <= 0 || offer.extradata.trim().is_empty()) {
            problem(Kind::OfferSongMissing, String::new());
        }
        if offer.cost_credits < 0 || offer.cost_points < 0 || offer.amount <= 0 {
            problem(Kind::OfferPriceInvalid, String::new());
        }
        if offer.cost_points > 0 && !reference.currencies.contains(&offer.points_type) {
            problem(Kind::OfferCurrencyUnknown, offer.points_type.to_string());
        }
        if offer.limited_stack < offer.limited_sells {
            problem(Kind::OfferLimitedBelowSales, format!("{}/{}", offer.limited_stack, offer.limited_sells));
        }
    }
    if cat == Catalogue::Normal {
        found.extend(club_gift_problems(catalog));
    }
    mark_club_gifts(cat, catalog, &mut found);
    found
}

/// The Manager's checks of the club gifts (the normal catalogue only: the emulator reads them nowhere else): a gift
/// page it does not use, and gifts whose days, furni or price are not what a gift is.
pub fn club_gift_problems(catalog: &Catalog) -> Vec<Problem> {
    let cat = Catalogue::Normal;
    let mut found = Vec::new();
    let pages = catalog_admin::club_gift_pages(&catalog.pages);
    for page in &pages {
        if let Some(problem) = catalog_admin::club_gift_page_problem(page) {
            found.push(Problem { kind: Kind::ClubGiftPageIgnored, cat, id: page.id, name: page.caption.clone(), value: problem.into(), club_gift: false, gift_days: 0 });
        }
    }
    let page_ids: HashSet<i64> = pages.iter().map(|p| p.id).collect();
    for offer in catalog.offers.iter().filter(|o| page_ids.contains(&o.page_id)) {
        let mut problem = |kind: Kind, value: String| found.push(Problem { kind, cat, id: offer.id, name: offer.catalog_name.clone(), value, club_gift: false, gift_days: 0 });
        let days = offer.extradata.trim();
        if !days.is_empty() && !days.parse::<i32>().is_ok_and(|d| d >= 0) {
            problem(Kind::ClubGiftDaysInvalid, days.to_string());
        }
        let tokens: Vec<&str> = offer.item_ids.split(';').map(str::trim).filter(|t| !t.is_empty()).collect();
        let one = matches!(tokens.as_slice(), [token] if token.parse::<i64>().is_ok_and(|id| id > 0) || token.split_once(':').is_some_and(|(id, n)| id.trim().parse::<i64>().is_ok_and(|id| id > 0) && n.trim() == "1"));
        // No furni at all is OFFER_ITEM_INVALID already.
        if !one && !tokens.is_empty() {
            problem(Kind::ClubGiftNotOneFurni, offer.item_ids.trim().to_string());
        }
        if offer.cost_credits > 0 || offer.cost_points > 0 {
            problem(Kind::ClubGiftPriced, format!("{}/{}", offer.cost_credits, offer.cost_points));
        }
    }
    found
}

/// What fixing the club gift problems changes: the pages and offers as they become.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ClubGiftFix {
    pub pages: Vec<Page>,
    pub offers: Vec<Offer>,
    /// The problems it leaves: a gift whose furni cannot be told (an `@` reference to an offer without furni ids),
    /// or a page left hidden because another club gift page is in use already.
    pub left: usize,
}

/// The fix of [`club_gift_problems`]: an ignored page is made visible, enabled and open to every rank, but only when no
/// club gift page is in use (the first by id; a second page would only show the gifts twice); a gift's HC days that
/// are not a number become 0, which the emulator reads already; a gift becomes its first furni, one of it (that of the
/// offer an `@` names); a gift's price becomes 0.
pub fn club_gift_fix(catalog: &Catalog) -> ClubGiftFix {
    let mut fix = ClubGiftFix::default();
    let problems = club_gift_problems(catalog);
    let pages = catalog_admin::club_gift_pages(&catalog.pages);
    let in_use = pages.iter().any(|p| catalog_admin::club_gift_page_problem(p).is_none());
    let mut fixed_page = in_use;
    for page in pages.iter().filter(|p| problems.iter().any(|x| x.kind == Kind::ClubGiftPageIgnored && x.id == p.id)) {
        if fixed_page {
            fix.left += 1;
            continue;
        }
        fixed_page = true;
        fix.pages.push(Page { visible: true, enabled: true, min_rank: page.min_rank.min(1), ..(*page).clone() });
    }
    let offers: HashMap<i64, &Offer> = catalog.offers.iter().map(|o| (o.id, o)).collect();
    // The first plain furni id of item_ids, following an `@` to the offer it names (once).
    let first_furni = |items: &str| -> Option<i64> {
        let plain = |items: &str| items.split(';').map(str::trim).find_map(|t| t.split(':').next().and_then(|id| id.trim().parse::<i64>().ok()).filter(|id| *id > 0));
        let first = items.split(';').map(str::trim).find(|t| !t.is_empty())?;
        match first.strip_prefix('@') {
            Some(_) => crate::bundle_admin::parse(first).and_then(|e| e.first().copied()).and_then(|e| offers.get(&e.id())).and_then(|o| plain(&o.item_ids)),
            None => plain(items),
        }
    };
    let mut ids: Vec<i64> = problems.iter().filter(|p| p.kind != Kind::ClubGiftPageIgnored).map(|p| p.id).collect();
    ids.sort_unstable();
    ids.dedup();
    for id in ids {
        let Some(offer) = offers.get(&id) else { continue };
        let mut gift = (*offer).clone();
        for problem in problems.iter().filter(|p| p.id == id && p.kind != Kind::ClubGiftPageIgnored) {
            match problem.kind {
                Kind::ClubGiftDaysInvalid => gift.extradata = "0".into(),
                Kind::ClubGiftPriced => {
                    gift.cost_credits = 0;
                    gift.cost_points = 0;
                }
                Kind::ClubGiftNotOneFurni => match first_furni(&gift.item_ids) {
                    Some(furni) => gift.item_ids = furni.to_string(),
                    None => fix.left += 1,
                },
                _ => {}
            }
        }
        if gift != **offer {
            fix.offers.push(gift);
        }
    }
    fix
}

/// Marks the problems of the club gift pages and their gifts, with each gift's HC days, so the list can sort them
/// together (the emulator's own problems and the files of a gift's furni too).
pub fn mark_club_gifts(cat: Catalogue, catalog: &Catalog, problems: &mut [Problem]) {
    if cat != Catalogue::Normal {
        return;
    }
    let pages: HashSet<i64> = catalog_admin::club_gift_pages(&catalog.pages).iter().map(|p| p.id).collect();
    if pages.is_empty() {
        return;
    }
    let gifts: HashMap<i64, i64> = catalog.offers.iter().filter(|o| pages.contains(&o.page_id)).map(|o| (o.id, catalog_admin::club_gift_days(&o.extradata))).collect();
    for problem in problems.iter_mut().filter(|p| p.cat == cat) {
        if problem.kind.is_page() {
            problem.club_gift = pages.contains(&problem.id);
        } else if let Some(days) = gifts.get(&problem.id) {
            problem.club_gift = true;
            problem.gift_days = *days;
        }
    }
}

fn int(value: Option<&SqlValue>) -> i64 {
    match value {
        Some(SqlValue::Int(v)) => *v,
        Some(SqlValue::UInt(v)) => *v as i64,
        Some(SqlValue::Text(t)) | Some(SqlValue::Decimal(t)) => t.trim().parse().unwrap_or(0),
        _ => 0,
    }
}

fn text(value: Option<&SqlValue>) -> String {
    match value {
        Some(SqlValue::Text(t)) => t.clone(),
        Some(SqlValue::Int(v)) => v.to_string(),
        _ => String::new(),
    }
}

/// Reads one catalogue for the check.
pub async fn load_catalog(session: &SqlSession, database: &str, cat: Catalogue) -> Result<Catalog> {
    let pages = catalog_admin::load_pages(session, database, cat).await?;
    let offers = catalog_admin::load_all_offers(session, database, cat).await?;
    let db = quote(database);
    let mut catalog = Catalog { pages, offers, ..Catalog::default() };
    if cat == Catalogue::Normal {
        // Older databases may miss these columns: then there is nothing to check.
        if let Ok(rows) = session.select(&format!("SELECT id, includes FROM {db}.catalog_pages WHERE includes <> ''"), Vec::new()).await {
            catalog.includes = rows.iter().map(|r| (int(r.first()), text(r.get(1)))).collect();
        }
        if let Ok(rows) = session.select(&format!("SELECT id, song_id FROM {db}.catalog_items WHERE catalog_name LIKE 'SONG %'"), Vec::new()).await {
            catalog.songs = rows.iter().map(|r| (int(r.first()), int(r.get(1)))).collect();
        }
    }
    Ok(catalog)
}

/// The furni ids and the currencies the hotel uses (as the emulator reads them).
pub async fn load_reference(session: &SqlSession, database: &str) -> Result<Reference> {
    let db = quote(database);
    let furni = session.select(&format!("SELECT id FROM {db}.items_base"), Vec::new()).await?;
    let mut currencies: HashSet<i64> = HashSet::from([0]);
    if let Ok(rows) = session.select(&format!("SELECT DISTINCT type FROM {db}.users_currency"), Vec::new()).await {
        currencies.extend(rows.iter().map(|r| int(r.first())));
    }
    if let Ok(rows) = session.select(&format!("SELECT `value` FROM {db}.emulator_settings WHERE `key` LIKE '%points.type%'"), Vec::new()).await {
        currencies.extend(rows.iter().filter_map(|r| text(r.first()).trim().parse::<i64>().ok()));
    }
    Ok(Reference { furni: furni.iter().map(|r| int(r.first())).collect(), currencies })
}

/// The file names the server's furniture and icon folders hold, and whether each folder was there at all: a folder
/// that could not be read is not a folder without files, and the view says so instead of reporting every furni.
#[derive(Debug, Clone, Default)]
pub struct AssetFiles {
    pub furniture: HashSet<String>,
    pub icons: HashSet<String>,
    pub furniture_found: bool,
    pub icons_found: bool,
}

/// A folder's names in lower case, to look a name up in it: a server's file system may keep another case than the
/// name in items_base. Made once per check: comparing every offer with every file was billions of steps.
fn lowered(files: &HashSet<String>) -> HashSet<String> {
    files.iter().map(|f| f.to_lowercase()).collect()
}

/// The furni an offer sells whose bundle or icon the server does not have, one problem per furni: `value` is the file
/// to put in the folder. A furni no `items_base` row has is left to [`Kind::OfferItemMissing`], and a folder that was
/// not found reports nothing, so that an unreadable server never looks like an empty hotel.
pub fn asset_problems(cat: Catalogue, catalog: &Catalog, names: &HashMap<i64, String>, files: &AssetFiles) -> Vec<Problem> {
    let mut found = Vec::new();
    let furniture = lowered(&files.furniture);
    let icons = lowered(&files.icons);
    for offer in &catalog.offers {
        let mut problem = |kind: Kind, value: String| {
            found.push(Problem { kind, cat, id: offer.id, name: offer.catalog_name.clone(), value, club_gift: false, gift_days: 0 });
        };
        for token in offer.item_ids.split(';').filter(|t| !t.trim().is_empty()) {
            // '@1234' names another offer of this catalogue, whose own furni are checked on that offer.
            if token.trim().starts_with('@') {
                continue;
            }
            let Some(id) = token.trim().split(':').next().and_then(|p| p.trim().parse::<i64>().ok()) else { continue };
            let Some(item_name) = names.get(&id) else { continue };
            let bundles = crate::furni_import::bundle_file_names(item_name);
            if files.furniture_found && !bundles.iter().any(|b| furniture.contains(&b.to_lowercase())) {
                if let Some(first) = bundles.first() {
                    problem(Kind::OfferBundleMissing, first.clone());
                }
            }
            let icon = crate::furni_import::icon_file_name(item_name);
            if files.icons_found && !icons.contains(&icon.to_lowercase()) {
                problem(Kind::OfferIconMissing, icon);
            }
        }
    }
    mark_club_gifts(cat, catalog, &mut found);
    found
}

/// The `items_base` name of every furni id, which says the bundle and icon files it needs.
pub async fn load_item_names(session: &SqlSession, database: &str) -> Result<HashMap<i64, String>> {
    let rows = session.select(&format!("SELECT id, item_name FROM {}.items_base", quote(database)), Vec::new()).await?;
    Ok(rows.iter().map(|r| (int(r.first()), text(r.get(1)))).collect())
}

/// Reads what [`list_assets_in`] printed: a section per folder, opened by its marker, whose first line is '+' when the
/// folder is there. No '+' means the folder itself was not found, which is not a folder without files.
fn parse_assets(output: &str) -> AssetFiles {
    let mut files = AssetFiles::default();
    let mut section: Option<bool> = None;
    for line in output.lines().map(str::trim).filter(|l| !l.is_empty()) {
        match line {
            "== furniture" => section = Some(true),
            "== icons" => section = Some(false),
            "+" => match section {
                Some(true) => files.furniture_found = true,
                Some(false) => files.icons_found = true,
                None => {}
            },
            name => match section {
                Some(true) => {
                    files.furniture.insert(name.to_string());
                }
                Some(false) => {
                    files.icons.insert(name.to_string());
                }
                None => {}
            },
        }
    }
    files
}

/// The file names of the two folders, as the server has them. A folder that is not there prints its marker and nothing
/// else, so that it is told apart from an empty one; neither is an error.
pub async fn list_assets_in(server: &dyn Server, furniture: &str, icons: &str) -> Result<AssetFiles> {
    let mut script = String::new();
    for (marker, folder) in [("furniture", furniture), ("icons", icons)] {
        let folder = shell_quote(folder);
        script.push_str(&format!("echo '== {marker}'
[ -d {folder} ] && {{ echo '+'; find {folder} -maxdepth 1 -type f -printf '%f\\n' 2>/dev/null; }}
"));
    }
    script.push_str("true");
    Ok(parse_assets(&server.run_as_root(&script).await?.output))
}

/// [`list_assets_in`] on the folders this server's gamedata layout gives (Settings -> Gamedata layout), which may keep
/// either of them outside gamedata.
pub async fn list_assets(server: &dyn Server) -> Result<AssetFiles> {
    list_assets_in(server, &crate::octane::gamedata_path("furniture"), &crate::octane::gamedata_path("icons")).await
}

/// The problems of both catalogues.
pub async fn check(session: &SqlSession, database: &str) -> Result<Vec<Problem>> {
    let reference = load_reference(session, database).await?;
    let mut found = Vec::new();
    for cat in [Catalogue::Normal, Catalogue::Builders] {
        match load_catalog(session, database, cat).await {
            Ok(catalog) => found.extend(problems(cat, &catalog, &reference)),
            // A hotel without the Builders Club tables has nothing to check there.
            Err(_) if cat == Catalogue::Builders => {}
            Err(error) => return Err(error),
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(id: i64, parent_id: i64, order_num: i64, visible: bool) -> Page {
        Page { id, parent_id, order_num, visible, layout: "default_3x3".into(), caption: format!("Page {id}"), ..Page::default() }
    }

    fn offer(id: i64, page_id: i64, item_ids: &str) -> Offer {
        Offer { id, page_id, item_ids: item_ids.into(), amount: 1, catalog_name: format!("offer_{id}"), ..Offer::default() }
    }

    fn kinds(found: &[Problem]) -> Vec<(Kind, i64)> {
        let mut kinds: Vec<(Kind, i64)> = found.iter().map(|p| (p.kind, p.id)).collect();
        kinds.sort();
        kinds
    }

    /// Both folders read, holding these names.
    fn found(furniture: &[&str], icons: &[&str]) -> AssetFiles {
        AssetFiles {
            furniture: furniture.iter().map(|f| f.to_string()).collect(),
            icons: icons.iter().map(|f| f.to_string()).collect(),
            furniture_found: true,
            icons_found: true,
        }
    }

    #[test]
    fn a_furni_without_its_bundle_is_a_problem_of_its_own() {
        let catalog = Catalog { offers: vec![offer(1, 10, "1;2")], ..Catalog::default() };
        let names = HashMap::from([(1, "chair".to_string()), (2, "table".to_string())]);
        let problems = asset_problems(Catalogue::Normal, &catalog, &names, &found(&["chair.hab"], &[]));
        assert!(problems.iter().any(|p| p.kind == Kind::OfferBundleMissing && p.value == "table.hab"));
        assert!(!problems.iter().any(|p| p.kind == Kind::OfferBundleMissing && p.value.starts_with("chair")));
    }

    #[test]
    fn a_furni_that_is_not_in_items_base_is_left_to_the_other_check() {
        let catalog = Catalog { offers: vec![offer(1, 10, "7")], ..Catalog::default() };
        let problems = asset_problems(Catalogue::Normal, &catalog, &HashMap::new(), &found(&[], &[]));
        assert!(problems.is_empty());
    }

    #[test]
    fn a_nitro_bundle_counts_and_every_colour_needs_its_icon() {
        let catalog = Catalog { offers: vec![offer(1, 10, "1")], ..Catalog::default() };
        let names = HashMap::from([(1, "rare_dragonlamp*4".to_string())]);
        let problems = asset_problems(Catalogue::Normal, &catalog, &names, &found(&["rare_dragonlamp.nitro"], &[]));
        assert_eq!(problems.iter().filter(|p| p.kind == Kind::OfferBundleMissing).count(), 0);
        assert!(problems.iter().any(|p| p.kind == Kind::OfferIconMissing && p.value == "rare_dragonlamp_4_icon.png"));
    }

    #[test]
    fn a_folder_that_was_not_found_is_not_a_folder_without_files() {
        // '+' is what says the folder is there; the marker alone is printed either way.
        let read = parse_assets("== furniture\n+\nchair.hab\n== icons\n+\n");
        assert!(read.furniture_found, "the furniture folder was there");
        assert!(read.icons_found, "the icons folder was there, holding nothing");
        assert!(read.icons.is_empty());
        let read = parse_assets("== furniture\n+\nchair.hab\n== icons\n");
        assert!(read.furniture_found && !read.icons_found, "the icons folder itself was not there");
    }

    #[test]
    fn club_gifts_are_checked_and_marked_with_their_days() {
        let gift_page = |id: i64, visible: bool, enabled: bool, min_rank: i64| Page { layout: catalog_admin::CLUB_GIFT_LAYOUT.into(), enabled, min_rank, ..page(id, -1, id, visible) };
        let gift = |id: i64, items: &str, days: &str, credits: i64| Offer { extradata: days.into(), cost_credits: credits, ..offer(id, 2, items) };
        let catalog = Catalog {
            pages: vec![Page { enabled: true, ..page(1, -1, 1, true) }, gift_page(2, true, true, 1), gift_page(3, false, true, 1), gift_page(4, true, true, 2)],
            offers: vec![
                gift(10, "5", "31", 0),
                gift(11, "5:1", "62", 0),
                gift(12, "5;6", "0", 0),
                gift(13, "5:2", "", 0),
                gift(14, "5", "a month", 0),
                gift(15, "5", "-1", 25),
                gift(16, "@10", "0", 0),
                Offer { cost_credits: 25, ..offer(20, 1, "5") },
            ],
            ..Catalog::default()
        };
        let found = problems(Catalogue::Normal, &catalog, &Reference::default());
        let gifts: Vec<(Kind, i64)> = kinds(&found).into_iter().filter(|(k, _)| k.code().starts_with("MANAGER_CLUB_GIFT")).collect();
        assert_eq!(
            gifts,
            [
                (Kind::ClubGiftPageIgnored, 3),
                (Kind::ClubGiftPageIgnored, 4),
                (Kind::ClubGiftDaysInvalid, 14),
                (Kind::ClubGiftDaysInvalid, 15),
                (Kind::ClubGiftNotOneFurni, 12),
                (Kind::ClubGiftNotOneFurni, 13),
                (Kind::ClubGiftNotOneFurni, 16),
                (Kind::ClubGiftPriced, 15),
            ],
            "an offer with a price on another page is no gift"
        );
        let value = |kind: Kind, id: i64| found.iter().find(|p| p.kind == kind && p.id == id).map(|p| p.value.clone()).unwrap();
        assert_eq!(value(Kind::ClubGiftPageIgnored, 3), "hidden");
        assert_eq!(value(Kind::ClubGiftPageIgnored, 4), "staff only");
        assert_eq!(value(Kind::ClubGiftPriced, 15), "25/0");
        // Every problem of a gift is marked, the emulator's own too, with the gift's days.
        let mut more = vec![Problem { kind: Kind::OfferIconMissing, cat: Catalogue::Normal, id: 11, name: String::new(), value: String::new(), club_gift: false, gift_days: 0 }];
        more.push(Problem { id: 20, ..more[0].clone() });
        more.push(Problem { cat: Catalogue::Builders, ..more[0].clone() });
        mark_club_gifts(Catalogue::Normal, &catalog, &mut more);
        assert_eq!(more.iter().map(|p| (p.club_gift, p.gift_days)).collect::<Vec<_>>(), [(true, 62), (false, 0), (false, 0)]);
        assert!(found.iter().filter(|p| p.kind == Kind::ClubGiftPageIgnored).all(|p| p.club_gift));
        assert!(Kind::ClubGiftPriced.is_manager() && Kind::ClubGiftPageIgnored.is_page() && !Kind::ClubGiftPriced.is_page());
        // The Builders Club has no club gifts.
        assert!(problems(Catalogue::Builders, &catalog, &Reference::default()).iter().all(|p| !p.kind.code().starts_with("MANAGER_CLUB_GIFT") && !p.club_gift));
    }

    #[test]
    fn the_club_gift_fix_makes_each_gift_one_free_furni_and_one_page_usable() {
        let gift_page = |id: i64, visible: bool, min_rank: i64| Page { layout: catalog_admin::CLUB_GIFT_LAYOUT.into(), enabled: true, min_rank, ..page(id, -1, id, visible) };
        let gift = |id: i64, items: &str, days: &str, credits: i64| Offer { extradata: days.into(), cost_credits: credits, ..offer(id, 2, items) };
        let mut catalog = Catalog {
            pages: vec![gift_page(2, false, 1), gift_page(3, true, 4)],
            offers: vec![
                gift(10, "5", "31", 0),
                gift(11, "7:3;8", "a month", 0),
                Offer { cost_points: 10, ..gift(12, "@20", "0", 25) },
                gift(13, "@99", "0", 0),
                offer(20, 1, "9:2"),
            ],
            ..Catalog::default()
        };
        let fix = club_gift_fix(&catalog);
        // Neither page is in use: the first becomes usable, the second stays (it would show the gifts twice).
        assert_eq!(fix.pages.iter().map(|p| (p.id, p.visible, p.enabled, p.min_rank)).collect::<Vec<_>>(), [(2, true, true, 1)]);
        let gifts: Vec<(i64, &str, &str, i64, i64)> = fix.offers.iter().map(|o| (o.id, o.item_ids.as_str(), o.extradata.as_str(), o.cost_credits, o.cost_points)).collect();
        assert_eq!(gifts, [(11, "7", "0", 0, 0), (12, "9", "0", 0, 0)], "@20 is offer 20's furni; gift 10 is fine");
        assert_eq!(fix.left, 2, "page 3, and @99 names no offer");
        // A page in use already: the hidden one is left alone.
        catalog.pages.push(gift_page(4, true, 1));
        let fix = club_gift_fix(&catalog);
        assert!(fix.pages.is_empty());
        assert_eq!(fix.left, 3);
        // After the fix, only what it leaves is found.
        let fixed = Catalog {
            pages: catalog.pages.iter().map(|p| club_gift_fix(&catalog).pages.into_iter().find(|f| f.id == p.id).unwrap_or_else(|| p.clone())).collect(),
            offers: catalog.offers.iter().map(|o| fix.offers.iter().find(|f| f.id == o.id).cloned().unwrap_or_else(|| o.clone())).collect(),
            ..Catalog::default()
        };
        assert_eq!(kinds(&club_gift_problems(&fixed)), [(Kind::ClubGiftPageIgnored, 2), (Kind::ClubGiftPageIgnored, 3), (Kind::ClubGiftNotOneFurni, 13)]);
    }

    #[test]
    fn the_manager_codes_are_its_own() {
        assert!(Kind::OfferBundleMissing.is_manager() && !Kind::OfferPageMissing.is_manager());
        assert!(Kind::OfferBundleMissing.code().starts_with("MANAGER_"));
    }

    #[test]
    fn a_healthy_catalogue_has_no_problems() {
        let catalog = Catalog { pages: vec![page(1, -1, 1, true), page(2, 1, 1, true)], offers: vec![offer(10, 2, "5;6:2")], ..Catalog::default() };
        let reference = Reference { furni: HashSet::from([5, 6]), currencies: HashSet::from([0]) };
        assert!(problems(Catalogue::Normal, &catalog, &reference).is_empty());
    }

    /// Polaris' bundle references: `@id` names another offer, which must exist in the same catalogue.
    #[test]
    fn bundle_references_must_name_an_offer() {
        let catalog = Catalog { pages: vec![page(1, -1, 1, true)], offers: vec![offer(10, 1, "5"), offer(11, 1, "@10;@10:2;5:3"), offer(12, 1, "@99;@x")], ..Catalog::default() };
        let reference = Reference { furni: HashSet::from([5]), currencies: HashSet::from([0]) };
        let found = problems(Catalogue::Normal, &catalog, &reference);
        assert_eq!(kinds(&found), vec![(Kind::OfferItemInvalid, 12), (Kind::OfferItemMissing, 12)]);
        assert!(found.iter().any(|p| p.value == "@99"));
    }

    #[test]
    fn finds_what_the_emulator_finds() {
        let mut odd = page(4, 1, 2, true);
        odd.layout = "frontpage4".into();
        let mut loop_a = page(7, 8, 1, false);
        loop_a.parent_id = 8;
        let loop_b = page(8, 7, 1, false);
        let catalog = Catalog {
            pages: vec![page(1, -1, 1, false), page(2, 1, 1, true), page(3, 1, 1, true), odd, page(5, 99, 1, true), loop_a, loop_b],
            offers: vec![
                offer(10, 2, "5"),
                offer(11, 42, "5"),
                offer(12, 2, "abc"),
                offer(13, 2, "77"),
                Offer { cost_points: 5, points_type: 103, ..offer(14, 2, "5") },
                Offer { limited_stack: 2, limited_sells: 5, ..offer(15, 2, "5") },
                Offer { amount: 0, ..offer(16, 2, "5") },
                Offer { catalog_name: "SONG test".into(), ..offer(17, 2, "5") },
            ],
            includes: HashMap::from([(2, "3;x;55".into())]),
            ..Catalog::default()
        };
        let reference = Reference { furni: HashSet::from([5]), currencies: HashSet::from([0, 5]) };
        let found = problems(Catalogue::Normal, &catalog, &reference);
        let k = kinds(&found);
        for expected in [
            (Kind::PageParentMissing, 5),
            (Kind::PageLayoutUnknown, 4),
            (Kind::PageOrderTwice, 2),
            (Kind::PageOrderTwice, 3),
            (Kind::PageIncludeInvalid, 2),
            (Kind::PageIncludeMissing, 2),
            (Kind::PageUnreachable, 2),
            (Kind::PageCycle, 7),
            (Kind::PageCycle, 8),
            (Kind::OfferPageMissing, 11),
            (Kind::OfferItemInvalid, 12),
            (Kind::OfferItemMissing, 13),
            (Kind::OfferCurrencyUnknown, 14),
            (Kind::OfferLimitedBelowSales, 15),
            (Kind::OfferPriceInvalid, 16),
            (Kind::OfferSongMissing, 17),
        ] {
            assert!(k.contains(&expected), "{expected:?} not in {k:?}");
        }
        assert!(!k.iter().any(|(_, id)| *id == 10), "offer 10 is fine");
        assert_eq!(k.iter().filter(|(kind, _)| *kind == Kind::PageCycle).count(), 2);
    }
}
