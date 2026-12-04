//! Sync clothing: catalog_clothing brought in line with the hotel's clothing furni and FigureData.json.
//!
//! A clothing furni (items_base interaction_type `clothing`, named `clothing_<name>`) gives its owner figure sets when
//! it is redeemed: Polaris looks its item_name up in catalog_clothing and adds the set ids of `setid` (a comma list)
//! to the player's wardrobe. Which sets a furni gives is in FurnitureData.json, as Habbo has it: the `customparams` of
//! the furni's entry ("3331,3334,3335").
//!
//! Only sets with `sellable` true in FigureData.json need it: a set that is not sellable can be worn by everyone
//! anyway. So the sync:
//! - adds a row for every clothing furni whose FurnitureData.json entry names its sets and that has none;
//! - corrects a row whose set ids differ from FurnitureData.json's (the same ids in another order or with spaces is
//!   the same);
//! - removes the extra rows of a furni that has more than one (the lowest id stays);
//!
//! and only reports (it changes nothing else): sellable sets no row gives (nobody can get them), set ids FigureData.json
//! does not have, set ids that are not sellable (everyone has them already), clothing furni whose sets are known
//! nowhere, rows of a furni the hotel does not have, `clothing_*` furni with another interaction (they cannot be
//! redeemed), and set lists longer than the column (75 characters).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde_json::Value;

use crate::script::{self, fill, sql_literal};
use crate::server::{Result, Server, ServerError};
use crate::server_tools;

/// catalog_clothing.setid is a varchar(75).
pub const SETID_LENGTH: usize = 75;

/// A furni of items_base that is (or is named as) clothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClothingFurni {
    pub id: i64,
    pub name: String,
    pub interaction: String,
}

/// A row of catalog_clothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClothingRow {
    pub id: i64,
    pub name: String,
    pub setid: String,
}

/// A set of FigureData.json.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FigureSet {
    pub id: i64,
    /// Its set type ("hr", "ch", "ha" ...).
    pub kind: String,
    pub gender: String,
    pub sellable: bool,
}

/// What the sync changes and what it reports.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClothingPlan {
    /// (furni name, setid) to add.
    pub inserts: Vec<(String, String)>,
    /// (row id, furni name, setid now, new setid).
    pub updates: Vec<(i64, String, String, String)>,
    /// (row id, furni name, setid) of extra rows of a furni.
    pub deletes: Vec<(i64, String, String)>,

    /// Sellable sets that no row (after the sync) gives: nobody can get them.
    pub unobtainable: Vec<FigureSet>,
    /// (furni name, set id) where FigureData.json has no such set.
    pub missing_sets: Vec<(String, i64)>,
    /// (furni name, set id) of sets that are not sellable: everyone can wear them already.
    pub free_sets: Vec<(String, i64)>,
    /// Clothing furni without set ids in FurnitureData.json and without a row.
    pub unknown: Vec<String>,
    /// Rows whose name is no clothing furni of items_base: (row id, name, setid).
    pub orphans: Vec<(i64, String, String)>,
    /// `clothing_*` furni of items_base with another interaction_type: (name, interaction_type).
    pub not_clothing: Vec<(String, String)>,
    /// Rows Polaris cannot read and FurnitureData.json does not say how to fix: (row id, name, setid).
    pub unreadable: Vec<(i64, String, String)>,
    /// (furni name, setid) too long for the column: left out.
    pub too_long: Vec<(String, String)>,

    /// What was read: clothing furni, rows, sets, sellable sets.
    pub furni: usize,
    pub rows: usize,
    pub sets: usize,
    pub sellable: usize,
}

impl ClothingPlan {
    /// Whether the sync changes anything.
    pub fn changes(&self) -> usize {
        self.inserts.len() + self.updates.len() + self.deletes.len()
    }
}

/// The set ids of a list ("3331,3334, 3335" or "3331;3334"): the numbers, each once, in order. Anything else in it
/// is left out.
pub fn set_ids(text: &str) -> Vec<i64> {
    let mut seen = BTreeSet::new();
    text.split(|c: char| c == ',' || c == ';' || c.is_whitespace())
        .filter_map(|part| part.trim().parse::<i64>().ok())
        .filter(|id| *id > 0 && seen.insert(*id))
        .collect()
}

/// Whether Polaris can read a setid: it splits it on "," and reads every part with Integer.parseInt, so a space, an
/// empty part or anything but digits stops the catalogue from loading that row.
pub fn readable(setid: &str) -> bool {
    !setid.is_empty() && setid.split(',').all(|part| !part.is_empty() && part.len() <= 10 && part.bytes().all(|b| b.is_ascii_digit()) && part.parse::<i32>().is_ok())
}

fn join(ids: &[i64]) -> String {
    ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",")
}

fn as_bool(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0) != 0,
        Some(Value::String(s)) => matches!(s.trim(), "1" | "true" | "True"),
        _ => false,
    }
}

/// The sets of FigureData.json, by id.
pub fn figure_sets(figuredata: &Value) -> BTreeMap<i64, FigureSet> {
    let mut sets = BTreeMap::new();
    for set_type in figuredata["setTypes"].as_array().map(Vec::as_slice).unwrap_or_default() {
        let kind = set_type["type"].as_str().unwrap_or_default().to_string();
        for set in set_type["sets"].as_array().map(Vec::as_slice).unwrap_or_default() {
            let id = match &set["id"] {
                Value::Number(n) => n.as_i64(),
                Value::String(s) => s.trim().parse().ok(),
                _ => None,
            };
            let Some(id) = id else { continue };
            sets.insert(id, FigureSet { id, kind: kind.clone(), gender: set["gender"].as_str().unwrap_or_default().to_string(), sellable: as_bool(set.get("sellable")) });
        }
    }
    sets
}

/// The set ids FurnitureData.json gives each classname (its first entry with a customparams that has any).
pub fn furnidata_sets(furnidata: &Value) -> HashMap<String, Vec<i64>> {
    let mut map: HashMap<String, Vec<i64>> = HashMap::new();
    for section in ["roomitemtypes", "wallitemtypes"] {
        for entry in furnidata[section]["furnitype"].as_array().map(Vec::as_slice).unwrap_or_default() {
            let Some(name) = entry["classname"].as_str() else { continue };
            if map.contains_key(name) {
                continue;
            }
            let ids = match &entry["customparams"] {
                Value::String(s) => set_ids(s),
                Value::Number(n) => n.as_i64().into_iter().filter(|id| *id > 0).collect(),
                _ => Vec::new(),
            };
            if !ids.is_empty() {
                map.insert(name.to_string(), ids);
            }
        }
    }
    map
}

/// Works the sync out.
pub fn plan(figuredata: &Value, furnidata: &Value, furni: &[ClothingFurni], rows: &[ClothingRow]) -> ClothingPlan {
    let sets = figure_sets(figuredata);
    let given = furnidata_sets(furnidata);
    let mut plan = ClothingPlan { furni: 0, rows: rows.len(), sets: sets.len(), sellable: sets.values().filter(|s| s.sellable).count(), ..ClothingPlan::default() };

    // The clothing furni by name (the redeem looks a furni up by its item_name), each name once.
    let mut clothing: BTreeSet<&str> = BTreeSet::new();
    for f in furni {
        if f.interaction.eq_ignore_ascii_case("clothing") {
            clothing.insert(&f.name);
        } else if !plan.not_clothing.iter().any(|(n, _)| n == &f.name) {
            plan.not_clothing.push((f.name.clone(), f.interaction.clone()));
        }
    }
    plan.furni = clothing.len();

    // The rows of each name, lowest id first.
    let mut by_name: BTreeMap<&str, Vec<&ClothingRow>> = BTreeMap::new();
    for row in rows {
        by_name.entry(&row.name).or_default().push(row);
    }
    for list in by_name.values_mut() {
        list.sort_by_key(|r| r.id);
    }

    // What each name gives after the sync (for the reports below).
    let mut gives: BTreeMap<String, Vec<i64>> = BTreeMap::new();
    for name in &clothing {
        let existing = by_name.get(name);
        let wanted = given.get(*name);
        if let Some(list) = existing {
            for extra in &list[1..] {
                plan.deletes.push((extra.id, extra.name.clone(), extra.setid.clone()));
            }
        }
        match (existing.and_then(|l| l.first()), wanted) {
            (Some(row), Some(ids)) => {
                let new = join(ids);
                let same = set_ids(&row.setid).into_iter().collect::<BTreeSet<_>>() == ids.iter().copied().collect::<BTreeSet<_>>();
                if !same || !readable(&row.setid) {
                    if new.len() > SETID_LENGTH {
                        plan.too_long.push((name.to_string(), new));
                        gives.insert(name.to_string(), set_ids(&row.setid));
                        continue;
                    }
                    plan.updates.push((row.id, row.name.clone(), row.setid.clone(), new));
                }
                gives.insert(name.to_string(), ids.clone());
            }
            (None, Some(ids)) => {
                let new = join(ids);
                if new.len() > SETID_LENGTH {
                    plan.too_long.push((name.to_string(), new));
                    continue;
                }
                plan.inserts.push((name.to_string(), new));
                gives.insert(name.to_string(), ids.clone());
            }
            // No set ids in FurnitureData.json: the row there is kept as it is.
            (Some(row), None) => {
                if !readable(&row.setid) {
                    plan.unreadable.push((row.id, row.name.clone(), row.setid.clone()));
                }
                gives.insert(name.to_string(), set_ids(&row.setid));
            }
            (None, None) => plan.unknown.push(name.to_string()),
        }
    }
    for (name, list) in &by_name {
        if !clothing.contains(name) {
            for row in list {
                plan.orphans.push((row.id, row.name.clone(), row.setid.clone()));
            }
        }
    }

    let mut covered: BTreeSet<i64> = BTreeSet::new();
    for (name, ids) in &gives {
        for id in ids {
            covered.insert(*id);
            match sets.get(id) {
                None => plan.missing_sets.push((name.clone(), *id)),
                Some(set) if !set.sellable => plan.free_sets.push((name.clone(), *id)),
                Some(_) => {}
            }
        }
    }
    plan.unobtainable = sets.values().filter(|s| s.sellable && !covered.contains(&s.id)).cloned().collect();
    plan
}

/// The changes as one SQL file. An update and a delete name the setid the row had, so a row changed meanwhile is left.
pub fn sql(plan: &ClothingPlan) -> String {
    let mut out = String::from("-- Sync clothing (All-in-1 Manager): catalog_clothing as FurnitureData.json's customparams.\nSET NAMES utf8mb4;\nSTART TRANSACTION;\n");
    for (id, name, setid) in &plan.deletes {
        out.push_str(&format!("DELETE FROM `catalog_clothing` WHERE `id` = {id} AND `name` = {} AND `setid` = {};\n", sql_literal(name), sql_literal(setid)));
    }
    for (id, name, from, to) in &plan.updates {
        out.push_str(&format!("UPDATE `catalog_clothing` SET `setid` = {} WHERE `id` = {id} AND `name` = {} AND `setid` = {};\n", sql_literal(to), sql_literal(name), sql_literal(from)));
    }
    for (name, setid) in &plan.inserts {
        out.push_str(&format!("INSERT INTO `catalog_clothing` (`name`, `setid`) VALUES ({}, {});\n", sql_literal(name), sql_literal(setid)));
    }
    out.push_str("COMMIT;\n");
    out
}

const READ: &str = r#"{{DatabaseName}}
set -o pipefail
mariadb -N "$db" -e 'SELECT 1' >/dev/null 2>&1 || fail "The hotel database $db does not exist or MariaDB does not run: run Install New Server first."
for t in items_base catalog_clothing; do
  [ "$(mariadb -N -e "SELECT COUNT(*) FROM information_schema.tables WHERE table_schema = '$db' AND table_name = '$t'")" = 1 ] ||
    fail "$db has no $t table: run the Emulator step first."
done
echo "DB=$db"
mariadb -N -B -r "$db" -e "SELECT 'I', id, interaction_type, item_name FROM items_base WHERE interaction_type = 'clothing' OR item_name LIKE 'clothing\_%'"
mariadb -N -B -r "$db" -e "SELECT 'C', id, setid, name FROM catalog_clothing""#;

/// Parses READ's output: (database, clothing furni, rows).
pub fn parse(output: &str) -> (String, Vec<ClothingFurni>, Vec<ClothingRow>) {
    let mut database = String::new();
    let (mut furni, mut rows) = (Vec::new(), Vec::new());
    for line in output.lines() {
        let line = line.trim_end_matches('\r');
        if let Some(db) = line.strip_prefix("DB=") {
            database = db.trim().to_string();
            continue;
        }
        match line.splitn(4, '\t').collect::<Vec<_>>().as_slice() {
            ["I", id, interaction, name] => {
                if let Ok(id) = id.parse() {
                    furni.push(ClothingFurni { id, name: name.to_string(), interaction: interaction.to_string() });
                }
            }
            ["C", id, setid, name] => {
                if let Ok(id) = id.parse() {
                    rows.push(ClothingRow { id, name: name.to_string(), setid: setid.to_string() });
                }
            }
            _ => {}
        }
    }
    (database, furni, rows)
}

/// Reads the clothing furni of items_base and catalog_clothing (only reads).
pub async fn read(server: &dyn Server) -> Result<(String, Vec<ClothingFurni>, Vec<ClothingRow>)> {
    let body = fill(READ, &[("DatabaseName", &server_tools::database_name())]);
    let result = server.run_as_root(&script::with_prelude(&body)).await?;
    if !result.succeeded() {
        let reason = result.output.lines().find_map(|l| l.strip_prefix("ERROR: ")).map(str::to_string).unwrap_or_else(|| result.error.trim().to_string());
        return Err(ServerError(format!("Reading catalog_clothing failed: {reason}")).into());
    }
    Ok(parse(&result.output))
}

/// FigureData.json on the server.
pub fn figuredata_path() -> String {
    crate::octane::gamedata_path("figuredata")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn furni(name: &str) -> ClothingFurni {
        ClothingFurni { id: 1, name: name.into(), interaction: "clothing".into() }
    }

    fn row(id: i64, name: &str, setid: &str) -> ClothingRow {
        ClothingRow { id, name: name.into(), setid: setid.into() }
    }

    fn figuredata() -> Value {
        json!({"setTypes": [
            {"type": "ha", "sets": [
                {"id": 3356, "gender": "U", "sellable": true},
                {"id": 3331, "gender": "U", "sellable": true},
                {"id": 3334, "gender": "U", "sellable": "1"},
                {"id": 3335, "gender": "U", "sellable": false},
                {"id": 4000, "gender": "F", "sellable": true}
            ]},
            {"type": "hr", "sets": [{"id": 3322, "gender": "U", "sellable": 1}, {"id": 10, "gender": "M", "sellable": false}]}
        ]})
    }

    fn furnidata() -> Value {
        json!({
            "roomitemtypes": {"furnitype": [
                {"classname": "clothing_squid", "customparams": "3356"},
                {"classname": "clothing_meowtfit", "customparams": "3331, 3334,3335"},
                {"classname": "clothing_gatsby", "customparams": "3322"},
                {"classname": "clothing_new", "customparams": "3322;9999"},
                {"classname": "clothing_nothing", "customparams": ""},
                {"classname": "chair", "customparams": ""}
            ]},
            "wallitemtypes": {"furnitype": [{"classname": "clothing_squid", "customparams": "1"}]}
        })
    }

    #[test]
    fn set_id_lists() {
        assert_eq!(set_ids("3331,3334, 3335"), [3331, 3334, 3335]);
        assert_eq!(set_ids(" 3331;3334 3334 x 0 -2"), [3331, 3334]);
        assert!(set_ids("").is_empty());
        assert!(readable("3331,3334") && readable("3356"));
        assert!(!readable("3331, 3334") && !readable("") && !readable("3331,") && !readable("x") && !readable("99999999999"));
        let sets = figure_sets(&figuredata());
        assert_eq!(sets.len(), 7);
        assert!(sets[&3334].sellable && sets[&3322].sellable && !sets[&3335].sellable);
        assert_eq!(sets[&3322].kind, "hr");
        let given = furnidata_sets(&furnidata());
        assert_eq!(given["clothing_squid"], [3356], "the first entry with set ids");
        assert!(!given.contains_key("clothing_nothing") && !given.contains_key("chair"));
    }

    #[test]
    fn plans_the_sync() {
        let furni = [
            furni("clothing_squid"),
            furni("clothing_meowtfit"),
            furni("clothing_gatsby"),
            furni("clothing_new"),
            furni("clothing_nothing"),
            furni("clothing_kept"),
            ClothingFurni { id: 9, name: "clothing_lamp".into(), interaction: "default".into() },
        ];
        let rows = [
            row(1, "clothing_squid", "3356"),            // right
            row(2, "clothing_meowtfit", "3335,3334,3331"), // the same ids: right
            row(3, "clothing_gatsby", "3346"),           // wrong
            row(4, "clothing_gatsby", "3322"),           // an extra row of gatsby
            row(5, "clothing_kept", "4000"),             // no customparams: kept
            row(6, "clothing_gone", "10"),               // no such furni
        ];
        let plan = plan(&figuredata(), &furnidata(), &furni, &rows);
        assert_eq!(plan.inserts, [("clothing_new".to_string(), "3322,9999".to_string())]);
        assert_eq!(plan.updates, [(3, "clothing_gatsby".to_string(), "3346".to_string(), "3322".to_string())]);
        assert_eq!(plan.deletes, [(4, "clothing_gatsby".to_string(), "3322".to_string())]);
        assert_eq!(plan.changes(), 3);
        assert_eq!(plan.unknown, ["clothing_nothing"]);
        assert_eq!(plan.orphans, [(6, "clothing_gone".to_string(), "10".to_string())]);
        assert_eq!(plan.not_clothing, [("clothing_lamp".to_string(), "default".to_string())]);
        assert_eq!(plan.missing_sets, [("clothing_new".to_string(), 9999)]);
        assert_eq!(plan.free_sets, [("clothing_meowtfit".to_string(), 3335)]);
        // Every sellable set is given by a furni after the sync (4000 by the kept row).
        assert!(plan.unobtainable.is_empty(), "{:?}", plan.unobtainable);
        assert_eq!((plan.furni, plan.rows, plan.sets, plan.sellable), (6, 6, 7, 5));

        let text = sql(&plan);
        assert!(text.contains("DELETE FROM `catalog_clothing` WHERE `id` = 4 AND `name` = 'clothing_gatsby' AND `setid` = '3322';"));
        assert!(text.contains("UPDATE `catalog_clothing` SET `setid` = '3322' WHERE `id` = 3 AND `name` = 'clothing_gatsby' AND `setid` = '3346';"));
        assert!(text.contains("INSERT INTO `catalog_clothing` (`name`, `setid`) VALUES ('clothing_new', '3322,9999');"));
        assert!(text.trim_end().ends_with("COMMIT;"));

        // After the sync: nothing more to change.
        let after = [row(1, "clothing_squid", "3356"), row(2, "clothing_meowtfit", "3335,3334,3331"), row(3, "clothing_gatsby", "3322"), row(5, "clothing_kept", "4000"), row(6, "clothing_gone", "10"), row(7, "clothing_new", "3322,9999")];
        assert_eq!(super::plan(&figuredata(), &furnidata(), &furni, &after).changes(), 0);
    }

    #[test]
    fn rows_polaris_cannot_read() {
        // The same ids with a space: rewritten (Polaris' parseInt stops at " 3334"). Without customparams: reported.
        let rows = [row(1, "clothing_meowtfit", "3331, 3334,3335"), row(2, "clothing_kept", "4000 ")];
        let plan = plan(&figuredata(), &furnidata(), &[furni("clothing_meowtfit"), furni("clothing_kept")], &rows);
        assert_eq!(plan.updates, [(1, "clothing_meowtfit".to_string(), "3331, 3334,3335".to_string(), "3331,3334,3335".to_string())]);
        assert_eq!(plan.unreadable, [(2, "clothing_kept".to_string(), "4000 ".to_string())]);
    }

    #[test]
    fn unobtainable_and_too_long() {
        let long = (1..=20).map(|i| (5000 + i).to_string()).collect::<Vec<_>>().join(",");
        let furnidata = json!({"roomitemtypes": {"furnitype": [{"classname": "clothing_big", "customparams": long}]}});
        let plan = plan(&figuredata(), &furnidata, &[furni("clothing_big")], &[]);
        assert!(plan.inserts.is_empty());
        assert_eq!(plan.too_long.len(), 1);
        let ids: Vec<i64> = plan.unobtainable.iter().map(|s| s.id).collect();
        assert_eq!(ids, [3322, 3331, 3334, 3356, 4000]);
    }

    #[test]
    fn reads_the_database() {
        let (db, furni, rows) = parse("DB=habbo\nI\t6284\tclothing\tclothing_squid\nC\t1\t3331,3334\tclothing_meowtfit\njunk\n");
        assert_eq!(db, "habbo");
        assert_eq!(furni, [ClothingFurni { id: 6284, name: "clothing_squid".into(), interaction: "clothing".into() }]);
        assert_eq!(rows, [row(1, "clothing_meowtfit", "3331,3334")]);
    }
}
