//! The hotel's database against the schema the emulator expects: every table and column it reads at runtime.
//! Octane-Emulator carries `database/emulator/contract.json` inside its program; the install keeps a copy of that
//! version's contract and migrations in `Emulator/schema/`. Polaris ships `db/runtime-schema-contract.json` inside its
//! jar. Either way the comparison is against the emulator that actually runs. What the two disagree on says a migration never ran, usually because the emulator was updated and never
//! restarted (Flyway migrates when it starts).
//!
//! Read only: the script extracts the file from the jar and asks `information_schema` what the database holds.

use std::collections::{BTreeMap, BTreeSet};

use crate::script::ScriptValues;
use crate::server::{Result, Server, ServerError};
use crate::emulator;

/// Where the contract sits inside the jar.
pub const CONTRACT_IN_JAR: &str = "db/runtime-schema-contract.json";
/// The emulator's own migrations, in the same jar: what the hotel's schema was built from.
pub const MIGRATIONS_IN_JAR: &str = "db/migration/*.sql";

/// How many tables and columns a line names before it says "and N more".
pub const NAMED_IN_A_LINE: usize = 6;

/// The tables and columns the emulator reads, from its own jar. Names are lowercase: MariaDB on Linux stores table
/// names as created and compares columns case-insensitively, so comparing in lowercase is the honest reading.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Contract {
    pub schema_version: u64,
    pub tables: BTreeMap<String, BTreeSet<String>>,
}

impl Contract {
    /// Reads the published JSON. `tables` maps a table to its columns, either as a list or as an object with a
    /// `columns` list, so a later shape with more per table still parses.
    pub fn parse(json: &str) -> Result<Contract> {
        let value: serde_json::Value =
            serde_json::from_str(json).map_err(|e| ServerError(format!("The schema contract in the jar is not valid JSON: {e}")))?;
        let tables = value.get("tables").and_then(|t| t.as_object()).ok_or_else(|| ServerError("The schema contract has no tables.".into()))?;
        let mut parsed = BTreeMap::new();
        for (name, columns) in tables {
            let list = match columns {
                serde_json::Value::Array(list) => Some(list),
                serde_json::Value::Object(fields) => fields.get("columns").and_then(|c| c.as_array()),
                _ => None,
            };
            let Some(list) = list else { continue };
            let columns: BTreeSet<String> = list.iter().filter_map(|c| c.as_str()).map(|c| c.to_lowercase()).collect();
            parsed.insert(name.to_lowercase(), columns);
        }
        if parsed.is_empty() {
            return Err(ServerError("The schema contract names no table.".into()).into());
        }
        Ok(Contract { schema_version: value.get("schemaVersion").and_then(|v| v.as_u64()).unwrap_or(0), tables: parsed })
    }

    pub fn column_count(&self) -> usize {
        self.tables.values().map(|c| c.len()).sum()
    }
}

/// What the hotel's database lacks of one table the emulator reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gap {
    pub table: String,
    /// Empty when the table itself is not there.
    pub missing_columns: Vec<String>,
    pub table_missing: bool,
}

/// What the check found. Every part is optional: an older emulator publishes no contract, and then there is simply
/// nothing to compare.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Found {
    /// The jar the comparison used; None when the emulator was never built.
    pub jar: Option<String>,
    /// The hotel database from the emulator's config.ini.
    pub database: Option<String>,
    pub contract: Option<Contract>,
    /// The database's own tables and columns, lowercase.
    pub hotel: BTreeMap<String, BTreeSet<String>>,
    /// Every table this emulator's own migrations create, drop or rename, lowercase: what Polaris has ever owned.
    pub migration_tables: BTreeSet<String>,
    /// Of those, the ones whose last statement in the migrations drops them or renames them away: what the emulator
    /// itself removes.
    pub dropped_tables: BTreeSet<String>,
    /// Octane-Emulator (not a Polaris jar): it drops the old wide `permissions` table itself once the migrations have
    /// taken it apart, so its contract's `permissions` is no table the hotel needs.
    pub octane: bool,
    /// Why there is nothing to compare, when the script could say.
    pub note: Option<String>,
}

impl Found {
    /// True when both sides were read and a comparison means something.
    pub fn compared(&self) -> bool {
        self.contract.is_some() && !self.hotel.is_empty()
    }

    /// What the emulator reads and the database does not have, tables first, then the tables that only lack columns.
    pub fn gaps(&self) -> Vec<Gap> {
        let Some(contract) = &self.contract else { return Vec::new() };
        if self.hotel.is_empty() {
            return Vec::new();
        }
        let mut gaps = Vec::new();
        for (table, columns) in &contract.tables {
            if self.octane && table == OCTANE_DROPS {
                continue;
            }
            match self.hotel.get(table) {
                None => gaps.push(Gap { table: table.clone(), missing_columns: Vec::new(), table_missing: true }),
                Some(have) => {
                    let missing: Vec<String> = columns.difference(have).cloned().collect();
                    if !missing.is_empty() {
                        gaps.push(Gap { table: table.clone(), missing_columns: missing, table_missing: false });
                    }
                }
            }
        }
        gaps.sort_by(|a, b| b.table_missing.cmp(&a.table_missing).then_with(|| a.table.cmp(&b.table)));
        gaps
    }

    /// Tables the database still has that this emulator's own migrations remove, and it does not read.
    ///
    /// A name gets here only when the last CREATE, DROP or RENAME naming it in the emulator's own migrations drops
    /// it or renames it away, so a CMS' tables in the same hotel database - AtomCMS' website_* among them - are never
    /// named, and neither is a table a newer migration made that the (older) contract does not list yet. Two things
    /// put a table here: its removal is still waiting for the restart that runs the migration, or a migration stopped
    /// halfway and left a table it builds in passing behind.
    pub fn retired(&self) -> Vec<String> {
        let Some(contract) = &self.contract else { return Vec::new() };
        if self.hotel.is_empty() || self.migration_tables.is_empty() {
            return Vec::new();
        }
        self.hotel.keys().filter(|t| self.dropped_tables.contains(*t) && !contract.tables.contains_key(*t)).cloned().collect()
    }
}

/// The table Octane-Emulator's contract still lists but the emulator drops itself (see [`Found::octane`]).
const OCTANE_DROPS: &str = "permissions";

/// The statements whose table this emulator owns. ALTER is left out on purpose: it never introduces a table, and
/// what this set is for is the tables the migrations themselves made or removed.
const OWNING_VERBS: [&str; 3] = ["create", "drop", "rename"];

/// The tables named by those statements, lowercase. The script sends one statement a line with its -- comment
/// already cut off; a line whose first word is another verb names nothing here, so a sentence inside a /* */
/// comment cannot invent a table. A CREATE or DROP gives its first name only, a RENAME every name it holds.
pub fn tables_named(lines: &str) -> BTreeSet<String> {
    statements(lines).into_iter().flat_map(|(_, names)| names).collect()
}

/// The tables whose last statement, in the order the migrations run, drops them or renames them away.
pub fn tables_dropped(lines: &str) -> BTreeSet<String> {
    let mut gone = BTreeSet::new();
    for (verb, names) in statements(lines) {
        match verb.as_str() {
            "create" => names.iter().for_each(|n| _ = gone.remove(n)),
            "drop" => gone.extend(names),
            // RENAME TABLE a TO b, c TO d: the first of each pair goes, the second comes.
            _ => {
                for pair in names.chunks(2) {
                    gone.insert(pair[0].clone());
                    if let Some(to) = pair.get(1) {
                        gone.remove(to);
                    }
                }
            }
        }
    }
    gone
}

/// Each owning statement's verb and the tables it names, in order.
fn statements(lines: &str) -> Vec<(String, Vec<String>)> {
    let mut found = Vec::new();
    for line in lines.lines() {
        let mut tables = Vec::new();
        let mut words = line.split_whitespace();
        let verb = words.next().unwrap_or_default().to_lowercase();
        if !OWNING_VERBS.contains(&verb.as_str()) {
            continue;
        }
        let only_first = verb != "rename";
        for word in words {
            let column_list_starts = word.contains('(');
            let name = word.split('(').next().unwrap_or_default().trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '_').to_lowercase();
            if name.is_empty() {
                if column_list_starts {
                    break;
                }
                continue;
            }
            if ["table", "if", "not", "exists", "to", "temporary", "or", "replace", "like", "as", "select"].contains(&name.as_str()) {
                continue;
            }
            tables.push(name);
            if only_first || column_list_starts {
                break;
            }
        }
        if !tables.is_empty() {
            found.push((verb, tables));
        }
    }
    found
}

/// The marker that ends a block of the script's output. It cannot appear in the JSON or in a column name.
const END: &str = "=== end ===";

const SCRIPT: &str = r#"d={{Directory}}
db=$(grep -sE '^db.database=' "$d/config.ini" | cut -d= -f2 | tr -d '[:space:]')
echo "database=$db"
jar=
octane=
if [ -x "$d/{{Program}}" ] && ! grep -qs 'jar-with-dependencies' "$d/emulator"; then
  octane=yes
  echo "emulator=octane"
  # Octane-Emulator: the copy of its contract that the install keeps beside it.
  echo "jar=$d/{{Program}} ($(head -1 "$d/{{SourceFile}}" 2>/dev/null))"
  s="$d/{{SchemaFolder}}"
  if [ -f "$s/contract.json" ]; then
    echo "contract"
    cat "$s/contract.json"
    echo "{{End}}"
    echo "statements"
    cat "$s/statements.sql" 2>/dev/null
    echo "{{End}}"
  else
    echo "note=no contract copy"
  fi
else
  jar=$(ls -t "$d"/target/Polaris-*-jar-with-dependencies.jar "$d"/target/Habbo-*-jar-with-dependencies.jar 2>/dev/null | head -1)
  echo "jar=$jar"
fi
if [ -n "$octane" ]; then
  :
elif [ -z "$jar" ]; then
  echo "note=no jar"
elif command -v unzip >/dev/null 2>&1; then
  echo "contract"
  unzip -p "$jar" {{Contract}} 2>/dev/null
  echo "{{End}}"
  echo "statements"
  unzip -p "$jar" '{{Migrations}}' 2>/dev/null | sed -e 's/--.*$//' | grep -iE '^[[:space:]]*[a-z]+[[:space:]]+table[[:space:]]'
  echo "{{End}}"
elif command -v python3 >/dev/null 2>&1; then
  echo "contract"
  python3 -c 'import sys,zipfile
z=zipfile.ZipFile(sys.argv[1])
try: sys.stdout.write(z.read(sys.argv[2]).decode("utf-8"))
except KeyError: pass' "$jar" {{Contract}} 2>/dev/null
  echo "{{End}}"
  echo "statements"
  python3 -c 'import sys,zipfile,re
z=zipfile.ZipFile(sys.argv[1])
keep=re.compile(r"^[ \t]*[A-Za-z]+[ \t]+table[ \t]", re.I)
for name in z.namelist():
  if name.startswith("db/migration/") and name.endswith(".sql"):
    for line in z.read(name).decode("utf-8","replace").splitlines():
      line=re.sub(r"--.*$","",line)
      if keep.match(line): sys.stdout.write(line.strip()+"\n")' "$jar" 2>/dev/null
  echo "{{End}}"
else
  echo "note=no unzip"
fi
if [ -n "$db" ] && command -v mariadb >/dev/null 2>&1; then
  echo "columns"
  mariadb -N -B -e "SELECT CONCAT(TABLE_NAME, '.', COLUMN_NAME) FROM information_schema.COLUMNS WHERE TABLE_SCHEMA = '$db'" 2>/dev/null
  echo "{{End}}"
elif [ -z "$db" ]; then
  echo "note=no database"
fi
true"#;

/// The script, for this layout's emulator folder. Read only.
pub fn script() -> String {
    SCRIPT
        .replace("{{Directory}}", &emulator::directory())
        .replace("{{Program}}", emulator::PROGRAM)
        .replace("{{SourceFile}}", emulator::SOURCE_FILE)
        .replace("{{SchemaFolder}}", emulator::SCHEMA_FOLDER)
        .replace("{{Contract}}", CONTRACT_IN_JAR)
        .replace("{{Migrations}}", MIGRATIONS_IN_JAR)
        .replace("{{End}}", END)
}

/// Reads the script's output: the key=value lines, wherever they stand, and the blocks between a line naming the
/// block and the end marker. A note the script prints after a block counts too, so the reading does not depend on
/// the order the script happens to print in.
pub fn parse(output: &str) -> Found {
    let (blocks, outside) = read(output);
    let values = ScriptValues::from_lines(outside);
    let mut found = Found {
        jar: values.string("jar").filter(|j| !j.is_empty()),
        database: values.string("database").filter(|d| !d.is_empty()),
        note: values.string("note").filter(|n| !n.is_empty()),
        octane: values.string("emulator").as_deref() == Some("octane"),
        ..Found::default()
    };
    for (name, body) in blocks {
        match name {
            "contract" if !body.trim().is_empty() => match Contract::parse(&body) {
                Ok(contract) => found.contract = Some(contract),
                Err(e) => found.note = Some(e.to_string()),
            },
            "columns" => {
                for line in body.lines() {
                    let line = line.trim();
                    let Some((table, column)) = line.split_once('.') else { continue };
                    if table.is_empty() || column.is_empty() {
                        continue;
                    }
                    found.hotel.entry(table.to_lowercase()).or_default().insert(column.to_lowercase());
                }
            }
            "statements" => {
                found.migration_tables = tables_named(&body);
                found.dropped_tables = tables_dropped(&body);
            }
            _ => {}
        }
    }
    found
}

/// Splits the output in two: the blocks (a line naming the block, its lines, the end marker) and every line outside
/// them, which is where the key=value lines are.
fn read(output: &str) -> (Vec<(&str, String)>, Vec<&str>) {
    let mut blocks = Vec::new();
    let mut outside = Vec::new();
    let mut open: Option<(&str, Vec<&str>)> = None;
    for line in output.lines() {
        match (&mut open, line.trim_end()) {
            (Some((name, body)), end) if end == END => {
                blocks.push((*name, body.join("\n")));
                open = None;
            }
            (Some((_, body)), _) => body.push(line),
            (None, "contract") => open = Some(("contract", Vec::new())),
            (None, "columns") => open = Some(("columns", Vec::new())),
            (None, "statements") => open = Some(("statements", Vec::new())),
            (None, _) => outside.push(line),
        }
    }
    // A block the output cut short is still worth what arrived.
    if let Some((name, body)) = open {
        blocks.push((name, body.join("\n")));
    }
    (blocks, outside)
}

/// Runs the check (read only).
pub async fn check(server: &dyn Server) -> Result<Found> {
    let result = server.run_as_root(&script()).await?;
    if result.output.trim().is_empty() && !result.succeeded() {
        return Err(ServerError(format!("The schema check could not run: {}", result.error.trim())).into());
    }
    Ok(parse(&result.output))
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONTRACT: &str = r#"{
      "schemaVersion": 1,
      "source": "Flyway migrated schema",
      "tables": {
        "users": ["id", "username", "online_time"],
        "hotel_view": ["id", "christmas_enabled"],
        "room_items": ["id", "limited_data"]
      }
    }"#;

    fn output(columns: &str) -> String {
        format!("jar=/home/polaris/target/Polaris-4.2.130-jar-with-dependencies.jar\ndatabase=hotel\ncontract\n{CONTRACT}\n{END}\ncolumns\n{columns}\n{END}\n")
    }

    #[test]
    fn octane_emulators_kept_copy_is_compared_like_a_jar() {
        let output = format!(
            "database=hotel\nemulator=octane\njar=/var/www/emulator/Emulator/octane-emulator (release v1.00)\ncontract\n{CONTRACT}\n{END}\nstatements\nCREATE TABLE `users` (\nCREATE TABLE IF NOT EXISTS `old_table` (\nDROP TABLE IF EXISTS `old_table`;\n{END}\ncolumns\nusers.id\nusers.username\nold_table.id\n{END}\n"
        );
        let found = parse(&output);
        assert_eq!(found.jar.as_deref(), Some("/var/www/emulator/Emulator/octane-emulator (release v1.00)"));
        assert!(found.compared());
        assert_eq!(found.gaps().len(), 3);
        assert_eq!(found.retired(), ["old_table"]);
        let missing = parse("database=hotel\njar=/x/octane-emulator (release v1.00)\nnote=no contract copy\n");
        assert!(!missing.compared());
        assert_eq!(missing.note.as_deref(), Some("no contract copy"));
    }

    #[test]
    fn the_contract_is_read_in_lowercase() {
        let contract = Contract::parse(CONTRACT).unwrap();
        assert_eq!(contract.schema_version, 1);
        assert_eq!(contract.tables.len(), 3);
        assert_eq!(contract.column_count(), 7);
        assert!(contract.tables["users"].contains("online_time"));
    }

    #[test]
    fn a_table_of_the_contract_may_carry_more_than_its_columns() {
        let later = r#"{"schemaVersion": 2, "tables": {"users": {"columns": ["id", "Username"], "engine": "InnoDB"}}}"#;
        let contract = Contract::parse(later).unwrap();
        assert_eq!(contract.schema_version, 2);
        assert_eq!(contract.tables["users"], ["id", "username"].iter().map(|c| c.to_string()).collect());
    }

    #[test]
    fn json_that_is_not_a_contract_is_refused() {
        assert!(Contract::parse("not json").is_err());
        assert!(Contract::parse(r#"{"schemaVersion": 1}"#).is_err());
        assert!(Contract::parse(r#"{"tables": {}}"#).is_err());
    }

    #[test]
    fn a_database_that_has_everything_has_no_gap() {
        let found = parse(&output(
            "users.id\nusers.username\nusers.online_time\nhotel_view.id\nhotel_view.christmas_enabled\nroom_items.id\nroom_items.limited_data\nextra.thing",
        ));
        assert_eq!(found.jar.as_deref(), Some("/home/polaris/target/Polaris-4.2.130-jar-with-dependencies.jar"));
        assert_eq!(found.database.as_deref(), Some("hotel"));
        assert!(found.compared());
        assert_eq!(found.gaps(), Vec::new());
    }

    #[test]
    fn the_missing_tables_come_before_the_missing_columns() {
        let found = parse(&output("users.id\nusers.username\nroom_items.id"));
        let gaps = found.gaps();
        assert_eq!(gaps.len(), 3);
        assert_eq!(gaps[0], Gap { table: "hotel_view".into(), missing_columns: Vec::new(), table_missing: true });
        assert_eq!(gaps[1], Gap { table: "room_items".into(), missing_columns: vec!["limited_data".into()], table_missing: false });
        assert_eq!(gaps[2], Gap { table: "users".into(), missing_columns: vec!["online_time".into()], table_missing: false });
    }

    #[test]
    fn the_case_the_database_uses_is_not_a_gap() {
        let found = parse(&output("Users.ID\nUsers.Username\nUsers.Online_Time\nHotel_View.id\nHOTEL_VIEW.CHRISTMAS_ENABLED\nroom_items.id\nroom_items.LIMITED_DATA"));
        assert_eq!(found.gaps(), Vec::new());
    }

    #[test]
    fn without_a_contract_there_is_nothing_to_compare() {
        let found = parse("jar=\ndatabase=hotel\nnote=no jar\n");
        assert!(!found.compared());
        assert_eq!(found.gaps(), Vec::new());
        assert_eq!(found.note.as_deref(), Some("no jar"));
        assert_eq!(found.jar, None);
    }

    #[test]
    fn a_note_the_script_prints_after_a_block_is_read_too() {
        // What a real run gives when the emulator is built but config.ini names no database: the note comes last.
        let found = parse(&format!("jar=/x.jar\ndatabase=\ncontract\n{CONTRACT}\n{END}\nnote=no database\n"));
        assert_eq!(found.note.as_deref(), Some("no database"));
        assert_eq!(found.database, None);
        assert!(found.contract.is_some());
        assert!(!found.compared());
    }

    #[test]
    fn without_the_database_the_contract_alone_says_nothing() {
        let found = parse(&format!("jar=/x.jar\ndatabase=hotel\ncontract\n{CONTRACT}\n{END}\n"));
        assert!(found.contract.is_some());
        assert!(!found.compared());
        assert_eq!(found.gaps(), Vec::new());
    }

    #[test]
    fn a_contract_the_jar_does_not_hold_is_not_a_contract() {
        let found = parse(&format!("jar=/x.jar\ndatabase=hotel\ncontract\n{END}\ncolumns\nusers.id\n{END}\n"));
        assert!(found.contract.is_none());
        assert!(!found.compared());
        assert_eq!(found.hotel["users"], ["id".to_string()].into_iter().collect());
    }

    #[test]
    fn broken_json_in_the_jar_is_reported_and_not_compared() {
        let found = parse(&format!("jar=/x.jar\ndatabase=hotel\ncontract\n{{ oops\n{END}\ncolumns\nusers.id\n{END}\n"));
        assert!(found.contract.is_none());
        assert!(found.note.is_some());
    }

    #[test]
    fn the_script_reads_and_changes_nothing() {
        let script = script();
        assert!(script.contains(CONTRACT_IN_JAR));
        assert!(script.contains(MIGRATIONS_IN_JAR));
        assert!(script.contains("information_schema.COLUMNS"));
        assert!(script.contains("jar-with-dependencies.jar"));
        // Lowercase too: a destructive statement in lowercase is just as destructive, and the check used to miss it.
        // That is why the line picking the migrations' statements asks for "<any word> table" instead of naming the
        // verbs: nothing in this script, in any case, is allowed to read as a statement that writes.
        let lowercase = script.to_lowercase();
        for forbidden in ["drop", "alter", "insert", "update ", "delete", "rm ", "mysqldump"] {
            assert!(!lowercase.contains(forbidden), "the script should only read, found {forbidden}");
        }
    }

    #[test]
    fn the_statements_give_up_the_tables_the_migrations_own() {
        // Lines as the script sends them, from Polaris' own migrations.
        let tables = tables_named(
            "CREATE TABLE IF NOT EXISTS `pet_foods` (`id` INT NOT NULL AUTO_INCREMENT,\n             DROP TABLE IF EXISTS `room_trax_playlist`;\n             CREATE TABLE `catalog_versions`(`id` INT,\n             RENAME TABLE `groups_items` TO `guilds_elements`;",
        );
        assert_eq!(
            tables.iter().map(String::as_str).collect::<Vec<_>>(),
            ["catalog_versions", "groups_items", "guilds_elements", "pet_foods", "room_trax_playlist"]
        );
    }

    #[test]
    fn a_table_only_altered_or_talked_about_is_not_owned() {
        // ALTER names a table that lives on, and a sentence inside a /* */ comment names nothing at all: the real
        // migrations hold both, and an earlier reading of them turned the word "is" into a table.
        let tables = tables_named(
            "ALTER TABLE `users_settings` ADD COLUMN `volume_wired` INT;\n             * the old DROP TABLE is kept here only as a note\n             -- DROP TABLE `pet_drinks`;",
        );
        assert!(tables.is_empty(), "{tables:?}");
    }

    #[test]
    fn a_table_the_emulator_stopped_reading_is_named_and_a_cms_table_is_not() {
        let found = Found {
            contract: Some(Contract::parse(r#"{"schemaVersion":1,"tables":{"users":["id"]}}"#).unwrap()),
            hotel: BTreeMap::from([
                ("users".to_string(), BTreeSet::from(["id".to_string()])),
                ("pet_foods".to_string(), BTreeSet::from(["id".to_string()])),
                ("website_settings".to_string(), BTreeSet::from(["id".to_string()])),
            ]),
            migration_tables: BTreeSet::from(["users".to_string(), "pet_foods".to_string()]),
            dropped_tables: BTreeSet::from(["pet_foods".to_string()]),
            ..Found::default()
        };
        // website_settings is AtomCMS', in the same database and in no migration of Polaris': it stays out of this.
        assert_eq!(found.retired(), vec!["pet_foods".to_string()]);
    }

    #[test]
    fn a_table_is_retired_only_when_the_migrations_last_drop_it() {
        let gone = tables_dropped(
            "DROP TABLE IF EXISTS `bots`;\nCREATE TABLE `bots` (\nCREATE TABLE `tmp_copy` (\nCREATE TABLE IF NOT EXISTS `users_reserved_names` (\nDROP TABLE `tmp_copy`;\nRENAME TABLE `groups_items` TO `guilds_elements`;",
        );
        assert_eq!(gone.iter().map(String::as_str).collect::<Vec<_>>(), ["groups_items", "tmp_copy"]);
        // A table a newer migration made, that the older contract does not list yet, is read all the same.
        let found = Found {
            contract: Some(Contract::parse(r#"{"schemaVersion":1,"tables":{"users":["id"]}}"#).unwrap()),
            hotel: BTreeMap::from([
                ("users".to_string(), BTreeSet::from(["id".to_string()])),
                ("users_reserved_names".to_string(), BTreeSet::from(["id".to_string()])),
                ("tmp_copy".to_string(), BTreeSet::from(["id".to_string()])),
            ]),
            migration_tables: BTreeSet::from(["users".to_string(), "users_reserved_names".to_string(), "tmp_copy".to_string()]),
            dropped_tables: gone,
            ..Found::default()
        };
        assert_eq!(found.retired(), ["tmp_copy"]);
    }

    #[test]
    fn octane_emulator_does_not_need_the_old_permissions_table() {
        let contract = r#"{"schemaVersion":1,"tables":{"users":["id"],"permissions":["id","rank_name"]}}"#;
        let output = |emulator: &str| format!("database=hotel\n{emulator}contract\n{contract}\n{END}\ncolumns\nusers.id\n{END}\n");
        assert!(parse(&output("emulator=octane\n")).gaps().is_empty());
        assert_eq!(parse(&output("")).gaps().len(), 1, "a Polaris jar still reads it");
    }

    #[test]
    fn without_the_migrations_nothing_is_called_retired() {
        // An emulator whose jar could not be opened for its migrations says nothing rather than naming every table
        // the contract happens to leave out.
        let found = Found {
            contract: Some(Contract::parse(r#"{"schemaVersion":1,"tables":{"users":["id"]}}"#).unwrap()),
            hotel: BTreeMap::from([("pet_foods".to_string(), BTreeSet::from(["id".to_string()]))]),
            ..Found::default()
        };
        assert!(found.retired().is_empty());
    }
}
