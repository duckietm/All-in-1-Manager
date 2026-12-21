# Catalogue asset check Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** The catalogue health check tells you, for every furni an offer sells, whether the server has its bundle and its icon.

**Architecture:** The naming rules move into one place in `furni_import` and every copy calls them. `catalog_health` gains
two codes of the Manager's own and a pure function that matches offers against a listing of the two folders; the listing
is read by a function of its own, so `check` keeps its SQL-only promise and a server that cannot be read becomes "not
checked" instead of "everything missing". The Catalog Manager shows the new problems in the list it already has.

**Tech Stack:** Rust, egui, tokio; the golden-file harness in `source/crates/remote/tests`.

**Spec:** `docs/superpowers/specs/2026-12-16-catalog-asset-check-design.md`

## Global Constraints

- The bundle rule is `furni_import`'s and must not be restated: `<name>.hab`, the name in lower case, `<name>.nitro`,
  the lower case of that, where `name` is `bundle_name(item_name)`, the part before `*`.
- The icon rule is `<item_name with '*' replaced by '_'>_icon.png`, one per colour variant.
- Folders come from the gamedata layout per server: `octane::gamedata_path("furniture")` and `..._path("icons")`.
  Never a hardcoded path: a layout may point either at an absolute path elsewhere.
- `catalog_health::check(session, database)` keeps its signature and asks the server for nothing.
- New `Kind` values are the Manager's, not Polaris': they go in a declared group with `Kind::is_manager()` beside
  `is_page()`, and their `code()` strings start with `MANAGER_`.
- Every new `t()` / `tf()` text needs its key in `keys.json` and a translation in all eight language files;
  `python source/tools/i18n_keys.py --check` is what CI runs.
- A new golden file is written with `AIO_UPDATE_GOLDEN=1 cargo test --workspace` and read before committing.

## Review Focus

1. The furniture folder is absent, or `find` lists nothing: the check must say "not checked", never report every furni
   as missing. Pinned in Task 3, step 5 (`parse_listing`) and Task 4, step 4.
2. An offer selling several furni (`item_ids` "1;2;3") where one lacks its bundle: one problem for that furni, naming
   it, not one for the offer. Pinned in Task 2.
3. A furni id no `items_base` row has: `OfferItemMissing` already covers it; the asset check must stay silent rather
   than report a bundle missing for a furni that does not exist. Pinned in Task 2.
4. An `item_name` with surrounding spaces or upper case: both rules trim, and the bundle rule tries the lower case.
   Pinned in Task 1.
5. A gamedata layout whose furniture folder is an absolute path (`/srv/furniture`): the script must list that path.
   Pinned in Task 3, step 1 (the `list_assets_in` scenario) and step 4.

---

## File Structure

- `source/crates/remote/src/furni_import.rs` — gains the two naming functions; its own bundle reading and icon lookup
  call them. The one place the rules live.
- `source/crates/remote/src/catalog_health.rs` — gains the two codes, the group test, the pure matching function, the
  `items_base` name loader and the listing function.
- `source/crates/remote/tests/golden_b.rs` — the golden scenario for the listing (group B is the gamedata and asset
  group). `catalog_health` has no golden file today; this is its first.
- `source/crates/app/src/views/catalog_manager.rs` — runs the listing after the check, renders the group, says when it
  could not be checked.
- `source/crates/app/src/views/catalog_explorer.rs`, `source/crates/app/src/views/catalog_manager/front_page.rs` — the
  two copies of the icon rule call the shared function instead.
- `source/crates/app/assets/i18n/*.json` — the new texts.

---

### Task 1: One place for the two naming rules

**Files:**
- Modify: `source/crates/remote/src/furni_import.rs` (beside `bundle_name` at 218; `read_bundle_in` at 196; the icon
  lookup at 873)
- Modify: `source/crates/app/src/views/catalog_explorer.rs:479`, `source/crates/app/src/views/catalog_manager/front_page.rs:166`
- Test: `source/crates/remote/src/furni_import.rs` (its own `mod tests`)

**Interfaces:**
- Produces: `pub fn bundle_file_names(item_name: &str) -> Vec<String>` — the file names that would be this furni's
  bundle, in the order `read_bundle_in` tries them. `pub fn icon_file_name(item_name: &str) -> String` — the icon file
  of this exact variant.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn bundle_file_names_are_the_order_read_bundle_in_tries() {
    assert_eq!(bundle_file_names("rare_dragonlamp*4"), ["rare_dragonlamp.hab", "rare_dragonlamp.nitro"]);
    assert_eq!(bundle_file_names(" Chair "), ["Chair.hab", "chair.hab", "Chair.nitro", "chair.nitro"]);
}

#[test]
fn icon_file_names_are_one_per_colour() {
    assert_eq!(icon_file_name("rare_dragonlamp*4"), "rare_dragonlamp_4_icon.png");
    assert_eq!(icon_file_name(" chair "), "chair_icon.png");
}
```

Note for the implementer: a name already in lower case yields two entries, not four; the duplicate is dropped.

- [ ] **Step 2: Run them to verify they fail**

Run: `cargo test -p aio-remote --lib furni_import::tests::bundle_file_names -- --exact` and the icon one.
Expected: FAIL, the functions do not exist.

- [ ] **Step 3: Implement both functions in `furni_import.rs`, beside `bundle_name`**

`bundle_file_names` trims, takes `bundle_name`, and builds `.hab` then `.nitro`, each with the name and its lower case,
without repeating a name. `icon_file_name` trims and replaces `*` with `_`.

- [ ] **Step 4: Make the existing copies call them**

`read_bundle_in` maps `bundle_file_names` over `dir.join(...)`; the icon lookup at 873 and the two view copies call
`icon_file_name`. No behaviour changes: the existing tests of `furni_import` prove it.

- [ ] **Step 5: Run the crate's tests**

Run: `cargo test -p aio-remote --lib furni_import` then `cargo test -p aio-app --lib`
Expected: PASS, nothing new fails.

- [ ] **Step 6: Commit**

```bash
git add source/crates/remote/src/furni_import.rs source/crates/app/src/views/catalog_explorer.rs source/crates/app/src/views/catalog_manager/front_page.rs
git commit -m "Furni naming: the bundle and icon file names in one place"
```

---

### Task 2: The matching, as a pure function

**Files:**
- Modify: `source/crates/remote/src/catalog_health.rs` (the `Kind` enum at 65, `code()` at 84, `is_page()` at 103)
- Test: `source/crates/remote/src/catalog_health.rs` (its own `mod tests`)

**Interfaces:**
- Consumes: `furni_import::bundle_file_names`, `furni_import::icon_file_name` (Task 1).
- Produces: `Kind::OfferBundleMissing`, `Kind::OfferIconMissing`, `pub fn is_manager(self) -> bool`, and
  `pub fn asset_problems(cat: Catalogue, catalog: &Catalog, names: &HashMap<i64, String>, files: &AssetFiles) -> Vec<Problem>`
  where `pub struct AssetFiles { pub furniture: HashSet<String>, pub icons: HashSet<String>, pub furniture_found: bool, pub icons_found: bool }`,
  deriving `Default`. The two flags tell "the folder holds no such file" from "the folder was not there", which Task 4
  needs: without them a server the check cannot read looks like a hotel whose every furni is missing.
  `Problem::value` carries the file that was looked for; `Problem::id` is the offer's id, `name` its `catalog_name`.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn a_furni_without_its_bundle_is_a_problem_of_its_own() {
    let catalog = Catalog { offers: vec![offer(1, 10, "1;2")], ..Catalog::default() };
    let names = HashMap::from([(1, "chair".to_string()), (2, "table".to_string())]);
    let files = found(&["chair.hab"], &[]);
    let found = asset_problems(Catalogue::Normal, &catalog, &names, &files);
    assert!(found.iter().any(|p| p.kind == Kind::OfferBundleMissing && p.value == "table.hab"));
    assert!(!found.iter().any(|p| p.kind == Kind::OfferBundleMissing && p.value.starts_with("chair")));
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
    let files = found(&["rare_dragonlamp.nitro"], &[]);
    let found = asset_problems(Catalogue::Normal, &catalog, &names, &files);
    assert_eq!(found.iter().filter(|p| p.kind == Kind::OfferBundleMissing).count(), 0);
    assert!(found.iter().any(|p| p.kind == Kind::OfferIconMissing && p.value == "rare_dragonlamp_4_icon.png"));
}

#[test]
fn the_manager_codes_are_its_own() {
    assert!(Kind::OfferBundleMissing.is_manager() && !Kind::OfferPageMissing.is_manager());
    assert!(Kind::OfferBundleMissing.code().starts_with("MANAGER_"));
}
```

Add to that `mod tests` the helper the three use:
`fn found(furniture: &[&str], icons: &[&str]) -> AssetFiles` — both folders found, holding those names.

- [ ] **Step 2: Run them to verify they fail**

Run: `cargo test -p aio-remote --lib catalog_health`
Expected: FAIL, `AssetFiles` and `asset_problems` do not exist.

- [ ] **Step 3: Implement the codes, `is_manager`, `AssetFiles` and `asset_problems`**

`asset_problems` walks the offers of `cat`, splits `item_ids` the way `problems` already does, looks each id up in
`names`, skips an id `names` does not have, and reports a problem per furni: the bundle when none of
`bundle_file_names` is in `files.furniture`, the icon when `icon_file_name` is not in `files.icons`. Comparison is by
lower case, as a server's file system may differ from the name's case. `value` holds the first candidate name, the one
to create.

- [ ] **Step 4: Run the tests**

Run: `cargo test -p aio-remote --lib catalog_health`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add source/crates/remote/src/catalog_health.rs
git commit -m "Catalogue check: which furni of an offer has no bundle or icon"
```

---

### Task 3: Reading the names and the files from the server

**Files:**
- Modify: `source/crates/remote/src/catalog_health.rs`
- Modify: `source/crates/remote/tests/golden_b.rs`
- Create: `source/crates/remote/tests/golden/catalog_health_list_assets.txt`, `..._list_assets_elsewhere.txt`

**Interfaces:**
- Consumes: `AssetFiles` (Task 2).
- Produces: `pub async fn load_item_names(session: &SqlSession, database: &str) -> Result<HashMap<i64, String>>`,
  `pub async fn list_assets(server: &dyn Server) -> Result<AssetFiles>` and
  `pub async fn list_assets_in(server: &dyn Server, furniture: &str, icons: &str) -> Result<AssetFiles>`.
  `list_assets` resolves the two folders from the layout and delegates, the way `emulator_assets::inspect` and
  `inspect_at` already pair in this crate.

- [ ] **Step 1: Write the failing golden scenarios in `golden_b.rs`**

```rust
#[tokio::test]
async fn catalog_health_scripts() {
    check("catalog_health_list_assets", None, |s| async move { catalog_health::list_assets(&*s).await }).await;
    // A layout may keep either folder somewhere else: the script must list that path, not a built-in one.
    check("catalog_health_list_assets_elsewhere", None, |s| async move {
        catalog_health::list_assets_in(&*s, "/srv/furniture", "/srv/icons").await
    })
    .await;
}
```

- [ ] **Step 2: Run them to verify they fail**

Run: `cargo test -p aio-remote --test golden_b catalog_health_scripts`
Expected: FAIL, `list_assets` does not exist.

- [ ] **Step 3: Implement `load_item_names`, `list_assets_in` and `list_assets`**

`load_item_names` selects `id, item_name` from `items_base`. `list_assets_in` sends one script in the house pattern,
`find <folder> -maxdepth 1 -type f -printf '%f\n'` per folder, each preceded by a marker line and guarded by
`[ -d <folder> ]` so that a folder which is not there prints its marker and no names: that is what sets
`furniture_found` / `icons_found` to false, and it is not an error. `list_assets` passes
`octane::gamedata_path("furniture")` and `octane::gamedata_path("icons")`.

- [ ] **Step 4: Write the golden files and read them**

Run: `AIO_UPDATE_GOLDEN=1 cargo test -p aio-remote --test golden_b catalog_health_scripts`
Then read both files. The second must name `/srv/furniture` and `/srv/icons` and no other path; neither may contain a
folder written into the code.

- [ ] **Step 5: Write the failing test for the folder that is not there**

```rust
#[test]
fn a_folder_that_was_not_found_is_not_a_folder_without_files() {
    let read = parse_listing("== furniture\nchair.hab\n== icons\n");
    assert!(read.furniture_found && read.icons_found && read.icons.is_empty());
    let read = parse_listing("== furniture\nchair.hab\n");
    assert!(read.furniture_found && !read.icons_found);
}
```

Reading the output is a pure function, `fn parse_listing(output: &str) -> AssetFiles`, which `list_assets_in` calls:
that is what makes this case testable without a server.

- [ ] **Step 6: Run the crate's tests**

Run: `cargo test -p aio-remote`
Expected: PASS.

- [ ] **Step 7: Commit**

```bash
git add source/crates/remote/src/catalog_health.rs source/crates/remote/tests/golden_b.rs source/crates/remote/tests/golden/
git commit -m "Catalogue check: list the furniture and icon folders of the server"
```

---

### Task 4: The Catalog Manager shows them

**Files:**
- Modify: `source/crates/app/src/views/catalog_manager.rs` (`load_checks` at 606, `problem_text` at 1806, `health` at 1831)
- Modify: `source/crates/app/assets/i18n/keys.json` and the eight language files
- Test: `source/crates/app/src/views/catalog_manager.rs` (its own `mod tests`)

**Interfaces:**
- Consumes: `catalog_health::{asset_problems, list_assets, load_item_names, AssetFiles, Kind}` (Tasks 2 and 3).

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn every_manager_problem_reads_as_words() {
    for kind in [Kind::OfferBundleMissing, Kind::OfferIconMissing] {
        let text = problem_text(&catalog_health::Problem { kind, cat: Catalogue::Normal, id: 1, name: "offer".into(), value: "chair.hab".into() });
        assert!(text.contains("chair.hab"), "{kind:?}: {text}");
    }
}
```

- [ ] **Step 2: Run it to verify it fails**

Run: `cargo test -p aio-app --lib catalog_manager`
Expected: FAIL, the `Kind` arms are missing (the match does not compile).

- [ ] **Step 3: Add the two arms to `problem_text` and the group to `health`**

The text names the file to put in the folder. Keep the strings to two, plus one for the state where the folders could
not be read, so that eight translations stay a small job.

- [ ] **Step 4: Run the listing after the check in `load_checks`**

`load_checks` holds `session` and `database`; the server comes the way `list_backups` gets it at 663. On `Err`, or when
`furniture_found` / `icons_found` is false, the group shows the "could not be checked" line for that folder and reports
no missing file from it; the database problems are shown as before, so a server that cannot be read never turns into a
catalogue full of problems.

- [ ] **Step 5: Collect and translate the texts**

Run: `python source/tools/i18n_keys.py` then translate the new keys in all eight files, then
`python source/tools/i18n_keys.py --check`
Expected: it reports nothing missing.

- [ ] **Step 6: Run the workspace**

Run: `cargo test --workspace` and `cargo clippy --workspace --all-targets -- -D warnings`
Expected: PASS, no warnings.

- [ ] **Step 7: Commit**

```bash
git add source/crates/app source/crates/remote
git commit -m "Catalog Manager: the furni an offer sells whose bundle or icon is not on the server"
```
