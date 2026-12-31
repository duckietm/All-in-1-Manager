//! The catalogue explorer: the hotel catalogue as the game shows it (root pages as tabs, the page tree with its
//! icons, the furni of a page as a grid with an info box), in two windows side by side. Furni are dragged like files:
//! onto another window, a page in a tree, or before another furni (to reorder); with Ctrl held they are copied. Every
//! drop is saved at once (one transaction, `catalog_admin::place_offers`) and can be undone; **Publish** makes the
//! emulator load the catalogue again. The icons come from the downloaded assets (Habbo and the Nitro retro profiles).

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use aio_remote::catalog_admin::{self, Catalogue, FieldKind, Furni, FurniColumn, Offer, Page, PageUndo, PlaceUndo};
use aio_remote::sql_session::SqlSession;
use aio_remote::Server;
use eframe::egui::{self, Color32, CornerRadius, RichText, Sense, Stroke};
use parking_lot::Mutex;

use super::multi_sort;
use super::sql_editor::login::{self, Outcome, Prompt};
use crate::gui::dialogs::Choice;
use crate::gui::image_loader::{ImageLoader, Source, State as LoadState};
use crate::gui::theme::Palette;
use crate::gui::{widgets, Page as AppPage, Request, Shared, View};
use crate::i18n::{t, tf};

/// The game's catalogue colours: the same in the light and the dark theme, as in the client.
mod game {
    use std::cell::Cell;

    use eframe::egui::Color32;

    thread_local! {
        /// Drawing the Builders Club warehouse: its colours (orange and dark teal) instead of the catalogue's blue.
        // Clippy 1.99 asks for the `const` that is already there.
        #[allow(clippy::missing_const_for_thread_local)]
        static WAREHOUSE: Cell<bool> = const { Cell::new(false) };
    }

    /// Which colours the explorer drawn next uses.
    pub fn set_builders(on: bool) {
        WAREHOUSE.with(|b| b.set(on));
    }

    fn pick(normal: Color32, builders: Color32) -> Color32 {
        if WAREHOUSE.with(Cell::get) {
            builders
        } else {
            normal
        }
    }

    /// The window's title bar.
    pub fn title() -> Color32 {
        pick(Color32::from_rgb(30, 114, 149), Color32::from_rgb(28, 74, 96))
    }
    /// The line under the title bar: orange in the warehouse.
    pub fn title_dark() -> Color32 {
        pick(Color32::from_rgb(21, 85, 112), Color32::from_rgb(243, 156, 18))
    }
    /// Selection outlines, the Without offer tab, focus.
    pub fn accent() -> Color32 {
        pick(Color32::from_rgb(30, 114, 149), Color32::from_rgb(226, 132, 10))
    }
    /// The open page in the tree, and its text.
    pub fn active() -> Color32 {
        pick(Color32::from_rgb(30, 114, 149), Color32::from_rgb(245, 166, 35))
    }
    pub fn active_text() -> Color32 {
        pick(Color32::WHITE, Color32::from_rgb(40, 24, 0))
    }
    pub fn tab() -> Color32 {
        pick(Color32::from_rgb(200, 210, 218), Color32::from_rgb(226, 214, 192))
    }
    pub fn tab_hover() -> Color32 {
        pick(Color32::from_rgb(218, 226, 232), Color32::from_rgb(240, 229, 208))
    }
    pub fn nav_hover() -> Color32 {
        pick(Color32::from_rgb(222, 236, 245), Color32::from_rgb(253, 235, 200))
    }
    pub fn page_bar() -> Color32 {
        pick(Color32::from_rgb(213, 226, 236), Color32::from_rgb(246, 231, 201))
    }
    pub fn tile_selected() -> Color32 {
        pick(Color32::from_rgb(222, 238, 249), Color32::from_rgb(253, 236, 200))
    }

    pub const FRAME: Color32 = Color32::from_rgb(40, 40, 40);
    pub const BODY: Color32 = Color32::from_rgb(234, 234, 234);
    pub const NAV: Color32 = Color32::WHITE;
    pub const TILE: Color32 = Color32::from_rgb(205, 211, 217);
    pub const TILE_EDGE: Color32 = Color32::from_rgb(182, 190, 197);
    pub const TEXT: Color32 = Color32::from_rgb(30, 30, 30);
    pub const MUTED: Color32 = Color32::from_rgb(110, 116, 122);
    pub const HIDDEN: Color32 = Color32::from_rgb(150, 150, 150);
    pub const CREDITS: Color32 = Color32::from_rgb(245, 197, 24);
    pub const DUCKETS: Color32 = Color32::from_rgb(196, 112, 220);
    pub const DIAMONDS: Color32 = Color32::from_rgb(91, 192, 235);
    pub const DROP: Color32 = Color32::from_rgb(255, 140, 0);
    pub const BUILDERS: Color32 = Color32::from_rgb(242, 160, 30);
}

const TILE: f32 = 58.0;

/// The room under a catalogue tile for its price: two lines, for an offer with credits and points.
const PRICE_HEIGHT: f32 = 30.0;
/// The window's tab of the furni no offer sells (not a page id: those are positive).
const UNOFFERED: i64 = i64::MIN;
/// The most unoffered furni shown at once (the search narrows it).
const UNOFFERED_SHOWN: usize = 400;
const NAV_WIDTH: f32 = 200.0;
const ROW: f32 = 24.0;

#[derive(Default, Clone)]
struct Status {
    text: String,
    error: bool,
}

/// One catalogue window.
#[derive(Default, Clone)]
struct Pane {
    /// The root page whose tab is open.
    root: Option<i64>,
    page: Option<i64>,
    expanded: HashSet<i64>,
    /// The offers selected (ids), and the one a Shift-click counts from.
    selected: Vec<i64>,
    anchor: Option<i64>,
    search: String,
    /// The Without offer tab: the furni selected (items_base ids) and the search.
    furni_selected: Vec<i64>,
    furni_search: String,
    /// What the furni search found last: for that search and that list, the ids in the list's order.
    /// Searching thousands of furni each frame (twice) was the tab's cost while dragging.
    furni_found: Option<(String, Arc<Vec<Furni>>, Arc<Vec<i64>>)>,
    /// The search of the open page's offers: the ones it finds can be selected at once, the others are dimmed.
    offer_search: String,
}

/// The page text translator: the language, which text columns, and whether it is busy.
struct Translator {
    language: String,
    columns: Vec<(String, bool)>,
    busy: bool,
    error: Option<String>,
}

#[derive(Default)]
struct State {
    /// The normal catalogue or the Builders Club warehouse (`catalog_pages_bc`, `catalog_items_bc`).
    cat: Catalogue,
    /// The page text translator (Google Translate, as Octane's page editor).
    translator: Option<Translator>,
    generation: u64,
    session: Option<Arc<SqlSession>>,
    session_for: Option<usize>,
    opening: bool,
    prompt: Option<Prompt>,
    /// The furni editor (right-click on a furni), and the items_base columns once read.
    editor: Option<Editor>,
    /// The image picker over the editor (icon_image, page_headline ...), the files of the server's
    /// c_images/catalogue (None until read), and the files fetched from it for their preview (None: could not be).
    picker: Option<Picker>,
    /// The HTML editor of a page text (page_text1 ...).
    html: Option<HtmlEditor>,
    /// The page builder (a new page with an offer per furni of a furni line).
    builder: Option<Builder>,
    /// The window the pointer was last over (0 or 1): Ctrl+V pastes onto its page.
    pointer_pane: Option<usize>,
    /// The offers copied (Copy, Ctrl+C), for this connection: Paste puts a copy of them on a page.
    clipboard: Option<OfferClipboard>,
    /// The selection that goes to another page, while the page picker is open.
    move_offers: Option<MoveOffers>,
    /// The selection whose prices, amount and HC change together, while that window is open.
    offer_change: Option<OfferChangeForm>,
    /// The offers the sort window sorts, while it is open.
    sort_form: Option<SortForm>,
    /// The keys the sort window chose last, for the next time it opens.
    last_sort: Option<OfferSort>,
    /// The page whose pages (under it) are being sorted, and the keys; and the keys chosen last.
    page_sort_form: Option<(i64, PageSort)>,
    last_page_sort: Option<PageSort>,
    /// The page a new chat style offer goes on, and its price (credits, points, points type), while one is chosen.
    chat_style_picker: Option<(i64, (i64, i64, i64))>,
    /// The habbicon picker of a page, while it is open.
    habbicon_picker: Option<HabbiconPicker>,
    /// The price a furni dragged from Without offer gets: credits, points, points type.
    new_price: (i64, i64, i64),
    /// The furni search of the offer editor (to add furni to a bundle): the text and what it found.
    furni_search: String,
    furni_results: Vec<Furni>,
    catalogue_files: Option<Vec<String>>,
    listing: bool,
    fetched: HashMap<String, Option<Arc<Vec<u8>>>>,
    /// The server images on screen this frame that still have to be fetched (newest view first), and whether the
    /// fetcher runs: it takes them from here, so what was scrolled past is never fetched.
    fetch_wanted: Vec<String>,
    fetch_running: bool,
    /// The files that could not be fetched, and from when they may be asked for again.
    fetch_failed: HashMap<String, Instant>,
    /// The columns of each table edited so far (items_base, catalog_items).
    columns: HashMap<&'static str, Vec<FurniColumn>>,
    login_visible: bool,
    database: String,
    subtitle: String,
    /// Set with [`State::set_pages`], which builds the index the tree reads every frame.
    pages: Vec<Page>,
    page_index: PageIndex,
    /// Each page's offers, in the order the catalogue shows them; pages being read.
    offers: HashMap<i64, Vec<Offer>>,
    loading: HashSet<i64>,
    /// The furni of the offers (by items_base id), and the ids asked for already.
    furni: HashMap<i64, Furni>,
    /// The names of the server's furnidata (FurnitureData.json), by lower-case class name: shown for a furni whose
    /// items_base public_name is only its class name (furni imported without a name, such as new Wired boxes).
    furnidata_names: Arc<HashMap<String, String>>,
    /// The hotel's chat styles (chat_bubbles), read once per login.
    chat_styles: Arc<ChatStyles>,
    /// The habbicons the loaded offers sell: offer id -> habbicon_id.
    habbicons: Arc<HashMap<i64, i64>>,
    furni_asked: HashSet<i64>,
    panes: [Pane; 2],
    two: bool,
    busy: bool,
    unpublished: bool,
    undo: Option<Undo>,
    /// The furni no offer sells (None until the Without offer tab is opened), and whether they are being read.
    /// Shared: the tab draws from it every frame without copying it.
    unoffered: Option<Arc<Vec<Furni>>>,
    unoffered_loading: bool,
    status: Status,
    sample: bool,
}

/// Positions in `State::pages`: by id, the children of each page and the roots, each in the catalogue's order.
#[derive(Default)]
struct PageIndex {
    by_id: HashMap<i64, usize>,
    children: HashMap<i64, Vec<usize>>,
    roots: Vec<usize>,
}

impl PageIndex {
    fn of(pages: &[Page]) -> Self {
        let by_id: HashMap<i64, usize> = pages.iter().enumerate().map(|(i, p)| (p.id, i)).collect();
        let order = |&i: &usize| (pages[i].order_num, pages[i].id);
        let mut children: HashMap<i64, Vec<usize>> = HashMap::new();
        let mut roots = Vec::new();
        for (i, page) in pages.iter().enumerate() {
            if page.parent_id <= 0 || !by_id.contains_key(&page.parent_id) {
                roots.push(i);
            }
            if page.parent_id != page.id {
                children.entry(page.parent_id).or_default().push(i);
            }
        }
        roots.sort_by_key(order);
        for list in children.values_mut() {
            list.sort_by_key(order);
        }
        PageIndex { by_id, children, roots }
    }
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
        *self = State { generation: self.generation, two: true, new_price: NEW_PRICE, cat: self.cat, ..State::default() };
    }

    /// Whether a server image is to be asked for: not fetched yet, nor failed a moment ago.
    fn may_fetch(&self, file: &str, now: Instant) -> bool {
        !self.fetched.contains_key(file) && self.fetch_failed.get(file).is_none_or(|from| *from <= now)
    }

    /// Keeps what came of asking for a server image ([`fetch_outcome`]).
    fn keep_fetched(&mut self, file: String, outcome: Option<Option<Arc<Vec<u8>>>>, now: Instant) {
        match outcome {
            Some(bytes) => {
                self.fetch_failed.remove(&file);
                self.fetched.insert(file, bytes);
            }
            None => {
                self.fetch_failed.insert(file, now + FETCH_RETRY);
            }
        }
    }

    /// The pages, and the index of them: every row of the tree looks up its page and children each frame.
    fn set_pages(&mut self, pages: Vec<Page>) {
        self.page_index = PageIndex::of(&pages);
        self.pages = pages;
    }

    fn page(&self, id: i64) -> Option<&Page> {
        self.page_index.by_id.get(&id).map(|&i| &self.pages[i])
    }

    /// Root pages: parent -1 (or a parent that is not there), in the catalogue's order.
    fn roots(&self) -> Vec<&Page> {
        self.page_index.roots.iter().map(|&i| &self.pages[i]).collect()
    }

    fn children(&self, id: i64) -> Vec<&Page> {
        self.page_index.children.get(&id).map(|list| list.iter().map(|&i| &self.pages[i]).collect()).unwrap_or_default()
    }

    /// The path of captions down to `id`.
    fn path(&self, id: i64) -> Vec<String> {
        let mut path = Vec::new();
        let mut at = Some(id);
        while let Some(page) = at.and_then(|i| self.page(i)) {
            path.insert(0, page.caption.clone());
            at = (page.parent_id > 0 && page.parent_id != page.id && path.len() < 12).then_some(page.parent_id);
        }
        path
    }

    /// The root page `id` sits under.
    fn root_of(&self, id: i64) -> i64 {
        let mut at = id;
        for _ in 0..12 {
            match self.page(at) {
                Some(page) if page.parent_id > 0 && self.page(page.parent_id).is_some() => at = page.parent_id,
                _ => break,
            }
        }
        at
    }
}

/// One furni's items_base row being edited: each column's value as loaded and as typed (None / ticked: NULL).
struct Editor {
    /// items_base (a furni) or catalog_items (an offer).
    table: &'static str,
    id: i64,
    /// The furni whose icon the window shows, and the page whose offers are read again after a save.
    furni: Option<i64>,
    page: Option<i64>,
    /// Read from the database (None until it is).
    original: Option<Vec<Option<String>>>,
    values: Vec<String>,
    nulls: Vec<bool>,
    saving: bool,
    status: Status,
}

impl Editor {
    /// Every column with its value as typed (None: NULL), for the row's rules.
    fn row(&self, columns: &[FurniColumn]) -> Vec<(String, Option<String>)> {
        columns
            .iter()
            .enumerate()
            .filter(|(i, _)| *i < self.values.len())
            .map(|(i, c)| (c.name.clone(), (!self.nulls[i]).then(|| self.values[i].trim().to_string())))
            .collect()
    }

    /// The first rule of Octane's catalogue admin the row breaks, in words.
    /// `styles`: an offer chat_bubbles links to a chat style is sold without furni.
    fn row_problem(&self, columns: &[FurniColumn], pages: &[Page], styles: &ChatStyles) -> Option<String> {
        let linked = self.table == "catalog_items" && self.id > 0 && styles.by_offer.contains_key(&self.id);
        catalog_admin::row_problem_of(self.table, self.id, &self.row(columns), pages, linked).map(|p| row_problem_text(&p))
    }

    /// The columns whose value differs from what was loaded.
    fn changes(&self, columns: &[FurniColumn]) -> Vec<(String, Option<String>)> {
        let Some(original) = &self.original else { return Vec::new() };
        columns
            .iter()
            .enumerate()
            .filter(|(i, c)| c.name != "id" && *i < self.values.len())
            .filter_map(|(i, c)| {
                let now = if self.nulls[i] { None } else { Some(self.values[i].trim().to_string()) };
                (now != original[i]).then(|| (c.name.clone(), now))
            })
            .collect()
    }
}

/// The table behind the editor's name for it: the `_bc` tables in the Builders Club explorer.
fn real_table(cat: Catalogue, table: &'static str) -> &'static str {
    match table {
        "catalog_pages" => cat.pages_table(),
        "catalog_items" => cat.items_table(),
        other => other,
    }
}

/// The picker of one editor field: a page icon (icon_image: its number) or a catalogue image (page_headline ...: its
/// name without .gif, as the client adds that).
struct Picker {
    column: usize,
    icon: bool,
    search: String,
}

/// What a new offer costs at first: 3 credits, as on the Catalogue page.
const NEW_PRICE: (i64, i64, i64) = (3, 0, 0);

/// The page builder: under which page, its name, the class name prefix, only furni without an offer, the price, and
/// the furni found (None until Find furni).
struct Builder {
    parent: i64,
    caption: String,
    prefix: String,
    only_new: bool,
    price: (i64, i64, i64),
    found: Option<Vec<Furni>>,
}

/// The HTML editor of one page text: the text as typed and the selection (characters) the toolbar wraps.
struct HtmlEditor {
    column: usize,
    text: String,
    selection: (usize, usize),
}

/// The catalog_pages columns that hold a catalogue image, and whether it is the page icon.
fn image_column(name: &str) -> Option<bool> {
    match name {
        "icon_image" => Some(true),
        "page_headline" | "page_teaser" | "page_special" => Some(false),
        _ => None,
    }
}

/// A furni as the windows show it: an items_base public_name that is empty, the class name itself or Habbo's
/// "<class> name" placeholder gives way to the furnidata's name. Only what is shown changes: items_base stays.
fn named(mut furni: Furni, names: &HashMap<String, String>) -> Furni {
    name_furni(&mut furni, names);
    furni
}

fn name_furni(furni: &mut Furni, names: &HashMap<String, String>) {
    let own = furni.public_name.trim();
    let placeholder = own.is_empty() || own.eq_ignore_ascii_case(&furni.item_name) || own.eq_ignore_ascii_case(&format!("{} name", furni.item_name));
    if placeholder {
        if let Some(name) = names.get(&furni.item_name.to_lowercase()) {
            furni.public_name = name.clone();
        }
    }
}

/// The furnidata's names by lower-case class name, without Habbo's "<class> name" placeholders.
fn furnidata_names(text: &str) -> HashMap<String, String> {
    let Ok(data) = aio_catalog_rip::furnidata::Furnidata::parse(text) else { return HashMap::new() };
    data.entries
        .values()
        .filter_map(|entry| {
            let class = entry.get("classname")?.as_str()?.trim();
            let name = entry.get("name")?.as_str()?.trim();
            // Exactly the class name: "Throne" for throne is a name.
            let placeholder = name.is_empty() || name == class || name == format!("{class} name");
            (!placeholder).then(|| (class.to_lowercase(), name.to_string()))
        })
        .collect()
}

/// The key of a furni icon among the server files fetched (the rest are files of c_images/catalogue).
const ICON_KEY: &str = "icons/";

/// The key of a currency icon among the server files fetched: the hotel's gamedata images/wallet/<type>.png, which
/// the client shows next to a price (-1 credits, 0 duckets, 5 diamonds, ...).
const WALLET_KEY: &str = "wallet/";

/// The installer's own currency icons (Assets/images/wallet), for while the server's are not there.
const WALLET_ICONS: &[(i64, &[u8])] = &[
    (-1, include_bytes!("../../../../Assets/images/wallet/-1.png")),
    (0, include_bytes!("../../../../Assets/images/wallet/0.png")),
    (5, include_bytes!("../../../../Assets/images/wallet/5.png")),
];

/// The client's Habbo Club marker of a club_only offer (Octane's catalog/hc_small.png).
const HC_ICON: &[u8] = include_bytes!("../../assets/catalog/icons/hc_small.png");

/// The key of a chat bubble among the server files fetched: a bubble image of the Octane client
/// (src/assets/images/chat/chatbubbles).
const BUBBLE_KEY: &str = "bubbles/";
/// Octane's habbicon spritesheet and its map (public/habbicons/default).
const HABBICON_KEY: &str = "habbicons/";

/// Where a habbicon is on Octane's spritesheet (habbicons.json): its id, name and rectangle in pixels.
#[derive(Debug, Clone, PartialEq)]
struct HabbiconSprite {
    name: String,
    rect: [f32; 4],
}

/// The habbicons of habbicons.json by id.
fn habbicon_sprites(json: &[u8]) -> HashMap<i64, HabbiconSprite> {
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(json) else { return HashMap::new() };
    let number = |v: &serde_json::Value, k: &str| v.get(k).and_then(|n| n.as_f64());
    value
        .get("habbicons")
        .and_then(|h| h.as_array())
        .into_iter()
        .flatten()
        .filter_map(|h| {
            let id = h.get("id")?.as_i64()?;
            let rect = [number(h, "x")? as f32, number(h, "y")? as f32, number(h, "width")? as f32, number(h, "height")? as f32];
            Some((id, HabbiconSprite { name: h.get("name").and_then(|n| n.as_str()).unwrap_or_default().to_string(), rect }))
        })
        .collect()
}

/// The hotel's chat styles: the style each offer sells (chat_bubbles.catalog_item_id) and their names.
#[derive(Default)]
struct ChatStyles {
    by_offer: HashMap<i64, u32>,
    names: HashMap<u32, String>,
    /// Every row of chat_bubbles.
    rows: Vec<catalog_admin::ChatBubble>,
}

/// A chat style a new offer can sell: its number, the name its chat_bubbles row gets when it has none yet, the
/// built-in definition's overridable and talking-furni values, and the offer that sells it already (0: none).
#[derive(Debug, Clone, PartialEq)]
struct ChatStyleChoice {
    style: u32,
    name: String,
    overridable: bool,
    talking: bool,
    sold_by: i64,
}

/// The emulator's own styles no player can buy: normal, alert, bot, red, blue, fortune teller, staff, the guide and
/// rentable bots, Wired, ambassador, the unknown 39-53 and the Wired teams.
fn system_chat_style(style: u32) -> bool {
    matches!(style, 0..=4 | 8 | 23 | 30 | 31 | 34 | 37 | 39..=53 | 130..=133)
}

impl ChatStyles {
    /// The styles a new chat style offer may sell: the hotel's own (chat_bubbles) and the built-in purchasable ones,
    /// without the system styles, by number.
    fn choices(&self) -> Vec<ChatStyleChoice> {
        let mut list: Vec<ChatStyleChoice> = catalog_admin::SELLABLE_CHAT_STYLES
            .iter()
            .map(|(style, name, overridable, talking)| ChatStyleChoice { style: *style, name: name.to_string(), overridable: *overridable, talking: *talking, sold_by: 0 })
            .collect();
        for row in &self.rows {
            match list.iter_mut().find(|c| c.style == row.style) {
                Some(choice) => choice.sold_by = row.offer,
                None if !system_chat_style(row.style) => list.push(ChatStyleChoice { style: row.style, name: row.name.clone(), overridable: true, talking: false, sold_by: row.offer }),
                None => {}
            }
        }
        list.sort_by_key(|c| c.style);
        list
    }

    fn of(bubbles: Vec<catalog_admin::ChatBubble>) -> Self {
        let mut styles = ChatStyles { rows: bubbles.clone(), ..ChatStyles::default() };
        for bubble in bubbles {
            if bubble.offer > 0 {
                styles.by_offer.insert(bubble.offer, bubble.style);
            }
            if !bubble.name.trim().is_empty() {
                styles.names.insert(bubble.style, bubble.name.trim().to_string());
            }
        }
        styles
    }

    /// A style's name as the hotel's chat_bubbles has it, else the emulator's own, written as words ("DARK_YELLOW" ->
    /// "Dark yellow"); None for a style without a name.
    fn name(&self, style: u32) -> Option<String> {
        let name = self.names.get(&style).map(String::as_str).or_else(|| BUILT_IN_CHAT_STYLES.iter().find(|(s, _)| *s == style).map(|(_, n)| *n))?;
        let words = name.replace('_', " ").to_lowercase();
        let mut chars = words.chars();
        Some(chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default())
    }
}

/// The emulator's built-in chat styles (RoomChatMessageBubbles), for a style the hotel's chat_bubbles does not name.
const BUILT_IN_CHAT_STYLES: &[(u32, &str)] = &[
    (0, "NORMAL"), (1, "ALERT"), (2, "BOT"), (3, "RED"), (4, "BLUE"), (5, "YELLOW"), (6, "GREEN"), (7, "BLACK"),
    (8, "FORTUNE_TELLER"), (9, "ZOMBIE_ARM"), (10, "SKELETON"), (11, "LIGHT_BLUE"), (12, "PINK"), (13, "PURPLE"),
    (14, "DARK_YELLOW"), (15, "DARK_BLUE"), (16, "HEARTS"), (17, "ROSES"), (18, "UNUSED"), (19, "PIG"), (20, "DOG"),
    (21, "BLAZE_IT"), (22, "DRAGON"), (23, "STAFF"), (24, "BATS"), (25, "MESSENGER"), (26, "STEAMPUNK"), (27, "THUNDER"),
    (28, "PARROT"), (29, "PIRATE"), (30, "BOT_GUIDE"), (31, "BOT_RENTABLE"), (32, "SCARY_THING"), (33, "FRANK"),
    (34, "WIRED"), (35, "GOAT"), (36, "SANTA"), (37, "AMBASSADOR"), (38, "RADIO"), (130, "WIRED_TEAM_RED"),
    (131, "WIRED_TEAM_BLUE"), (132, "WIRED_TEAM_YELLOW"), (133, "WIRED_TEAM_GREEN"),
];

/// The chat style an offer sells: the one chat_bubbles.catalog_item_id links to it (by offer id), else for an offer
/// without furni the catalog_name `chat_style_<style>`, as the hotel's chat_styles_catalog.sql names them.
fn chat_style(offer: &Offer, styles: &ChatStyles) -> Option<u32> {
    if let Some(style) = styles.by_offer.get(&offer.id).filter(|_| offer.id > 0) {
        return Some(*style);
    }
    if first_furni(offer).is_some_and(|id| id > 0) {
        return None;
    }
    offer.catalog_name.trim().to_ascii_lowercase().strip_prefix("chat_style_")?.parse().ok()
}

/// The Octane client's picture of a chat style (the one its chat-style selector shows); a few styles share one.
fn bubble_file(style: u32) -> String {
    let file = match style {
        31 => 2,
        37 => 35,
        other => other,
    };
    format!("bubble_{file}.png")
}

/// How long a server image that could not be fetched (a lost connection, not a missing file) waits before it is asked
/// for again.
const FETCH_RETRY: Duration = Duration::from_secs(30);

/// What came of asking the server for a file: its bytes, None within when the server has no (usable) file of that name,
/// or None when it could not be asked, so it is worth asking again.
fn fetch_outcome(result: anyhow::Result<Option<Vec<u8>>>) -> Option<Option<Arc<Vec<u8>>>> {
    match result {
        Ok(bytes) => Some(bytes.map(Arc::new)),
        Err(error) if error.is::<aio_remote::server::NoSuchFile>() => Some(None),
        Err(_) => None,
    }
}

/// The number of a page icon file (icon_12.png -> 12).
fn icon_number(file: &str) -> Option<i64> {
    file.strip_prefix("icon_")?.strip_suffix(".png")?.parse().ok()
}

/// What a picked file writes in the field: the icon's number, or the image's name (without .gif: the client adds it).
fn picked_value(file: &str, icon: bool) -> String {
    if icon {
        return icon_number(file).map(|n| n.to_string()).unwrap_or_default();
    }
    file.strip_suffix(".gif").unwrap_or(file).to_string()
}

/// The files a field's value can mean, in the order the client tries them.
fn value_files(value: &str, icon: bool) -> Vec<String> {
    let value = value.trim();
    if value.is_empty() {
        return Vec::new();
    }
    if icon {
        return vec![format!("icon_{value}.png")];
    }
    if value.contains('.') {
        vec![value.to_string()]
    } else {
        vec![format!("{value}.gif"), format!("{value}.png")]
    }
}

/// What the last change did, to put it back.
enum Undo {
    Offers(PlaceUndo),
    Page(PageUndo),
}

/// Furni without an offer being dragged (items_base ids).
#[derive(Clone)]
struct DragFurni(Vec<i64>);

/// A page being dragged in a tree.
#[derive(Clone)]
struct DragPage(i64);

/// The offers being dragged, from which window.
#[derive(Clone)]
struct DragOffers {
    ids: Vec<i64>,
    from: usize,
}

enum Action {
    Login,
    Refresh,
    LoadOffers(i64),
    FurniNames(Vec<i64>),
    Place { ids: Vec<i64>, page: i64, before: Option<i64>, copy: bool },
    PlaceFurni { ids: Vec<i64>, page: i64, before: Option<i64> },
    MovePage { id: i64, parent: i64, before: Option<i64> },
    LoadUnoffered,
    EditRow { table: &'static str, id: i64, furni: Option<i64>, page: Option<i64> },
    SaveRow,
    ListCatalogueFiles,
    NewPage(i64),
    DeletePage(i64),
    DeleteOffers { ids: Vec<i64>, page: i64 },
    SortByName(i64),
    OpenBuilder(i64),
    OpenChatStylePicker(i64),
    OpenHabbiconPicker(i64),
    NewHabbiconOffer { page: i64, habbicon: i64, name: String },
    OpenOfferChange { ids: Vec<i64>, page: i64 },
    /// The window that sorts on up to three keys: these offers (all of the page, or a selection).
    OpenSort { ids: Vec<i64>, page: i64 },
    /// Sort the pages under a page (or a tab) on up to three keys.
    OpenPageSort(i64),
    SortPages { parent: i64, sort: PageSort },
    OpenMoveOffers { ids: Vec<i64>, page: i64, copy: bool },
    SortOffers { ids: Vec<i64>, page: i64, sort: OfferSort },
    ChangeOffers,
    NewChatStyleOffer { page: i64, style: u32 },
    BuilderFind,
    BuilderBuild,
    SearchFurni(String),
    TranslateTexts,
    FetchFiles,
    Undo,
    Publish,
}

/// The icons on this computer: the furni icons (`icons/<class>_icon.png`) of Habbo's download and the retro profiles,
/// and the catalogue's page icons (`c_images/catalogue/icon_<n>.png`). Read and decoded in the background
/// ([`ImageLoader`]) when first shown; until then a placeholder. A furni icon this computer does not have (a furni
/// imported on the server only, a Wired box newer than the download) comes from the server's gamedata icons folder.
#[derive(Default)]
struct Images {
    icon_folders: Vec<PathBuf>,
    /// Furni and page icons fetched from the server, by their key among the fetched files (`icons/<file>` for a furni
    /// icon, the file name for one of c_images/catalogue). None: the server has none either.
    server_files: HashMap<String, Option<Arc<Vec<u8>>>>,
    /// The icons drawn this frame that neither this computer nor the fetched ones have, by that key.
    wanted: Vec<String>,
    /// The connection the server's images are of. It is in their keys in the loader, so an image of the server before
    /// that was still being decoded is never taken for one of this server.
    generation: u64,
    /// The chat styles sold by offer id (the window's [`State::chat_styles`], none in the Builders Club warehouse).
    chat_styles: Arc<ChatStyles>,
    /// The habbicon each offer sells (offer id -> habbicon id), as [`State::habbicons`].
    habbicons: Arc<HashMap<i64, i64>>,
    /// habbicons.json once fetched.
    habbicon_sprites: Option<HashMap<i64, HabbiconSprite>>,
    catalogue_folders: Vec<PathBuf>,
    loader: ImageLoader,
    /// The files of the local c_images/catalogue folders (read once, for the picker).
    local_catalogue: Option<Vec<String>>,
}

impl Images {
    fn new() -> Self {
        let settings = aio_core::InstallerSettings::load();
        let assets = settings.assets_folder();
        let mut gamedata = vec![aio_remote::habbo_assets::gamedata_folder(&assets)];
        gamedata.extend(settings.retro_profiles().iter().map(|p| aio_remote::habbo_assets::gamedata_folder(&aio_remote::habbo_assets::retro::custom_folder(&assets, p))));
        Images {
            icon_folders: gamedata.iter().map(|g| g.join("icons")).collect(),
            catalogue_folders: gamedata.iter().map(|g| g.join("c_images").join("catalogue")).collect(),
            ..Images::default()
        }
    }

    /// Takes over the images fetched in this connection (its generation). Those of another connection are forgotten:
    /// another server has its own icons under the same names.
    fn take_fetched(&mut self, generation: u64, fetched: &HashMap<String, Option<Arc<Vec<u8>>>>) {
        if self.generation != generation {
            self.generation = generation;
            self.server_files.clear();
            self.habbicon_sprites = None;
            self.loader.forget("server:");
        }
        for (key, bytes) in fetched {
            if !self.server_files.contains_key(key) {
                self.server_files.insert(key.clone(), bytes.clone());
            }
        }
    }

    /// A furni's icon by its items_base name ("rare_dragonlamp*4" -> rare_dragonlamp_4_icon.png): from this computer,
    /// else the server's copy (asked for in [`Images::wanted`] until it is fetched).
    fn furni(&mut self, _ctx: &egui::Context, item_name: &str) -> Option<egui::TextureHandle> {
        let file = aio_remote::furni_import::icon_file_name(item_name);
        let local = format!("furni:{file}");
        match self.loader.state(&local) {
            LoadState::Ready(texture) => return Some(texture),
            LoadState::Pending => return None,
            LoadState::Unknown => {
                let folders = &self.icon_folders;
                return self.loader.get(&local, || Source::Files(folders.iter().flat_map(|f| [f.join(&file), f.join(file.to_lowercase())]).collect()));
            }
            // Not on this computer: the server's copy.
            LoadState::Missing => {}
        }
        self.server_copy(format!("{ICON_KEY}{file}"))
    }

    /// The icon of a currency (-1 credits, else a points type): the hotel's own from the server, else the installer's.
    fn currency(&mut self, kind: i64) -> Option<egui::TextureHandle> {
        let key = format!("{WALLET_KEY}{kind}.png");
        if let Some(texture) = self.server_copy(key) {
            return Some(texture);
        }
        // Until the server's has come (or when it has none): the installer's.
        let bytes = WALLET_ICONS.iter().find(|(k, _)| *k == kind)?.1;
        self.loader.get(&format!("embedded:wallet:{kind}"), || Source::Bytes(Arc::new(bytes.to_vec())))
    }

    /// The Habbo Club marker.
    fn hc(&mut self) -> Option<egui::TextureHandle> {
        self.loader.get("embedded:hc_small", || Source::Bytes(Arc::new(HC_ICON.to_vec())))
    }

    /// The spritesheet and where habbicon `id` is on it, from the Octane client on the server.
    fn habbicon(&mut self, id: i64) -> Option<(egui::TextureHandle, HabbiconSprite)> {
        if self.habbicon_sprites.is_none() {
            let key = format!("{HABBICON_KEY}habbicons.json");
            match self.server_files.get(&key) {
                None => {
                    if !self.wanted.contains(&key) {
                        self.wanted.push(key);
                    }
                    return None;
                }
                Some(bytes) => self.habbicon_sprites = Some(bytes.as_deref().map(|b| habbicon_sprites(b)).unwrap_or_default()),
            }
        }
        let sprite = self.habbicon_sprites.as_ref()?.get(&id)?.clone();
        let sheet = self.server_copy(format!("{HABBICON_KEY}habbicons_spritesheet.png"))?;
        Some((sheet, sprite))
    }

    /// The picture of a chat style, from the Octane client on the server.
    fn bubble(&mut self, style: u32) -> Option<egui::TextureHandle> {
        self.server_copy(format!("{BUBBLE_KEY}{}", bubble_file(style)))
    }

    /// A file fetched from the server by its key, or None while it is not (yet): then it is asked for.
    fn server_copy(&mut self, key: String) -> Option<egui::TextureHandle> {
        match self.server_files.get(&key) {
            None => {
                if !self.wanted.contains(&key) {
                    self.wanted.push(key);
                }
                None
            }
            Some(None) => None,
            Some(Some(bytes)) => {
                let bytes = bytes.clone();
                self.loader.get(&format!("server:{}:{key}", self.generation), || Source::Bytes(bytes))
            }
        }
    }

    /// The image files of the local c_images/catalogue folders.
    fn local_catalogue(&mut self) -> Vec<String> {
        if self.local_catalogue.is_none() {
            let mut files: Vec<String> = self
                .catalogue_folders
                .iter()
                .filter_map(|f| std::fs::read_dir(f).ok())
                .flat_map(|entries| entries.flatten().filter_map(|e| e.file_name().into_string().ok()))
                .filter(|n| n.to_lowercase().ends_with(".png") || n.to_lowercase().ends_with(".gif"))
                .collect();
            files.sort();
            files.dedup();
            self.local_catalogue = Some(files);
        }
        self.local_catalogue.clone().unwrap_or_default()
    }

    /// A file of c_images/catalogue: from this computer, else from what was fetched from the server. The second value
    /// is true when it still has to be fetched (it is not on this computer).
    fn catalogue_file(&mut self, _ctx: &egui::Context, file: &str, fetched: &HashMap<String, Option<Arc<Vec<u8>>>>) -> (Option<egui::TextureHandle>, bool) {
        let local = format!("page:{file}");
        match self.loader.state(&local) {
            LoadState::Ready(texture) => return (Some(texture), false),
            LoadState::Pending => return (None, false),
            LoadState::Unknown => {
                let folders = &self.catalogue_folders;
                self.loader.get(&local, || Source::Files(folders.iter().map(|f| f.join(file)).collect()));
                return (None, false);
            }
            // Not on this computer: the server's copy.
            LoadState::Missing => {}
        }
        match fetched.get(file) {
            None => (None, true),
            Some(None) => (None, false),
            Some(Some(bytes)) => {
                let bytes = bytes.clone();
                (self.loader.get(&format!("server:{}:{file}", self.generation), || Source::Bytes(bytes)), false)
            }
        }
    }

    /// A page icon by its number (icon_image): from this computer, else the server's c_images/catalogue (a page icon
    /// added on the server only).
    fn page(&mut self, _ctx: &egui::Context, number: i64) -> Option<egui::TextureHandle> {
        let file = format!("icon_{number}.png");
        let local = format!("page:{file}");
        match self.loader.state(&local) {
            LoadState::Ready(texture) => Some(texture),
            LoadState::Pending => None,
            LoadState::Unknown => {
                let folders = &self.catalogue_folders;
                self.loader.get(&local, || Source::Files(folders.iter().map(|f| f.join(&file)).collect()))
            }
            // Not on this computer: the server's copy.
            LoadState::Missing => self.server_copy(file),
        }
    }
}

pub struct CatalogExplorerView {
    state: Arc<Mutex<State>>,
    images: Images,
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

    /// Which catalogue this explorer shows: the normal one or the Builders Club warehouse.
    fn cat(&self) -> Catalogue {
        self.lock().cat
    }

    /// The table of the editor's name for it: `catalog_pages` and `catalog_items` are the `_bc` tables in the
    /// Builders Club explorer.
    fn table(&self, table: &'static str) -> &'static str {
        real_table(self.cat(), table)
    }

    fn session(&self) -> Option<(u64, Arc<SqlSession>, String)> {
        let state = self.lock();
        state.session.clone().map(|s| (state.generation, s, state.database.clone()))
    }

    fn spawn<F: std::future::Future<Output = ()> + Send + 'static>(&self, task: impl FnOnce(Ctl) -> F) {
        self.shared.spawn(task(self.clone()));
    }

    /// Finds the hotel database and logs in to MariaDB like the SQL Editor (the saved account, or asks).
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
            self.with(generation, |s| s.status = Status { text: t("Dry run: there is no MariaDB to connect to.").into(), error: true });
            return;
        }
        self.with(generation, |s| s.subtitle = t("Looking for the hotel database ...").into());
        let database = match catalog_admin::hotel_database(&*server).await {
            Ok(database) => database,
            Err(error) => {
                self.with(generation, |s| s.status = Status { text: error.to_string(), error: true });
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
        self.load_chat_styles().await;
        // The furnidata's names, in the background: the windows show the pages meanwhile.
        let names = self.clone();
        self.shared.spawn(async move { names.load_furnidata_names(server, generation).await });
    }

    /// Reads the server's furnidata once per login, for the names of furni whose public_name is only their class name.
    async fn load_furnidata_names(self, server: Arc<dyn Server>, generation: u64) {
        let path = aio_remote::octane::furnidata();
        let bytes = match server.read_file(&path, 64 << 20).await {
            Ok(Some(bytes)) => Some(bytes),
            // A file only root (or www-data) may read: through sudo.
            _ => server.run_as_root(&format!("cat {}", aio_remote::server::shell_quote(&path))).await.ok().filter(|r| r.succeeded()).map(|r| r.output.into_bytes()),
        };
        let Some(bytes) = bytes else { return };
        let Ok(names) = tokio::task::spawn_blocking(move || furnidata_names(&String::from_utf8_lossy(&bytes))).await else { return };
        if names.is_empty() {
            return;
        }
        self.with(generation, |s| {
            for furni in s.furni.values_mut().chain(s.furni_results.iter_mut()) {
                name_furni(furni, &names);
            }
            if let Some(list) = s.unoffered.as_mut() {
                for furni in Arc::make_mut(list).iter_mut() {
                    name_furni(furni, &names);
                }
            }
            s.furnidata_names = Arc::new(names);
        });
    }

    /// The offers chat_bubbles links to a chat style, so a renamed one shows its bubble too.
    async fn load_chat_styles(&self) {
        let Some((generation, session, database)) = self.session() else { return };
        let styles = ChatStyles::of(catalog_admin::chat_bubbles(&session, &database).await);
        self.with(generation, |s| s.chat_styles = Arc::new(styles));
    }

    async fn load_pages(&self) {
        let Some((generation, session, database)) = self.session() else { return };
        self.with(generation, |s| s.busy = true);
        let loaded = catalog_admin::load_pages(&session, &database, self.cat()).await;
        self.with(generation, |s| {
            s.busy = false;
            match loaded {
                Ok(pages) => {
                    s.set_pages(pages);
                    s.offers.clear();
                    s.loading.clear();
                    let roots: Vec<i64> = s.roots().iter().map(|p| p.id).collect();
                    for (i, pane) in s.panes.iter_mut().enumerate() {
                        if pane.root.is_none_or(|r| r != UNOFFERED && !roots.contains(&r)) {
                            pane.root = roots.get(i.min(roots.len().saturating_sub(1))).copied();
                            pane.page = pane.root;
                        }
                    }
                    s.status = Status { text: tf("{count} catalogue pages.", &[("count", &s.pages.len().to_string())]), error: false };
                }
                Err(error) => s.status = Status { text: error.to_string(), error: true },
            }
        });
    }

    async fn load_offers(&self, page: i64) {
        let Some((generation, session, database)) = self.session() else { return };
        let loaded = catalog_admin::load_offers(&session, &database, self.cat(), page).await;
        let habbicons = if self.cat() == Catalogue::Normal { catalog_admin::habbicon_ids(&session, &database, page).await } else { HashMap::new() };
        self.with(generation, |s| {
            s.loading.remove(&page);
            match loaded {
                Ok(offers) => {
                    let mut all = (*s.habbicons).clone();
                    for offer in &offers {
                        all.remove(&offer.id);
                    }
                    all.extend(habbicons);
                    s.habbicons = Arc::new(all);
                    s.offers.insert(page, offers);
                }
                Err(error) => s.status = Status { text: error.to_string(), error: true },
            }
        });
    }

    async fn furni_names(&self, ids: Vec<i64>) {
        let Some((generation, session, database)) = self.session() else { return };
        if let Ok(found) = catalog_admin::furni_by_ids(&session, &database, &ids).await {
            self.with(generation, |s| {
                for furni in found {
                    s.furni.insert(furni.id, named(furni, &s.furnidata_names));
                }
            });
        }
    }

    async fn place(self, ids: Vec<i64>, page: i64, before: Option<i64>, copy: bool) {
        let Some((generation, session, database)) = self.session() else { return };
        self.with(generation, |s| s.busy = true);
        let result = catalog_admin::place_offers(&session, &database, self.cat(), &ids, page, before, copy).await;
        let caption = self.lock().page(page).map(|p| p.caption.clone()).unwrap_or_default();
        let pages = match &result {
            Ok(undo) => undo.pages.clone(),
            Err(_) => vec![page],
        };
        self.with(generation, |s| {
            s.busy = false;
            match result {
                Ok(undo) => {
                    let count = ids.len().to_string();
                    s.status = Status {
                        text: if copy {
                            tf("{count} furni copied to {page}. Publish to show it in the hotel.", &[("count", &count), ("page", &caption)])
                        } else {
                            tf("{count} furni moved to {page}. Publish to show it in the hotel.", &[("count", &count), ("page", &caption)])
                        },
                        error: false,
                    };
                    s.undo = Some(Undo::Offers(undo));
                    s.unpublished = true;
                    for pane in s.panes.iter_mut() {
                        pane.selected.clear();
                    }
                }
                Err(error) => s.status = Status { text: error.to_string(), error: true },
            }
        });
        for page in pages {
            self.load_offers(page).await;
        }
    }

    async fn undo(self) {
        let Some((generation, session, database)) = self.session() else { return };
        let Some(undo) = self.lock().undo.take() else { return };
        self.with(generation, |s| s.busy = true);
        let result = match &undo {
            Undo::Offers(undo) => catalog_admin::undo_place(&session, &database, self.cat(), undo).await,
            Undo::Page(undo) => catalog_admin::undo_page_move(&session, &database, self.cat(), undo).await,
        };
        self.with(generation, |s| {
            s.busy = false;
            s.status = match result {
                Ok(_) => Status { text: t("The last drop is undone.").into(), error: false },
                Err(error) => Status { text: error.to_string(), error: true },
            };
        });
        match undo {
            Undo::Offers(undo) => {
                if !undo.inserted.is_empty() {
                    self.with(generation, |s| s.unoffered = None);
                }
                for page in undo.pages {
                    self.load_offers(page).await;
                }
            }
            Undo::Page(_) => self.load_pages().await,
        }
    }

    /// Writes the change window's columns to every offer of its selection, in one operation.
    async fn change_offers(self) {
        let Some((generation, session, database)) = self.session() else { return };
        let Some(form) = self.lock().offer_change.clone() else { return };
        let change = form.change();
        if let Some(problem) = change.problem() {
            self.with(generation, |s| s.status = Status { text: row_problem_text(&problem), error: true });
            return;
        }
        self.with(generation, |s| {
            s.busy = true;
            s.offer_change = None;
        });
        let result = catalog_admin::change_offers(&session, &database, &form.ids, &change).await;
        self.with(generation, |s| {
            s.busy = false;
            s.status = match result {
                Ok(_) => {
                    s.unpublished = true;
                    s.undo = None;
                    Status { text: tf("{count} offers changed. Publish to show it in the hotel.", &[("count", &form.ids.len().to_string())]), error: false }
                }
                Err(error) => Status { text: error.to_string(), error: true },
            };
        });
        self.load_offers(form.page).await;
    }

    /// A new offer at the end of the page that sells the chat style, pointed at in chat_bubbles.
    async fn new_chat_style_offer(self, page: i64, style: u32) {
        let Some((generation, session, database)) = self.session() else { return };
        let (choice, price, order, caption) = {
            let s = self.lock();
            let choice = s.chat_styles.choices().into_iter().find(|c| c.style == style);
            let order = s.offers.get(&page).and_then(|o| o.iter().map(|o| o.order_number).max()).unwrap_or(0) + 1;
            (choice, s.chat_style_picker.map(|(_, price)| price).unwrap_or(s.new_price), order, s.page(page).map(|p| p.caption.clone()).unwrap_or_default())
        };
        let Some(choice) = choice else { return };
        self.with(generation, |s| {
            s.busy = true;
            s.chat_style_picker = None;
        });
        let result = catalog_admin::new_chat_style_offer(&session, &database, page, style, (&choice.name, choice.overridable, choice.talking), price, order).await;
        self.with(generation, |s| {
            s.busy = false;
            s.unpublished = true;
            s.status = match &result {
                Ok(_) => Status {
                    text: tf(
                        "The chat bubble {name} is sold on {page}. Publish, then type :update_chat_bubbles in the hotel (or restart the emulator).",
                        &[("name", &s.chat_styles.name(style).unwrap_or_else(|| format!("#{style}"))), ("page", &caption)],
                    ),
                    error: false,
                },
                Err(error) => Status { text: error.to_string(), error: true },
            };
        });
        self.load_chat_styles().await;
        self.load_offers(page).await;
    }

    async fn load_sold_habbicons(&self) {
        let Some((generation, session, database)) = self.session() else { return };
        let sold = catalog_admin::sold_habbicons(&session, &database).await;
        self.with(generation, |s| {
            if let Some(picker) = s.habbicon_picker.as_mut() {
                picker.sold = Some(sold);
            }
        });
    }

    async fn new_habbicon_offer(self, page: i64, habbicon: i64, name: String) {
        let Some((generation, session, database)) = self.session() else { return };
        let (price, order, caption) = {
            let s = self.lock();
            let order = s.offers.get(&page).and_then(|o| o.iter().map(|o| o.order_number).max()).unwrap_or(0) + 1;
            (s.habbicon_picker.as_ref().map(|p| p.price).unwrap_or(s.new_price), order, s.page(page).map(|p| p.caption.clone()).unwrap_or_default())
        };
        self.with(generation, |s| {
            s.busy = true;
            s.habbicon_picker = None;
        });
        let result = catalog_admin::new_habbicon_offer(&session, &database, page, habbicon, &name, price, order).await;
        self.with(generation, |s| {
            s.busy = false;
            s.unpublished = true;
            s.status = match &result {
                Ok(_) => Status { text: tf("The habbicon {name} is sold on {page}. Publish to show it in the hotel.", &[("name", &name), ("page", &caption)]), error: false },
                Err(error) => Status { text: error.to_string(), error: true },
            };
        });
        self.load_offers(page).await;
    }

    /// Furni without an offer dropped on a page: an offer each.
    async fn place_furni(self, ids: Vec<i64>, page: i64, before: Option<i64>) {
        let Some((generation, session, database)) = self.session() else { return };
        let (furni, caption) = {
            let s = self.lock();
            let furni: Vec<Furni> = ids.iter().filter_map(|id| s.unoffered.iter().flat_map(|list| list.iter()).find(|f| f.id == *id).cloned()).collect();
            (furni, s.page(page).map(|p| p.caption.clone()).unwrap_or_default())
        };
        if furni.is_empty() {
            return;
        }
        self.with(generation, |s| s.busy = true);
        let (credits, points, points_type) = self.lock().new_price;
        let result = catalog_admin::place_new_furni(&session, &database, self.cat(), &furni, page, before, credits, points, points_type).await;
        self.with(generation, |s| {
            s.busy = false;
            match result {
                Ok(undo) => {
                    s.status = Status {
                        text: tf("{count} furni got an offer on {page}. Publish to show it in the hotel.", &[("count", &furni.len().to_string()), ("page", &caption)]),
                        error: false,
                    };
                    s.undo = Some(Undo::Offers(undo));
                    s.unpublished = true;
                    if let Some(list) = s.unoffered.as_mut() {
                        Arc::make_mut(list).retain(|f| !ids.contains(&f.id));
                    }
                    for pane in s.panes.iter_mut() {
                        pane.furni_selected.clear();
                    }
                }
                Err(error) => s.status = Status { text: error.to_string(), error: true },
            }
        });
        self.load_offers(page).await;
    }

    async fn move_page(self, id: i64, parent: i64, before: Option<i64>) {
        let Some((generation, session, database)) = self.session() else { return };
        let (caption, under) = {
            let s = self.lock();
            (s.page(id).map(|p| p.caption.clone()).unwrap_or_default(), s.page(parent).map(|p| p.caption.clone()).unwrap_or_default())
        };
        self.with(generation, |s| s.busy = true);
        let result = catalog_admin::move_page(&session, &database, self.cat(), id, parent, before).await;
        self.with(generation, |s| {
            s.busy = false;
            match result {
                Ok(undo) => {
                    s.status = Status { text: tf("{page} is now under {parent}. Publish to show it in the hotel.", &[("page", &caption), ("parent", &under)]), error: false };
                    s.undo = Some(Undo::Page(undo));
                    s.unpublished = true;
                }
                Err(error) => s.status = Status { text: error.to_string(), error: true },
            }
        });
        // The windows stay where they were: load_pages only resets a tab that is gone.
        self.load_pages().await;
    }

    async fn sort_pages(self, parent: i64, sort: PageSort) {
        let Some((generation, session, database)) = self.session() else { return };
        let (order, caption) = {
            let s = self.lock();
            (sorted_pages(&s.pages, parent, &sort), s.page(parent).map(|p| p.caption.clone()).unwrap_or_else(|| t("the top level (the tabs)").to_string()))
        };
        if order.len() < 2 {
            return;
        }
        self.with(generation, |s| s.busy = true);
        let result = catalog_admin::order_pages(&session, &database, self.cat(), parent, &order).await;
        self.with(generation, |s| {
            s.busy = false;
            match result {
                Ok(undo) => {
                    let text = tf("The {count} pages under {page} are sorted: {sort}. Publish to show it in the hotel.", &[("count", &order.len().to_string()), ("page", &caption), ("sort", &sort.describe())]);
                    s.status = Status { text, error: false };
                    s.undo = Some(Undo::Page(undo));
                    s.unpublished = true;
                }
                Err(error) => s.status = Status { text: error.to_string(), error: true },
            }
        });
        self.load_pages().await;
    }

    async fn load_unoffered(&self) {
        let Some((generation, session, database)) = self.session() else { return };
        let furni = catalog_admin::load_sellable_furni(&session, &database).await;
        let offers = catalog_admin::load_all_offers(&session, &database, self.cat()).await;
        self.with(generation, |s| {
            s.unoffered_loading = false;
            match (furni, offers) {
                (Ok(furni), Ok(offers)) => {
                    let mut list: Vec<Furni> = catalog_admin::unoffered_furni(&furni, &offers).into_iter().map(|f| named(f, &s.furnidata_names)).collect();
                    list.sort_by_key(|a| a.item_name.to_lowercase());
                    s.unoffered = Some(Arc::new(list));
                }
                (Err(error), _) | (_, Err(error)) => s.status = Status { text: error.to_string(), error: true },
            }
        });
    }

    /// Opens the editor of row `id` of `table`: the table's columns (read once) and the row.
    async fn edit_row(self, table: &'static str, id: i64, furni: Option<i64>, page: Option<i64>) {
        let Some((generation, session, database)) = self.session() else { return };
        self.with(generation, |s| {
            s.editor = Some(Editor { table, id, furni, page, original: None, values: Vec::new(), nulls: Vec::new(), saving: false, status: Status::default() });
        });
        let cached = self.lock().columns.get(table).cloned();
        let columns = match cached {
            Some(columns) => Ok(columns),
            None => catalog_admin::table_columns(&session, &database, self.table(table)).await,
        };
        let row = catalog_admin::load_row(&session, &database, self.table(table), id).await;
        self.with(generation, |s| {
            let Some(editor) = s.editor.as_mut().filter(|e| e.id == id && e.table == table) else { return };
            match (columns, row) {
                (Ok(columns), Ok(row)) => {
                    let original: Vec<Option<String>> = columns.iter().map(|c| row.iter().find(|(name, _)| *name == c.name).and_then(|(_, v)| v.clone())).collect();
                    editor.values = original.iter().map(|v| v.clone().unwrap_or_default()).collect();
                    editor.nulls = original.iter().map(Option::is_none).collect();
                    editor.original = Some(original);
                    s.columns.insert(table, columns);
                }
                (Err(error), _) | (_, Err(error)) => editor.status = Status { text: error.to_string(), error: true },
            }
        });
    }

    async fn save_row(self) {
        let Some((generation, session, database)) = self.session() else { return };
        let (table, id, page, changes, cleaned) = {
            let mut s = self.lock();
            let Some(table) = s.editor.as_ref().map(|e| e.table) else { return };
            let columns = s.columns.get(table).cloned().unwrap_or_default();
            let Some(editor) = s.editor.as_mut() else { return };
            let mut changes = editor.changes(&columns);
            // Page texts keep only the HTML Octane and the gameserver both show, however they were typed.
            let mut cleaned: Vec<String> = Vec::new();
            if table == "catalog_pages" {
                for (name, value) in changes.iter_mut() {
                    if let (true, Some(text)) = (catalog_admin::PAGE_TEXT_COLUMNS.contains(&name.as_str()), value.as_mut()) {
                        let safe = catalog_admin::safe_page_html(text);
                        if safe != *text {
                            cleaned.push(name.clone());
                            *text = safe;
                        }
                    }
                }
            }
            if let Some(problem) = changes.iter().find_map(|(name, value)| {
                let column = columns.iter().find(|c| c.name == *name)?;
                value.as_deref().and_then(|v| catalog_admin::field_problem(column, v))
            }) {
                editor.status = Status { text: problem, error: true };
                return;
            }
            if changes.is_empty() {
                editor.status = Status { text: t("Nothing changed.").into(), error: false };
                return;
            }
            let pages = s.pages.clone();
            let styles = if s.cat == Catalogue::Normal { s.chat_styles.clone() } else { Arc::default() };
            let Some(editor) = s.editor.as_mut() else { return };
            if let Some(problem) = editor.row_problem(&columns, &pages, &styles) {
                editor.status = Status { text: problem, error: true };
                return;
            }
            editor.saving = true;
            (editor.table, editor.id, editor.page, changes, cleaned)
        };
        // Every furni of the offer must be in items_base, or the emulator leaves the offer out.
        if table == "catalog_items" {
            if let Some(Some(ids)) = changes.iter().find(|(c, _)| c == "item_ids").map(|(_, v)| v.as_deref().and_then(catalog_admin::item_ids)) {
                let missing = match catalog_admin::furni_by_ids(&session, &database, &ids).await {
                    Ok(found) => ids.iter().copied().find(|id| !found.iter().any(|f| f.id == *id)),
                    Err(_) => None,
                };
                if let Some(id) = missing {
                    self.with(generation, |s| {
                        if let Some(editor) = s.editor.as_mut() {
                            editor.saving = false;
                            editor.status = Status { text: tf("Furni {id} is not in items_base.", &[("id", &id.to_string())]), error: true };
                        }
                    });
                    return;
                }
            }
        }
        let result = catalog_admin::save_row(&session, &database, self.table(table), id, &changes).await;
        let ok = result.is_ok();
        self.with(generation, |s| {
            if result.is_ok() && table != "items_base" {
                s.unpublished = true;
            }
            let Some(editor) = s.editor.as_mut() else { return };
            editor.saving = false;
            editor.status = match result {
                Ok(_) if table == "catalog_items" => {
                    Status { text: tf("Saved {count} values of the offer. Publish to show it in the hotel.", &[("count", &changes.len().to_string())]), error: false }
                }
                Ok(_) if table == "catalog_pages" => {
                    let mut text = tf("Saved {count} values of the page. Publish to show it in the hotel.", &[("count", &changes.len().to_string())]);
                    if !cleaned.is_empty() {
                        text = format!("{text} {}", tf("HTML the client does not show was taken out of {columns}.", &[("columns", &cleaned.join(", "))]));
                    }
                    Status { text, error: false }
                }
                Ok(_) => Status {
                    text: tf("Saved {count} values. The emulator reads items_base when it starts: restart it (Tools), or :update_items in the hotel.", &[("count", &changes.len().to_string())]),
                    error: false,
                },
                Err(error) => Status { text: error.to_string(), error: true },
            };
        });
        if ok {
            // The new values as the database has them, and the windows: the names of a furni, the page of an offer.
            let row = catalog_admin::load_row(&session, &database, self.table(table), id).await;
            let names = if table == "items_base" { catalog_admin::furni_by_ids(&session, &database, &[id]).await.ok() } else { None };
            let moved_to = row.as_ref().ok().and_then(|r| r.iter().find(|(n, _)| n == "page_id")).and_then(|(_, v)| v.as_deref()?.trim().parse::<i64>().ok());
            self.with(generation, |s| {
                let columns = s.columns.get(table).cloned().unwrap_or_default();
                if let (Some(editor), Ok(row)) = (s.editor.as_mut().filter(|e| e.id == id && e.table == table), row) {
                    let original: Vec<Option<String>> = columns.iter().map(|c| row.iter().find(|(name, _)| *name == c.name).and_then(|(_, v)| v.clone())).collect();
                    editor.values = original.iter().map(|v| v.clone().unwrap_or_default()).collect();
                    editor.nulls = original.iter().map(Option::is_none).collect();
                    editor.original = Some(original);
                }
                for furni in names.into_iter().flatten() {
                    if let Some(list) = s.unoffered.as_mut() {
                        if let Some(entry) = Arc::make_mut(list).iter_mut().find(|f| f.id == furni.id) {
                            *entry = furni.clone();
                        }
                    }
                    s.furni.insert(furni.id, named(furni, &s.furnidata_names));
                }
            });
            if table == "catalog_items" {
                for page in [page, moved_to].into_iter().flatten().collect::<HashSet<i64>>() {
                    self.load_offers(page).await;
                }
            }
            if table == "catalog_pages" {
                // The tree: its caption, icon, parent, order, visible ... (the windows stay where they were).
                self.load_pages().await;
            }
        }
    }

    /// The image files of the server's gamedata/c_images/catalogue, for the picker.
    async fn list_catalogue_files(self) {
        let Some(server) = self.shared.session() else { return };
        let generation = self.lock().generation;
        let folder = format!("{}/catalogue", aio_remote::octane::gamedata_path("images"));
        let command = format!(
            "find {} -maxdepth 1 -type f \\( -iname '*.gif' -o -iname '*.png' \\) -printf '%f\\n' 2>/dev/null | sort; true",
            aio_remote::server::shell_quote(&folder)
        );
        let result = server.run_as_root(&command).await;
        self.with(generation, |s| {
            s.listing = false;
            s.catalogue_files = Some(match result {
                Ok(result) => result.output.lines().map(str::trim).filter(|l| !l.is_empty() && !l.contains('/')).map(str::to_string).collect(),
                Err(error) => {
                    if let Some(editor) = s.editor.as_mut() {
                        editor.status = Status { text: error.to_string(), error: true };
                    }
                    Vec::new()
                }
            });
        });
    }

    /// Fetches the server images that are on screen, a few at a time over one SFTP session, until none is wanted.
    /// What was scrolled past before its turn is left out.
    async fn fetch_files(self) {
        let Some(server) = self.shared.session() else {
            self.lock().fetch_running = false;
            return;
        };
        let generation = self.lock().generation;
        let folder = format!("{}/catalogue", aio_remote::octane::gamedata_path("images"));
        let icons = aio_remote::octane::gamedata_path("icons");
        let bubbles = format!("{}/src/assets/images/chat/chatbubbles", aio_remote::octane::octane());
        let wallet = format!("{}/images/wallet", aio_remote::octane::gamedata().trim_end_matches('/'));
        let habbicons = format!("{}/public/habbicons/default", aio_remote::octane::octane());
        // A furni icon's key starts with ICON_KEY, a chat bubble's with BUBBLE_KEY; the others are files of
        // c_images/catalogue.
        let remote = |key: &str| {
            if let Some(file) = key.strip_prefix(ICON_KEY) {
                format!("{icons}/{file}")
            } else if let Some(file) = key.strip_prefix(BUBBLE_KEY) {
                format!("{bubbles}/{file}")
            } else if let Some(file) = key.strip_prefix(WALLET_KEY) {
                format!("{wallet}/{file}")
            } else if let Some(file) = key.strip_prefix(HABBICON_KEY) {
                format!("{habbicons}/{file}")
            } else {
                format!("{folder}/{key}")
            }
        };
        let temp = std::env::temp_dir().join(format!("all-in-1-catalogue-{}", std::process::id()));
        loop {
            let batch: Vec<String> = {
                let mut s = self.lock();
                if s.generation != generation {
                    return;
                }
                let mut batch: Vec<String> = Vec::new();
                for file in s.fetch_wanted.iter() {
                    if s.may_fetch(file, Instant::now()) && !batch.contains(file) && batch.len() < 12 {
                        batch.push(file.clone());
                    }
                }
                if batch.is_empty() {
                    s.fetch_running = false;
                    return;
                }
                batch
            };
            let pairs: Vec<(String, PathBuf)> = batch.iter().map(|f| (remote(f), temp.join(f.replace('/', "_")))).collect();
            let together = server.download_files(&pairs, &|_| {}, tokio_util::sync::CancellationToken::new()).await.is_ok();
            let mut results = Vec::new();
            for (file, (remote, local)) in batch.iter().zip(&pairs) {
                let result = if together {
                    std::fs::read(local).map(Some).map_err(anyhow::Error::from)
                } else {
                    // One missing file stops a batch: then one by one.
                    server.read_file(remote, 8 << 20).await
                };
                let _ = std::fs::remove_file(local);
                results.push((file.clone(), fetch_outcome(result)));
            }
            if self
                .with(generation, |s| {
                    for (file, outcome) in results {
                        s.keep_fetched(file, outcome, Instant::now());
                    }
                })
                .is_none()
            {
                return;
            }
        }
    }

    /// Translates the ticked texts of the page editor into the chosen language; they become changes to save.
    async fn translate_texts(self) {
        let generation = self.lock().generation;
        let (language, work) = {
            let mut s = self.lock();
            let columns = s.editor.as_ref().and_then(|e| s.columns.get(e.table)).cloned().unwrap_or_default();
            let Some(translator) = s.translator.as_mut() else { return };
            translator.busy = true;
            translator.error = None;
            let ticked: Vec<String> = translator.columns.iter().filter(|(_, on)| *on).map(|(c, _)| c.clone()).collect();
            let language = translator.language.clone();
            let Some(editor) = s.editor.as_ref() else { return };
            let work: Vec<(usize, String)> = ticked
                .iter()
                .filter_map(|name| columns.iter().position(|c| &c.name == name))
                .filter(|i| !editor.nulls.get(*i).copied().unwrap_or(true) && !editor.values[*i].trim().is_empty())
                .map(|i| (i, editor.values[i].clone()))
                .collect();
            (language, work)
        };
        let mut done = Vec::new();
        let mut failed = None;
        for (index, text) in work {
            match aio_remote::page_translate::translate(&text, &language).await {
                Ok(translated) => done.push((index, catalog_admin::safe_page_html(&translated))),
                Err(error) => {
                    failed = Some(error.to_string());
                    break;
                }
            }
        }
        self.with(generation, |s| {
            if let Some(editor) = s.editor.as_mut() {
                for (index, text) in &done {
                    if let Some(value) = editor.values.get_mut(*index) {
                        *value = text.clone();
                    }
                }
                if failed.is_none() {
                    editor.status = Status { text: tf("{count} texts translated: check them, then Save.", &[("count", &done.len().to_string())]), error: false };
                }
            }
            match failed {
                Some(error) => {
                    if let Some(translator) = s.translator.as_mut() {
                        translator.busy = false;
                        translator.error = Some(error);
                    }
                }
                None => s.translator = None,
            }
        });
    }

    /// A new page under `parent` (hidden until Visible is ticked), then its editor to name it.
    async fn new_page(self, parent: i64) {
        let Some((generation, session, database)) = self.session() else { return };
        // One lock: `self.cat()` locks too, and a lock held for the call's arguments would wait on itself.
        let page = {
            let s = self.lock();
            catalog_admin::new_page(&s.pages, parent, s.cat)
        };
        self.with(generation, |s| s.busy = true);
        let saved = catalog_admin::save_page(&session, &database, self.cat(), &page).await;
        self.with(generation, |s| s.busy = false);
        match saved {
            Ok(id) => {
                self.with(generation, |s| {
                    s.unpublished = true;
                    s.status = Status { text: t("New page made, hidden until you tick visible: give it a name in the editor.").into(), error: false };
                    for pane in s.panes.iter_mut() {
                        pane.expanded.insert(parent);
                    }
                });
                self.load_pages().await;
                self.edit_row("catalog_pages", id, None, None).await;
            }
            Err(error) => {
                self.with(generation, |s| s.status = Status { text: error.to_string(), error: true });
            }
        }
    }

    /// Asks first, then deletes the page with its offers (never one with pages under it or sold limited offers).
    async fn delete_page(self, id: i64) {
        let Some((generation, session, database)) = self.session() else { return };
        let offers = match catalog_admin::load_offers(&session, &database, self.cat(), id).await {
            Ok(offers) => offers,
            Err(error) => {
                self.with(generation, |s| s.status = Status { text: error.to_string(), error: true });
                return;
            }
        };
        let (problem, page) = {
            let s = self.lock();
            (catalog_admin::page_delete_problem(&s.pages, &offers, id), s.page(id).cloned())
        };
        let Some(page) = page else { return };
        if let Some(problem) = problem {
            self.with(generation, |s| s.status = Status { text: problem, error: true });
            return;
        }
        let linked = self.linked_chat_styles(&offers);
        let mut message = tf("The page {name} and its {count} offers are deleted from the database. This cannot be undone.", &[("name", &page.caption), ("count", &offers.len().to_string())]);
        if !linked.is_empty() {
            message = format!("{message} {}", t("The chat bubbles they sell are no longer sold (chat_bubbles.catalog_item_id goes back to 0); players who bought one keep it."));
        }
        let options = vec![Choice::new(t("Delete the page"), t("Delete it and its offers."), true).primary(), Choice::new(t("Cancel"), t("Keep the page."), false)];
        if !self.shared.dialogs.choose(t("Are you sure?"), &tf("Delete {name}?", &[("name", &page.caption)]), &message, false, options).await {
            return;
        }
        self.with(generation, |s| s.busy = true);
        let deleted = catalog_admin::delete_page(&session, &database, self.cat(), id).await;
        self.with(generation, |s| {
            s.busy = false;
            match deleted {
                Ok(_) => {
                    s.unpublished = true;
                    s.undo = None;
                    s.status = Status { text: tf("Page {name} deleted. Publish to take it out of the hotel.", &[("name", &page.caption)]), error: false };
                    unlink_status(s, &linked);
                    // A window on the page goes to the page above it.
                    for pane in s.panes.iter_mut() {
                        if pane.page == Some(id) {
                            pane.page = Some(page.parent_id).filter(|p| *p > 0).or(pane.root);
                            pane.selected.clear();
                        }
                    }
                }
                Err(error) => s.status = Status { text: error.to_string(), error: true },
            }
        });
        if !linked.is_empty() {
            self.load_chat_styles().await;
        }
        self.load_pages().await;
    }

    /// The offers among these that chat_bubbles points a chat style at (none in the Builders Club warehouse).
    fn linked_chat_styles(&self, offers: &[Offer]) -> Vec<i64> {
        let s = self.lock();
        if s.cat != Catalogue::Normal {
            return Vec::new();
        }
        offers.iter().map(|o| o.id).filter(|id| s.chat_styles.by_offer.contains_key(id)).collect()
    }

    /// Asks first, then deletes these offers of `page` (never one with limited sales: its record of who has which
    /// number stays).
    async fn delete_offers(self, ids: Vec<i64>, page: i64) {
        let Some((generation, session, database)) = self.session() else { return };
        let offers: Vec<Offer> = self.lock().offers.get(&page).map(|o| o.iter().filter(|o| ids.contains(&o.id)).cloned().collect()).unwrap_or_default();
        if offers.is_empty() {
            return;
        }
        if let Some(problem) = offers.iter().find_map(catalog_admin::offer_delete_problem) {
            self.with(generation, |s| s.status = Status { text: problem, error: true });
            return;
        }
        let heading = if offers.len() == 1 { tf("Delete {name}?", &[("name", &offers[0].catalog_name)]) } else { tf("Delete {count} offers?", &[("count", &offers.len().to_string())]) };
        let options = vec![Choice::new(t("Delete"), t("Take them off the page for good."), true).primary(), Choice::new(t("Cancel"), t("Keep them."), false)];
        let linked = self.linked_chat_styles(&offers);
        let mut message = t("The offers are deleted from the database. Furni players already bought stays theirs. This cannot be undone.").to_string();
        if !linked.is_empty() {
            message = format!("{message} {}", t("The chat bubbles they sell are no longer sold (chat_bubbles.catalog_item_id goes back to 0); players who bought one keep it."));
        }
        if !self.shared.dialogs.choose(t("Are you sure?"), &heading, &message, false, options).await {
            return;
        }
        self.with(generation, |s| s.busy = true);
        let ids: Vec<i64> = offers.iter().map(|o| o.id).collect();
        let deleted = catalog_admin::delete_offers(&session, &database, self.cat(), &ids).await;
        self.with(generation, |s| {
            s.busy = false;
            match deleted {
                Ok(_) => {
                    s.unpublished = true;
                    s.undo = None;
                    s.unoffered = None;
                    for pane in s.panes.iter_mut() {
                        pane.selected.retain(|id| !ids.contains(id));
                    }
                    s.status = Status { text: tf("{count} offers deleted. Publish to take them out of the hotel.", &[("count", &ids.len().to_string())]), error: false };
                    unlink_status(s, &linked);
                }
                Err(error) => s.status = Status { text: error.to_string(), error: true },
            }
        });
        if !linked.is_empty() {
            self.load_chat_styles().await;
        }
        self.load_offers(page).await;
    }

    /// Puts the page's furni in the order of their names (Undo puts the old order back).
    async fn sort_by_name(self, page: i64) {
        let Some(offers) = self.lock().offers.get(&page).cloned() else { return };
        let order: Vec<i64> = catalog_admin::sorted_by_name(&offers).into_iter().map(|(id, _)| id).collect();
        if order.len() > 1 {
            let ctl = self.clone();
            self.place(order, page, None, false).await;
            let generation = ctl.lock().generation;
            ctl.with(generation, |s| s.status = Status { text: t("The furni of the page are in the order of their names. Publish to show it in the hotel.").into(), error: false });
        }
    }

    /// Puts the page's offers in this order (Undo puts the old order back).
    async fn sort_offers(self, order: Vec<i64>, page: i64, sort: OfferSort) {
        if order.len() > 1 {
            let ctl = self.clone();
            self.place(order, page, None, false).await;
            let generation = ctl.lock().generation;
            let text = tf("The offers are sorted: {sort}. Publish to show it in the hotel.", &[("sort", &sort.describe())]);
            ctl.with(generation, |s| s.status = Status { text, error: false });
        }
    }

    async fn builder_find(&self) {
        let Some((generation, session, database)) = self.session() else { return };
        let Some((prefix, only_new)) = self.lock().builder.as_ref().map(|b| (b.prefix.trim().to_string(), b.only_new)) else { return };
        self.with(generation, |s| s.busy = true);
        let furni = catalog_admin::furni_by_prefix(&session, &database, &prefix).await;
        let offers = if only_new { catalog_admin::load_all_offers(&session, &database, self.cat()).await.map(Some) } else { Ok(None) };
        self.with(generation, |s| {
            s.busy = false;
            match (furni, offers) {
                (Ok(furni), Ok(offers)) => {
                    let found = match offers {
                        Some(offers) => catalog_admin::unoffered_furni(&furni, &offers),
                        None => furni,
                    };
                    if let Some(builder) = s.builder.as_mut() {
                        builder.found = Some(found);
                    }
                }
                (Err(error), _) | (_, Err(error)) => s.status = Status { text: error.to_string(), error: true },
            }
        });
    }

    /// Adds the page, then an offer for each furni found on it, and opens it in the first window.
    async fn builder_build(self) {
        let Some((generation, session, database)) = self.session() else { return };
        let (page, found, price) = {
            let s = self.lock();
            let Some(builder) = s.builder.as_ref() else { return };
            let Some(found) = builder.found.clone().filter(|f| !f.is_empty()) else { return };
            let mut page = catalog_admin::new_page(&s.pages, builder.parent, s.cat);
            page.caption = builder.caption.trim().to_string();
            (page, found, builder.price)
        };
        if let Some(problem) = catalog_admin::page_problem(&page, &self.lock().pages) {
            self.with(generation, |s| s.status = Status { text: problem, error: true });
            return;
        }
        self.with(generation, |s| s.busy = true);
        let page_id = match catalog_admin::save_page(&session, &database, self.cat(), &page).await {
            Ok(id) => id,
            Err(error) => {
                self.with(generation, |s| {
                    s.busy = false;
                    s.status = Status { text: error.to_string(), error: true };
                });
                return;
            }
        };
        let offers = catalog_admin::offers_for(&found, page_id, &[], price.0, price.1, price.2);
        let added = catalog_admin::add_offers(&session, &database, self.cat(), &offers).await;
        self.with(generation, |s| {
            s.busy = false;
            s.unpublished = true;
            s.unoffered = None;
            match added {
                Ok(count) => {
                    s.builder = None;
                    s.status = Status {
                        text: tf("Page {page} made with {count} offers. It is hidden until you tick Visible; publish to put it in the hotel.", &[("page", &page.caption), ("count", &count.to_string())]),
                        error: false,
                    };
                    s.panes[0].page = Some(page_id);
                    s.panes[0].expanded.insert(page.parent_id);
                }
                Err(error) => s.status = Status { text: tf("The page was made, but its offers were not: {error}", &[("error", &error.to_string())]), error: true },
            }
        });
        self.load_pages().await;
        let root = self.lock().root_of(page_id);
        self.with(generation, |s| s.panes[0].root = Some(root));
    }

    async fn search_furni(&self, text: String) {
        let Some((generation, session, database)) = self.session() else { return };
        match catalog_admin::search_furni(&session, &database, &text).await {
            Ok(found) => {
                self.with(generation, |s| {
                    let found: Vec<Furni> = found.into_iter().map(|f| named(f, &s.furnidata_names)).collect();
                    for furni in &found {
                        s.furni.insert(furni.id, furni.clone());
                    }
                    s.furni_results = found;
                });
            }
            Err(error) => {
                self.with(generation, |s| s.status = Status { text: error.to_string(), error: true });
            }
        }
    }

    async fn publish(self) {
        let Some(server) = self.shared.session() else { return };
        let generation = self.lock().generation;
        self.with(generation, |s| {
            s.busy = true;
            s.status = Status { text: t("Asking the emulator to load the catalogue again ...").into(), error: false };
        });
        let result = catalog_admin::reload_catalog(&*server).await;
        self.with(generation, |s| {
            s.busy = false;
            match result {
                Ok(()) => {
                    s.unpublished = false;
                    s.status = Status { text: t("Published: the emulator loaded the catalogue again and the players online were told to refresh it.").into(), error: false };
                }
                Err(error) => s.status = Status { text: error.to_string(), error: true },
            }
        });
    }
}

impl CatalogExplorerView {
    pub fn new(_shared: &Shared) -> Self {
        Self::with(Catalogue::Normal)
    }

    /// The Builders Club warehouse: its own pages and offers (`catalog_pages_bc`, `catalog_items_bc`), free, no
    /// prices.
    pub fn new_builders(_shared: &Shared) -> Self {
        Self::with(Catalogue::Builders)
    }

    fn with(cat: Catalogue) -> Self {
        Self { state: Arc::new(Mutex::new(State { cat, two: true, new_price: NEW_PRICE, ..State::default() })), images: Images::new() }
    }

    fn ctl(&self, shared: &Shared) -> Ctl {
        Ctl { state: self.state.clone(), shared: shared.clone() }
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
            // The screenshot of the page shows a sample catalogue: the dry run has no database.
            if server.is_dry_run() && std::env::var_os("AIO_SCREENSHOT").is_some() {
                sample(&mut state);
                return;
            }
        }
        self.ctl(shared).spawn(|ctl| ctl.open(false));
    }
}

impl View for CatalogExplorerView {
    fn show(&mut self, ui: &mut egui::Ui, palette: &Palette, shared: &Shared) {
        self.connect_if_needed(shared);
        game::set_builders(self.state.lock().cat == Catalogue::Builders);
        self.images.loader.poll(ui.ctx());
        let ctx = ui.ctx().clone();
        let mut actions = Vec::new();
        {
            let mut guard = self.state.lock();
            let s = &mut *guard;
            // The server images on screen this frame: the fetcher takes them from here.
            s.fetch_wanted.clear();
            self.images.wanted.clear();
            self.images.take_fetched(s.generation, &s.fetched);
            self.images.chat_styles = if s.cat == Catalogue::Normal { s.chat_styles.clone() } else { Arc::default() };
            self.images.habbicons = if s.cat == Catalogue::Normal { s.habbicons.clone() } else { Arc::default() };
            editor_window(&ctx, palette, s, &mut self.images, &mut actions);
            picker_window(&ctx, palette, s, &mut self.images);
            html_window(&ctx, palette, s);
            translator_window(&ctx, palette, s, &mut actions);
            builder_window(&ctx, palette, s, &mut actions);
            chat_style_window(&ctx, palette, s, &mut self.images, &mut actions);
            habbicon_window(&ctx, palette, s, &mut self.images, &mut actions);
            offer_change_window(&ctx, palette, s, &mut self.images, &mut actions);
            sort_window(&ctx, palette, s, &mut actions);
            page_sort_window(&ctx, palette, s, &mut actions);
            move_offers_window(&ctx, palette, s, &mut self.images, &mut actions);
            // Ctrl+C copies the offers selected in a window, Ctrl+V pastes a copy of them at the end of the page of the
            // window under the pointer. The system clipboard carries a line naming them, which is how the paste key
            // reaches the app; the paste itself takes the offers this connection copied.
            let modal = s.editor.is_some() || s.builder.is_some() || s.move_offers.is_some() || s.offer_change.is_some() || s.chat_style_picker.is_some() || s.habbicon_picker.is_some() || s.prompt.is_some();
            if !modal && !ctx.wants_keyboard_input() {
                let (copied, pasted) = ctx.input(|i| (i.events.iter().any(|e| matches!(e, egui::Event::Copy)), i.events.iter().any(|e| matches!(e, egui::Event::Paste(text) if text.starts_with(CLIPBOARD_MARK)))));
                let count = if s.two { 2 } else { 1 };
                let order: Vec<usize> = s.pointer_pane.into_iter().chain(0..count).filter(|i| *i < count).collect();
                if copied {
                    let selection = order.iter().map(|i| &s.panes[*i]).find(|p| !p.selected.is_empty() && p.page.is_some()).map(|p| (p.page.unwrap_or_default(), p.selected.clone()));
                    if let Some((page, selected)) = selection {
                        let ids: Vec<i64> = s.offers.get(&page).map(|o| o.iter().map(|o| o.id).filter(|id| selected.contains(id)).collect()).unwrap_or_default();
                        if !ids.is_empty() {
                            ctx.copy_text(clipboard_text(&ids));
                            copy_offers(s, ids);
                        }
                    }
                }
                if pasted {
                    if let (Some(page), Some(ids)) = (order.first().and_then(|i| s.panes[*i].page), paste_ids(s)) {
                        if s.page(page).is_some_and(|p| !is_front_page(p)) {
                            actions.push(Action::Place { ids, page, before: None, copy: true });
                        }
                    }
                }
            }
            // The Delete key deletes the furni selected in a window (asks first).
            if s.editor.is_none() && s.builder.is_none() && !ctx.wants_keyboard_input() && ctx.input(|i| i.key_pressed(egui::Key::Delete)) {
                let count = if s.two { 2 } else { 1 };
                if let Some(pane) = s.panes.iter().take(count).find(|p| !p.selected.is_empty() && p.page.is_some()) {
                    let page = pane.page.unwrap_or_default();
                    actions.push(Action::DeleteOffers { ids: pane.selected.clone(), page });
                }
            }
            if let Some(prompt) = s.prompt.as_mut() {
                if prompt.show(&ctx, palette) {
                    s.prompt = None;
                }
            }
            header(ui, palette, s, shared, &mut actions);
            ui.add_space(8.0);
            if !s.pages.is_empty() {
                let count = if s.two { 2 } else { 1 };
                let gap = 12.0;
                let width = ((ui.available_width() - gap * (count as f32 - 1.0)) / count as f32).max(420.0);
                let height = (ui.available_height() - 20.0).max(380.0);
                ui.horizontal_top(|ui| {
                    for index in 0..count {
                        if index > 0 {
                            ui.add_space(gap - ui.spacing().item_spacing.x);
                        }
                        ui.allocate_ui_with_layout(egui::vec2(width, height), egui::Layout::top_down(egui::Align::Min), |ui| {
                            window(ui, s, &mut self.images, index, width, height, &mut actions);
                        });
                    }
                });
                drag_label(&ctx, s, &mut self.images);
                // What the windows need: their page's offers and the furni of those offers.
                for pane in s.panes.iter().take(count) {
                    if let Some(page) = pane.page {
                        if !s.offers.contains_key(&page) && !s.loading.contains(&page) && !s.sample {
                            actions.push(Action::LoadOffers(page));
                        }
                    }
                }
                for action in &actions {
                    if let Action::LoadOffers(page) = action {
                        s.loading.insert(*page);
                    }
                }
                let mut missing: Vec<i64> = Vec::new();
                for pane in s.panes.iter().take(count) {
                    for offer in pane.page.and_then(|p| s.offers.get(&p)).into_iter().flatten() {
                        if let Some(id) = first_furni(offer) {
                            if !s.furni.contains_key(&id) && !s.furni_asked.contains(&id) && !missing.contains(&id) {
                                missing.push(id);
                            }
                        }
                    }
                }
                if !missing.is_empty() && !s.sample {
                    s.furni_asked.extend(missing.iter().copied());
                    actions.push(Action::FurniNames(missing));
                }
            }
            // The furni and page icons drawn this frame that this computer lacks come from the server, with the images
            // of the picker: only what is on screen, a few at a time.
            for key in self.images.wanted.drain(..) {
                if !s.fetched.contains_key(&key) && !s.fetch_wanted.contains(&key) {
                    s.fetch_wanted.push(key);
                }
            }
            // What failed a moment ago waits; the window draws again when its time has come.
            let now = Instant::now();
            if let Some(from) = s.fetch_wanted.iter().filter_map(|f| s.fetch_failed.get(f)).filter(|from| **from > now).min() {
                ctx.request_repaint_after(*from - now);
            }
            let mut wanted = std::mem::take(&mut s.fetch_wanted);
            wanted.retain(|f| s.may_fetch(f, now));
            s.fetch_wanted = wanted;
            if !s.fetch_wanted.is_empty() && !s.fetch_running && !s.sample {
                s.fetch_running = true;
                actions.push(Action::FetchFiles);
            }
        }
        let ctl = self.ctl(shared);
        for action in actions {
            match action {
                Action::Login => ctl.spawn(|c| c.open(true)),
                Action::Refresh => ctl.spawn(|c| async move { c.load_pages().await }),
                Action::LoadOffers(page) => ctl.spawn(move |c| async move { c.load_offers(page).await }),
                Action::FurniNames(ids) => ctl.spawn(move |c| async move { c.furni_names(ids).await }),
                Action::Place { ids, page, before, copy } => {
                    if self.state.lock().sample {
                        sample_place(&mut self.state.lock(), &ids, page, before, copy);
                    } else {
                        ctl.spawn(move |c| c.place(ids, page, before, copy));
                    }
                }
                Action::PlaceFurni { ids, page, before } => ctl.spawn(move |c| c.place_furni(ids, page, before)),
                Action::MovePage { id, parent, before } => ctl.spawn(move |c| c.move_page(id, parent, before)),
                Action::LoadUnoffered => ctl.spawn(|c| async move { c.load_unoffered().await }),
                Action::EditRow { table, id, furni, .. } if self.state.lock().sample => sample_editor(&mut self.state.lock(), table, id, furni),
                Action::EditRow { table, id, furni, page } => ctl.spawn(move |c| c.edit_row(table, id, furni, page)),
                Action::SaveRow => ctl.spawn(|c| c.save_row()),
                Action::ListCatalogueFiles => ctl.spawn(|c| c.list_catalogue_files()),
                Action::NewPage(parent) => ctl.spawn(move |c| c.new_page(parent)),
                Action::DeletePage(id) => ctl.spawn(move |c| c.delete_page(id)),
                Action::DeleteOffers { ids, page } => ctl.spawn(move |c| c.delete_offers(ids, page)),
                Action::SortByName(page) => ctl.spawn(move |c| c.sort_by_name(page)),
                Action::SortOffers { ids, page, sort } => {
                    let order = {
                        let s = self.state.lock();
                        // By the name the windows show (the habbicon's, the furni's, the chat bubble's), as players read it.
                        let sprites = self.images.habbicon_sprites.as_ref();
                        let named = |o: &Offer| match s.habbicons.get(&o.id).and_then(|h| sprites?.get(h)) {
                            Some(sprite) => sprite.name.clone(),
                            None => offer_name(o, first_furni(o).and_then(|id| s.furni.get(&id)), &s.chat_styles),
                        };
                        let class = |o: &Offer| first_furni(o).and_then(|id| s.furni.get(&id)).map(|f| (f.item_name.clone(), f.kind.clone())).unwrap_or_default();
                        s.offers.get(&page).map(|offers| sorted_offers(offers, &ids, sort, named, class)).unwrap_or_default()
                    };
                    if self.state.lock().sample {
                        sample_place(&mut self.state.lock(), &order, page, None, false);
                    } else {
                        ctl.spawn(move |c| c.sort_offers(order, page, sort));
                    }
                }
                Action::OpenBuilder(parent) => {
                    let mut s = self.state.lock();
                    s.builder = Some(Builder { parent, caption: String::new(), prefix: String::new(), only_new: true, price: s.new_price, found: None });
                }
                Action::OpenPageSort(parent) => {
                    let mut s = self.state.lock();
                    let sort = s.last_page_sort.unwrap_or(PageSort::of(&[(PageKey::Caption, false)]));
                    s.page_sort_form = Some((parent, sort));
                }
                Action::SortPages { parent, sort } => ctl.spawn(move |c| c.sort_pages(parent, sort)),
                Action::OpenSort { ids, page } => {
                    let mut s = self.state.lock();
                    let sort = opening_sort(s.last_sort, &SortKey::of_page(s.cat, &page_layout(&s.pages, page)));
                    s.sort_form = Some(SortForm { ids, page, sort });
                }
                Action::OpenOfferChange { ids, page } => {
                    let mut s = self.state.lock();
                    let first = s.offers.get(&page).and_then(|o| o.iter().find(|o| ids.contains(&o.id))).cloned().unwrap_or_default();
                    s.offer_change = Some(OfferChangeForm::of(ids, page, &first));
                }
                Action::ChangeOffers => ctl.spawn(|c| c.change_offers()),
                Action::OpenMoveOffers { ids, page, copy } => {
                    self.state.lock().move_offers = Some(MoveOffers { ids, from: page, search: String::new(), copy });
                }
                Action::OpenChatStylePicker(page) => {
                    let mut s = self.state.lock();
                    s.chat_style_picker = Some((page, s.new_price));
                }
                Action::NewChatStyleOffer { page, style } => ctl.spawn(move |c| c.new_chat_style_offer(page, style)),
                Action::OpenHabbiconPicker(page) => {
                    {
                        let mut s = self.state.lock();
                        s.habbicon_picker = Some(HabbiconPicker { page, price: s.new_price, search: String::new(), sold: None });
                    }
                    ctl.spawn(|c| async move { c.load_sold_habbicons().await });
                }
                Action::NewHabbiconOffer { page, habbicon, name } => ctl.spawn(move |c| c.new_habbicon_offer(page, habbicon, name)),
                Action::BuilderFind => ctl.spawn(|c| async move { c.builder_find().await }),
                Action::BuilderBuild => ctl.spawn(|c| c.builder_build()),
                Action::SearchFurni(text) => ctl.spawn(move |c| async move { c.search_furni(text).await }),
                Action::TranslateTexts => ctl.spawn(|c| c.translate_texts()),
                Action::FetchFiles => ctl.spawn(|c| c.fetch_files()),
                Action::Undo => ctl.spawn(|c| c.undo()),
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

/// A front page (layout frontpage, frontpage4, frontpage_featured ...): it shows promotions, never furni, so
/// nothing can be dropped on it.
fn is_front_page(page: &Page) -> bool {
    let layout = page.layout.trim().to_lowercase();
    layout.starts_with("frontpage") || layout == "builders_club_frontpage"
}

/// What was dropped on `response`, when it is a `P`. egui's `dnd_release_payload` takes the payload before it checks
/// its type, so asking for the wrong type first would throw a dragged page or furni away: look first.
fn released<P: std::any::Any + Send + Sync>(response: &egui::Response) -> Option<Arc<P>> {
    if egui::DragAndDrop::has_payload_of_type::<P>(&response.ctx) {
        response.dnd_release_payload::<P>()
    } else {
        None
    }
}

/// The furni an offer shows: its first items_base id.
pub(super) fn first_furni(offer: &Offer) -> Option<i64> {
    catalog_admin::item_ids(&offer.item_ids).and_then(|ids| ids.first().copied())
}

fn header(ui: &mut egui::Ui, palette: &Palette, s: &mut State, shared: &Shared, actions: &mut Vec<Action>) {
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.add(widgets::secondary_button(t("Back"))).clicked() {
                shared.request(Request::Go(AppPage::Dashboard));
            }
            let ready = (s.session.is_some() || s.sample) && !s.busy;
            let publish = if s.unpublished { t("Publish changes") } else { t("Publish") };
            if widgets::button(ui, ready && !s.sample, widgets::Look::Primary, publish).on_hover_text(t("The emulator loads the catalogue again and tells the players online to refresh it.")).clicked() {
                actions.push(Action::Publish);
            }
            if widgets::button(ui, ready && s.undo.is_some(), widgets::Look::Secondary, t("Undo")).on_hover_text(t("Puts the last drop back.")).clicked() {
                actions.push(Action::Undo);
            }
            if widgets::button(ui, ready && !s.sample, widgets::Look::Secondary, t("Refresh")).clicked() {
                actions.push(Action::Refresh);
            }
            let label = if s.two { t("One window") } else { t("Two windows") };
            if ui.add(widgets::secondary_button(label)).clicked() {
                s.two = !s.two;
            }
            if s.login_visible && ui.add(widgets::primary_button(t("Log in to MariaDB"))).clicked() {
                actions.push(Action::Login);
            }
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.add(egui::Label::new(RichText::new(&s.subtitle).size(12.0).color(palette.muted)).wrap());
            });
        });
    });
    let text = if s.status.text.is_empty() {
        t("Drag furni onto the other window, a page, or before another furni; hold Ctrl to copy. Ctrl- or Shift-click selects more.").to_string()
    } else {
        s.status.text.clone()
    };
    let color = if s.status.error { palette.error_text } else { palette.muted };
    ui.add(egui::Label::new(RichText::new(text).size(12.0).color(color)).wrap());
}

/// One catalogue window, drawn like the game's.
fn window(ui: &mut egui::Ui, s: &mut State, images: &mut Images, index: usize, width: f32, height: f32, actions: &mut Vec<Action>) {
    let ctx = ui.ctx().clone();
    egui::Frame::new()
        .fill(game::BODY)
        .stroke(Stroke::new(1.0_f32, game::FRAME))
        .corner_radius(CornerRadius::same(8))
        .show(ui, |ui| {
            ui.set_width(width - 2.0);
            ui.set_height(height - 2.0);
            ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
            title_bar(ui, s, index, width - 2.0);
            tabs(ui, &ctx, s, images, index, actions);
            ui.horizontal_top(|ui| {
                let body_height = ui.available_height();
                ui.allocate_ui_with_layout(egui::vec2(NAV_WIDTH, body_height), egui::Layout::top_down(egui::Align::Min), |ui| {
                    navigation(ui, &ctx, s, images, index, body_height, actions);
                });
                ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), body_height), egui::Layout::top_down(egui::Align::Min), |ui| {
                    content(ui, &ctx, s, images, index, actions);
                });
            });
        });
}

fn title_bar(ui: &mut egui::Ui, s: &mut State, index: usize, width: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 30.0), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius { nw: 8, ne: 8, sw: 0, se: 0 }, game::title());
    painter.line_segment([rect.left_bottom(), rect.right_bottom()], Stroke::new(1.0_f32, game::title_dark()));
    let path = s.panes[index].page.map(|p| s.path(p).join(" › ")).unwrap_or_default();
    painter.text(rect.left_center() + egui::vec2(12.0, 0.0), egui::Align2::LEFT_CENTER, if s.cat == Catalogue::Builders { t("Builders Club warehouse") } else { t("Catalogue") }, egui::FontId::proportional(14.0), Color32::WHITE);
    let galley = painter.layout(path, egui::FontId::proportional(11.5), Color32::from_rgb(214, 234, 244), (rect.width() - 120.0).max(40.0));
    let at = egui::pos2(rect.right() - 10.0 - galley.size().x, rect.center().y - galley.size().y / 2.0);
    painter.galley(at, galley, Color32::WHITE);
}

/// The root pages as tabs.
fn tabs(ui: &mut egui::Ui, ctx: &egui::Context, s: &mut State, images: &mut Images, index: usize, actions: &mut Vec<Action>) {
    let mut roots: Vec<(i64, String, i64, bool)> = s.roots().iter().map(|p| (p.id, p.caption.clone(), p.icon_image, p.visible)).collect();
    roots.push((UNOFFERED, t("Without offer").to_string(), -1, true));
    let mut chosen = None;
    egui::Frame::new().fill(game::tab()).inner_margin(egui::Margin { left: 6, right: 6, top: 6, bottom: 0 }).show(ui, |ui| {
        ui.set_width(ui.available_width());
        egui::ScrollArea::horizontal().id_salt(("catalog-tabs", index)).scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                for (id, caption, icon, visible) in &roots {
                    let active = s.panes[index].root == Some(*id);
                    let font = egui::FontId::proportional(12.0);
                    let text_width = ui.painter().layout_no_wrap(caption.clone(), font.clone(), game::TEXT).size().x;
                    let size = egui::vec2(text_width + if *id == UNOFFERED { 18.0 } else { 34.0 }, 26.0);
                    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
                    // A page dropped on a tab goes under that root page.
                    let page_drop = *id != UNOFFERED && response.dnd_hover_payload::<DragPage>().is_some();
                    let fill = if active || page_drop { game::BODY } else if response.hovered() { game::tab_hover() } else { game::tab() };
                    ui.painter().rect_filled(rect, CornerRadius { nw: 6, ne: 6, sw: 0, se: 0 }, fill);
                    if page_drop {
                        ui.painter().rect_stroke(rect, CornerRadius { nw: 6, ne: 6, sw: 0, se: 0 }, Stroke::new(2.0_f32, game::DROP), egui::StrokeKind::Inside);
                    }
                    let mut x = rect.left() + 9.0;
                    if *id != UNOFFERED {
                        if let Some(texture) = images.page(ctx, *icon) {
                            sharp_image(ui.painter(), &texture, rect.left_center() + egui::vec2(14.0, 0.0), egui::vec2(22.0, 22.0), 1);
                        }
                        x = rect.left() + 26.0;
                    }
                    let color = if *id == UNOFFERED { game::accent() } else if *visible { game::TEXT } else { game::HIDDEN };
                    ui.painter().text(egui::pos2(x, rect.center().y), egui::Align2::LEFT_CENTER, caption, font, color);
                    if *id != UNOFFERED {
                        response.context_menu(|ui| page_menu(ui, s, *id, false, actions));
                    }
                    if let Some(page) = released::<DragPage>(&response) {
                        if *id != UNOFFERED {
                            actions.push(Action::MovePage { id: page.0, parent: *id, before: None });
                        }
                    } else if response.clicked() {
                        chosen = Some(*id);
                    }
                }
            });
        });
    });
    if let Some(id) = chosen {
        let pane = &mut s.panes[index];
        pane.root = Some(id);
        pane.page = (id != UNOFFERED).then_some(id);
        pane.selected.clear();
        pane.search.clear();
        pane.offer_search.clear();
        if id == UNOFFERED && s.unoffered.is_none() && !s.unoffered_loading && !s.sample {
            s.unoffered_loading = true;
            actions.push(Action::LoadUnoffered);
        }
    }
}

/// Text fields as the game draws them: white with a grey edge and dark text, also in the dark theme.
fn light_fields(ui: &mut egui::Ui) {
    let visuals = ui.visuals_mut();
    visuals.extreme_bg_color = Color32::WHITE;
    visuals.override_text_color = Some(game::TEXT);
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, game::TILE_EDGE);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, game::accent());
    // Buttons in the light panes: light grey like the game's, so their dark text reads (the app's own dark blue made
    // Select all and Clear almost unreadable here).
    for (state, fill) in [
        (&mut visuals.widgets.inactive, game::TILE),
        (&mut visuals.widgets.hovered, Color32::from_rgb(222, 227, 232)),
        (&mut visuals.widgets.active, game::TILE_EDGE),
    ] {
        state.weak_bg_fill = fill;
        state.bg_fill = fill;
    }
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, game::accent());
    visuals.selection.stroke = Stroke::new(1.0_f32, game::accent());
    visuals.text_cursor.stroke = Stroke::new(1.5_f32, game::TEXT);
}

/// Draws `texture` as the game does: each of its pixels on whole screen pixels (1:1, or `zoom` times when that fits),
/// on the screen's pixel grid, so the icons stay sharp at every display scale (125 %, 150 %, ...). An image larger
/// than `room` is made smaller to fit.
fn sharp_image(painter: &egui::Painter, texture: &egui::TextureHandle, center: egui::Pos2, room: egui::Vec2, zoom: u32) {
    let [w, h] = texture.size().map(|v| v as f32);
    sharp_part(painter, texture, [0.0, 0.0, w, h], center, room, zoom);
}

/// [`sharp_image`] of a part of a texture (x, y, width, height in its pixels), such as one sprite of a sheet.
fn sharp_part(painter: &egui::Painter, texture: &egui::TextureHandle, part: [f32; 4], center: egui::Pos2, room: egui::Vec2, zoom: u32) {
    let ppp = painter.ctx().pixels_per_point();
    let [tw, th] = texture.size().map(|v| v.max(1) as f32);
    let (w, h) = (part[2].max(1.0), part[3].max(1.0));
    let fits = ((room.x * ppp) / w).min((room.y * ppp) / h);
    let factor = if fits >= 1.0 { fits.floor().clamp(1.0, zoom.max(1) as f32) } else { fits };
    let size = egui::vec2(w * factor / ppp, h * factor / ppp);
    let snap = |v: f32| (v * ppp).round() / ppp;
    let min = egui::pos2(snap(center.x - size.x / 2.0), snap(center.y - size.y / 2.0));
    let uv = egui::Rect::from_min_size(egui::pos2(part[0] / tw, part[1] / th), egui::vec2(w / tw, h / th));
    painter.image(texture.id(), egui::Rect::from_min_size(min, size), uv, Color32::WHITE);
}

fn uv() -> egui::Rect {
    egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0))
}

/// Where a page dragged over a tree row lands.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Zone {
    Before,
    Into,
    After,
}

/// The page tree of the open tab (or, with a search, every page that matches). Each row takes dropped furni, and
/// rows are dragged like folders: onto the middle of a page to go under it, onto its top or bottom edge to go before
/// or after it.
fn navigation(ui: &mut egui::Ui, ctx: &egui::Context, s: &mut State, images: &mut Images, index: usize, height: f32, actions: &mut Vec<Action>) {
    egui::Frame::new().fill(game::NAV).inner_margin(egui::Margin::same(6)).show(ui, |ui| {
        ui.set_width(NAV_WIDTH - 12.0);
        ui.set_height(height - 12.0);
        ui.spacing_mut().item_spacing.y = 4.0;
        light_fields(ui);
        if s.panes[index].root == Some(UNOFFERED) {
            ui.add(egui::TextEdit::singleline(&mut s.panes[index].furni_search).hint_text(RichText::new(t("Search furni")).italics()).desired_width(NAV_WIDTH - 12.0));
            // Select every furni the search finds at once, to drag them together.
            let found: Arc<Vec<i64>> = match s.unoffered.clone() {
                Some(list) => found_furni(&mut s.panes[index], &list),
                None => Arc::default(),
            };
            let pane = &mut s.panes[index];
            ui.horizontal_wrapped(|ui| {
                let label = if pane.furni_search.trim().is_empty() {
                    tf("Select all ({count})", &[("count", &found.len().to_string())])
                } else {
                    tf("Select all found ({count})", &[("count", &found.len().to_string())])
                };
                if widgets::enabled(ui, !found.is_empty(), egui::Button::new(RichText::new(label).size(11.5))).on_hover_text(t("Selects every furni the search finds (Ctrl+A); then drag one of them to take them all.")).clicked() {
                    pane.furni_selected = found.to_vec();
                }
                if !pane.furni_selected.is_empty() && ui.add(egui::Button::new(RichText::new(tf("Clear ({count})", &[("count", &pane.furni_selected.len().to_string())])).size(11.5))).clicked() {
                    pane.furni_selected.clear();
                }
            });
            ui.add_space(6.0);
            if s.cat == Catalogue::Builders {
                ui.add(egui::Label::new(RichText::new(t("Furni the Builders Club warehouse has no offer for yet. Drag them onto a page in the other window (or a page in its tree): each gets an offer there, free for members to place.")).size(11.5).color(game::MUTED)).wrap());
                return;
            }
            ui.add(egui::Label::new(RichText::new(t("Furni no offer sells yet. Drag them onto a page in the other window (or a page in its tree): each gets an offer at the price below there.")).size(11.5).color(game::MUTED)).wrap());
            ui.add_space(8.0);
            ui.label(RichText::new(t("Price of the new offers")).size(12.0).strong().color(game::TEXT));
            let price = &mut s.new_price;
            egui::Grid::new(("catalog-new-price", index)).num_columns(2).spacing([6.0, 4.0]).show(ui, |ui| {
                ui.label(RichText::new(t("Credits")).size(11.5).color(game::TEXT));
                ui.add(egui::DragValue::new(&mut price.0).range(0..=1_000_000_000));
                ui.end_row();
                ui.label(RichText::new(t("Points")).size(11.5).color(game::TEXT));
                ui.add(egui::DragValue::new(&mut price.1).range(0..=1_000_000_000));
                ui.end_row();
                ui.label(RichText::new(t("Points type")).size(11.5).color(game::TEXT)).on_hover_text(t("0 duckets, 5 diamonds; other numbers are the hotel's own points."));
                ui.add(egui::DragValue::new(&mut price.2).range(0..=1000));
                ui.end_row();
            });
            // As the new offers' tiles will show it.
            let (credits, points, points_type) = s.new_price;
            editor_prices(ui, images, &Offer { cost_credits: credits, cost_points: points, points_type, ..Offer::default() }, false);
            return;
        }
        ui.add(egui::TextEdit::singleline(&mut s.panes[index].search).hint_text(RichText::new(t("Search pages")).italics()).desired_width(NAV_WIDTH - 12.0));
        let search = s.panes[index].search.trim().to_lowercase();
        let mut rows: Vec<(i64, usize, bool)> = Vec::new();
        if search.is_empty() {
            if let Some(root) = s.panes[index].root {
                // depth first: the tab's pages, opened where expanded.
                let mut stack: Vec<(i64, usize)> = s.children(root).iter().rev().map(|p| (p.id, 0)).collect();
                while let Some((id, depth)) = stack.pop() {
                    let children: Vec<i64> = s.children(id).iter().map(|p| p.id).collect();
                    rows.push((id, depth, !children.is_empty()));
                    if s.panes[index].expanded.contains(&id) && depth < 10 {
                        stack.extend(children.iter().rev().map(|c| (*c, depth + 1)));
                    }
                }
            }
        } else {
            rows = s.pages.iter().filter(|p| p.caption.to_lowercase().contains(&search) || p.id.to_string() == search).map(|p| (p.id, 0, false)).collect();
        }
        egui::ScrollArea::vertical().id_salt(("catalog-nav", index)).auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            for (id, depth, has_children) in rows {
                let Some(page) = s.page(id).cloned() else { continue };
                let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW), Sense::click_and_drag());
                let active = s.panes[index].page == Some(id);
                let locked = is_front_page(&page);
                let furni_over = !locked && (response.dnd_hover_payload::<DragOffers>().is_some() || response.dnd_hover_payload::<DragFurni>().is_some());
                // A page dragged over this row: before, into or after it (never into itself or its own pages).
                let page_zone = response.dnd_hover_payload::<DragPage>().and_then(|dragged| {
                    let y = ctx.pointer_latest_pos()?.y;
                    let zone = if y < rect.top() + rect.height() * 0.28 {
                        Zone::Before
                    } else if y > rect.bottom() - rect.height() * 0.28 {
                        Zone::After
                    } else {
                        Zone::Into
                    };
                    let parent = if zone == Zone::Into { id } else { page.parent_id };
                    let allowed = dragged.0 != id && catalog_admin::page_move_problem(&s.pages, dragged.0, parent).is_none() && !(zone == Zone::Into && locked);
                    allowed.then_some(zone)
                });
                let highlight = furni_over || page_zone == Some(Zone::Into);
                let fill = if highlight {
                    game::tile_selected()
                } else if active {
                    game::active()
                } else if response.hovered() {
                    game::nav_hover()
                } else {
                    game::NAV
                };
                ui.painter().rect_filled(rect, CornerRadius::same(4), fill);
                if highlight {
                    ui.painter().rect_stroke(rect, CornerRadius::same(4), Stroke::new(2.0_f32, game::DROP), egui::StrokeKind::Inside);
                }
                response.context_menu(|ui| page_menu(ui, s, id, false, actions));
                match page_zone {
                    Some(Zone::Before) => {
                        ui.painter().line_segment([rect.left_top() + egui::vec2(depth as f32 * 12.0, 0.0), rect.right_top()], Stroke::new(3.0_f32, game::DROP));
                    }
                    Some(Zone::After) => {
                        ui.painter().line_segment([rect.left_bottom() + egui::vec2(depth as f32 * 12.0, 0.0), rect.right_bottom()], Stroke::new(3.0_f32, game::DROP));
                    }
                    _ => {}
                }
                let mut x = rect.left() + 4.0 + depth as f32 * 12.0;
                let text_color = if active && !highlight { game::active_text() } else if page.visible { game::TEXT } else { game::HIDDEN };
                if has_children {
                    let open = s.panes[index].expanded.contains(&id);
                    ui.painter().text(egui::pos2(x + 4.0, rect.center().y), egui::Align2::CENTER_CENTER, if open { "▾" } else { "▸" }, egui::FontId::proportional(12.0), text_color);
                }
                x += 12.0;
                if let Some(texture) = images.page(ctx, page.icon_image) {
                    sharp_image(ui.painter(), &texture, egui::pos2(x + 9.0, rect.center().y), egui::vec2(22.0, ROW), 1);
                }
                x += 24.0;
                let caption = if page.enabled { page.caption.clone() } else { format!("{} ({})", page.caption, t("off")) };
                let galley = ui.painter().layout(caption, egui::FontId::proportional(12.0), text_color, (rect.right() - x - 4.0).max(10.0));
                ui.painter().galley(egui::pos2(x, rect.center().y - galley.size().y / 2.0), galley, text_color);
                if let (Some(payload), false) = (released::<DragOffers>(&response), locked) {
                    let copy = ctx.input(|i| i.modifiers.command || i.modifiers.ctrl);
                    actions.push(Action::Place { ids: payload.ids.clone(), page: id, before: None, copy });
                } else if let (Some(payload), false) = (released::<DragFurni>(&response), locked) {
                    actions.push(Action::PlaceFurni { ids: payload.0.clone(), page: id, before: None });
                } else if let (Some(dragged), Some(zone)) = (released::<DragPage>(&response), page_zone) {
                    let (parent, before) = match zone {
                        Zone::Into => (id, None),
                        Zone::Before => (page.parent_id, Some(id)),
                        Zone::After => {
                            let siblings: Vec<i64> = s.children(page.parent_id).iter().map(|p| p.id).filter(|p| *p != dragged.0).collect();
                            let next = siblings.iter().position(|p| *p == id).and_then(|i| siblings.get(i + 1)).copied();
                            (page.parent_id, next)
                        }
                    };
                    if zone == Zone::Into {
                        s.panes[index].expanded.insert(id);
                    }
                    actions.push(Action::MovePage { id: dragged.0, parent, before });
                } else if response.drag_started() && !s.sample {
                    egui::DragAndDrop::set_payload(ctx, DragPage(id));
                } else if response.clicked() {
                    let root = s.root_of(id);
                    let pane = &mut s.panes[index];
                    // Clicking the page that is already open, or a page that is not expanded yet, toggles it.
                    if has_children
                        && (pane.page == Some(id) || !pane.expanded.contains(&id))
                        && !pane.expanded.insert(id)
                        && pane.page == Some(id)
                    {
                        pane.expanded.remove(&id);
                    }
                    pane.page = Some(id);
                    pane.selected.clear();
                    if !search.is_empty() {
                        pane.root = Some(root);
                    }
                }
            }
        });
    });
}

/// The open page: its title, the furni grid (drop targets) and the info box of the selected furni.
fn content(ui: &mut egui::Ui, ctx: &egui::Context, s: &mut State, images: &mut Images, index: usize, actions: &mut Vec<Action>) {
    if s.panes[index].root == Some(UNOFFERED) {
        unoffered(ui, ctx, s, images, index, actions);
        return;
    }
    let Some(page_id) = s.panes[index].page else { return };
    let Some(page) = s.page(page_id).cloned() else { return };
    let offers = s.offers.get(&page_id).cloned();
    egui::Frame::new().inner_margin(egui::Margin::same(8)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        // The page bar: icon, caption, what it holds; right-click edits the page.
        let (bar, bar_response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 40.0), Sense::click());
        bar_response.on_hover_text(t("Right-click: edit the page")).context_menu(|ui| page_menu(ui, s, page_id, true, actions));
        ui.painter().rect_filled(bar, CornerRadius::same(6), game::page_bar());
        if let Some(texture) = images.page(ctx, page.icon_image) {
            sharp_image(ui.painter(), &texture, bar.left_center() + egui::vec2(22.0, 0.0), egui::vec2(34.0, 34.0), 1);
        }
        ui.painter().text(bar.left_center() + egui::vec2(44.0, -7.0), egui::Align2::LEFT_CENTER, &page.caption, egui::FontId::proportional(15.0), game::TEXT);
        let mut facts = vec![page.layout.clone(), format!("id {}", page.id)];
        if !page.visible {
            facts.push(t("hidden").into());
        }
        if !page.enabled {
            facts.push(t("off").into());
        }
        if page.min_rank > 1 {
            facts.push(tf("rank {rank}+", &[("rank", &page.min_rank.to_string())]));
        }
        ui.painter().text(bar.left_center() + egui::vec2(44.0, 9.0), egui::Align2::LEFT_CENTER, facts.join(" · "), egui::FontId::proportional(11.0), game::MUTED);
        ui.add_space(8.0);

        if is_front_page(&page) {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 70.0), Sense::hover());
            ui.painter().rect_filled(rect, CornerRadius::same(6), Color32::WHITE);
            ui.painter().rect_stroke(rect, CornerRadius::same(6), Stroke::new(1.0_f32, game::TILE_EDGE), egui::StrokeKind::Inside);
            let text = t("The front page shows the promotions of HOTEL → Catalogue (Front page tab), not furni: it is locked here. Open a page in the tree to drag furni.");
            let galley = ui.painter().layout(text.to_string(), egui::FontId::proportional(12.5), game::MUTED, rect.width() - 24.0);
            ui.painter().galley(egui::pos2(rect.left() + 12.0, rect.center().y - galley.size().y / 2.0), galley, game::MUTED);
            return;
        }

        let Some(offers) = offers else {
            ui.label(RichText::new(t("Loading ...")).color(game::MUTED));
            return;
        };
        // Find offers on the page, and select every one it finds (or all of them) at once, to drag them together.
        let searching = !s.panes[index].offer_search.trim().is_empty();
        // Without a search every offer is found: no name to work out for each one, each frame.
        let found: Vec<i64> = if searching {
            let search = s.panes[index].offer_search.clone();
            offers.iter().filter(|o| offer_matches(s, o, &search)).map(|o| o.id).collect()
        } else {
            offers.iter().map(|o| o.id).collect()
        };
        let found_set: HashSet<i64> = if searching { found.iter().copied().collect() } else { HashSet::new() };
        ui.horizontal(|ui| {
            light_fields(ui);
            let pane = &mut s.panes[index];
            ui.add(egui::TextEdit::singleline(&mut pane.offer_search).hint_text(RichText::new(t("Find on this page")).italics()).desired_width(200.0));
            let label = if searching {
                tf("Select all found ({count})", &[("count", &found.len().to_string())])
            } else {
                tf("Select all ({count})", &[("count", &found.len().to_string())])
            };
            if widgets::enabled(ui, !found.is_empty(), egui::Button::new(RichText::new(label).size(11.5)))
                .on_hover_text(t("Selects every offer the search finds (Ctrl+A over the page); then drag one of them to take them all."))
                .clicked()
            {
                pane.selected = found.clone();
                pane.anchor = found.first().copied();
            }
            if !pane.selected.is_empty() {
                ui.label(RichText::new(tf("{count} selected.", &[("count", &pane.selected.len().to_string())])).size(11.5).color(game::MUTED));
                if ui.add(egui::Button::new(RichText::new(tf("Clear ({count})", &[("count", &pane.selected.len().to_string())])).size(11.5))).clicked() {
                    pane.selected.clear();
                    pane.anchor = None;
                }
            }
        });
        ui.add_space(6.0);
        let info_height = 96.0;
        let grid_height = (ui.available_height() - info_height - 8.0).max(120.0);
        let width = ui.available_width();
        // Clicks: a right-click on the page's empty room opens its menu (the furni, drawn later, take their own).
        let (area, area_response) = ui.allocate_exact_size(egui::vec2(width, grid_height), Sense::click());
        // Ctrl+A over the page selects what the search finds (every offer without a search).
        if ui.rect_contains_pointer(area) && !ctx.wants_keyboard_input() && ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::A)) {
            s.panes[index].selected = found.clone();
            s.panes[index].anchor = found.first().copied();
        }
        let mut grid = ui.new_child(egui::UiBuilder::new().max_rect(area));
        let mut hovered_before: Option<(i64, egui::Rect)> = None;
        egui::ScrollArea::vertical().id_salt(("catalog-grid", index, page_id)).auto_shrink([false, false]).show(&mut grid, |ui| {
            let columns = ((width - 4.0) / (TILE + 6.0)).floor().max(1.0) as usize;
            let price_height = if s.cat == Catalogue::Normal { PRICE_HEIGHT } else { 0.0 };
            if offers.is_empty() {
                ui.label(RichText::new(t("No furni on this page: drop some here.")).color(game::MUTED));
            }
            for row in offers.chunks(columns) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    for offer in row {
                        // In the catalogue the price goes under the tile, as in the client (two lines for two prices).
                        let (cell, response) = ui.allocate_exact_size(egui::vec2(TILE, TILE + price_height), Sense::click_and_drag());
                        // Only the tiles on screen are drawn, and only their icons are loaded.
                        if !ui.is_rect_visible(cell) {
                            continue;
                        }
                        let rect = egui::Rect::from_min_size(cell.min, egui::vec2(TILE, TILE));
                        let selected = s.panes[index].selected.contains(&offer.id);
                        let painter = ui.painter();
                        painter.rect_filled(rect, CornerRadius::same(6), if selected { game::tile_selected() } else { game::TILE });
                        painter.rect_stroke(rect, CornerRadius::same(6), Stroke::new(if selected { 2.0_f32 } else { 1.0 }, if selected { game::accent() } else { game::TILE_EDGE }), egui::StrokeKind::Inside);
                        let furni = first_furni(offer).and_then(|id| s.furni.get(&id)).cloned();
                        draw_furni(painter, ctx, images, furni.as_ref(), offer, rect.shrink(4.0), 1);
                        let club = offer.club_only && s.cat == Catalogue::Normal;
                        if offer.limited_stack > 0 {
                            // Under the HC marker when there is one.
                            let at = if club { rect.right_bottom() + egui::vec2(-4.0, -3.0) } else { rect.right_top() + egui::vec2(-4.0, 3.0) };
                            let align = if club { egui::Align2::RIGHT_BOTTOM } else { egui::Align2::RIGHT_TOP };
                            painter.text(at, align, "LTD", egui::FontId::proportional(9.0), game::DROP);
                        }
                        if club {
                            if let Some(hc) = images.hc() {
                                let hc_rect = egui::Rect::from_min_size(rect.right_top() + egui::vec2(-19.0, 3.0), egui::vec2(15.0, 15.0));
                                painter.image(hc.id(), hc_rect, uv(), Color32::WHITE);
                            }
                        }
                        if price_height > 0.0 {
                            draw_prices(painter, images, offer, egui::Rect::from_min_max(egui::pos2(cell.left(), rect.bottom() + 2.0), cell.max));
                        }
                        // While searching, what the search does not find is dimmed.
                        if searching && !found_set.contains(&offer.id) {
                            painter.rect_filled(cell, CornerRadius::same(6), Color32::from_black_alpha(140));
                        }
                        if catalog_admin::item_ids(&offer.item_ids).is_some_and(|ids| ids.len() > 1) {
                            painter.text(rect.left_top() + egui::vec2(4.0, 3.0), egui::Align2::LEFT_TOP, "+", egui::FontId::proportional(11.0), game::accent());
                        }
                        let response = response.on_hover_text(shown_name(images, offer, furni.as_ref()));
                        let bundle: Vec<i64> = catalog_admin::item_ids(&offer.item_ids).unwrap_or_default();
                        response.context_menu(|ui| {
                            if ui.button(t("Edit offer (catalog_items) ...")).clicked() {
                                actions.push(Action::EditRow { table: "catalog_items", id: offer.id, furni: bundle.first().copied(), page: Some(page_id) });
                                ui.close_menu();
                            }
                            ui.separator();
                            for id in &bundle {
                                let name = s.furni.get(id).map(|f| if f.public_name.is_empty() { f.item_name.clone() } else { f.public_name.clone() }).unwrap_or_else(|| id.to_string());
                                let label = if bundle.len() > 1 { tf("Edit furni: {name}", &[("name", &name)]) } else { t("Edit furni (items_base) ...").to_string() };
                                if ui.button(label).clicked() {
                                    actions.push(Action::EditRow { table: "items_base", id: *id, furni: Some(*id), page: None });
                                    ui.close_menu();
                                }
                            }
                            ui.separator();
                            // The selection when this furni is in it, else this one.
                            let selected = &s.panes[index].selected;
                            let ids: Vec<i64> = if selected.contains(&offer.id) { offers.iter().map(|o| o.id).filter(|id| selected.contains(id)).collect() } else { vec![offer.id] };
                            let label = if ids.len() > 1 { tf("Move {count} offers to another page ...", &[("count", &ids.len().to_string())]) } else { t("Move to another page ...").to_string() };
                            if ui.button(label).clicked() {
                                actions.push(Action::OpenMoveOffers { ids: ids.clone(), page: page_id, copy: false });
                                ui.close_menu();
                            }
                            let label = if ids.len() > 1 { tf("Copy {count} offers (Ctrl+C)", &[("count", &ids.len().to_string())]) } else { t("Copy (Ctrl+C)").to_string() };
                            if ui.button(label).clicked() {
                                ui.ctx().copy_text(clipboard_text(&ids));
                                copy_offers(s, ids.clone());
                                ui.close_menu();
                            }
                            if let Some(paste) = paste_ids(s) {
                                if ui.button(tf("Paste {count} offers here", &[("count", &paste.len().to_string())])).clicked() {
                                    actions.push(Action::Place { ids: paste, page: page_id, before: Some(offer.id), copy: true });
                                    ui.close_menu();
                                }
                            }
                            let label = if ids.len() > 1 { tf("Copy {count} offers to a page ...", &[("count", &ids.len().to_string())]) } else { t("Copy to a page ...").to_string() };
                            if ui.button(label).clicked() {
                                actions.push(Action::OpenMoveOffers { ids: ids.clone(), page: page_id, copy: true });
                                ui.close_menu();
                            }
                            // Sorting: the selection among its own places, or the whole page for one offer.
                            let sorted: Vec<i64> = if ids.len() > 1 { ids.clone() } else { offers.iter().map(|o| o.id).collect() };
                            let count = ids.len().to_string();
                            let mut sorts = Vec::new();
                            if ids.len() > 1 {
                                sorts.push((tf("Sort {count} offers by name, A to Z", &[("count", &count)]), OfferSort::NAME_UP));
                                sorts.push((tf("Sort {count} offers by name, Z to A", &[("count", &count)]), OfferSort::NAME_DOWN));
                            } else {
                                sorts.push((t("Sort the page by name, A to Z").to_string(), OfferSort::NAME_UP));
                                sorts.push((t("Sort the page by name, Z to A").to_string(), OfferSort::NAME_DOWN));
                            }
                            if s.cat == Catalogue::Normal {
                                if ids.len() > 1 {
                                    sorts.push((tf("Sort {count} offers by price, cheapest first", &[("count", &count)]), OfferSort::CHEAPEST));
                                    sorts.push((tf("Sort {count} offers by price, most expensive first", &[("count", &count)]), OfferSort::DEAREST));
                                } else {
                                    sorts.push((t("Sort the page by price, cheapest first").to_string(), OfferSort::CHEAPEST));
                                    sorts.push((t("Sort the page by price, most expensive first").to_string(), OfferSort::DEAREST));
                                }
                            }
                            ui.menu_button(t("Sort"), |ui| {
                                for (label, sort) in sorts {
                                    if ui.button(label).clicked() {
                                        actions.push(Action::SortOffers { ids: sorted.clone(), page: page_id, sort });
                                        ui.close_menu();
                                    }
                                }
                                ui.separator();
                                let label = if ids.len() > 1 { tf("Sort {count} offers on up to 3 keys ...", &[("count", &count)]) } else { t("Sort the page on up to 3 keys ...").to_string() };
                                if ui.button(label).clicked() {
                                    actions.push(Action::OpenSort { ids: sorted.clone(), page: page_id });
                                    ui.close_menu();
                                }
                            });
                            if s.cat == Catalogue::Normal && !s.sample {
                                let label = if ids.len() > 1 { tf("Change price, amount and HC of {count} offers ...", &[("count", &ids.len().to_string())]) } else { t("Change price, amount and HC ...").to_string() };
                                if ui.button(label).clicked() {
                                    actions.push(Action::OpenOfferChange { ids: ids.clone(), page: page_id });
                                    ui.close_menu();
                                }
                            }
                            let label = if ids.len() > 1 { tf("Delete {count} offers ...", &[("count", &ids.len().to_string())]) } else { t("Delete offer ...").to_string() };
                            if ui.button(label).clicked() {
                                actions.push(Action::DeleteOffers { ids, page: page_id });
                                ui.close_menu();
                            }
                        });
                        if response.dnd_hover_payload::<DragOffers>().is_some() || response.dnd_hover_payload::<DragFurni>().is_some() {
                            hovered_before = Some((offer.id, rect));
                        }
                        if let Some(payload) = released::<DragFurni>(&response) {
                            actions.push(Action::PlaceFurni { ids: payload.0.clone(), page: page_id, before: Some(offer.id) });
                        }
                        if let Some(payload) = released::<DragOffers>(&response) {
                            let copy = ctx.input(|i| i.modifiers.command || i.modifiers.ctrl);
                            // Dropped on itself (a click that moved a little): nothing changes.
                            if copy || !payload.ids.contains(&offer.id) {
                                actions.push(Action::Place { ids: payload.ids.clone(), page: page_id, before: Some(offer.id), copy });
                            }
                        } else if response.drag_started() {
                            let pane = &mut s.panes[index];
                            if !pane.selected.contains(&offer.id) {
                                pane.selected = vec![offer.id];
                                pane.anchor = Some(offer.id);
                            }
                            // In the page's order.
                            let ids: Vec<i64> = offers.iter().map(|o| o.id).filter(|id| pane.selected.contains(id)).collect();
                            egui::DragAndDrop::set_payload(ctx, DragOffers { ids, from: index });
                        } else if response.clicked() {
                            select(&mut s.panes[index], &offers, offer.id, ctx);
                        }
                    }
                });
                ui.add_space(6.0);
            }
        });
        // Where it lands: before the furni under the pointer, or at the end of the page.
        if let Some((_, rect)) = hovered_before {
            ui.painter().line_segment([rect.left_top() + egui::vec2(-3.5, 2.0), rect.left_bottom() + egui::vec2(-3.5, -2.0)], Stroke::new(3.0_f32, game::DROP));
        } else if area_response.dnd_hover_payload::<DragOffers>().is_some() || area_response.dnd_hover_payload::<DragFurni>().is_some() {
            ui.painter().rect_stroke(area, CornerRadius::same(6), Stroke::new(2.0_f32, game::DROP), egui::StrokeKind::Inside);
        }
        if area_response.contains_pointer() {
            s.pointer_pane = Some(index);
        }
        let paste = paste_ids(s).filter(|_| !is_front_page(&page));
        let chat_style = s.cat == Catalogue::Normal && !s.sample;
        let habbicons = habbicon_offers(s, page_id);
        if paste.is_some() || chat_style {
            area_response.context_menu(|ui| {
                if let Some(ids) = &paste {
                    if ui.button(tf("Paste {count} offers here", &[("count", &ids.len().to_string())])).clicked() {
                        actions.push(Action::Place { ids: ids.clone(), page: page_id, before: None, copy: true });
                        ui.close_menu();
                    }
                }
                if chat_style && ui.button(t("New chat style offer ...")).clicked() {
                    actions.push(Action::OpenChatStylePicker(page_id));
                    ui.close_menu();
                }
                if chat_style && ui.button(t("New habbicon offer ...")).clicked() {
                    actions.push(Action::OpenHabbiconPicker(page_id));
                    ui.close_menu();
                }
                if chat_style && !habbicons.is_empty() && ui.button(tf("Change price, amount and HC of the {count} habbicon offers ...", &[("count", &habbicons.len().to_string())])).clicked() {
                    actions.push(Action::OpenOfferChange { ids: habbicons.clone(), page: page_id });
                    ui.close_menu();
                }
                if !habbicons.is_empty() && ui.button(tf("Move the {count} habbicon offers to another page ...", &[("count", &habbicons.len().to_string())])).clicked() {
                    actions.push(Action::OpenMoveOffers { ids: habbicons.clone(), page: page_id, copy: false });
                    ui.close_menu();
                }
                if !habbicons.is_empty() && ui.button(tf("Copy the {count} habbicon offers to a page ...", &[("count", &habbicons.len().to_string())])).clicked() {
                    actions.push(Action::OpenMoveOffers { ids: habbicons.clone(), page: page_id, copy: true });
                    ui.close_menu();
                }
                if habbicons.len() > 1 {
                    for (label, sort) in habbicon_sorts(habbicons.len()) {
                        if ui.button(label).clicked() {
                            actions.push(Action::SortOffers { ids: habbicons.clone(), page: page_id, sort });
                            ui.close_menu();
                        }
                    }
                }
                if chat_style && !habbicons.is_empty() && ui.button(tf("Delete the {count} habbicon offers ...", &[("count", &habbicons.len().to_string())])).clicked() {
                    actions.push(Action::DeleteOffers { ids: habbicons.clone(), page: page_id });
                    ui.close_menu();
                }
            });
        }
        if hovered_before.is_none() {
            if let Some(payload) = released::<DragOffers>(&area_response) {
                let copy = ctx.input(|i| i.modifiers.command || i.modifiers.ctrl);
                actions.push(Action::Place { ids: payload.ids.clone(), page: page_id, before: None, copy });
            }
            if let Some(payload) = released::<DragFurni>(&area_response) {
                actions.push(Action::PlaceFurni { ids: payload.0.clone(), page: page_id, before: None });
            }
        }
        ui.add_space(8.0);
        info_box(ui, ctx, s, images, index, &offers, info_height);
    });
}

/// The Without offer tab: the furni no offer sells, as tiles to drag onto a page.
fn unoffered(ui: &mut egui::Ui, ctx: &egui::Context, s: &mut State, images: &mut Images, index: usize, actions: &mut Vec<Action>) {
    egui::Frame::new().inner_margin(egui::Margin::same(8)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        let (bar, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 40.0), Sense::hover());
        ui.painter().rect_filled(bar, CornerRadius::same(6), game::page_bar());
        ui.painter().text(bar.left_center() + egui::vec2(12.0, -7.0), egui::Align2::LEFT_CENTER, t("Without offer"), egui::FontId::proportional(15.0), game::TEXT);
        let Some(list) = s.unoffered.clone() else {
            ui.painter().text(bar.left_center() + egui::vec2(12.0, 9.0), egui::Align2::LEFT_CENTER, t("Reading the furni and the offers ..."), egui::FontId::proportional(11.0), game::MUTED);
            return;
        };
        let found = found_furni(&mut s.panes[index], &list);
        let first: HashSet<i64> = found.iter().take(UNOFFERED_SHOWN).copied().collect();
        let shown: Vec<Furni> = list.iter().filter(|f| first.contains(&f.id)).take(UNOFFERED_SHOWN).cloned().collect();
        // Ctrl+A over the list selects every furni the search finds, the ones not shown too.
        let over = ui.rect_contains_pointer(ui.max_rect());
        if over && ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::A)) && !ctx.wants_keyboard_input() {
            s.panes[index].furni_selected = found.to_vec();
        }
        let selected_count = s.panes[index].furni_selected.len();
        let facts = if shown.len() == UNOFFERED_SHOWN {
            tf("{count} furni without an offer; the first {shown} shown, search to narrow it.", &[("count", &list.len().to_string()), ("shown", &UNOFFERED_SHOWN.to_string())])
        } else {
            tf("{count} furni without an offer.", &[("count", &list.len().to_string())])
        };
        let facts = if selected_count > 0 { format!("{facts}  {}", tf("{count} selected.", &[("count", &selected_count.to_string())])) } else { facts };
        ui.painter().text(bar.left_center() + egui::vec2(12.0, 9.0), egui::Align2::LEFT_CENTER, facts, egui::FontId::proportional(11.0), game::MUTED);
        ui.add_space(8.0);
        let width = ui.available_width();
        egui::ScrollArea::vertical().id_salt(("catalog-unoffered", index)).auto_shrink([false, false]).show(ui, |ui| {
            let columns = ((width - 4.0) / (TILE + 6.0)).floor().max(1.0) as usize;
            // Under each furni the price its new offer gets (the window's Price of the new offers).
            let price_height = if s.cat == Catalogue::Normal { PRICE_HEIGHT } else { 0.0 };
            let (credits, points, points_type) = s.new_price;
            let new_offer = Offer { cost_credits: credits, cost_points: points, points_type, ..Offer::default() };
            for row in shown.chunks(columns) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    for furni in row {
                        let (cell, response) = ui.allocate_exact_size(egui::vec2(TILE, TILE + price_height), Sense::click_and_drag());
                        // Only the tiles on screen are drawn, and only their icons are loaded.
                        if !ui.is_rect_visible(cell) {
                            continue;
                        }
                        let rect = egui::Rect::from_min_size(cell.min, egui::vec2(TILE, TILE));
                        let selected = s.panes[index].furni_selected.contains(&furni.id);
                        let painter = ui.painter();
                        painter.rect_filled(rect, CornerRadius::same(6), if selected { game::tile_selected() } else { game::TILE });
                        painter.rect_stroke(rect, CornerRadius::same(6), Stroke::new(if selected { 2.0_f32 } else { 1.0 }, if selected { game::accent() } else { game::TILE_EDGE }), egui::StrokeKind::Inside);
                        let offer = Offer { catalog_name: furni.item_name.clone(), ..Offer::default() };
                        draw_furni(painter, ctx, images, Some(furni), &offer, rect.shrink(4.0), 1);
                        if price_height > 0.0 {
                            draw_prices(painter, images, &new_offer, egui::Rect::from_min_max(egui::pos2(cell.left(), rect.bottom() + 2.0), cell.max));
                        }
                        let name = if furni.public_name.is_empty() { furni.item_name.clone() } else { format!("{} ({})", furni.public_name, furni.item_name) };
                        let response = response.on_hover_text(name);
                        response.context_menu(|ui| {
                            if ui.button(t("Edit furni (items_base) ...")).clicked() {
                                actions.push(Action::EditRow { table: "items_base", id: furni.id, furni: Some(furni.id), page: None });
                                ui.close_menu();
                            }
                        });
                        let pane = &mut s.panes[index];
                        if response.drag_started() {
                            if !pane.furni_selected.contains(&furni.id) {
                                pane.furni_selected = vec![furni.id];
                            }
                            // Every selected furni, in the list's order: also the ones the list does not show.
                            let chosen: HashSet<i64> = pane.furni_selected.iter().copied().collect();
                            let ids: Vec<i64> = list.iter().map(|f| f.id).filter(|id| chosen.contains(id)).collect();
                            egui::DragAndDrop::set_payload(ctx, DragFurni(ids));
                        } else if response.clicked() {
                            let modifiers = ctx.input(|i| i.modifiers);
                            if modifiers.command || modifiers.ctrl || modifiers.shift {
                                if let Some(i) = pane.furni_selected.iter().position(|x| *x == furni.id) {
                                    pane.furni_selected.remove(i);
                                } else {
                                    pane.furni_selected.push(furni.id);
                                }
                            } else {
                                pane.furni_selected = vec![furni.id];
                            }
                        }
                    }
                });
                ui.add_space(6.0);
            }
        });
    });
}

/// Whether the page search finds an offer: by the name shown, the furni's class name, the offer's catalogue name or
/// its id (an empty search finds every offer).
fn offer_matches(s: &State, offer: &Offer, search: &str) -> bool {
    let search = search.trim().to_lowercase();
    if search.is_empty() || offer.id.to_string() == search || offer.catalog_name.to_lowercase().contains(&search) {
        return true;
    }
    let furni = first_furni(offer).and_then(|id| s.furni.get(&id));
    furni.is_some_and(|f| f.item_name.to_lowercase().contains(&search)) || offer_name(offer, furni, &s.chat_styles).to_lowercase().contains(&search)
}

/// The ids the furni search finds in `list`, worked out again only when the search or the list changed.
fn found_furni(pane: &mut Pane, list: &Arc<Vec<Furni>>) -> Arc<Vec<i64>> {
    match &pane.furni_found {
        Some((search, of, ids)) if *search == pane.furni_search && Arc::ptr_eq(of, list) => ids.clone(),
        _ => {
            let ids = Arc::new(matching_furni(list, &pane.furni_search).map(|f| f.id).collect::<Vec<_>>());
            pane.furni_found = Some((pane.furni_search.clone(), list.clone(), ids.clone()));
            ids
        }
    }
}

/// The furni of the Without offer list that the search finds: by class name, name or id.
fn matching_furni<'a>(list: &'a [Furni], search: &str) -> impl Iterator<Item = &'a Furni> + 'a {
    let search = search.trim().to_lowercase();
    list.iter().filter(move |f| search.is_empty() || f.item_name.to_lowercase().contains(&search) || f.public_name.to_lowercase().contains(&search) || f.id.to_string() == search)
}

/// The furni editor: every items_base column of one furni, the flags as ticks, the rest in the table's order.
fn editor_window(ctx: &egui::Context, palette: &Palette, s: &mut State, images: &mut Images, actions: &mut Vec<Action>) {
    let fetched = &s.fetched;
    let mut want: Vec<String> = Vec::new();
    let mut open_picker: Option<(usize, bool)> = None;
    let mut open_html: Option<usize> = None;
    let mut open_translator = false;
    let mut want_names: Vec<i64> = Vec::new();
    let furni_names = &s.furni;
    let furni_search = &mut s.furni_search;
    let furni_results = &s.furni_results;
    let Some(editor) = s.editor.as_mut() else { return };
    let columns = s.columns.get(editor.table).cloned().unwrap_or_default();
    let furni = editor.furni.and_then(|id| s.furni.get(&id).cloned().or_else(|| s.unoffered.iter().flat_map(|list| list.iter()).find(|f| f.id == id).cloned()));
    let offer_name = columns.iter().position(|c| c.name == "catalog_name").and_then(|i| editor.values.get(i).cloned());
    let mut close = false;
    let changed = editor.changes(&columns).len();
    let row_issue = if editor.original.is_some() { editor.row_problem(&columns, &s.pages, &images.chat_styles) } else { None };
    egui::Modal::new(egui::Id::new("catalog-furni-editor")).frame(widgets::card_frame(palette).inner_margin(egui::Margin::symmetric(22, 18))).show(ctx, |ui| {
        ui.set_width(640.0);
        // An offer that sells a chat style (by its id, or by the name and furni being typed) shows the bubble.
        let value = |name: &str| columns.iter().position(|c| c.name == name).and_then(|i| editor.values.get(i).cloned());
        let style = (editor.table == "catalog_items")
            .then(|| Offer { id: editor.id, catalog_name: offer_name.clone().unwrap_or_default(), item_ids: value("item_ids").unwrap_or_default(), ..Offer::default() })
            .and_then(|offer| chat_style(&offer, &images.chat_styles));
        // An offer that sells a habbicon (habbicon_id as typed) shows it.
        let habbicon = (editor.table == "catalog_items").then(|| value("habbicon_id")).flatten().and_then(|v| v.trim().parse::<i64>().ok()).filter(|h| *h > 0);
        ui.horizontal(|ui| {
            // A bubble is wide: twice its size needs a wider box.
            let (rect, _) = ui.allocate_exact_size(egui::vec2(if style.is_some() { 140.0 } else { 72.0 }, 72.0), Sense::hover());
            ui.painter().rect_filled(rect, CornerRadius::same(6), game::page_bar());
            if editor.table == "catalog_pages" {
                let icon = value("icon_image").and_then(|v| v.trim().parse::<i64>().ok()).unwrap_or(0);
                if let Some(texture) = images.page(ctx, icon) {
                    sharp_image(ui.painter(), &texture, rect.center(), rect.size() - egui::vec2(8.0, 8.0), 2);
                }
            } else if let Some(id) = habbicon {
                match images.habbicon(id) {
                    Some((sheet, sprite)) => sharp_part(ui.painter(), &sheet, sprite.rect, rect.center(), rect.size() - egui::vec2(8.0, 8.0), 2),
                    None => {
                        ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, format!("#{id}"), egui::FontId::proportional(15.0), game::MUTED);
                    }
                }
            } else if let Some(style) = style {
                let offer = Offer { catalog_name: format!("chat_style_{style}"), ..Offer::default() };
                draw_furni(ui.painter(), ctx, images, None, &offer, rect.shrink(4.0), 2);
            } else {
                let offer = Offer { catalog_name: furni.as_ref().map(|f| f.item_name.clone()).unwrap_or_default(), ..Offer::default() };
                draw_furni(ui.painter(), ctx, images, furni.as_ref(), &offer, rect.shrink(4.0), 2);
            }
            ui.vertical(|ui| {
                let furni_name = furni.as_ref().map(|f| if f.public_name.is_empty() { f.item_name.clone() } else { f.public_name.clone() }).unwrap_or_default();
                if editor.table == "catalog_pages" {
                    let caption = value("caption").unwrap_or_default();
                    ui.label(RichText::new(caption).size(17.0).strong());
                    ui.label(RichText::new(format!("{} id {}", real_table(s.cat, "catalog_pages"), editor.id)).size(12.0).color(palette.muted));
                    ui.label(RichText::new(t("Every column of the page's catalog_pages row: caption, layout, icon, parent, order, rank, visible, texts and images ... Changed values are marked; Save writes only those.")).size(11.5).color(palette.muted));
                    if widgets::button(ui, !editor.saving, widgets::Look::Secondary, t("Translate texts ...")).on_hover_text(t("Translate the page's texts with Google Translate, as Octane UI's page editor does; the HTML stays as it is.")).clicked() {
                        open_translator = true;
                    }
                } else if editor.table == "catalog_items" {
                    ui.label(RichText::new(offer_name.clone().filter(|n| !n.is_empty()).unwrap_or(furni_name)).size(17.0).strong());
                    let mut about = format!("{} id {}", real_table(s.cat, "catalog_items"), editor.id);
                    if let Some(style) = style {
                        let name = images.chat_styles.name(style).unwrap_or_else(|| format!("#{style}"));
                        about = format!("{about} · {} · {}", tf("Chat bubble {name}", &[("name", &name)]), tf("chat style {number}", &[("number", &style.to_string())]));
                    }
                    if let Some(id) = habbicon {
                        let name = images.habbicon_sprites.as_ref().and_then(|s| s.get(&id)).map(|s| s.name.clone()).unwrap_or_default();
                        about = format!("{about} · {}", tf("Habbicon {name} #{id}", &[("name", &name), ("id", &id.to_string())]));
                    }
                    ui.label(RichText::new(about).size(12.0).color(palette.muted));
                    if s.cat == Catalogue::Normal {
                        // The price as the tile shows it, as typed.
                        let number = |name: &str| value(name).and_then(|v| v.trim().parse::<i64>().ok()).unwrap_or(0);
                        let typed = Offer { cost_credits: number("cost_credits"), cost_points: number("cost_points"), points_type: number("points_type"), ..Offer::default() };
                        let club = value("club_only").is_some_and(|v| v.trim() == "1");
                        editor_prices(ui, images, &typed, club);
                    }
                    let about = if s.cat == Catalogue::Builders {
                        t("Every column of the offer's catalog_items_bc row: name, furni, page, order and extra data (Builders Club offers have no price). Changed values are marked; Save writes only those.")
                    } else {
                        t("Every column of the offer's catalog_items row: price, amount, page, order, limited series ... Changed values are marked; Save writes only those.")
                    };
                    ui.label(RichText::new(about).size(11.5).color(palette.muted));
                } else {
                    ui.label(RichText::new(furni_name).size(17.0).strong());
                    ui.label(RichText::new(format!("{} · items_base id {}", furni.as_ref().map(|f| f.item_name.as_str()).unwrap_or(""), editor.id)).size(12.0).color(palette.muted));
                    ui.label(RichText::new(t("Every column of the furni's items_base row. Changed values are marked; Save writes only those.")).size(11.5).color(palette.muted));
                }
            });
        });
        ui.add_space(10.0);
        let Some(original) = editor.original.clone() else {
            if editor.status.text.is_empty() {
                ui.label(RichText::new(t("Reading the furni ...")).color(palette.muted));
            } else {
                ui.label(RichText::new(&editor.status.text).color(palette.error_text));
            }
            ui.add_space(8.0);
            if ui.add(widgets::secondary_button(t("Close"))).clicked() {
                close = true;
            }
            return;
        };
        let mark = |ui: &mut egui::Ui, i: usize, editor: &Editor| {
            let now = if editor.nulls[i] { None } else { Some(editor.values[i].trim().to_string()) };
            if now != original[i] {
                ui.label(RichText::new("●").size(10.0).color(palette.warning_text));
            }
        };
        egui::ScrollArea::vertical().max_height(ctx.screen_rect().height() * 0.6).auto_shrink([false, true]).show(ui, |ui| {
            // The flags, as ticks in three columns.
            let flags: Vec<usize> = columns.iter().enumerate().filter(|(_, c)| c.kind() == FieldKind::Flag).map(|(i, _)| i).collect();
            if !flags.is_empty() {
                ui.label(RichText::new(t("Flags")).size(13.0).strong());
                egui::Grid::new("furni-flags").num_columns(3).spacing([18.0, 4.0]).show(ui, |ui| {
                    for (n, i) in flags.iter().enumerate() {
                        let column = &columns[*i];
                        ui.horizontal(|ui| {
                            let mut on = editor.values[*i].trim() == "1";
                            if ui.checkbox(&mut on, &column.name).on_hover_text(hover(column)).changed() {
                                editor.values[*i] = if on { "1" } else { "0" }.into();
                                editor.nulls[*i] = false;
                            }
                            mark(ui, *i, editor);
                        });
                        if n % 3 == 2 {
                            ui.end_row();
                        }
                    }
                });
                ui.add_space(10.0);
            }
            ui.label(RichText::new(t("Values")).size(13.0).strong());
            egui::Grid::new("furni-values").num_columns(3).spacing([12.0, 6.0]).min_col_width(80.0).show(ui, |ui| {
                for (i, column) in columns.iter().enumerate() {
                    let kind = column.kind();
                    if kind == FieldKind::Flag {
                        continue;
                    }
                    ui.label(RichText::new(&column.name).size(12.5)).on_hover_text(hover(column));
                    ui.horizontal(|ui| {
                        let editable = column.name != "id";
                        ui.add_enabled_ui(editable && !editor.nulls[i], |ui| match &kind {
                            FieldKind::Choice(options) => {
                                egui::ComboBox::from_id_salt(("furni-choice", i)).selected_text(editor.values[i].clone()).width(220.0).show_ui(ui, |ui| {
                                    for option in options {
                                        ui.selectable_value(&mut editor.values[i], option.clone(), option);
                                    }
                                });
                            }
                            // A text column (page_text1 ...) can hold several lines.
                            FieldKind::Text { max: None } => {
                                ui.add(egui::TextEdit::multiline(&mut editor.values[i]).desired_rows(2).desired_width(300.0));
                            }
                            _ => {
                                let width = if matches!(kind, FieldKind::Text { max: Some(65..) }) { 300.0 } else { 140.0 };
                                ui.add(egui::TextEdit::singleline(&mut editor.values[i]).desired_width(width));
                            }
                        });
                        if editor.table == "catalog_pages"
                            && catalog_admin::PAGE_TEXT_COLUMNS.contains(&column.name.as_str())
                            && widgets::button(ui, !editor.nulls[i], widgets::Look::Secondary, t("HTML ...")).on_hover_text(t("A small HTML editor with a preview; only the HTML Octane UI and the gameserver both show is kept.")).clicked()
                        {
                            open_html = Some(i);
                        }
                        if let (true, Some(icon)) = (editor.table == "catalog_pages", image_column(&column.name)) {
                            // The image the value means, small, and the picker.
                            let files = value_files(&editor.values[i], icon);
                            let (rect, _) = ui.allocate_exact_size(egui::vec2(if icon { 26.0 } else { 90.0 }, 22.0), Sense::hover());
                            ui.painter().rect_filled(rect, CornerRadius::same(3), game::page_bar());
                            let mut texture = None;
                            for file in &files {
                                let (found, fetch) = images.catalogue_file(ctx, file, fetched);
                                if fetch {
                                    want.push(file.clone());
                                }
                                if found.is_some() {
                                    texture = found;
                                    break;
                                }
                            }
                            if let Some(texture) = texture {
                                sharp_image(ui.painter(), &texture, rect.center(), rect.size(), 1);
                            }
                            if widgets::button(ui, !editor.nulls[i], widgets::Look::Secondary, t("Choose ...")).clicked() {
                                open_picker = Some((i, icon));
                            }
                        }
                        if column.nullable && column.name != "id" {
                            ui.checkbox(&mut editor.nulls[i], "NULL");
                        }
                        mark(ui, i, editor);
                    });
                    let problem = (!editor.nulls[i]).then(|| catalog_admin::field_problem(column, &editor.values[i])).flatten();
                    match problem {
                        Some(problem) => ui.label(RichText::new(problem).size(11.0).color(palette.error_text)),
                        // A long enum type would make the window wide: cut, the whole type on hover.
                        None => {
                            let shown = if column.column_type.chars().count() > 28 { format!("{}…", column.column_type.chars().take(26).collect::<String>()) } else { column.column_type.clone() };
                            ui.label(RichText::new(shown).size(11.0).color(palette.muted)).on_hover_text(hover(column))
                        }
                    };
                    ui.end_row();
                }
            });
            // An offer's furni by name, to take one out of a bundle or add one found by name.
            if let (true, Some(col)) = (editor.table == "catalog_items", columns.iter().position(|c| c.name == "item_ids")) {
                ui.add_space(10.0);
                ui.label(RichText::new(t("Furni of this offer")).size(13.0).strong());
                let ids = catalog_admin::item_ids(&editor.values[col]).unwrap_or_default();
                for id in &ids {
                    ui.horizontal(|ui| {
                        let name = match furni_names.get(id) {
                            Some(f) => format!("{} ({})", if f.public_name.is_empty() { &f.item_name } else { &f.public_name }, f.item_name),
                            None => {
                                want_names.push(*id);
                                id.to_string()
                            }
                        };
                        ui.label(RichText::new(format!("{id}  ·  {name}")).size(12.5));
                        if ids.len() > 1 && ui.add(widgets::secondary_button(t("Remove"))).clicked() {
                            editor.values[col] = catalog_admin::remove_furni_id(&editor.values[col], *id);
                        }
                    });
                }
                ui.horizontal(|ui| {
                    let response = ui.add(egui::TextEdit::singleline(furni_search).hint_text(RichText::new(t("Find furni by name, class name or id")).italics()).desired_width(260.0));
                    let enter = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if ui.add(widgets::secondary_button(t("Search"))).clicked() || enter {
                        actions.push(Action::SearchFurni(furni_search.trim().to_string()));
                    }
                });
                for furni in furni_results.iter().take(20) {
                    ui.horizontal(|ui| {
                        let name = if furni.public_name.is_empty() { furni.item_name.clone() } else { format!("{} ({})", furni.public_name, furni.item_name) };
                        ui.label(RichText::new(format!("{}  ·  {name}", furni.id)).size(12.0).color(palette.muted));
                        if !ids.contains(&furni.id) && ui.add(widgets::secondary_button(t("Add"))).clicked() {
                            editor.values[col] = catalog_admin::add_furni_id(&editor.values[col], furni.id);
                            editor.nulls[col] = false;
                        }
                    });
                }
            }
        });
        ui.add_space(10.0);
        if !editor.status.text.is_empty() {
            let color = if editor.status.error { palette.error_text } else { palette.muted };
            ui.add(egui::Label::new(RichText::new(&editor.status.text).size(12.0).color(color)).wrap());
            ui.add_space(6.0);
        }
        if let Some(issue) = &row_issue {
            ui.add(egui::Label::new(RichText::new(issue).size(12.0).color(palette.error_text)).wrap());
            ui.add_space(6.0);
        }
        ui.horizontal(|ui| {
            let label = if changed > 0 { tf("Save changes ({count})", &[("count", &changed.to_string())]) } else { t("Save").to_string() };
            if widgets::button(ui, changed > 0 && row_issue.is_none() && !editor.saving && !s.sample, widgets::Look::Primary, &label).clicked() {
                actions.push(Action::SaveRow);
            }
            if widgets::button(ui, changed > 0 && !editor.saving, widgets::Look::Secondary, t("Undo changes")).clicked() {
                editor.values = original.iter().map(|v| v.clone().unwrap_or_default()).collect();
                editor.nulls = original.iter().map(Option::is_none).collect();
                editor.status = Status::default();
            }
            if ui.add(widgets::secondary_button(t("Close"))).clicked() {
                close = true;
            }
        });
    });
    if !s.sample {
        s.fetch_wanted.extend(want);
    }
    if open_translator {
        let present: Vec<String> = columns.iter().map(|c| c.name.clone()).collect();
        let choices: Vec<(String, bool)> = ["caption", "page_text1", "page_text2", "page_text_details", "page_text_teaser"]
            .iter()
            .filter(|c| present.iter().any(|p| p == *c))
            .map(|c| (c.to_string(), *c != "caption"))
            .collect();
        let language = s.translator.as_ref().map(|t| t.language.clone()).unwrap_or_else(|| "en".into());
        s.translator = Some(Translator { language, columns: choices, busy: false, error: None });
    }
    want_names.retain(|id| !s.furni_asked.contains(id));
    want_names.dedup();
    if !want_names.is_empty() && !s.sample {
        s.furni_asked.extend(want_names.iter().copied());
        actions.push(Action::FurniNames(want_names));
    }
    if let Some(column) = open_html {
        let text = s.editor.as_ref().and_then(|e| e.values.get(column).cloned()).unwrap_or_default();
        s.html = Some(HtmlEditor { column, text, selection: (0, 0) });
    }
    if let Some((column, icon)) = open_picker {
        s.picker = Some(Picker { column, icon, search: String::new() });
        if s.catalogue_files.is_none() && !s.listing && !s.sample {
            s.listing = true;
            actions.push(Action::ListCatalogueFiles);
        }
    }
    if close {
        s.editor = None;
        s.picker = None;
        s.html = None;
    }
}

/// The image picker over the editor: the page icons (icon_image) or the catalogue images (page_headline ...) of this
/// computer and the server, with a search; a click writes the choice in the field.
fn picker_window(ctx: &egui::Context, palette: &Palette, s: &mut State, images: &mut Images) {
    let Some(picker) = s.picker.as_mut() else { return };
    let Some(editor) = s.editor.as_mut() else {
        s.picker = None;
        return;
    };
    let icon = picker.icon;
    // Every file of this computer and the server, once; icons for the icon, the other images for the rest.
    let mut files = images.local_catalogue();
    files.extend(s.catalogue_files.iter().flatten().cloned());
    files.sort();
    files.dedup();
    let search = picker.search.trim().to_lowercase();
    let mut shown: Vec<String> = files.into_iter().filter(|f| icon_number(f).is_some() == icon).filter(|f| search.is_empty() || f.to_lowercase().contains(&search)).collect();
    if icon {
        shown.sort_by_key(|f| icon_number(f).unwrap_or(0));
    }
    let current = editor.values.get(picker.column).cloned().unwrap_or_default();
    let mut chosen: Option<String> = None;
    let mut close = false;
    let mut want: Vec<String> = Vec::new();
    egui::Modal::new(egui::Id::new("catalog-image-picker")).frame(widgets::card_frame(palette).inner_margin(egui::Margin::symmetric(20, 16))).show(ctx, |ui| {
        ui.set_width(if icon { 560.0 } else { 720.0 });
        ui.label(RichText::new(if icon { t("Choose the page icon") } else { t("Choose the image") }).size(16.0).strong());
        ui.label(
            RichText::new(if icon {
                t("The page icons (c_images/catalogue/icon_<n>.png) of this computer and the server: a click writes the number in icon_image.")
            } else {
                t("The images in c_images/catalogue of this computer and the server: a click writes the name (without .gif, the client adds it).")
            })
            .size(11.5)
            .color(palette.muted),
        );
        ui.add_space(6.0);
        ui.add(egui::TextEdit::singleline(&mut picker.search).hint_text(RichText::new(t("Search")).italics()).desired_width(260.0));
        ui.add_space(6.0);
        if s.listing {
            ui.label(RichText::new(t("Reading the server's catalogue images ...")).size(12.0).color(palette.muted));
        }
        let (cell, label_height) = if icon { (egui::vec2(60.0, 44.0), 14.0) } else { (egui::vec2(228.0, 84.0), 16.0) };
        if shown.is_empty() && !s.listing {
            ui.label(RichText::new(t("No images found.")).color(palette.muted));
        }
        // Only the rows on screen are laid out: a server can have thousands of catalogue images.
        let columns = ((ui.available_width() - 14.0 + 6.0) / (cell.x + 6.0)).floor().max(1.0) as usize;
        let rows: Vec<&[String]> = shown.chunks(columns).collect();
        let row_height = cell.y + label_height + 4.0;
        egui::ScrollArea::vertical().max_height(ctx.screen_rect().height() * 0.55).auto_shrink([false, true]).show_rows(ui, row_height, rows.len(), |ui, range| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for row in rows[range].iter().copied() {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    for file in row {
                        let (rect, response) = ui.allocate_exact_size(cell + egui::vec2(0.0, label_height), Sense::click());
                        let selected = picked_value(file, icon) == current.trim();
                        let image_rect = egui::Rect::from_min_size(rect.min, cell);
                        ui.painter().rect_filled(image_rect, CornerRadius::same(5), if selected { game::tile_selected() } else { game::page_bar() });
                        ui.painter().rect_stroke(
                            image_rect,
                            CornerRadius::same(5),
                            Stroke::new(if selected { 2.0_f32 } else if response.hovered() { 1.5 } else { 1.0 }, if selected || response.hovered() { game::accent() } else { game::TILE_EDGE }),
                            egui::StrokeKind::Inside,
                        );
                        // Previews only of what is on screen: the rest is fetched when scrolled to.
                        if ui.is_rect_visible(rect) {
                            let (texture, fetch) = images.catalogue_file(ctx, file, &s.fetched);
                            if fetch {
                                want.push(file.clone());
                            }
                            match texture {
                                Some(texture) => sharp_image(ui.painter(), &texture, image_rect.center(), image_rect.size() - egui::vec2(6.0, 6.0), 1),
                                None => {
                                    ui.painter().text(image_rect.center(), egui::Align2::CENTER_CENTER, "…", egui::FontId::proportional(14.0), game::MUTED);
                                }
                            }
                        }
                        let label = if icon { icon_number(file).map(|n| n.to_string()).unwrap_or_default() } else { picked_value(file, false) };
                        let galley = ui.painter().layout(label, egui::FontId::proportional(10.5), palette.muted, rect.width());
                        ui.painter().galley(egui::pos2(rect.center().x - galley.size().x / 2.0, image_rect.bottom() + 1.0), galley, palette.muted);
                        if response.on_hover_text(file).clicked() {
                            chosen = Some(picked_value(file, icon));
                        }
                    }
                });
                ui.add_space(4.0);
            }
        });
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.add(widgets::secondary_button(t("Cancel"))).clicked() {
                close = true;
            }
            ui.label(RichText::new(tf("{count} shown", &[("count", &shown.len().to_string())])).size(11.5).color(palette.muted));
        });
    });
    if let Some(value) = chosen {
        if let Some(slot) = editor.values.get_mut(picker.column) {
            *slot = value;
        }
        if let Some(null) = editor.nulls.get_mut(picker.column) {
            *null = false;
        }
        close = true;
    }
    if !s.sample {
        s.fetch_wanted.extend(want);
    }
    if close {
        s.picker = None;
    }
}

/// The HTML editor of a page text: a toolbar that wraps the selection, the text, and a preview of what the client
/// shows. Use writes the safe HTML (catalog_admin::safe_page_html) in the field.
fn html_window(ctx: &egui::Context, palette: &Palette, s: &mut State) {
    let Some(html) = s.html.as_mut() else { return };
    let Some(editor) = s.editor.as_mut() else {
        s.html = None;
        return;
    };
    let name = s.columns.get(editor.table).and_then(|c| c.get(html.column)).map(|c| c.name.clone()).unwrap_or_default();
    let mut close = false;
    let mut apply = false;
    egui::Modal::new(egui::Id::new("catalog-html-editor")).frame(widgets::card_frame(palette).inner_margin(egui::Margin::symmetric(20, 16))).show(ctx, |ui| {
        ui.set_width(760.0);
        ui.label(RichText::new(tf("HTML of {column}", &[("column", &name)])).size(16.0).strong());
        ui.label(
            RichText::new(t("Only what Octane UI and the gameserver both show is kept: b, i, u, strong, em, br, p, div, span, a (http, https, mailto or #, opens in a new tab; or event: for a hotel link) and img (http or https); styles only color, background-color, font-weight, font-style, font-size, text-decoration and text-align."))
                .size(11.5)
                .color(palette.muted),
        );
        ui.add_space(8.0);
        // The toolbar: wraps the selection in a tag, or puts one in at the cursor.
        let mut wrap: Option<(String, String)> = None;
        ui.horizontal_wrapped(|ui| {
            let tool = |ui: &mut egui::Ui, label: RichText, tip: &str| ui.add(egui::Button::new(label).min_size(egui::vec2(30.0, 26.0))).on_hover_text(tip).clicked();
            if tool(ui, RichText::new("B").strong(), t("Bold")) {
                wrap = Some(("<b>".into(), "</b>".into()));
            }
            if tool(ui, RichText::new("I").italics(), t("Italic")) {
                wrap = Some(("<i>".into(), "</i>".into()));
            }
            if tool(ui, RichText::new("U").underline(), t("Underline")) {
                wrap = Some(("<u>".into(), "</u>".into()));
            }
            if tool(ui, RichText::new("↵"), t("Line break")) {
                wrap = Some(("<br>".into(), String::new()));
            }
            if tool(ui, RichText::new("¶"), t("Paragraph")) {
                wrap = Some(("<p>".into(), "</p>".into()));
            }
            if tool(ui, RichText::new("🔗"), t("Link (opens in a new tab)")) {
                wrap = Some(("<a href=\"https://\" target=\"_blank\">".into(), "</a>".into()));
            }
            if tool(ui, RichText::new("🏨"), t("Hotel link (event:, opens in the client: catalog/open/<page>, habbopages/<page> ...)")) {
                wrap = Some(("<a href=\"event:catalog/open/\">".into(), "</a>".into()));
            }
            if tool(ui, RichText::new("🖼"), t("Image (http or https)")) {
                wrap = Some(("<img src=\"https://\" alt=\"\">".into(), String::new()));
            }
            ui.add_space(8.0);
            for (color, hex) in [(Color32::from_rgb(214, 39, 40), "#d62728"), (Color32::from_rgb(31, 119, 180), "#1f77b4"), (Color32::from_rgb(44, 160, 44), "#2ca02c"), (Color32::from_rgb(255, 127, 14), "#ff7f0e"), (Color32::BLACK, "#000000")] {
                let (rect, response) = ui.allocate_exact_size(egui::vec2(22.0, 22.0), Sense::click());
                ui.painter().rect_filled(rect.shrink(2.0), CornerRadius::same(4), color);
                ui.painter().rect_stroke(rect.shrink(2.0), CornerRadius::same(4), Stroke::new(1.0_f32, palette.muted), egui::StrokeKind::Inside);
                if response.on_hover_text(tf("Text colour {color}", &[("color", hex)])).clicked() {
                    wrap = Some((format!("<span style=\"color: {hex}\">"), "</span>".into()));
                }
            }
        });
        if let Some((open, end)) = wrap {
            let chars: Vec<char> = html.text.chars().collect();
            let (a, b) = (html.selection.0.min(html.selection.1).min(chars.len()), html.selection.0.max(html.selection.1).min(chars.len()));
            let before: String = chars[..a].iter().collect();
            let inside: String = chars[a..b].iter().collect();
            let after: String = chars[b..].iter().collect();
            html.text = format!("{before}{open}{inside}{end}{after}");
            let at = a + open.chars().count() + inside.chars().count();
            html.selection = (at, at);
        }
        ui.add_space(6.0);
        let output = egui::TextEdit::multiline(&mut html.text).code_editor().desired_rows(8).desired_width(f32::INFINITY).show(ui);
        if let Some(range) = output.cursor_range {
            html.selection = (range.primary.ccursor.index, range.secondary.ccursor.index);
        }
        ui.add_space(8.0);
        let safe = catalog_admin::safe_page_html(&html.text);
        ui.label(RichText::new(t("Preview")).size(13.0).strong());
        egui::Frame::new().fill(game::NAV).stroke(Stroke::new(1.0_f32, game::TILE_EDGE)).corner_radius(CornerRadius::same(6)).inner_margin(egui::Margin::same(10)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::ScrollArea::vertical().id_salt("catalog-html-preview").max_height(160.0).show(ui, |ui| {
                ui.label(html_preview(&safe));
            });
        });
        if safe.contains("href=\"event:") {
            ui.add_space(4.0);
            ui.label(
                RichText::new(t("Hotel links (event:) open in the client on the layouts single_bundle, info_loyalty, the info pages, guild_frontpage, info_illustration, trophies and builders_club_buy; on the others only their text shows."))
                    .size(11.5)
                    .color(palette.muted),
            );
        }
        if safe != html.text {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(t("Part of this HTML is not shown by the client (or not allowed): it is taken out when used.")).size(12.0).color(palette.warning_text));
                if ui.add(widgets::secondary_button(t("Clean up"))).on_hover_text(&safe).clicked() {
                    html.text = safe.clone();
                }
            });
        }
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            if ui.add(widgets::primary_button(t("Use"))).clicked() {
                apply = true;
            }
            if ui.add(widgets::secondary_button(t("Cancel"))).clicked() {
                close = true;
            }
        });
    });
    if apply {
        let safe = catalog_admin::safe_page_html(&html.text);
        if let Some(value) = editor.values.get_mut(html.column) {
            *value = safe;
        }
        close = true;
    }
    if close {
        s.html = None;
    }
}

/// Safe page HTML as the client shows it, roughly: bold, italic, underline, colour, links, line breaks and paragraphs.
fn html_preview(html: &str) -> egui::text::LayoutJob {
    #[derive(Clone, Default)]
    struct Look {
        bold: bool,
        italic: bool,
        underline: bool,
        link: bool,
        color: Option<Color32>,
    }
    fn color(value: &str) -> Option<Color32> {
        let value = value.trim().to_lowercase();
        let hex = value.strip_prefix('#')?;
        let full = if hex.len() == 3 { hex.chars().flat_map(|c| [c, c]).collect::<String>() } else { hex.to_string() };
        if full.len() != 6 {
            return None;
        }
        let n = u32::from_str_radix(&full, 16).ok()?;
        Some(Color32::from_rgb((n >> 16) as u8, (n >> 8) as u8, n as u8))
    }
    fn decode(text: &str) -> String {
        text.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").replace("&nbsp;", " ").replace("&amp;", "&")
    }
    let mut job = egui::text::LayoutJob::default();
    let mut stack: Vec<(String, Look)> = Vec::new();
    let mut look = Look::default();
    let add = |job: &mut egui::text::LayoutJob, text: &str, look: &Look| {
        if text.is_empty() {
            return;
        }
        // Real bold: the bold UI font (Ubuntu Bold) the app installs as the "bold" family.
        let family = if look.bold { egui::FontFamily::Name("bold".into()) } else { egui::FontFamily::Proportional };
        let mut format = egui::TextFormat {
            font_id: egui::FontId::new(13.0, family),
            color: if look.link { game::title() } else { look.color.unwrap_or(game::TEXT) },
            italics: look.italic,
            ..Default::default()
        };
        if look.underline || look.link {
            format.underline = Stroke::new(1.0_f32, format.color);
        }
        job.append(&decode(text), 0.0, format);
    };
    let mut rest = html;
    while !rest.is_empty() {
        match rest.find('<') {
            Some(0) => {
                let end = rest.find('>').unwrap_or(rest.len() - 1);
                let tag = &rest[1..end];
                rest = &rest[(end + 1).min(rest.len())..];
                let closing = tag.starts_with('/');
                let name: String = tag.trim_start_matches('/').chars().take_while(|c| c.is_ascii_alphanumeric()).collect::<String>().to_lowercase();
                if closing {
                    if let Some(at) = stack.iter().rposition(|(n, _)| *n == name) {
                        look = stack[at].1.clone();
                        stack.truncate(at);
                    }
                    if matches!(name.as_str(), "p" | "div") {
                        add(&mut job, "\n", &look);
                    }
                    continue;
                }
                match name.as_str() {
                    "br" => add(&mut job, "\n", &look),
                    "img" => add(&mut job, "[image]", &Look { italic: true, ..look.clone() }),
                    _ => {
                        stack.push((name.clone(), look.clone()));
                        match name.as_str() {
                            "b" | "strong" => look.bold = true,
                            "i" | "em" => look.italic = true,
                            "u" => look.underline = true,
                            "a" => look.link = true,
                            _ => {}
                        }
                        if let Some(style) = tag.split("style=\"").nth(1).and_then(|s| s.split('"').next()) {
                            for declaration in style.split(';') {
                                if let Some((property, value)) = declaration.split_once(':') {
                                    match property.trim() {
                                        "color" => look.color = color(value).or(look.color),
                                        "font-weight" if value.trim().starts_with("bold") || value.trim().parse::<u32>().is_ok_and(|w| w >= 600) => look.bold = true,
                                        "font-style" if value.trim() == "italic" => look.italic = true,
                                        "text-decoration" if value.contains("underline") => look.underline = true,
                                        _ => {}
                                    }
                                }
                            }
                        }
                    }
                }
            }
            Some(at) => {
                add(&mut job, &rest[..at], &look);
                rest = &rest[at..];
            }
            None => {
                add(&mut job, rest, &look);
                rest = "";
            }
        }
    }
    job
}

/// A column's type and comment, for its hover text.
fn hover(column: &FurniColumn) -> String {
    if column.comment.trim().is_empty() {
        column.column_type.clone()
    } else {
        format!("{}\n{}", column.column_type, column.comment)
    }
}

/// The right-click menu of a page (in a tree, on its tab, on its page bar).
fn page_menu(ui: &mut egui::Ui, s: &State, id: i64, on_bar: bool, actions: &mut Vec<Action>) {
    let mut pick = |ui: &mut egui::Ui, label: &str, action: Action| {
        if ui.button(label).clicked() {
            actions.push(action);
            ui.close_menu();
        }
    };
    pick(ui, t("Edit page (catalog_pages) ..."), Action::EditRow { table: "catalog_pages", id, furni: None, page: None });
    ui.separator();
    pick(ui, t("New page here"), Action::NewPage(id));
    pick(ui, t("Build page from a furni line ..."), Action::OpenBuilder(id));
    if s.cat == Catalogue::Normal && !s.sample {
        pick(ui, t("New chat style offer ..."), Action::OpenChatStylePicker(id));
        pick(ui, t("New habbicon offer ..."), Action::OpenHabbiconPicker(id));
        let habbicons = habbicon_offers(s, id);
        if !habbicons.is_empty() {
            pick(ui, &tf("Change price, amount and HC of the {count} habbicon offers ...", &[("count", &habbicons.len().to_string())]), Action::OpenOfferChange { ids: habbicons.clone(), page: id });
            pick(ui, &tf("Move the {count} habbicon offers to another page ...", &[("count", &habbicons.len().to_string())]), Action::OpenMoveOffers { ids: habbicons.clone(), page: id, copy: false });
            pick(ui, &tf("Copy the {count} habbicon offers to a page ...", &[("count", &habbicons.len().to_string())]), Action::OpenMoveOffers { ids: habbicons.clone(), page: id, copy: true });
            if habbicons.len() > 1 {
                for (label, sort) in habbicon_sorts(habbicons.len()) {
                    pick(ui, &label, Action::SortOffers { ids: habbicons.clone(), page: id, sort });
                }
            }
            pick(ui, &tf("Delete the {count} habbicon offers ...", &[("count", &habbicons.len().to_string())]), Action::DeleteOffers { ids: habbicons, page: id });
        }
    }
    let under = s.pages.iter().filter(|p| p.parent_id == id && p.id != id).count();
    if under > 1 {
        pick(ui, &tf("Sort the {count} pages under it on up to 3 keys ...", &[("count", &under.to_string())]), Action::OpenPageSort(id));
    }
    // On a tab (a page whose parent is no page): sort the tabs themselves.
    if let Some(top) = s.page(id).map(|p| p.parent_id).filter(|parent| s.page(*parent).is_none()) {
        let tabs = s.pages.iter().filter(|p| p.parent_id == top && p.id != top).count();
        if tabs > 1 {
            pick(ui, &tf("Sort the {count} tabs on up to 3 keys ...", &[("count", &tabs.to_string())]), Action::OpenPageSort(top));
        }
    }
    if on_bar && s.offers.get(&id).is_some_and(|o| o.len() > 1) {
        pick(ui, t("Sort the furni by name"), Action::SortByName(id));
    }
    if let Some(offers) = s.offers.get(&id).filter(|o| o.len() > 1) {
        pick(ui, t("Sort the furni on up to 3 keys ..."), Action::OpenSort { ids: offers.iter().map(|o| o.id).collect(), page: id });
    }
    ui.separator();
    pick(ui, t("Delete page ..."), Action::DeletePage(id));
}

/// The offers copied, with the catalogue and connection they are of.
#[derive(Debug, Clone, PartialEq)]
struct OfferClipboard {
    cat: Catalogue,
    generation: u64,
    ids: Vec<i64>,
}

/// What Ctrl+C puts on the system clipboard: a line that names the offers (so Ctrl+V reaches the app as a paste).
const CLIPBOARD_MARK: &str = "all-in-1 catalogue offers:";

fn clipboard_text(ids: &[i64]) -> String {
    format!("{CLIPBOARD_MARK} {}", ids.iter().map(|id| id.to_string()).collect::<Vec<_>>().join(","))
}

fn copy_offers(s: &mut State, ids: Vec<i64>) {
    s.status = Status { text: tf("{count} offers copied: Paste (Ctrl+V or right-click) puts a copy of them on a page.", &[("count", &ids.len().to_string())]), error: false };
    s.clipboard = Some(OfferClipboard { cat: s.cat, generation: s.generation, ids });
}

/// The offers to paste here: copied in this catalogue, on this connection, and still there.
fn paste_ids(s: &State) -> Option<Vec<i64>> {
    let clip = s.clipboard.as_ref().filter(|c| c.cat == s.cat && c.generation == s.generation)?;
    let ids: Vec<i64> = clip.ids.iter().copied().filter(|id| s.offers.values().flatten().any(|o| o.id == *id)).collect();
    (!ids.is_empty()).then_some(ids)
}

/// The page picker of a selection of offers: they go (or, with copy, a copy of them goes) to the end of the page clicked.
#[derive(Debug, Clone, PartialEq)]
struct MoveOffers {
    ids: Vec<i64>,
    from: i64,
    search: String,
    copy: bool,
}

/// The pages a selection can go to: every page but the one it is on (`from`, 0 for none) and the front pages, matching the search (caption,
/// internal name or id), as "parent › page".
fn move_targets(pages: &[Page], from: i64, search: &str) -> Vec<(i64, String)> {
    let search = search.trim().to_lowercase();
    let caption = |id: i64| pages.iter().find(|p| p.id == id).map(|p| p.caption.clone());
    let mut list: Vec<(i64, String)> = pages
        .iter()
        .filter(|p| p.id != from && !is_front_page(p))
        .filter(|p| search.is_empty() || p.caption.to_lowercase().contains(&search) || p.caption_save.to_lowercase().contains(&search) || p.id.to_string() == search)
        .map(|p| {
            let name = match caption(p.parent_id) {
                Some(parent) => format!("{parent} › {}", p.caption),
                None => p.caption.clone(),
            };
            (p.id, name)
        })
        .collect();
    list.sort_by_key(|a| a.1.to_lowercase());
    list
}

fn move_offers_window(ctx: &egui::Context, palette: &Palette, s: &mut State, images: &mut Images, actions: &mut Vec<Action>) {
    let busy = s.busy;
    let Some(form) = s.move_offers.as_mut() else { return };
    // A copy may also go on the page it is on (a second offer of the same furni there).
    let targets = move_targets(&s.pages, if form.copy { 0 } else { form.from }, &form.search);
    let mut close = false;
    egui::Modal::new(egui::Id::new("catalog-move-offers")).frame(widgets::card_frame(palette).inner_margin(egui::Margin::symmetric(22, 18))).show(ctx, |ui| {
        ui.set_width(480.0);
        let title = if form.copy { tf("Copy {count} offers", &[("count", &form.ids.len().to_string())]) } else { tf("Move {count} offers", &[("count", &form.ids.len().to_string())]) };
        ui.label(RichText::new(title).size(17.0).strong());
        ui.label(RichText::new(t("Click the page they go to: they are put at its end. Dragging them onto a page in the tree does the same.")).size(12.0).color(palette.muted));
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut form.search).hint_text(RichText::new(t("Find a page by name or id")).italics()).desired_width(260.0));
            ui.checkbox(&mut form.copy, t("Copy instead (the offers stay here too)"));
        });
        ui.add_space(6.0);
        egui::ScrollArea::vertical().max_height(340.0).auto_shrink([false, true]).show(ui, |ui| {
            if targets.is_empty() {
                ui.label(RichText::new(t("No page matches.")).color(palette.muted));
            }
            for (id, name) in targets.iter().take(300) {
                let icon = s.pages.iter().find(|p| p.id == *id).map(|p| p.icon_image).unwrap_or(0);
                ui.horizontal(|ui| {
                    let (rect, _) = ui.allocate_exact_size(egui::vec2(20.0, 20.0), Sense::hover());
                    if let Some(texture) = images.page(ctx, icon) {
                        sharp_image(ui.painter(), &texture, rect.center(), rect.size(), 1);
                    }
                    let button = egui::Button::new(RichText::new(format!("{name}  #{id}")).size(12.5)).frame(false);
                    if widgets::enabled(ui, !busy, button).clicked() {
                        actions.push(Action::Place { ids: form.ids.clone(), page: *id, before: None, copy: form.copy });
                        close = true;
                    }
                });
            }
        });
        ui.add_space(10.0);
        if ui.add(widgets::secondary_button(t("Cancel"))).clicked() {
            close = true;
        }
    });
    if close {
        s.move_offers = None;
    }
}

/// The change window of a selection: per column whether it changes (ticked) and to what, filled in from the first
/// offer.
#[derive(Debug, Clone, PartialEq)]
struct OfferChangeForm {
    ids: Vec<i64>,
    page: i64,
    credits: (bool, i64),
    points: (bool, i64),
    points_type: (bool, i64),
    amount: (bool, i64),
    club_only: (bool, bool),
}

impl OfferChangeForm {
    fn of(ids: Vec<i64>, page: i64, first: &Offer) -> Self {
        OfferChangeForm {
            ids,
            page,
            credits: (false, first.cost_credits),
            points: (false, first.cost_points),
            points_type: (false, first.points_type),
            amount: (false, first.amount.max(1)),
            club_only: (false, first.club_only),
        }
    }

    fn change(&self) -> catalog_admin::OfferChange {
        let pick = |(on, value): (bool, i64)| on.then_some(value);
        catalog_admin::OfferChange {
            cost_credits: pick(self.credits),
            cost_points: pick(self.points),
            points_type: pick(self.points_type),
            amount: pick(self.amount),
            club_only: self.club_only.0.then_some(self.club_only.1),
        }
    }
}

/// The change window: the ticked columns are written to every offer of the selection.
fn offer_change_window(ctx: &egui::Context, palette: &Palette, s: &mut State, images: &mut Images, actions: &mut Vec<Action>) {
    let busy = s.busy;
    let Some(form) = s.offer_change.as_mut() else { return };
    let mut close = false;
    egui::Modal::new(egui::Id::new("catalog-offer-change")).frame(widgets::card_frame(palette).inner_margin(egui::Margin::symmetric(22, 18))).show(ctx, |ui| {
        ui.set_width(460.0);
        ui.label(RichText::new(tf("Change {count} offers", &[("count", &form.ids.len().to_string())])).size(17.0).strong());
        ui.label(RichText::new(t("Tick what changes: every selected offer gets that value, the rest of each offer stays as it is.")).size(12.0).color(palette.muted));
        ui.add_space(10.0);
        egui::Grid::new("catalog-offer-change-grid").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
            for (label, field, max) in [
                ("cost_credits", &mut form.credits, 1_000_000_000),
                ("cost_points", &mut form.points, 1_000_000_000),
                ("points_type", &mut form.points_type, 1000),
                ("amount", &mut form.amount, 10_000),
            ] {
                ui.checkbox(&mut field.0, label);
                widgets::enabled_with(ui, field.0, &mut field.1, |ui, value| ui.add(egui::DragValue::new(value).range(if label == "amount" { 1 } else { 0 }..=max)));
                ui.end_row();
            }
            ui.checkbox(&mut form.club_only.0, "club_only");
            widgets::enabled_with(ui, form.club_only.0, &mut form.club_only.1, |ui, value| ui.add(egui::Checkbox::new(value, t("Habbo Club only"))));
            ui.end_row();
        });
        ui.add_space(6.0);
        // The price the ticked columns give (an unticked one as the first offer has it).
        let preview = Offer {
            cost_credits: form.credits.1,
            cost_points: form.points.1,
            points_type: form.points_type.1,
            ..Offer::default()
        };
        editor_prices(ui, images, &preview, form.club_only.1);
        let change = form.change();
        let problem = change.problem().map(|p| row_problem_text(&p));
        if let Some(problem) = &problem {
            ui.label(RichText::new(problem).size(12.0).color(palette.error_text));
        }
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            let ready = !change.is_empty() && problem.is_none() && !busy;
            if widgets::button(ui, ready, widgets::Look::Primary, &tf("Change {count} offers", &[("count", &form.ids.len().to_string())])).clicked() {
                actions.push(Action::ChangeOffers);
            }
            if ui.add(widgets::secondary_button(t("Cancel"))).clicked() {
                close = true;
            }
        });
    });
    if close {
        s.offer_change = None;
    }
}

/// The offers the sort window sorts, and the keys chosen so far.
struct SortForm {
    ids: Vec<i64>,
    page: i64,
    sort: OfferSort,
}

/// Sorts a page's offers (or a selection, in its own places) on up to three keys: first by, then by, then by.
fn sort_window(ctx: &egui::Context, palette: &Palette, s: &mut State, actions: &mut Vec<Action>) {
    let busy = s.busy;
    let Some(page) = s.sort_form.as_ref().map(|f| f.page) else { return };
    let keys = SortKey::of_page(s.cat, &page_layout(&s.pages, page));
    let Some(form) = s.sort_form.as_mut() else { return };
    let title = tf("Sort {count} offers", &[("count", &form.ids.len().to_string())]);
    match multi_sort::window(ctx, palette, "catalog-offers", &title, &title, &keys, &mut form.sort, busy) {
        multi_sort::Outcome::Open => {}
        multi_sort::Outcome::Close => s.sort_form = None,
        multi_sort::Outcome::Apply(sort) => {
            if let Some(form) = s.sort_form.take() {
                s.last_sort = Some(sort);
                actions.push(Action::SortOffers { ids: form.ids, page: form.page, sort });
            }
        }
    }
}

/// Sorts the pages under a page (a heading, or a tab) on up to three keys.
fn page_sort_window(ctx: &egui::Context, palette: &Palette, s: &mut State, actions: &mut Vec<Action>) {
    let busy = s.busy;
    let keys = PageKey::of(s.cat);
    let Some((parent, sort)) = s.page_sort_form.as_mut() else { return };
    let parent = *parent;
    let caption = s.pages.iter().find(|p| p.id == parent).map(|p| p.caption.clone()).unwrap_or_else(|| t("the top level (the tabs)").to_string());
    let count = s.pages.iter().filter(|p| p.parent_id == parent && p.id != parent).count();
    let title = tf("Sort the {count} pages under {page}", &[("count", &count.to_string()), ("page", &caption)]);
    match multi_sort::window(ctx, palette, "catalog-pages", &title, t("Sort the pages"), &keys, sort, busy) {
        multi_sort::Outcome::Open => {}
        multi_sort::Outcome::Close => s.page_sort_form = None,
        multi_sort::Outcome::Apply(sort) => {
            s.page_sort_form = None;
            s.last_page_sort = Some(sort);
            actions.push(Action::SortPages { parent, sort });
        }
    }
}

/// Adds to the status that the chat bubbles of deleted offers are no longer sold (the delete cleared their links).
fn unlink_status(s: &mut State, linked: &[i64]) {
    if !linked.is_empty() {
        s.status.text = format!("{} {}", s.status.text, tf("{count} chat bubbles are no longer sold: type :update_chat_bubbles in the hotel.", &[("count", &linked.len().to_string())]));
    }
}

/// The chat styles a new offer on the page can sell, as bubbles: a click adds the offer. A style another offer sells
/// already is shown but cannot be chosen (chat_bubbles points at one offer per style).
fn chat_style_window(ctx: &egui::Context, palette: &Palette, s: &mut State, images: &mut Images, actions: &mut Vec<Action>) {
    let Some((page, _)) = s.chat_style_picker else { return };
    let caption = s.page(page).map(|p| p.caption.clone()).unwrap_or_default();
    let choices = s.chat_styles.choices();
    let busy = s.busy;
    let Some((_, price)) = s.chat_style_picker.as_mut() else { return };
    let mut close = false;
    egui::Modal::new(egui::Id::new("catalog-chat-style-picker")).frame(widgets::card_frame(palette).inner_margin(egui::Margin::symmetric(22, 18))).show(ctx, |ui| {
        ui.set_width(640.0);
        ui.label(RichText::new(t("New chat style offer")).size(17.0).strong());
        ui.label(RichText::new(tf("An offer on {page} that sells the chat bubble you click (chat_style_<number>, no furni), pointed at in chat_bubbles.", &[("page", &caption)])).size(12.0).color(palette.muted));
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.label(t("Credits"));
            ui.add(egui::DragValue::new(&mut price.0).range(0..=1_000_000_000));
            ui.label(t("Points"));
            ui.add(egui::DragValue::new(&mut price.1).range(0..=1_000_000_000));
            ui.label(t("Points type"));
            ui.add(egui::DragValue::new(&mut price.2).range(0..=1000));
        });
        ui.add_space(8.0);
        egui::ScrollArea::vertical().max_height(380.0).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                for choice in &choices {
                    let (rect, response) = ui.allocate_exact_size(egui::vec2(96.0, 74.0), Sense::click());
                    let sold = choice.sold_by > 0;
                    let painter = ui.painter();
                    let fill = if response.hovered() && !sold { game::tile_selected() } else { game::TILE };
                    painter.rect_filled(rect, CornerRadius::same(6), fill);
                    painter.rect_stroke(rect, CornerRadius::same(6), Stroke::new(1.0_f32, game::TILE_EDGE), egui::StrokeKind::Inside);
                    let bubble = egui::Rect::from_min_size(rect.left_top() + egui::vec2(4.0, 4.0), egui::vec2(rect.width() - 8.0, 46.0));
                    let offer = Offer { catalog_name: format!("chat_style_{}", choice.style), ..Offer::default() };
                    draw_furni(painter, ctx, images, None, &offer, bubble, 1);
                    let name = s.chat_styles.name(choice.style).unwrap_or_else(|| format!("#{}", choice.style));
                    let label = if sold { tf("offer {id}", &[("id", &choice.sold_by.to_string())]) } else { name.clone() };
                    painter.text(egui::pos2(rect.center().x, rect.bottom() - 12.0), egui::Align2::CENTER_CENTER, label, egui::FontId::proportional(10.5), game::MUTED);
                    if sold {
                        painter.rect_filled(rect, CornerRadius::same(6), Color32::from_white_alpha(110));
                    }
                    let hover = if sold {
                        tf("{name} (chat style {number}) is sold by offer {id} already.", &[("name", &name), ("number", &choice.style.to_string()), ("id", &choice.sold_by.to_string())])
                    } else {
                        tf("{name}: chat style {number}", &[("name", &name), ("number", &choice.style.to_string())])
                    };
                    if response.on_hover_text(hover).clicked() && !sold && !busy {
                        actions.push(Action::NewChatStyleOffer { page, style: choice.style });
                    }
                }
            });
        });
        ui.add_space(10.0);
        if ui.add(widgets::secondary_button(t("Close"))).clicked() {
            close = true;
        }
    });
    if close {
        s.chat_style_picker = None;
    }
}

/// The menu entries that sort a page's habbicon offers by their habbicon's name or by price, in the places they have.
fn habbicon_sorts(count: usize) -> [(String, OfferSort); 4] {
    let count = count.to_string();
    [
        (tf("Sort the {count} habbicon offers by name, A to Z", &[("count", &count)]), OfferSort::NAME_UP),
        (tf("Sort the {count} habbicon offers by name, Z to A", &[("count", &count)]), OfferSort::NAME_DOWN),
        (tf("Sort the {count} habbicon offers by price, cheapest first", &[("count", &count)]), OfferSort::CHEAPEST),
        (tf("Sort the {count} habbicon offers by price, most expensive first", &[("count", &count)]), OfferSort::DEAREST),
    ]
}

/// The offers of a page that sell a habbicon, in the page's order.
fn habbicon_offers(s: &State, page: i64) -> Vec<i64> {
    s.offers.get(&page).map(|o| o.iter().map(|o| o.id).filter(|id| s.habbicons.contains_key(id)).collect()).unwrap_or_default()
}

/// The habbicon picker of a page: the price, a search, and the hotel's habbicons.
#[derive(Debug, Clone, PartialEq)]
struct HabbiconPicker {
    page: i64,
    price: (i64, i64, i64),
    search: String,
    /// habbicon_id -> the offer that sells it, once read.
    sold: Option<HashMap<i64, i64>>,
}

/// The habbicons of habbicons.json that match the search (name or id), by id.
fn habbicon_choices(sprites: &HashMap<i64, HabbiconSprite>, search: &str) -> Vec<(i64, HabbiconSprite)> {
    let search = search.trim().to_lowercase();
    let mut list: Vec<(i64, HabbiconSprite)> = sprites
        .iter()
        .filter(|(id, s)| search.is_empty() || s.name.to_lowercase().contains(&search) || id.to_string() == search)
        .map(|(id, s)| (*id, s.clone()))
        .collect();
    list.sort_by_key(|(id, _)| *id);
    list
}

/// The habbicons a new offer on the page can sell, from the Octane client's habbicons.json: a click adds the offer
/// (named after the habbicon, item_ids 0). One another offer sells already is marked; it can be sold twice.
fn habbicon_window(ctx: &egui::Context, palette: &Palette, s: &mut State, images: &mut Images, actions: &mut Vec<Action>) {
    let Some(page) = s.habbicon_picker.as_ref().map(|p| p.page) else { return };
    let caption = s.page(page).map(|p| p.caption.clone()).unwrap_or_default();
    let busy = s.busy;
    // Asks for habbicons.json while it has not come.
    let _ = images.habbicon(0);
    let sprites = images.habbicon_sprites.clone();
    let Some(picker) = s.habbicon_picker.as_mut() else { return };
    let mut close = false;
    egui::Modal::new(egui::Id::new("catalog-habbicon-picker")).frame(widgets::card_frame(palette).inner_margin(egui::Margin::symmetric(22, 18))).show(ctx, |ui| {
        ui.set_width(640.0);
        ui.label(RichText::new(t("New habbicon offer")).size(17.0).strong());
        ui.label(RichText::new(tf("An offer on {page} that sells the habbicon you click (habbicon_id, item_ids 0, no furni), named after it.", &[("page", &caption)])).size(12.0).color(palette.muted));
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.label(t("Credits"));
            ui.add(egui::DragValue::new(&mut picker.price.0).range(0..=1_000_000_000));
            ui.label(t("Points"));
            ui.add(egui::DragValue::new(&mut picker.price.1).range(0..=1_000_000_000));
            ui.label(t("Points type"));
            ui.add(egui::DragValue::new(&mut picker.price.2).range(0..=1000));
        });
        ui.add(egui::TextEdit::singleline(&mut picker.search).hint_text(RichText::new(t("Find a habbicon by name or id")).italics()).desired_width(260.0));
        ui.add_space(8.0);
        egui::ScrollArea::vertical().max_height(380.0).show(ui, |ui| {
            let Some(sprites) = &sprites else {
                ui.label(RichText::new(t("Reading habbicons.json from the Octane UI client on the server ...")).color(palette.muted));
                return;
            };
            let choices = habbicon_choices(sprites, &picker.search);
            if choices.is_empty() {
                ui.label(RichText::new(t("No habbicon matches.")).color(palette.muted));
            }
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                for (id, sprite) in choices {
                    let (rect, response) = ui.allocate_exact_size(egui::vec2(96.0, 74.0), Sense::click());
                    let sold = picker.sold.as_ref().and_then(|m| m.get(&id)).copied();
                    let painter = ui.painter();
                    painter.rect_filled(rect, CornerRadius::same(6), if response.hovered() { game::tile_selected() } else { game::TILE });
                    painter.rect_stroke(rect, CornerRadius::same(6), Stroke::new(1.0_f32, game::TILE_EDGE), egui::StrokeKind::Inside);
                    let icon = egui::Rect::from_min_size(rect.left_top() + egui::vec2(4.0, 4.0), egui::vec2(rect.width() - 8.0, 46.0));
                    if let Some((sheet, _)) = images.habbicon(id) {
                        sharp_part(painter, &sheet, sprite.rect, icon.center(), icon.size(), 1);
                    }
                    let label = match sold {
                        Some(offer) => tf("offer {id}", &[("id", &offer.to_string())]),
                        None => sprite.name.clone(),
                    };
                    painter.text(egui::pos2(rect.center().x, rect.bottom() - 12.0), egui::Align2::CENTER_CENTER, label, egui::FontId::proportional(10.5), game::MUTED);
                    let hover = match sold {
                        Some(offer) => tf("{name} (habbicon {id}) is sold by offer {offer} already; a click adds another offer.", &[("name", &sprite.name), ("id", &id.to_string()), ("offer", &offer.to_string())]),
                        None => tf("{name}: habbicon {id}", &[("name", &sprite.name), ("id", &id.to_string())]),
                    };
                    if response.on_hover_text(hover).clicked() && !busy {
                        actions.push(Action::NewHabbiconOffer { page, habbicon: id, name: sprite.name.clone() });
                    }
                }
            });
        });
        ui.add_space(10.0);
        if ui.add(widgets::secondary_button(t("Close"))).clicked() {
            close = true;
        }
    });
    if close {
        s.habbicon_picker = None;
    }
}

/// The page builder: a new page under the chosen one with an offer for every floor and wall furni of a furni line
/// (class names that start with the prefix), at one price.
fn builder_window(ctx: &egui::Context, palette: &Palette, s: &mut State, actions: &mut Vec<Action>) {
    let busy = s.busy;
    let builders = s.cat == Catalogue::Builders;
    let parent = s.builder.as_ref().map(|b| b.parent).and_then(|p| s.page(p)).map(|p| p.caption.clone()).unwrap_or_default();
    let Some(builder) = s.builder.as_mut() else { return };
    let mut close = false;
    egui::Modal::new(egui::Id::new("catalog-page-builder")).frame(widgets::card_frame(palette).inner_margin(egui::Margin::symmetric(22, 18))).show(ctx, |ui| {
        ui.set_width(560.0);
        ui.label(RichText::new(t("Build page")).size(17.0).strong());
        ui.label(RichText::new(tf("A new page under {page} with an offer for every floor and wall furni whose class name starts with the prefix (a furni line, like rare_dragonlamp).", &[("page", &parent)])).size(12.0).color(palette.muted));
        ui.add_space(10.0);
        egui::Grid::new("catalog-builder").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
            ui.label(t("Name"));
            ui.add(egui::TextEdit::singleline(&mut builder.caption).desired_width(260.0));
            ui.end_row();
            ui.label(t("Class name starts with"));
            ui.horizontal(|ui| {
                let response = ui.add(egui::TextEdit::singleline(&mut builder.prefix).hint_text("rare_dragonlamp").desired_width(200.0));
                let enter = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let ready = builder.prefix.trim().chars().count() >= 3 && !busy;
                if (widgets::button(ui, ready, widgets::Look::Secondary, t("Find furni")).clicked() || enter) && ready {
                    actions.push(Action::BuilderFind);
                }
            });
            ui.end_row();
            ui.label("");
            ui.checkbox(&mut builder.only_new, t("Only furni no offer sells yet"));
            ui.end_row();
            if !builders {
                ui.label(t("Credits"));
                ui.add(egui::DragValue::new(&mut builder.price.0).range(0..=1_000_000_000));
                ui.end_row();
                ui.label(t("Points"));
                ui.horizontal(|ui| {
                    ui.add(egui::DragValue::new(&mut builder.price.1).range(0..=1_000_000_000));
                    ui.label(RichText::new(t("type")).size(12.0).color(palette.muted));
                    ui.add(egui::DragValue::new(&mut builder.price.2).range(0..=1000));
                });
                ui.end_row();
            }
        });
        ui.add_space(8.0);
        match &builder.found {
            None => {
                ui.label(RichText::new(t("Find furni first: the page gets an offer for each one found.")).size(12.0).color(palette.muted));
            }
            Some(found) => {
                ui.label(RichText::new(tf("{count} furni found.", &[("count", &found.len().to_string())])).size(12.5).strong());
                egui::ScrollArea::vertical().max_height(160.0).auto_shrink([false, true]).show(ui, |ui| {
                    for furni in found {
                        ui.label(RichText::new(format!("{}  ·  {}", furni.item_name, furni.public_name)).size(12.0).color(palette.muted));
                    }
                });
            }
        }
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            let ready = !busy && !builder.caption.trim().is_empty() && builder.found.as_ref().is_some_and(|f| !f.is_empty());
            if widgets::button(ui, ready, widgets::Look::Primary, t("Build page")).clicked() {
                actions.push(Action::BuilderBuild);
            }
            if ui.add(widgets::secondary_button(t("Cancel"))).clicked() {
                close = true;
            }
        });
    });
    if close {
        s.builder = None;
    }
}

/// Click selects one; Ctrl toggles; Shift selects from the last one clicked.
fn select(pane: &mut Pane, offers: &[Offer], id: i64, ctx: &egui::Context) {
    let modifiers = ctx.input(|i| i.modifiers);
    if modifiers.shift {
        let at = |x: i64| offers.iter().position(|o| o.id == x);
        if let (Some(from), Some(to)) = (pane.anchor.and_then(at), at(id)) {
            let (a, b) = if from <= to { (from, to) } else { (to, from) };
            pane.selected = offers[a..=b].iter().map(|o| o.id).collect();
            return;
        }
    }
    if modifiers.command || modifiers.ctrl {
        if let Some(i) = pane.selected.iter().position(|x| *x == id) {
            pane.selected.remove(i);
        } else {
            pane.selected.push(id);
        }
    } else {
        pane.selected = vec![id];
    }
    pane.anchor = Some(id);
}

/// The furni's icon centred in `rect` (at its own size, or smaller to fit), or its initials while there is none. A
/// chat style offer shows its bubble, or its style number while there is none.
fn draw_furni(painter: &egui::Painter, ctx: &egui::Context, images: &mut Images, furni: Option<&Furni>, offer: &Offer, rect: egui::Rect, zoom: u32) {
    if let Some(id) = images.habbicons.get(&offer.id).copied() {
        match images.habbicon(id) {
            Some((sheet, sprite)) => sharp_part(painter, &sheet, sprite.rect, rect.center(), rect.size(), zoom),
            None => {
                painter.text(rect.center(), egui::Align2::CENTER_CENTER, format!("#{id}"), egui::FontId::proportional(15.0), game::MUTED);
            }
        }
        return;
    }
    if let Some(style) = chat_style(offer, &images.chat_styles) {
        match images.bubble(style) {
            // Twice what a furni may grow to: a bubble is small; the room it has still limits it.
            Some(texture) => sharp_image(painter, &texture, rect.center(), rect.size(), zoom * 2),
            None => {
                painter.text(rect.center(), egui::Align2::CENTER_CENTER, format!("#{style}"), egui::FontId::proportional(15.0), game::MUTED);
            }
        }
        return;
    }
    let name = furni.map(|f| f.item_name.as_str()).unwrap_or(offer.catalog_name.as_str());
    if let Some(texture) = images.furni(ctx, name) {
        sharp_image(painter, &texture, rect.center(), rect.size(), zoom);
    } else {
        let initials: String = name.split(['_', '*', ' ']).filter(|p| !p.is_empty()).take(2).filter_map(|p| p.chars().next()).collect::<String>().to_uppercase();
        painter.text(rect.center(), egui::Align2::CENTER_CENTER, initials, egui::FontId::proportional(15.0), game::MUTED);
    }
}

/// An offer's name as the windows show it: the chat bubble it sells, else its furni's public_name, else its
/// catalog_name.
fn offer_name(offer: &Offer, furni: Option<&Furni>, styles: &ChatStyles) -> String {
    match chat_style(offer, styles) {
        Some(style) => tf("Chat bubble {name}", &[("name", &styles.name(style).unwrap_or_else(|| format!("#{style}")))]),
        None => furni.map(|f| f.public_name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| offer.catalog_name.clone()),
    }
}

/// The name the tooltip and the info box give an offer: its habbicon's (Habbicon duck_happy #29), else [`offer_name`].
fn shown_name(images: &Images, offer: &Offer, furni: Option<&Furni>) -> String {
    match images.habbicons.get(&offer.id).copied() {
        Some(id) => {
            let sprite = images.habbicon_sprites.as_ref().and_then(|s| s.get(&id)).map(|s| s.name.clone()).unwrap_or_default();
            tf("Habbicon {name} #{id}", &[("name", &sprite), ("id", &id.to_string())])
        }
        None => offer_name(offer, furni, &images.chat_styles),
    }
}

/// What offers can be sorted on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SortKey {
    /// The name the windows show: furnidata's (or the habbicon's, the chat bubble's), case blind.
    Name,
    /// The furni's class name (items_base.item_name), case blind.
    ClassName,
    /// Credits, then points.
    Price,
    /// Credits only first, then the points currency by number (0 duckets, 5 diamonds, ...).
    Currency,
    /// Habbo Club only first.
    Hc,
    /// Limited series first, the smallest series first.
    Limited,
    /// The furni's type (items_base.type): badge, effect, floor, wall, ... by its letter.
    Type,
    /// The offer's own name (catalog_items.catalog_name), case blind.
    CatalogName,
    /// A club gift's days of Habbo Club needed (its extradata). Club gift pages only.
    Days,
    /// A club gift's VIP mark (club_only). Club gift pages only.
    Vip,
}

impl multi_sort::Field for SortKey {
    fn label(self) -> &'static str {
        match self {
            SortKey::Name => t("Name (furnidata)"),
            SortKey::ClassName => t("Furni class name"),
            SortKey::Price => t("Price"),
            SortKey::Currency => t("Currency"),
            SortKey::Hc => "HC",
            SortKey::Limited => t("Limited (LTD)"),
            SortKey::Type => t("Furni type"),
            SortKey::CatalogName => t("Catalogue name"),
            SortKey::Days => t("HC days needed"),
            SortKey::Vip => t("VIP mark"),
        }
    }

    fn directions(self) -> [&'static str; 2] {
        match self {
            SortKey::Name | SortKey::ClassName | SortKey::CatalogName | SortKey::Type => multi_sort::alphabetical(),
            SortKey::Price => [t("cheapest first"), t("most expensive first")],
            SortKey::Currency => [t("credits first, then by currency number"), t("highest currency number first")],
            SortKey::Hc => [t("HC first"), t("HC last")],
            SortKey::Limited => [t("LTD first, smallest series first"), t("LTD last")],
            SortKey::Days => [t("fewest days first"), t("most days first")],
            SortKey::Vip => [t("with the mark first"), t("with the mark last")],
        }
    }
}

impl SortKey {
    const ALL: [SortKey; 8] =
        [SortKey::Name, SortKey::ClassName, SortKey::CatalogName, SortKey::Type, SortKey::Price, SortKey::Currency, SortKey::Hc, SortKey::Limited];

    /// The keys a catalogue has: the Builders Club sells free, one at a time, never HC or limited.
    pub(super) fn of(cat: Catalogue) -> Vec<SortKey> {
        match cat {
            Catalogue::Normal => SortKey::ALL.to_vec(),
            _ => vec![SortKey::Name, SortKey::ClassName, SortKey::CatalogName, SortKey::Type],
        }
    }

    /// The keys of one page: a club gift page sorts on the days of HC needed and the VIP mark (its gifts are free,
    /// so price, currency and limited mean nothing there).
    pub(super) fn of_page(cat: Catalogue, layout: &str) -> Vec<SortKey> {
        if cat == Catalogue::Normal && layout == catalog_admin::CLUB_GIFT_LAYOUT {
            vec![SortKey::Name, SortKey::ClassName, SortKey::CatalogName, SortKey::Days, SortKey::Vip]
        } else {
            SortKey::of(cat)
        }
    }
}

/// The sort the window opens with: the last one when every key of it is one of `keys` (the page may be of another
/// kind), else by name.
pub(super) fn opening_sort(last: Option<OfferSort>, keys: &[SortKey]) -> OfferSort {
    last.filter(|sort| sort.keys().all(|(key, _)| keys.contains(&key))).unwrap_or(OfferSort::NAME_UP)
}

/// How a selection of offers is sorted: up to three keys; then by id.
pub(super) type OfferSort = multi_sort::Sort<SortKey>;

/// What the pages under a page can be sorted on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PageKey {
    Caption,
    CaptionSave,
    Id,
    Layout,
    Icon,
    MinRank,
    Visible,
    Enabled,
    Order,
}

impl multi_sort::Field for PageKey {
    fn label(self) -> &'static str {
        match self {
            PageKey::Caption => t("Page name (caption)"),
            PageKey::CaptionSave => t("Internal name (caption_save)"),
            PageKey::Id => t("Page id"),
            PageKey::Layout => t("Layout"),
            PageKey::Icon => t("Icon number"),
            PageKey::MinRank => t("Minimum rank"),
            PageKey::Visible => t("Shown or hidden"),
            PageKey::Enabled => t("On or off"),
            PageKey::Order => t("Order now"),
        }
    }

    fn directions(self) -> [&'static str; 2] {
        match self {
            PageKey::Caption | PageKey::CaptionSave | PageKey::Layout => multi_sort::alphabetical(),
            PageKey::Id | PageKey::Icon | PageKey::MinRank | PageKey::Order => multi_sort::numeric(),
            PageKey::Visible => [t("shown first"), t("hidden first")],
            PageKey::Enabled => [t("on first"), t("off first")],
        }
    }
}

impl PageKey {
    /// The keys a catalogue has: the Builders Club pages have no internal name or rank of their own.
    pub(super) fn of(cat: Catalogue) -> Vec<PageKey> {
        let all = [PageKey::Caption, PageKey::CaptionSave, PageKey::Id, PageKey::Layout, PageKey::Icon, PageKey::MinRank, PageKey::Visible, PageKey::Enabled, PageKey::Order];
        all.into_iter().filter(|k| cat == Catalogue::Normal || !matches!(k, PageKey::CaptionSave | PageKey::MinRank)).collect()
    }
}

/// How the pages under a page are sorted: up to three keys; then as they are now.
pub(super) type PageSort = multi_sort::Sort<PageKey>;

/// The pages under `parent`, in their new order: on the keys of `sort`, equal ones as they are now (order_num, id).
pub(super) fn sorted_pages(pages: &[Page], parent: i64, sort: &PageSort) -> Vec<i64> {
    let mut under: Vec<&Page> = pages.iter().filter(|p| p.parent_id == parent && p.id != parent).collect();
    under.sort_by_key(|p| (p.order_num, p.id));
    sort.apply(&mut under, |a, b, key| match key {
        PageKey::Caption => multi_sort::text(&a.caption, &b.caption),
        PageKey::CaptionSave => multi_sort::text(&a.caption_save, &b.caption_save),
        PageKey::Id => a.id.cmp(&b.id),
        PageKey::Layout => multi_sort::text(&a.layout, &b.layout),
        PageKey::Icon => a.icon_image.cmp(&b.icon_image),
        PageKey::MinRank => a.min_rank.cmp(&b.min_rank),
        PageKey::Visible => b.visible.cmp(&a.visible),
        PageKey::Enabled => b.enabled.cmp(&a.enabled),
        PageKey::Order => (a.order_num, a.id).cmp(&(b.order_num, b.id)),
    });
    under.into_iter().map(|p| p.id).collect()
}

impl OfferSort {
    pub(super) const NAME_UP: OfferSort = multi_sort::Sort([Some((SortKey::Name, false)), None, None]);
    const NAME_DOWN: OfferSort = multi_sort::Sort([Some((SortKey::Name, true)), None, None]);
    const CHEAPEST: OfferSort = multi_sort::Sort([Some((SortKey::Price, false)), Some((SortKey::Name, false)), None]);
    const DEAREST: OfferSort = multi_sort::Sort([Some((SortKey::Price, true)), Some((SortKey::Name, false)), None]);
}

/// The layout of a page ("" when it is not known).
pub(super) fn page_layout(pages: &[Page], id: i64) -> String {
    pages.iter().find(|p| p.id == id).map(|p| p.layout.clone()).unwrap_or_default()
}

/// The page's offers in their new order: the ones of `ids` sorted in the places they had, the others where they are.
/// `name`: the name the windows show; `furni`: the furni's class name and type.
pub(super) fn sorted_offers(offers: &[Offer], ids: &[i64], sort: OfferSort, name: impl Fn(&Offer) -> String, furni: impl Fn(&Offer) -> (String, String)) -> Vec<i64> {
    let mut chosen: Vec<(&Offer, String, (String, String))> = offers
        .iter()
        .filter(|o| ids.contains(&o.id))
        .map(|o| {
            let (class, kind) = furni(o);
            (o, name(o).to_lowercase(), (class.to_lowercase(), kind))
        })
        .collect();
    chosen.sort_by(|left, right| {
        let order = sort.compare(left, right, |(a, a_name, (a_class, a_kind)), (b, b_name, (b_class, b_kind)), key| match key {
                SortKey::Name => a_name.cmp(b_name),
                SortKey::ClassName => a_class.cmp(b_class),
                SortKey::CatalogName => a.catalog_name.to_lowercase().cmp(&b.catalog_name.to_lowercase()),
                SortKey::Type => a_kind.cmp(b_kind),
                SortKey::Price => (a.cost_credits, a.cost_points).cmp(&(b.cost_credits, b.cost_points)),
                SortKey::Currency => {
                    let currency = |o: &Offer| if o.cost_points > 0 { o.points_type } else { -1 };
                    currency(a).cmp(&currency(b))
                }
                SortKey::Hc | SortKey::Vip => b.club_only.cmp(&a.club_only),
                SortKey::Days => catalog_admin::club_gift_days(&a.extradata).cmp(&catalog_admin::club_gift_days(&b.extradata)),
                SortKey::Limited => {
                    let series = |o: &Offer| (o.limited_stack <= 0, o.limited_stack);
                    series(a).cmp(&series(b))
                }
        });
        order.then(left.0.id.cmp(&right.0.id))
    });
    let chosen: Vec<&Offer> = chosen.into_iter().map(|(o, _, _)| o).collect();
    let mut next = chosen.into_iter();
    offers.iter().map(|o| if ids.contains(&o.id) { next.next().map(|c| c.id).unwrap_or(o.id) } else { o.id }).collect()
}

/// The prices of an offer, as the client's catalogue shows them under a tile: the credits, then the points in their
/// currency, each with its icon; a second price on its own line after a "+". Nothing for a free offer.
fn offer_prices(offer: &Offer) -> Vec<(i64, i64)> {
    let mut prices = Vec::new();
    if offer.cost_credits > 0 {
        prices.push((offer.cost_credits, -1));
    }
    if offer.cost_points > 0 {
        prices.push((offer.cost_points, offer.points_type));
    }
    prices
}

fn draw_prices(painter: &egui::Painter, images: &mut Images, offer: &Offer, rect: egui::Rect) {
    let font = egui::FontId::proportional(11.0);
    for (line, (amount, kind)) in offer_prices(offer).into_iter().enumerate() {
        let text = if line > 0 { format!("+ {amount}") } else { amount.to_string() };
        let galley = painter.layout_no_wrap(text, font.clone(), game::TEXT);
        let icon = images.currency(kind);
        let icon_size = 13.0;
        let width = galley.size().x + if icon.is_some() { icon_size + 3.0 } else { 0.0 };
        let y = rect.top() + line as f32 * 14.0;
        let x = rect.center().x - width / 2.0;
        let text_height = galley.size().y;
        painter.galley(egui::pos2(x, y + (icon_size - text_height) / 2.0), galley, game::TEXT);
        if let Some(icon) = icon {
            let at = egui::Rect::from_min_size(egui::pos2(x + width - icon_size, y), egui::vec2(icon_size, icon_size));
            painter.image(icon.id(), at, uv(), Color32::WHITE);
        }
    }
}

/// The offer editor's price line: each price with its currency icon ("+" before the second), "Free" without one, and
/// the HC marker of a club_only offer.
fn editor_prices(ui: &mut egui::Ui, images: &mut Images, offer: &Offer, club: bool) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let prices = offer_prices(offer);
        if prices.is_empty() {
            ui.label(RichText::new(t("Free")).size(13.0).strong());
        }
        for (index, (amount, kind)) in prices.into_iter().enumerate() {
            if index > 0 {
                ui.label(RichText::new("+").size(13.0));
            }
            ui.label(RichText::new(amount.to_string()).size(13.0).strong());
            if let Some(icon) = images.currency(kind) {
                ui.add(egui::Image::new(&icon).fit_to_exact_size(egui::vec2(15.0, 15.0)));
            }
        }
        if club {
            if let Some(hc) = images.hc() {
                ui.add_space(6.0);
                ui.add(egui::Image::new(&hc).fit_to_exact_size(egui::vec2(15.0, 15.0))).on_hover_text("Habbo Club");
            }
        }
    });
}

/// The selected furni as the game's catalogue shows it: a large icon, the name and the price.
fn info_box(ui: &mut egui::Ui, ctx: &egui::Context, s: &State, images: &mut Images, index: usize, offers: &[Offer], height: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), height), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(6), Color32::WHITE);
    painter.rect_stroke(rect, CornerRadius::same(6), Stroke::new(1.0_f32, game::TILE_EDGE), egui::StrokeKind::Inside);
    let selected = &s.panes[index].selected;
    let Some(offer) = selected.last().and_then(|id| offers.iter().find(|o| o.id == *id)) else {
        painter.text(rect.center(), egui::Align2::CENTER_CENTER, t("Select a furni to see it here."), egui::FontId::proportional(12.0), game::MUTED);
        return;
    };
    let furni = first_furni(offer).and_then(|id| s.furni.get(&id));
    let style = chat_style(offer, &images.chat_styles);
    // A chat bubble is wide: its preview too, so the bubble shows at twice its size (63 pixels wide at most).
    let width = if style.is_some() { 150.0 } else { height - 16.0 };
    let preview = egui::Rect::from_min_size(rect.left_top() + egui::vec2(8.0, 8.0), egui::vec2(width, height - 16.0));
    painter.rect_filled(preview, CornerRadius::same(6), game::page_bar());
    draw_furni(painter, ctx, images, furni, offer, preview.shrink(6.0), 2);
    let x = preview.right() + 12.0;
    let name = shown_name(images, offer, furni);
    painter.text(egui::pos2(x, rect.top() + 12.0), egui::Align2::LEFT_TOP, name, egui::FontId::proportional(15.0), game::TEXT);
    let mut facts = vec![offer.catalog_name.clone(), format!("{} {}", t("offer"), offer.id)];
    if let Some(style) = style {
        facts.push(tf("chat style {number}", &[("number", &style.to_string())]));
    }
    if let Some(furni) = furni {
        facts.push(format!("{} ({})", furni.item_name, furni.id));
    }
    if selected.len() > 1 {
        facts.push(tf("{count} selected", &[("count", &selected.len().to_string())]));
    }
    painter.text(egui::pos2(x, rect.top() + 34.0), egui::Align2::LEFT_TOP, facts.join(" · "), egui::FontId::proportional(11.0), game::MUTED);
    // The price: credits, then the points in their currency.
    let mut px = x;
    let y = rect.bottom() - 22.0;
    let mut coin = |amount: i64, color: Color32, label: &str, kind: i64| {
        if amount <= 0 {
            return;
        }
        // The currency's icon, as in the grid; a coin of its colour while there is none.
        match images.currency(kind) {
            Some(icon) => {
                painter.image(icon.id(), egui::Rect::from_center_size(egui::pos2(px + 7.0, y), egui::vec2(15.0, 15.0)), uv(), Color32::WHITE);
            }
            None => {
                painter.circle_filled(egui::pos2(px + 7.0, y), 7.0, color);
                painter.circle_stroke(egui::pos2(px + 7.0, y), 7.0, Stroke::new(1.0_f32, Color32::from_black_alpha(90)));
            }
        }
        let text = format!("{amount} {label}");
        let galley = painter.layout_no_wrap(text, egui::FontId::proportional(13.0), game::TEXT);
        let w = galley.size().x;
        painter.galley(egui::pos2(px + 18.0, y - galley.size().y / 2.0), galley, game::TEXT);
        px += 30.0 + w;
    };
    if s.cat == Catalogue::Builders {
        painter.circle_filled(egui::pos2(px + 7.0, y), 7.0, game::BUILDERS);
        painter.circle_stroke(egui::pos2(px + 7.0, y), 7.0, Stroke::new(1.0_f32, Color32::from_black_alpha(90)));
        painter.text(egui::pos2(px + 18.0, y), egui::Align2::LEFT_CENTER, t("Builders Club"), egui::FontId::proportional(13.0), game::TEXT);
        return;
    }
    coin(offer.cost_credits, game::CREDITS, t("credits"), -1);
    let (color, label) = match offer.points_type {
        0 => (game::DUCKETS, t("duckets")),
        5 => (game::DIAMONDS, t("diamonds")),
        _ => (game::DIAMONDS, t("points")),
    };
    coin(offer.cost_points, color, label, offer.points_type);
    if offer.cost_credits <= 0 && offer.cost_points <= 0 {
        painter.text(egui::pos2(x, y), egui::Align2::LEFT_CENTER, t("Free"), egui::FontId::proportional(13.0), game::TEXT);
    }
    if offer.amount > 1 {
        painter.text(egui::pos2(rect.right() - 10.0, y), egui::Align2::RIGHT_CENTER, format!("× {}", offer.amount), egui::FontId::proportional(13.0), game::TEXT);
    }
}

/// While dragging: the furni and how many, at the pointer, and whether a drop copies.
fn drag_label(ctx: &egui::Context, s: &State, images: &mut Images) {
    let Some(pointer) = ctx.pointer_latest_pos() else { return };
    let small = |text: String| {
        egui::Area::new(egui::Id::new("catalog-drag")).order(egui::Order::Tooltip).fixed_pos(pointer + egui::vec2(14.0, 10.0)).interactable(false).show(ctx, |ui| {
            egui::Frame::new().fill(Color32::WHITE).stroke(Stroke::new(1.0_f32, game::FRAME)).corner_radius(CornerRadius::same(6)).inner_margin(egui::Margin::same(6)).show(ui, |ui| {
                ui.label(RichText::new(text).color(game::TEXT).size(12.0));
            });
        });
    };
    if let Some(page) = egui::DragAndDrop::payload::<DragPage>(ctx) {
        let caption = s.page(page.0).map(|p| p.caption.clone()).unwrap_or_default();
        small(tf("Page {page}: onto a page to put it under it, onto its edge to put it before or after it", &[("page", &caption)]));
        return;
    }
    if let Some(furni) = egui::DragAndDrop::payload::<DragFurni>(ctx) {
        small(tf("New offer: {count} furni", &[("count", &furni.0.len().to_string())]));
        return;
    }
    let Some(payload) = egui::DragAndDrop::payload::<DragOffers>(ctx) else { return };
    let copy = ctx.input(|i| i.modifiers.command || i.modifiers.ctrl);
    let first = payload.ids.first().and_then(|id| s.offers.values().flatten().find(|o| o.id == *id)).cloned();
    egui::Area::new(egui::Id::new("catalog-drag")).order(egui::Order::Tooltip).fixed_pos(pointer + egui::vec2(14.0, 10.0)).interactable(false).show(ctx, |ui| {
        egui::Frame::new().fill(Color32::WHITE).stroke(Stroke::new(1.0_f32, game::FRAME)).corner_radius(CornerRadius::same(6)).inner_margin(egui::Margin::same(6)).show(ui, |ui| {
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(egui::vec2(36.0, 36.0), Sense::hover());
                ui.painter().rect_filled(rect, CornerRadius::same(4), game::TILE);
                if let Some(offer) = &first {
                    let furni = first_furni(offer).and_then(|id| s.furni.get(&id));
                    draw_furni(ui.painter(), ctx, images, furni, offer, rect.shrink(3.0), 1);
                }
                let what = if copy { t("Copy") } else { t("Move") };
                ui.label(RichText::new(format!("{what}: {}", tf("{count} furni", &[("count", &payload.ids.len().to_string())]))).color(game::TEXT).size(12.0));
                let _ = payload.from;
            });
        });
    });
}

/// A small catalogue for the page's screenshot (the dry run has no database).
fn sample(s: &mut State) {
    let page = |id: i64, parent_id: i64, caption: &str, icon: i64, order: i64| Page {
        id,
        parent_id,
        caption: caption.into(),
        caption_save: caption.to_lowercase(),
        layout: "default_3x3".into(),
        icon_image: icon,
        min_rank: 1,
        order_num: order,
        visible: true,
        enabled: true,
        catalog_mode: "NORMAL".into(),
        ..Page::default()
    };
    s.set_pages(vec![
        Page { layout: "frontpage4".into(), ..page(1, -1, "Front page", 1, 1) },
        page(2, -1, "Furni", 2, 2),
        page(3, -1, "Clothes", 3, 3),
        page(4, -1, "Pets", 4, 4),
        page(10, 2, "Rares", 21, 1),
        page(11, 2, "Area", 22, 2),
        page(12, 11, "Area Blue", 23, 1),
        page(13, 2, "Plastic", 24, 3),
        page(14, 2, "Mode", 25, 4),
        Page { visible: false, ..page(15, 2, "Staff only", 26, 5) },
    ]);
    let names = [
        ("rare_dragonlamp*4", "Blue Dragon Lamp"),
        ("throne", "Throne"),
        ("rare_icecream*1", "Ice Cream Machine"),
        ("hc_crtn", "Curtain"),
        ("pillow*2", "Silk Pillow"),
        ("rare_fountain", "Fountain"),
        ("scifiport*3", "Sci-Fi Port"),
        ("rare_parasol*0", "Parasol"),
    ];
    let mut id = 100;
    for (page_id, take) in [(10, 8), (13, 5)] {
        let mut offers = Vec::new();
        for (i, (item, name)) in names.iter().take(take).enumerate() {
            id += 1;
            s.furni.insert(id, Furni { id, item_name: item.to_string(), public_name: name.to_string(), kind: "s".into(), sprite_id: id });
            offers.push(Offer {
                id,
                page_id,
                catalog_name: item.to_string(),
                item_ids: id.to_string(),
                cost_credits: 5 + i as i64 * 5,
                cost_points: if i % 3 == 0 { 10 } else { 0 },
                points_type: if i % 2 == 0 { 5 } else { 0 },
                amount: 1,
                limited_stack: if i == 1 { 100 } else { 0 },
                order_number: i as i64 + 1,
                offer_id: id,
                ..Offer::default()
            });
        }
        s.offers.insert(page_id, offers);
    }
    for page_id in [1, 2, 3, 4, 11, 12, 14, 15] {
        s.offers.entry(page_id).or_default();
    }
    s.panes[0] = Pane { root: Some(2), page: Some(10), expanded: [11].into_iter().collect(), selected: vec![102], anchor: Some(102), ..Pane::default() };
    s.panes[1] = Pane { root: Some(UNOFFERED), page: None, furni_selected: vec![902], ..Pane::default() };
    s.unoffered = Some(
        [("hc_crtn", "Curtain"), ("pillow*2", "Silk Pillow"), ("rare_fountain", "Fountain"), ("rare_parasol*0", "Parasol"), ("throne", "Throne")]
            .iter()
            .enumerate()
            .map(|(i, (item, name))| Furni { id: 900 + i as i64, item_name: item.to_string(), public_name: name.to_string(), kind: "s".into(), sprite_id: 900 + i as i64 })
            .collect::<Vec<_>>()
            .into(),
    );
    s.two = true;
    s.sample = true;
    s.database = "habbo".into();
    s.subtitle = t("A sample catalogue: the dry run has no database.").into();
    if std::env::var_os("AIO_SCREENSHOT_EDITOR").is_some() {
        let table = match std::env::var("AIO_SCREENSHOT_EDITOR").as_deref() {
            Ok("offer") => "catalog_items",
            Ok("page") => "catalog_pages",
            _ => "items_base",
        };
        sample_editor(s, table, 102, Some(102));
        if let (Ok(_), Some(editor)) = (std::env::var("AIO_SCREENSHOT_HTML"), s.editor.as_ref()) {
            if let Some(column) = s.columns.get(editor.table).and_then(|c| c.iter().position(|c| c.name == "page_text1")) {
                let text = "<p>The <b>rarest</b> furni of the hotel, <span style=\"color: #d62728; position: fixed\">only this week</span>!</p>\n<a href=\"https://hotel.example.com/rares\">See all rares</a><script>steal()</script>".to_string();
                s.html = Some(HtmlEditor { column, text, selection: (0, 0) });
            }
        }
        if let (Some(kind), Some(editor)) = (std::env::var("AIO_SCREENSHOT_PICKER").ok(), s.editor.as_ref()) {
            let name = if kind == "icon" { "icon_image" } else { "page_headline" };
            if let Some(column) = s.columns.get(editor.table).and_then(|c| c.iter().position(|c| c.name == name)) {
                s.picker = Some(Picker { column, icon: kind == "icon", search: String::new() });
            }
        }
    }
}

/// The editor on a sample furni (the columns of Arcturus' items_base), for the screenshot.
fn sample_editor(s: &mut State, table: &'static str, id: i64, furni: Option<i64>) {
    if table == "catalog_pages" {
        let columns: Vec<(&str, &str, &str)> = vec![
            ("id", "int(11)", "10"),
            ("parent_id", "int(11)", "2"),
            ("caption_save", "varchar(25)", "rares"),
            ("caption", "varchar(128)", "Rares"),
            ("page_layout", "enum('default_3x3','frontpage','frontpage4','spaces','trophies','pets','info_loyalty','soundmachine')", "default_3x3"),
            ("icon_color", "int(11)", "1"),
            ("icon_image", "int(11)", "21"),
            ("min_rank", "int(11)", "1"),
            ("order_num", "int(11)", "1"),
            ("visible", "enum('0','1')", "1"),
            ("enabled", "enum('0','1')", "1"),
            ("club_only", "enum('0','1')", "0"),
            ("vip_only", "enum('0','1')", "0"),
            ("page_headline", "varchar(1024)", "catalog_rares_headline1"),
            ("page_teaser", "varchar(64)", ""),
            ("page_special", "varchar(2048)", ""),
            ("page_text1", "text", "The rarest furni of the hotel."),
            ("page_text2", "text", ""),
            ("page_text_details", "text", ""),
            ("page_text_teaser", "text", ""),
            ("room_id", "int(11)", "0"),
            ("includes", "varchar(32)", ""),
        ];
        s.columns.insert(table, columns.iter().map(|(name, kind, _)| FurniColumn { name: name.to_string(), column_type: kind.to_string(), nullable: false, comment: String::new() }).collect());
        let original: Vec<Option<String>> = columns.iter().map(|(_, _, v)| Some(v.to_string())).collect();
        let values: Vec<String> = original.iter().map(|v| v.clone().unwrap_or_default()).collect();
        s.editor = Some(Editor { table, id, furni, page: None, nulls: vec![false; values.len()], values, original: Some(original), saving: false, status: Status::default() });
        return;
    }
    if table == "catalog_items" {
        let columns: Vec<(&str, &str, &str)> = vec![
            ("id", "int(11)", "102"),
            ("item_ids", "varchar(666)", "102"),
            ("page_id", "int(11)", "10"),
            ("catalog_name", "varchar(100)", "throne"),
            ("cost_credits", "int(11)", "10"),
            ("cost_points", "int(11)", "0"),
            ("points_type", "int(11)", "0"),
            ("amount", "int(11)", "1"),
            ("limited_stack", "int(11)", "100"),
            ("limited_sells", "int(11)", "12"),
            ("order_number", "int(11)", "2"),
            ("offer_id", "int(11)", "102"),
            ("song_id", "int(11) unsigned", "0"),
            ("extradata", "varchar(500)", ""),
            ("have_offer", "enum('0','1')", "1"),
            ("club_only", "enum('0','1')", "0"),
        ];
        s.columns.insert(table, columns.iter().map(|(name, kind, _)| FurniColumn { name: name.to_string(), column_type: kind.to_string(), nullable: false, comment: String::new() }).collect());
        let original: Vec<Option<String>> = columns.iter().map(|(_, _, v)| Some(v.to_string())).collect();
        let values: Vec<String> = original.iter().map(|v| v.clone().unwrap_or_default()).collect();
        s.editor = Some(Editor { table, id, furni, page: Some(10), nulls: vec![false; values.len()], values, original: Some(original), saving: false, status: Status::default() });
        return;
    }
    let columns: Vec<(&str, &str, &str)> = vec![
        ("id", "int(11)", "102"),
        ("sprite_id", "int(11)", "4906"),
        ("item_name", "varchar(70)", "throne"),
        ("public_name", "varchar(56)", "Throne"),
        ("width", "int(11)", "1"),
        ("length", "int(11)", "1"),
        ("stack_height", "double(4,2)", "1.6"),
        ("allow_stack", "enum('0','1')", "0"),
        ("allow_sit", "enum('0','1')", "1"),
        ("allow_lay", "enum('0','1')", "0"),
        ("allow_walk", "enum('0','1')", "0"),
        ("allow_gift", "enum('0','1')", "1"),
        ("allow_trade", "enum('0','1')", "1"),
        ("allow_recycle", "enum('0','1')", "0"),
        ("allow_marketplace_sell", "enum('0','1')", "1"),
        ("allow_inventory_stack", "enum('0','1')", "1"),
        ("type", "enum('s','i','e','h','v','r','b','p')", "s"),
        ("interaction_type", "varchar(500)", "default"),
        ("interaction_modes_count", "int(11)", "1"),
        ("vending_ids", "varchar(255)", "0"),
        ("multiheight", "varchar(50)", "0"),
        ("customparams", "varchar(256)", ""),
        ("effect_id_male", "int(11)", "0"),
        ("effect_id_female", "int(11)", "0"),
        ("clothing_on_walk", "varchar(255)", ""),
    ];
    s.columns.insert(table, columns.iter().map(|(name, kind, _)| FurniColumn { name: name.to_string(), column_type: kind.to_string(), nullable: false, comment: String::new() }).collect());
    let original: Vec<Option<String>> = columns.iter().map(|(_, _, v)| Some(v.to_string())).collect();
    let mut values: Vec<String> = original.iter().map(|v| v.clone().unwrap_or_default()).collect();
    values[6] = "1.5".into();
    s.editor = Some(Editor { table, id, furni, page: None, nulls: vec![false; values.len()], values, original: Some(original), saving: false, status: Status::default() });
}

/// The screenshot's drops, without a database.
fn sample_place(s: &mut State, ids: &[i64], page: i64, before: Option<i64>, copy: bool) {
    let all: Vec<Offer> = s.offers.values().flatten().cloned().collect();
    let target: Vec<i64> = s.offers.get(&page).map(|o| o.iter().map(|o| o.id).collect()).unwrap_or_default();
    let mut placed = Vec::new();
    for id in ids {
        if let Some(mut offer) = all.iter().find(|o| o.id == *id).cloned() {
            if copy {
                offer = Offer { id: all.iter().map(|o| o.id).max().unwrap_or(0) + 1 + placed.len() as i64, ..catalog_admin::copy_of(&offer, page) };
            } else {
                for offers in s.offers.values_mut() {
                    offers.retain(|o| o.id != *id);
                }
            }
            offer.page_id = page;
            placed.push(offer);
        }
    }
    let order = catalog_admin::arranged(&target, &placed.iter().map(|o| o.id).collect::<Vec<_>>(), before);
    let mut pool: Vec<Offer> = s.offers.remove(&page).unwrap_or_default();
    pool.extend(placed);
    let offers = order.iter().filter_map(|id| pool.iter().find(|o| o.id == *id).cloned()).collect();
    s.offers.insert(page, offers);
}

/// A broken rule of an offer or page row, in words.
fn row_problem_text(problem: &catalog_admin::RowProblem) -> String {
    use catalog_admin::RowProblem as P;
    match problem {
        P::OfferNameEmpty => t("The offer needs a name (catalog_name).").into(),
        P::OfferItemIds => t("item_ids must be furni ids like 123 or 123:2, separated by ;.").into(),
        P::OfferAmount(amount) => tf("The amount must be 1 to 10,000, not {amount}.", &[("amount", &amount.to_string())]),
        P::OfferNegativePrice => t("Credits and points cannot be negative.").into(),
        P::OfferLimitedBelowSold { size, sold } => tf("The limited size {size} is below the {sold} already sold.", &[("size", &size.to_string()), ("sold", &sold.to_string())]),
        P::OfferPageMissing(page) => tf("Page {page} does not exist.", &[("page", &page.to_string())]),
        P::OfferSongMissing => t("A song offer (SONG ...) needs a song_id and the soundtrack code in extradata.").into(),
        P::PageCaptionEmpty => t("The page needs a caption.").into(),
        P::PageMinRank(rank) => tf("min_rank must be at least 1, not {rank}.", &[("rank", &rank.to_string())]),
        P::PageNegative(column) => tf("{column} cannot be negative.", &[("column", column)]),
        P::PageParentMissing(page) => tf("The parent page {page} does not exist.", &[("page", &page.to_string())]),
        P::PageParentLoop => t("A page cannot go under itself or one of its own pages.").into(),
        P::PageIncludeInvalid(token) => tf("\"{token}\" in includes is not a page id: write page ids separated by ;.", &[("token", token)]),
        P::PageIncludeMissing(page) => tf("includes names page {page}, which does not exist.", &[("page", &page.to_string())]),
    }
}

/// The page text translator: a language and which texts, then Translate (Google Translate).
fn translator_window(ctx: &egui::Context, palette: &Palette, s: &mut State, actions: &mut Vec<Action>) {
    if s.editor.is_none() {
        s.translator = None;
    }
    let Some(translator) = s.translator.as_mut() else { return };
    let mut close = false;
    egui::Modal::new(egui::Id::new("catalog-translator")).frame(widgets::card_frame(palette).inner_margin(egui::Margin::symmetric(20, 16))).show(ctx, |ui| {
        ui.set_width(420.0);
        ui.label(RichText::new(t("Translate texts")).size(16.0).strong());
        ui.label(RichText::new(t("Google Translate puts the ticked texts in the language you choose (the language they are in now is found by itself). The HTML stays as it is. The texts become changes in the editor: check them, then Save.")).size(11.5).color(palette.muted));
        ui.add_space(8.0);
        let name = aio_remote::page_translate::LANGUAGES.iter().find(|(code, _)| *code == translator.language).map(|(_, n)| *n).unwrap_or("?");
        egui::ComboBox::from_id_salt("catalog-translate-language").selected_text(name).width(240.0).height(320.0).show_ui(ui, |ui| {
            for (code, name) in aio_remote::page_translate::LANGUAGES {
                ui.selectable_value(&mut translator.language, code.to_string(), *name);
            }
        });
        ui.add_space(6.0);
        for (column, on) in translator.columns.iter_mut() {
            ui.checkbox(on, column.as_str());
        }
        if let Some(error) = &translator.error {
            ui.add_space(6.0);
            ui.label(RichText::new(error).size(12.0).color(palette.error_text));
        }
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            let any = translator.columns.iter().any(|(_, on)| *on);
            let label = if translator.busy { t("Translating ...") } else { t("Translate") };
            if widgets::button(ui, any && !translator.busy && !s.sample, widgets::Look::Primary, label).clicked() {
                actions.push(Action::TranslateTexts);
            }
            if widgets::button(ui, !translator.busy, widgets::Look::Secondary, t("Cancel")).clicked() {
                close = true;
            }
        });
    });
    if close {
        s.translator = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Draws the page icon 12 until it is there, as frames do.
    fn page_icon(images: &mut Images, ctx: &egui::Context) -> Option<egui::TextureHandle> {
        (0..100).find_map(|_| {
            images.loader.poll(ctx);
            let texture = images.page(ctx, 12);
            if texture.is_none() {
                std::thread::sleep(Duration::from_millis(5));
            }
            texture
        })
    }

    #[test]
    fn another_server_shows_its_own_icons() {
        let icon = |width: u32| {
            let mut png = std::io::Cursor::new(Vec::new());
            image::RgbaImage::new(width, 1).write_to(&mut png, image::ImageFormat::Png).unwrap();
            HashMap::from([("icon_12.png".to_string(), Some(Arc::new(png.into_inner())))])
        };
        let ctx = egui::Context::default();
        let mut images = Images::default();
        images.take_fetched(1, &icon(3));
        assert_eq!(page_icon(&mut images, &ctx).unwrap().size(), [3, 1]);
        // The next server: nothing of the first shows, and its own icon is asked for.
        images.take_fetched(2, &HashMap::new());
        images.wanted.clear();
        assert!(images.page(&ctx, 12).is_none(), "the icon of the server before");
        assert_eq!(images.wanted, ["icon_12.png"]);
        images.take_fetched(2, &icon(5));
        assert_eq!(page_icon(&mut images, &ctx).unwrap().size(), [5, 1]);
        // In the picker and the editor too.
        let (texture, _) = images.catalogue_file(&ctx, "icon_12.png", &icon(5));
        assert_eq!(texture.unwrap().size(), [5, 1]);
    }

    #[test]
    fn an_icon_that_could_not_be_fetched_is_asked_for_again() {
        let now = Instant::now();
        let mut s = State::default();
        s.keep_fetched("lost.png".into(), fetch_outcome(Err(aio_remote::server::ServerError("connection lost".into()).into())), now);
        assert!(!s.may_fetch("lost.png", now), "not at once");
        assert!(s.may_fetch("lost.png", now + FETCH_RETRY), "but after a while");
        // A file the server does not have, or a too large one, is not asked for again.
        s.keep_fetched("gone.png".into(), fetch_outcome(Err(aio_remote::server::NoSuchFile("no such file".into()).into())), now);
        s.keep_fetched("huge.png".into(), fetch_outcome(Ok(None)), now);
        assert!(!s.may_fetch("gone.png", now + FETCH_RETRY) && !s.may_fetch("huge.png", now + FETCH_RETRY));
    }

    #[test]
    fn a_page_lists_its_habbicon_offers_in_order() {
        let mut s = State::default();
        s.offers.insert(4, [3, 1, 2, 7].map(|id| Offer { id, page_id: 4, ..Offer::default() }).to_vec());
        s.habbicons = Arc::new(HashMap::from([(2, 29), (3, 70), (9, 28)]));
        assert_eq!(habbicon_offers(&s, 4), [3, 2]);
        assert!(habbicon_offers(&s, 5).is_empty());
    }

    #[test]
    fn the_habbicon_picker_finds_by_name_or_id() {
        let sprite = |name: &str| HabbiconSprite { name: name.into(), rect: [0.0, 0.0, 42.0, 42.0] };
        let sprites = HashMap::from([(29, sprite("duck_happy")), (28, sprite("duck_duck")), (70, sprite("toast_flustered"))]);
        let ids = |search: &str| habbicon_choices(&sprites, search).into_iter().map(|(id, _)| id).collect::<Vec<_>>();
        assert_eq!(ids(""), [28, 29, 70]);
        assert_eq!(ids("DUCK"), [28, 29]);
        assert_eq!(ids("70"), [70]);
    }

    #[test]
    fn habbicons_json_maps_each_id_to_its_sprite() {
        let json = br#"{"habbicons":[{"x":42,"y":84,"id":29,"name":"duck_happy","dir":-1,"width":42,"height":40},{"id":"bad"}],"collectionIcons":[]}"#;
        let sprites = habbicon_sprites(json);
        assert_eq!(sprites.len(), 1);
        assert_eq!(sprites[&29], HabbiconSprite { name: "duck_happy".into(), rect: [42.0, 84.0, 42.0, 40.0] });
        assert!(habbicon_sprites(b"not json").is_empty());
    }

    #[test]
    fn the_selection_is_sorted_by_price_in_its_own_places() {
        let offer = |id: i64, credits: i64, points: i64| Offer { id, catalog_name: format!("o{id}"), cost_credits: credits, cost_points: points, ..Offer::default() };
        let page = [offer(1, 20, 0), offer(2, 99, 0), offer(3, 5, 0), offer(4, 5, 100), offer(5, 1, 0)];
        // 2 and 5 stay; 1, 3 and 4 share their three places by price.
        let name = |o: &Offer| o.catalog_name.clone();
        let none = |_: &Offer| (String::new(), String::new());
        assert_eq!(sorted_offers(&page, &[1, 3, 4], OfferSort::CHEAPEST, name, none), [3, 2, 4, 1, 5]);
        assert_eq!(sorted_offers(&page, &[1, 3, 4], OfferSort::DEAREST, name, none), [1, 2, 4, 3, 5]);
        assert_eq!(sorted_offers(&page, &[1, 2, 3, 4, 5], OfferSort::CHEAPEST, name, none), [5, 3, 4, 1, 2]);
        // By the name shown, case blind.
        let shown = |o: &Offer| ["", "Zebra", "apple", "Mango", "banana", "cherry"][o.id as usize].to_string();
        assert_eq!(sorted_offers(&page, &[1, 2, 3, 4], OfferSort::NAME_UP, shown, none), [2, 4, 3, 1, 5]);
        assert_eq!(sorted_offers(&page, &[1, 2, 3, 4], OfferSort::NAME_DOWN, shown, none), [1, 3, 4, 2, 5]);
    }

    #[test]
    fn select_all_takes_every_furni_the_search_finds() {
        let furni = |id: i64, class: &str, name: &str| Furni { id, item_name: class.into(), public_name: name.into(), ..Furni::default() };
        let list = [furni(1, "chair_norja", "Norja Chair"), furni(2, "bed_polyfon", "Double Bed"), furni(3, "rare_chair", "Throne"), furni(42, "x", "y")];
        let ids = |search: &str| matching_furni(&list, search).map(|f| f.id).collect::<Vec<_>>();
        assert_eq!(ids("CHAIR"), [1, 3]);
        assert_eq!(ids("42"), [42]);
        assert_eq!(ids(" "), [1, 2, 3, 42]);
    }

    #[test]
    fn the_furni_search_is_worked_out_again_only_when_it_changed() {
        let furni = |id: i64, class: &str| Furni { id, item_name: class.into(), ..Furni::default() };
        let list = Arc::new(vec![furni(1, "chair"), furni(2, "bed"), furni(3, "chair_2")]);
        let mut pane = Pane { furni_search: "chair".into(), ..Pane::default() };
        let first = found_furni(&mut pane, &list);
        assert_eq!(*first, [1, 3]);
        assert!(Arc::ptr_eq(&first, &found_furni(&mut pane, &list)), "same search, same list: kept");
        pane.furni_search = "bed".into();
        assert_eq!(*found_furni(&mut pane, &list), [2]);
        let reloaded = Arc::new(vec![furni(2, "bed"), furni(4, "bed_big")]);
        assert_eq!(*found_furni(&mut pane, &reloaded), [2, 4]);
    }

    #[test]
    fn the_page_search_finds_offers_by_name_class_or_id() {
        let mut s = State::default();
        s.furni.insert(7, Furni { id: 7, item_name: "chair_norja".into(), public_name: "Norja Seat".into(), ..Furni::default() });
        let offer = |id: i64, name: &str, items: &str| Offer { id, catalog_name: name.into(), item_ids: items.into(), ..Offer::default() };
        let offers = [offer(1, "offer_a", "7"), offer(2, "big_chair", ""), offer(3, "bed", "")];
        let found = |search: &str| offers.iter().filter(|o| offer_matches(&s, o, search)).map(|o| o.id).collect::<Vec<_>>();
        assert_eq!(found("Chair"), [1, 2]);
        assert_eq!(found("norja seat"), [1]);
        assert_eq!(found("3"), [3]);
        assert_eq!(found(""), [1, 2, 3]);
    }

    #[test]
    fn the_pages_under_a_heading_sort_on_three_keys() {
        let page = |id: i64, parent: i64, caption: &str, layout: &str, visible: bool, order: i64| Page {
            id,
            parent_id: parent,
            caption: caption.into(),
            layout: layout.into(),
            visible,
            order_num: order,
            ..Page::default()
        };
        let pages = [
            page(1, -1, "Furni", "default_3x3", true, 1),
            page(2, 1, "plastic", "default_3x3", true, 1),
            page(3, 1, "Area", "spaces", true, 2),
            page(4, 1, "Mode", "default_3x3", false, 3),
            page(5, 1, "area", "default_3x3", true, 4),
            page(6, 3, "Not under Furni", "default_3x3", true, 1),
        ];
        assert_eq!(sorted_pages(&pages, 1, &PageSort::of(&[(PageKey::Caption, false)])), [3, 5, 4, 2]);
        assert_eq!(sorted_pages(&pages, 1, &PageSort::of(&[(PageKey::Visible, false), (PageKey::Layout, true), (PageKey::Caption, false)])), [3, 5, 2, 4]);
        assert_eq!(sorted_pages(&pages, 1, &PageSort::of(&[(PageKey::Order, true)])), [5, 4, 3, 2]);
    }

    #[test]
    fn three_keys_sort_in_turn() {
        let offer = |id: i64, class: &str, club: bool, ltd: i64, points: i64, kind: i64| Offer {
            id,
            catalog_name: class.into(),
            club_only: club,
            limited_stack: ltd,
            cost_points: points,
            points_type: kind,
            ..Offer::default()
        };
        let page = [
            offer(1, "chair", false, 0, 0, 0),
            offer(2, "Bed", true, 0, 0, 0),
            offer(3, "chair", true, 100, 5, 5),
            offer(4, "bed", false, 10, 3, 0),
            offer(5, "chair", true, 0, 0, 0),
        ];
        let all = [1, 2, 3, 4, 5];
        let class = |o: &Offer| (o.catalog_name.clone(), String::new());
        let none = |_: &Offer| String::new();
        let sort = |keys: &[(SortKey, bool)]| OfferSort::of(keys);
        // Class name, then HC first, then LTD first: equal ones by id.
        let by = sort(&[(SortKey::ClassName, false), (SortKey::Hc, false), (SortKey::Limited, false)]);
        assert_eq!(sorted_offers(&page, &all, by, none, class), [2, 4, 3, 5, 1]);
        // Class name Z to A, then HC last.
        let by = sort(&[(SortKey::ClassName, true), (SortKey::Hc, true)]);
        assert_eq!(sorted_offers(&page, &all, by, none, class), [1, 3, 5, 4, 2]);
        // LTD first, the smallest series first; then credits only before duckets (0) before diamonds (5).
        assert_eq!(sorted_offers(&page, &all, sort(&[(SortKey::Limited, false)]), none, class), [4, 3, 1, 2, 5]);
        assert_eq!(sorted_offers(&page, &all, sort(&[(SortKey::Currency, false)]), none, class), [1, 2, 5, 4, 3]);
        assert_eq!(sorted_offers(&page, &all, sort(&[(SortKey::Currency, true)]), none, class), [3, 4, 1, 2, 5]);
    }

    #[test]
    fn a_club_gift_page_sorts_on_the_days_and_the_vip_mark() {
        let keys = SortKey::of_page(Catalogue::Normal, catalog_admin::CLUB_GIFT_LAYOUT);
        assert_eq!(keys, [SortKey::Name, SortKey::ClassName, SortKey::CatalogName, SortKey::Days, SortKey::Vip]);
        assert_eq!(SortKey::of_page(Catalogue::Normal, "default_3x3"), SortKey::of(Catalogue::Normal));
        let gift = |id: i64, days: &str, vip: bool| Offer { id, catalog_name: format!("club_gift_{id}"), extradata: days.into(), club_only: vip, ..Offer::default() };
        let page = [gift(1, "62", false), gift(2, "31", true), gift(3, "0", false), gift(4, "31", false)];
        let none = |_: &Offer| String::new();
        let class = |_: &Offer| (String::new(), String::new());
        let all = [1, 2, 3, 4];
        assert_eq!(sorted_offers(&page, &all, OfferSort::of(&[(SortKey::Days, false)]), none, class), [3, 2, 4, 1]);
        assert_eq!(sorted_offers(&page, &all, OfferSort::of(&[(SortKey::Days, true), (SortKey::Vip, true)]), none, class), [1, 4, 2, 3]);
        // The last sort of a gift page does not open on a normal page, nor the other way.
        let by_days = OfferSort::of(&[(SortKey::Days, false)]);
        assert_eq!(opening_sort(Some(by_days), &SortKey::of(Catalogue::Normal)), OfferSort::NAME_UP);
        assert_eq!(opening_sort(Some(by_days), &keys), by_days);
        assert_eq!(opening_sort(Some(OfferSort::CHEAPEST), &keys), OfferSort::NAME_UP);
    }

    #[test]
    fn the_builders_club_sorts_on_three_keys_of_its_own() {
        let keys = SortKey::of(Catalogue::Builders);
        assert_eq!(keys, [SortKey::Name, SortKey::ClassName, SortKey::CatalogName, SortKey::Type]);
        let offer = |id: i64, name: &str| Offer { id, catalog_name: name.into(), ..Offer::default() };
        let page = [offer(1, "b_chair"), offer(2, "a_poster"), offer(3, "a_chair"), offer(4, "b_chair")];
        let kind = |o: &Offer| (String::new(), if o.catalog_name.ends_with("poster") { "i" } else { "s" }.to_string());
        let shown = |o: &Offer| ["", "Chair", "Poster", "Chair", "Armchair"][o.id as usize].to_string();
        // Floor before wall (A to Z on the letter is i, s: Z to A puts s first), then the name shown, then the catalogue name.
        let by = OfferSort::of(&[(SortKey::Type, true), (SortKey::Name, false), (SortKey::CatalogName, false)]);
        assert_eq!(sorted_offers(&page, &[1, 2, 3, 4], by, shown, kind), [4, 3, 1, 2]);
    }

    #[test]
    fn copied_offers_paste_only_in_their_own_catalogue_and_connection() {
        let mut s = State { generation: 4, ..State::default() };
        s.offers.insert(2, vec![Offer { id: 7, page_id: 2, ..Offer::default() }, Offer { id: 8, page_id: 2, ..Offer::default() }]);
        copy_offers(&mut s, vec![7, 8, 99]);
        assert_eq!(paste_ids(&s), Some(vec![7, 8]), "an offer deleted since is left out");
        s.cat = Catalogue::Builders;
        assert_eq!(paste_ids(&s), None);
        s.cat = Catalogue::Normal;
        s.generation = 5;
        assert_eq!(paste_ids(&s), None, "another connection");
        assert_eq!(clipboard_text(&[7, 8]), "all-in-1 catalogue offers: 7,8");
    }

    #[test]
    fn offers_move_to_any_page_but_their_own_and_the_front_page() {
        let page = |id: i64, parent: i64, caption: &str, layout: &str| Page { id, parent_id: parent, caption: caption.into(), layout: layout.into(), ..Page::default() };
        let pages = vec![page(1, -1, "Front page", "frontpage4"), page(2, -1, "Shop", "default_3x3"), page(3, 2, "Rares", "default_3x3"), page(4, 2, "Chat styles", "default_3x3")];
        let names: Vec<String> = move_targets(&pages, 4, "").into_iter().map(|(_, n)| n).collect();
        assert_eq!(names, ["Shop", "Shop › Rares"]);
        assert_eq!(move_targets(&pages, 4, "rar").len(), 1);
        assert_eq!(move_targets(&pages, 4, "3")[0].0, 3, "by id");
    }

    #[test]
    fn the_change_window_writes_only_the_ticked_columns() {
        let first = Offer { cost_credits: 5, cost_points: 200, points_type: 101, amount: 1, club_only: true, ..Offer::default() };
        let mut form = OfferChangeForm::of(vec![1, 2], 9, &first);
        assert!(form.change().is_empty(), "nothing ticked");
        form.credits = (true, 8);
        form.club_only.0 = true;
        form.club_only.1 = false;
        assert_eq!(form.change(), catalog_admin::OfferChange { cost_credits: Some(8), club_only: Some(false), ..Default::default() });
    }

    #[test]
    fn a_tile_shows_credits_then_points() {
        let offer = |credits: i64, points: i64, kind: i64| Offer { cost_credits: credits, cost_points: points, points_type: kind, ..Offer::default() };
        assert_eq!(offer_prices(&offer(5, 0, 0)), [(5, -1)]);
        assert_eq!(offer_prices(&offer(5, 200, 101)), [(5, -1), (200, 101)]);
        assert_eq!(offer_prices(&offer(0, 150, 5)), [(150, 5)]);
        assert!(offer_prices(&offer(0, 0, 0)).is_empty(), "free");
    }

    #[test]
    fn chat_style_offers_show_their_bubble() {
        let offer = |name: &str, items: &str| Offer { catalog_name: name.into(), item_ids: items.into(), ..Offer::default() };
        let none = ChatStyles::default();
        assert_eq!(chat_style(&offer("chat_style_22", ""), &none), Some(22));
        assert_eq!(chat_style(&offer("Chat_Style_5", "0"), &none), Some(5));
        assert_eq!(chat_style(&offer("chat_style_22", "1234"), &none), None, "a furni");
        assert_eq!(chat_style(&offer("chat_bubble", ""), &none), None);
        // An offer chat_bubbles links to a style, whatever its name.
        let linked = ChatStyles::of(vec![catalog_admin::ChatBubble { style: 24, name: String::new(), offer: 77 }, catalog_admin::ChatBubble { style: 200, name: "GOLD_SHINE".into(), offer: 0 }]);
        assert_eq!(chat_style(&Offer { id: 77, ..offer("Bats bubble", "") }, &linked), Some(24));
        assert_eq!(chat_style(&Offer { id: 78, ..offer("Bats bubble", "") }, &linked), None);
        // Names: the hotel's, else the emulator's, as words.
        assert_eq!(linked.name(200).as_deref(), Some("Gold shine"));
        assert_eq!(linked.name(14).as_deref(), Some("Dark yellow"));
        assert_eq!(linked.name(24).as_deref(), Some("Bats"));
        assert_eq!(linked.name(999), None);
        // The styles a new offer can sell: the built-in purchasable ones and the hotel's own, without system styles.
        let hotel = ChatStyles::of(vec![
            catalog_admin::ChatBubble { style: 24, name: "BATS".into(), offer: 77 },
            catalog_admin::ChatBubble { style: 1000, name: "Nft habbo avatar bronze".into(), offer: 0 },
            catalog_admin::ChatBubble { style: 2, name: "BOT".into(), offer: 0 },
        ]);
        let choices = hotel.choices();
        assert_eq!(choices.first().map(|c| c.style), Some(5));
        assert_eq!(choices.iter().find(|c| c.style == 24).map(|c| c.sold_by), Some(77));
        assert!(choices.iter().any(|c| c.style == 1000 && c.sold_by == 0));
        assert!(!choices.iter().any(|c| c.style == 2), "a system style");
        assert_eq!((bubble_file(22).as_str(), bubble_file(31).as_str(), bubble_file(37).as_str()), ("bubble_22.png", "bubble_2.png", "bubble_35.png"));
    }

    /// A furni whose public_name is only its class name (or empty, or Habbo's placeholder) shows the furnidata's name;
    /// a hotel's own name stays, and the furnidata's own placeholders are not used.
    #[test]
    fn class_names_give_way_to_the_furnidata_name() {
        let json = r#"{"roomitemtypes":{"furnitype":[
            {"id":1,"classname":"wf_trg_cine_skip_camera","name":"WIRED Trigger: User Skips Camera Control","description":"wf_trg_cine_skip_camera desc"},
            {"id":2,"classname":"throne","name":"Throne"},
            {"id":3,"classname":"hygge_c27_lamp","name":"hygge_c27_lamp name"}]},
            "wallitemtypes":{"furnitype":[{"id":4,"classname":"poster*5","name":"Poster"}]}}"#;
        let names = furnidata_names(json);
        assert_eq!(names.len(), 3, "the placeholder name is left out: {names:?}");
        let furni = |item: &str, public: &str| Furni { id: 1, item_name: item.into(), public_name: public.into(), kind: "s".into(), sprite_id: 1 };
        assert_eq!(named(furni("wf_trg_cine_skip_camera", "wf_trg_cine_skip_camera"), &names).public_name, "WIRED Trigger: User Skips Camera Control");
        assert_eq!(named(furni("WF_TRG_CINE_SKIP_CAMERA", ""), &names).public_name, "WIRED Trigger: User Skips Camera Control");
        assert_eq!(named(furni("throne", "throne name"), &names).public_name, "Throne");
        assert_eq!(named(furni("Poster*5", "poster*5"), &names).public_name, "Poster");
        // The hotel's own name, and a furni the furnidata does not name, stay as they are.
        assert_eq!(named(furni("throne", "Golden Throne"), &names).public_name, "Golden Throne");
        assert_eq!(named(furni("hygge_c27_lamp", "hygge_c27_lamp"), &names).public_name, "hygge_c27_lamp");
        assert!(furnidata_names("not furnidata").is_empty());
    }

    #[test]
    fn the_page_index_finds_what_a_search_finds() {
        // 500 pages: roots, children in any order, a parent that is gone, a page that is its own parent.
        let pages: Vec<Page> = (1..=500)
            .map(|id: i64| Page {
                id,
                parent_id: match id % 7 { 0 => -1, 1 => 9999, 2 => id, _ => (id * 13) % 97 + 1 },
                caption: format!("p{id}"),
                order_num: (id * 31) % 11,
                ..Page::default()
            })
            .collect();
        let mut s = State::default();
        s.set_pages(pages.clone());
        let old_children = |id: i64| {
            let mut c: Vec<i64> = pages.iter().filter(|p| p.parent_id == id && p.id != id).map(|p| (p.order_num, p.id)).collect::<Vec<_>>().into_iter().map(|(_, id)| id).collect();
            let key = |x: &i64| pages.iter().find(|p| p.id == *x).map(|p| (p.order_num, p.id)).unwrap();
            c.sort_by_key(key);
            c
        };
        let ids: HashSet<i64> = pages.iter().map(|p| p.id).collect();
        let mut old_roots: Vec<&Page> = pages.iter().filter(|p| p.parent_id <= 0 || !ids.contains(&p.parent_id)).collect();
        old_roots.sort_by_key(|p| (p.order_num, p.id));
        assert_eq!(s.roots().iter().map(|p| p.id).collect::<Vec<_>>(), old_roots.iter().map(|p| p.id).collect::<Vec<_>>());
        for id in -1..=510 {
            assert_eq!(s.children(id).iter().map(|p| p.id).collect::<Vec<_>>(), old_children(id), "children of {id}");
            assert_eq!(s.page(id).map(|p| p.id), pages.iter().find(|p| p.id == id).map(|p| p.id));
        }
    }

    /// A frame with the pointer at `pos`, pressed or released, and a drop target over the whole screen that asks for
    /// offers first and then for a page, as a tree row does.
    fn frame(ctx: &egui::Context, pos: egui::Pos2, pressed: Option<bool>, start: Option<DragPage>) -> (Option<i64>, bool) {
        let mut input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 300.0))), ..Default::default() };
        input.events.push(egui::Event::PointerMoved(pos));
        if let Some(pressed) = pressed {
            input.events.push(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        }
        let mut got = (None, false);
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let response = ui.allocate_rect(ui.max_rect(), Sense::click_and_drag());
                if let Some(page) = start.clone() {
                    egui::DragAndDrop::set_payload(ctx, page);
                }
                let offers = released::<DragOffers>(&response).is_some();
                let page = released::<DragPage>(&response).map(|p| p.0);
                got = (page, offers);
            });
        });
        got
    }

    #[test]
    fn the_preview_shows_the_text_with_its_breaks() {
        let job = html_preview("<p>A <b>bold</b> &amp; <a href=\"#x\">link</a></p>B<br>C<img src=\"https://h/a.png\">");
        assert_eq!(job.text, "A bold & link\nB\nC[image]");
        assert!(job.sections.iter().any(|s| s.format.underline.width > 0.0), "the link is underlined");
    }

    #[test]
    fn the_builders_club_explorer_edits_the_bc_tables() {
        assert_eq!(real_table(Catalogue::Normal, "catalog_pages"), "catalog_pages");
        assert_eq!(real_table(Catalogue::Builders, "catalog_pages"), "catalog_pages_bc");
        assert_eq!(real_table(Catalogue::Builders, "catalog_items"), "catalog_items_bc");
        assert_eq!(real_table(Catalogue::Builders, "items_base"), "items_base");
        let page = |layout: &str| Page { layout: layout.into(), ..Page::default() };
        assert!(is_front_page(&page("builders_club_frontpage")) && is_front_page(&page("frontpage4")));
        assert!(!is_front_page(&page("builders_club_addons")));
    }

    #[test]
    fn picked_images_become_the_values_the_client_reads() {
        assert_eq!(icon_number("icon_12.png"), Some(12));
        assert_eq!(icon_number("icon_x.png"), None);
        assert_eq!(picked_value("icon_12.png", true), "12");
        assert_eq!(picked_value("catalog_rares_headline1.gif", false), "catalog_rares_headline1");
        assert_eq!(picked_value("teaser.png", false), "teaser.png", "the client adds .gif: a png keeps its ending");
        assert_eq!(value_files("12", true), ["icon_12.png"]);
        assert_eq!(value_files("catalog_rares_headline1", false), ["catalog_rares_headline1.gif", "catalog_rares_headline1.png"]);
        assert_eq!(value_files("teaser.png", false), ["teaser.png"]);
        assert!(value_files(" ", false).is_empty());
        assert_eq!(image_column("icon_image"), Some(true));
        assert_eq!(image_column("page_headline"), Some(false));
        assert_eq!(image_column("caption"), None);
    }

    #[test]
    fn a_dropped_page_is_not_thrown_away_by_an_offer_target() {
        let ctx = egui::Context::default();
        let at = egui::pos2(100.0, 100.0);
        frame(&ctx, at, None, None);
        frame(&ctx, at, Some(true), Some(DragPage(42)));
        let (page, offers) = frame(&ctx, at + egui::vec2(20.0, 20.0), Some(false), None);
        assert!(!offers, "the payload is a page, not offers");
        assert_eq!(page, Some(42), "the page arrives although the offers were asked for first");
    }
}
