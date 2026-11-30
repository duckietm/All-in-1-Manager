//! Developer harness for the room import (not shipped):
//!   room_dry_run plan <dump> <capture.json>...                       what each import would make and leave out
//!   room_dry_run rebuild <out folder> <recording folder>...           rooms rebuilt from packet recordings
//!   room_dry_run sql <dump> <capture.json> <owner id> <owner name> <out.sql>
//!                                                                    the import's statements as one SQL script
//!   room_dry_run undo <database> <room id> <owner id> <owner name> <custom 0|1> <item ids file> <bot ids file> <out.sql>
//! <dump>: items_base.tsv, pages.tsv, offers.tsv, and for `sql` columns.tsv (table, column, length), categories.tsv,
//! models.tsv (name, hex heightmap, door x, y, dir).
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use aio_catalog_rip::room::{self, BaseItem, CatalogPage, Catalogue, Door, ImportChoice, ImportRecord, PlanValue, RoomCapture, RoomCategory, Target};

fn tsv(path: &Path) -> Vec<Vec<String>> {
    std::fs::read_to_string(path).unwrap_or_default().lines().filter(|l| !l.is_empty()).map(|l| l.split('\t').map(String::from).collect()).collect()
}

fn target(dump: &Path) -> Target {
    let items_base: Vec<BaseItem> = tsv(&dump.join("items_base.tsv"))
        .into_iter()
        .map(|r| BaseItem {
            id: r[0].parse().unwrap(),
            sprite_id: r[1].parse().unwrap(),
            item_name: r[2].clone(),
            item_type: r[3].clone(),
            interaction_type: r[4].clone(),
            tradeable: room::can_change_hands(Some(r[5] == "1"), Some(r[6] == "1"), Some(r[7] == "1")),
        })
        .collect();
    let pages: Vec<CatalogPage> = tsv(&dump.join("pages.tsv"))
        .into_iter()
        .map(|r| CatalogPage { id: r[0].parse().unwrap(), parent_id: r[1].parse().unwrap(), enabled: r[2] == "1", visible: r[3] == "1", min_rank: r[4].parse().unwrap(), builder: r[5] == "1" })
        .collect();
    let offers = tsv(&dump.join("offers.tsv"));
    let catalogue = Catalogue::new(&pages, offers.iter().map(|r| (r[0].parse().unwrap(), r[1].as_str(), r[2].parse().unwrap_or(0))));
    let mut target = Target { database: "habbo".into(), items_base, catalogue: Some(catalogue), ..Target::default() };
    for r in tsv(&dump.join("columns.tsv")) {
        if let Some(len) = r.get(2).and_then(|l| l.parse::<usize>().ok()) {
            target.lengths.insert(format!("{}.{}", r[0], r[1]), len);
        }
        if let Some(charset) = r.get(3).filter(|c| !c.is_empty() && *c != "NULL") {
            target.charsets.insert(format!("{}.{}", r[0], r[1]), charset.clone());
        }
        match r[0].as_str() {
            "rooms" => target.room_columns.insert(r[1].clone()),
            "bots" => target.bot_columns.insert(r[1].clone()),
            _ => target.item_columns.insert(r[1].clone()),
        };
    }
    if let Ok(text) = std::fs::read_to_string(dump.join("our_gamedata.tsv")) {
        target.gamedata = Some(room::parse_our_gamedata(&text));
    }
    target.categories = tsv(&dump.join("categories.tsv")).into_iter().map(|r| RoomCategory { id: r[0].parse().unwrap(), caption: r[1].clone(), max_users: r[2].parse().unwrap_or(0) }).collect();
    target
}

fn unhex(text: &str) -> String {
    let bytes: Vec<u8> = (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap()).collect();
    String::from_utf8_lossy(&bytes).to_string()
}

/// A MariaDB literal of a plan value; `@id_N` for the id statement N inserted.
fn literal(value: &PlanValue) -> String {
    let text = |t: &str| {
        let mut out = String::from("'");
        for c in t.chars() {
            match c {
                '\\' => out.push_str("\\\\"),
                '\'' => out.push_str("\\'"),
                '\0' => out.push_str("\\0"),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\u{1a}' => out.push_str("\\Z"),
                c => out.push(c),
            }
        }
        out.push('\'');
        out
    };
    match value {
        PlanValue::Int(i) => i.to_string(),
        PlanValue::Double(d) => {
            assert!(d.is_finite(), "a double that is not finite: {d}");
            format!("{d:?}")
        }
        PlanValue::Text(t) => text(t),
        PlanValue::InsertId(n) => format!("@id_{n}"),
        PlanValue::Template(t) => {
            // `{#N}` becomes the id statement N inserted.
            let mut parts = Vec::new();
            let mut rest = t.as_str();
            while let Some(start) = rest.find("{#") {
                let end = rest[start..].find('}').unwrap() + start;
                parts.push(text(&rest[..start]));
                parts.push(format!("@id_{}", &rest[start + 2..end]));
                rest = &rest[end + 1..];
            }
            parts.push(text(rest));
            format!("CONCAT({})", parts.join(", "))
        }
    }
}

/// The statements as a script: each `?` gets its literal, and `@id_N` keeps what statement N inserted.
fn script(statements: &[(String, Vec<PlanValue>)]) -> String {
    let mut out = String::new();
    for (n, (sql, values)) in statements.iter().enumerate() {
        let mut values = values.iter();
        let mut line = String::new();
        for c in sql.chars() {
            if c == '?' {
                line.push_str(&literal(values.next().expect("fewer values than ?")));
            } else {
                line.push(c);
            }
        }
        assert!(values.next().is_none(), "more values than ? in statement {n}");
        out.push_str(&line);
        out.push_str(";\n");
        if sql.starts_with("INSERT") {
            out.push_str(&format!("SET @id_{n} = LAST_INSERT_ID();\n"));
        }
    }
    out
}

fn ids(path: &str) -> Vec<u64> {
    std::fs::read_to_string(path).unwrap_or_default().split_whitespace().filter_map(|t| t.parse().ok()).collect()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("rebuild") => {
            let out = std::path::PathBuf::from(&args[1]);
            let runtime = tokio::runtime::Runtime::new().unwrap();
            for rec in &args[2..] {
                // Official Habbo's furnidata, as the page loads it for a recording made there.
                let readme = std::fs::read_to_string(Path::new(rec).join("README.txt")).unwrap_or_default();
                let info = room::RecordingInfo::parse(&readme);
                // FURNIDATA=<file or URL>: the furnidata of a retro, else official Habbo's for a recording made there.
                let source = std::env::var("FURNIDATA").ok().or_else(|| aio_catalog_rip::furnidata::official_url(&info.host));
                let furnidata = source.and_then(|url| runtime.block_on(aio_catalog_rip::furnidata::load(&url)).ok());
                println!("   furnidata: {}", if furnidata.is_some() { "official" } else { "none" });
                let r = room::rebuild(Path::new(rec), &out, furnidata, None).unwrap();
                println!("== {rec}");
                for l in &r.log {
                    println!("   {l}");
                }
                for (p, s) in &r.rooms {
                    let c = RoomCapture::load(p).unwrap();
                    println!("   room {} {:?}: floor {} wall {} bots {} -> {}", s.room_id, s.name, s.floor_items, s.wall_items, c.bots.len(), p.display());
                }
            }
        }
        Some("fd") => {
            // fd <furnidata URL or file> <type id>...: the class names it gives.
            let runtime = tokio::runtime::Runtime::new().unwrap();
            let data = runtime.block_on(aio_catalog_rip::furnidata::load(&args[1])).unwrap();
            println!("{} floor, {} wall", data.floor.len(), data.wall.len());
            for id in &args[2..] {
                let id: i32 = id.parse().unwrap();
                println!("{id} = {:?}", data.floor.get(&id));
            }
        }
        Some("sql") => {
            let target = target(Path::new(&args[1]));
            let capture = RoomCapture::load(Path::new(&args[2])).unwrap();
            let models = tsv(&Path::new(&args[1]).join("models.tsv"));
            let target = Target {
                model: models.iter().find(|r| r[0] == capture.model_name).map(|r| {
                    (unhex(&r[1]), Door { x: r[2].parse().unwrap(), y: r[3].parse().unwrap(), dir: r[4].parse().unwrap() })
                }),
                ..target
            };
            let door = capture.door_or_guess().unwrap();
            let choice = ImportChoice {
                owner_id: args[3].parse().unwrap(),
                owner_name: args[4].clone(),
                room_name: capture.name(),
                door,
                now: 1_764_500_000,
                include: BTreeSet::new(),
                category: None,
                bots: true,
                sprite_matches: false,
                empty_wired: std::env::var("EMPTY_WIRED").is_ok(),
            };
            match room::plan(&capture, &target, &choice) {
                Err(e) => {
                    eprintln!("PLAN ERROR {e:#}");
                    std::process::exit(2);
                }
                Ok(plan) => {
                    let r = &plan.report;
                    let mut out = String::from("SET NAMES utf8mb4;\nSET SESSION sql_mode = CONCAT(@@sql_mode, ',STRICT_ALL_TABLES');\nSTART TRANSACTION;\n");
                    out.push_str(&script(&plan.statements));
                    out.push_str("COMMIT;\nSELECT @id_0;\n");
                    std::fs::write(&args[5], out).unwrap();
                    // What the database must hold afterwards: floor, wall, bots, custom model.
                    println!("{} {} {} {} {}", r.floor_items, r.wall_items, r.bots, u8::from(r.custom_model), plan.statements.len());
                    eprintln!("captured floor {} wall {} bots {}; valuables left {}; not sold imported {}; missing {}; sprite {}; would break {}; wired boxes left out {}; outside plan {}", r.captured_floor, r.captured_wall, r.captured_bots,
                        r.valuables.iter().filter(|v| !v.included).count(), r.not_sold_imported, r.missing.iter().map(|m| m.1).sum::<usize>(), r.matched_by_sprite, r.broken.iter().map(|b| b.2).sum::<usize>(), r.wired_boxes_left_out, r.outside_plan);
                    for w in r.wired_empty.iter() {
                        eprintln!("    wired: {w}");
                    }
                    for (name, why, n) in r.broken.iter().take(6) {
                        eprintln!("    break: {n} x {name}: {why}");
                    }
                }
            }
        }
        Some("undo") => {
            let record = ImportRecord {
                server: "wsl".into(),
                database: args[1].clone(),
                room_id: args[2].parse().unwrap(),
                room_name: String::new(),
                owner_id: args[3].parse().unwrap(),
                owner_name: args[4].clone(),
                item_ids: ids(&args[6]),
                bot_ids: ids(&args[7]),
                custom_model: args[5] == "1",
                source: String::new(),
                imported_at: String::new(),
            };
            let mut out = String::from("START TRANSACTION;\n");
            out.push_str(&script(&room::undo_statements(&record)));
            out.push_str("COMMIT;\n");
            if let Some(model) = room::undo_model_statement(&record) {
                out.push_str(&script(&[model]));
            }
            std::fs::write(&args[8], out).unwrap();
        }
        Some("plan") => {
            let target = target(Path::new(&args[1]));
            for file in &args[2..] {
                let capture = RoomCapture::load(Path::new(file)).unwrap();
                let choice = ImportChoice { owner_id: 1, owner_name: "x".into(), room_name: "x".into(), door: capture.door_or_guess().unwrap(), now: 0, include: BTreeSet::new(), category: None, bots: true, sprite_matches: false, empty_wired: false };
                println!("\n=== {file}  floor {} wall {} bots {}", capture.floor_items.len(), capture.wall_items.len(), capture.bots.len());
                match room::plan(&capture, &target, &choice) {
                    Err(e) => println!("  ERROR {e:#}"),
                    Ok(plan) => {
                        let r = &plan.report;
                        println!("  imported floor {} wall {} bots {}  by sprite {}  not sold imported {}", r.floor_items, r.wall_items, r.bots, r.matched_by_sprite, r.not_sold_imported);
                        println!("  missing: {:?}", r.missing);
                        let mut names: BTreeMap<(String, String), usize> = BTreeMap::new();
                        for v in &r.valuables {
                            *names.entry((format!("{:?}", v.why).split(' ').next().unwrap().to_string(), v.name.clone())).or_default() += 1;
                        }
                        let mut top: Vec<_> = names.into_iter().collect();
                        top.sort_by(|a, b| b.1.cmp(&a.1));
                        println!("  valuables left out: {}", r.valuables.len());
                        for ((w, n), c) in top.iter().take(12) {
                            println!("     {c:4} {w:14} {n}");
                        }
                        println!("  notes {:?}", r.notes);
                    }
                }
            }
        }
        _ => eprintln!("usage: see the top of room_dry_run.rs"),
    }
}
