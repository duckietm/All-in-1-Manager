//! The Catalogue manager's "Merge a rip": a ripped catalogue fitted into the hotel's (the file is made by the ripper's
//! merge, `aio_catalog_rip::merge_plan`) and, in the same preview and the same transaction, the furni interactions the
//! merge's furni should have.
//!
//! Interactions: for every items_base furni the rip's offers resolve to, the interaction its bundle (.hab or .nitro in
//! the owner's bundled/furniture folder) gives ([`furni_import::interaction_for`]) is proposed only where
//! items_base.interaction_type is 'default' or empty and the mapped value is something else: a specific type is never
//! changed, nor the type of a furni any `items` row uses (placed in a room or in an inventory: the emulator has it
//! loaded with its old interaction). They are written with the catalogue changes in one transaction.
//!
//! Backup: before Apply the catalogue tables and items_base are dumped on the server ([`backup`]); without the history
//! and without that backup a merge is refused ([`may_apply`]).
//!
//! Undo: the catalogue's history (`catalog_manager_history`) is shared with the emulator's Catalog Studio, which reads
//! only PAGE and OFFER entries, so the old interaction types go to a small table of the Manager's own,
//! [`RECORD_TABLE`], one row per merge with the history revision it was written with. Undoing that operation in the
//! Manager's History tab puts the old values back in the same transaction (only where items_base still holds what the
//! merge wrote). Undo from Octane's Catalog Studio puts back only pages and offers.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::catalog_journal::{self as journal, Change, Entity, Operation};
use crate::catalog_transfer;
use crate::furni_import::{self, Bundle};
use crate::server::{Result, Server, ServerError};
use crate::sql_session::{quote, SqlSession, SqlValue};

/// The Manager's record of the interaction types a merge changed (by history revision).
pub const RECORD_TABLE: &str = "aio_manager_items_history";

/// One items_base row's interaction_type, as read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemRow {
    pub id: i64,
    pub item_name: String,
    pub interaction_type: Option<String>,
}

/// An interaction_type the merge changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InteractionChange {
    pub item_id: i64,
    pub item_name: String,
    /// As it is (None: NULL).
    pub before: Option<String>,
    pub after: String,
}

/// 'default', empty or NULL: nothing specific.
pub fn is_plain(value: Option<&str>) -> bool {
    value.map(str::trim).is_none_or(|v| v.is_empty() || v.eq_ignore_ascii_case("default"))
}

/// The interaction changes for these rows: only where the row is plain and its bundle maps to something else. `read`
/// gives a bundle by its name (the classname before '*'); each bundle is read once.
pub fn propose(rows: &[ItemRow], read: &dyn Fn(&str) -> Option<Bundle>) -> Vec<InteractionChange> {
    let mut bundles: HashMap<String, Option<Bundle>> = HashMap::new();
    let mut list = Vec::new();
    for row in rows {
        if !is_plain(row.interaction_type.as_deref()) {
            continue;
        }
        let name = furni_import::bundle_name(&row.item_name);
        if name.is_empty() {
            continue;
        }
        let bundle = bundles.entry(name.to_lowercase()).or_insert_with(|| read(name));
        let Some(bundle) = *bundle else { continue };
        let mapped = furni_import::interaction_for(&row.item_name, &bundle);
        if is_plain(Some(mapped)) {
            continue;
        }
        list.push(InteractionChange { item_id: row.id, item_name: row.item_name.clone(), before: row.interaction_type.clone(), after: mapped.to_string() });
    }
    list
}

fn text(value: Option<&SqlValue>) -> Option<String> {
    match value {
        Some(SqlValue::Text(t)) | Some(SqlValue::Decimal(t)) => Some(t.clone()),
        Some(SqlValue::Bytes(b)) => Some(String::from_utf8_lossy(b).into_owned()),
        Some(SqlValue::Int(v)) => Some(v.to_string()),
        Some(SqlValue::UInt(v)) => Some(v.to_string()),
        _ => None,
    }
}

fn int(value: Option<&SqlValue>) -> i64 {
    match value {
        Some(SqlValue::Int(v)) => *v,
        Some(SqlValue::UInt(v)) => *v as i64,
        other => text(other).and_then(|t| t.trim().parse().ok()).unwrap_or(0),
    }
}

/// id, item_name and interaction_type of these items_base rows.
pub async fn read_items(session: &SqlSession, database: &str, ids: &[i64]) -> Result<Vec<ItemRow>> {
    let db = quote(database);
    let mut rows = Vec::new();
    for chunk in ids.chunks(500) {
        let sql = format!("SELECT id, item_name, interaction_type FROM {db}.items_base WHERE id IN ({}) ORDER BY id", vec!["?"; chunk.len()].join(", "));
        for row in session.select(&sql, chunk.iter().map(|id| SqlValue::Int(*id)).collect()).await? {
            rows.push(ItemRow { id: int(row.first()), item_name: text(row.get(1)).unwrap_or_default(), interaction_type: text(row.get(2)) });
        }
    }
    Ok(rows)
}

/// The ids read per query of [`read_in_use`]: a window never returns more rows than the Manager's read limit.
pub const IN_USE_WINDOW: usize = 500;
const _: () = assert!(IN_USE_WINDOW <= crate::sql_session::MAX_QUERY_ROWS);

/// The queries that find which of these items_base ids any `items` row uses, one per window of ids.
pub fn in_use_statements(database: &str, ids: &[i64]) -> Vec<(String, Vec<SqlValue>)> {
    let db = quote(database);
    ids.chunks(IN_USE_WINDOW)
        .map(|chunk| {
            (
                format!("SELECT DISTINCT item_id FROM {db}.items WHERE item_id IN ({})", vec!["?"; chunk.len()].join(", ")),
                chunk.iter().map(|id| SqlValue::Int(*id)).collect(),
            )
        })
        .collect()
}

/// The items_base ids among `ids` that a furni placed in a room or in an inventory uses.
pub async fn read_in_use(session: &SqlSession, database: &str, ids: &[i64]) -> Result<BTreeSet<i64>> {
    let mut used = BTreeSet::new();
    for (sql, params) in in_use_statements(database, ids) {
        for row in session.select(&sql, params).await.map_err(|e| e.context("reading which furni are in use (items)"))? {
            used.insert(int(row.first()));
        }
    }
    Ok(used)
}

/// The changes split into the ones to write and the ones left alone because their furni is in use.
pub fn protect_in_use(changes: Vec<InteractionChange>, in_use: &BTreeSet<i64>) -> (Vec<InteractionChange>, Vec<InteractionChange>) {
    changes.into_iter().partition(|c| !in_use.contains(&c.item_id))
}

/// What the file changes in the catalogue; a file with no statements (a rip already merged) changes nothing. A merge
/// only creates pages and offers: a file that would change or delete one of the hotel's is refused.
pub fn catalogue_changes(current: &BTreeMap<Entity, Value>, sql: &str) -> std::result::Result<Vec<Change>, String> {
    if catalog_transfer::statements(sql)?.is_empty() {
        return Ok(Vec::new());
    }
    let target = catalog_transfer::target(current, sql)?;
    let changes = catalog_transfer::changes(current, &target);
    only_creations(&changes)?;
    Ok(changes)
}

/// Err when a change is not the creation of a new page or offer.
fn only_creations(changes: &[Change]) -> std::result::Result<(), String> {
    match changes.iter().find(|c| c.before.is_some()) {
        Some(c) => Err(format!(
            "a merge only adds pages and offers, but this file would {} the hotel's {} #{}",
            if c.after.is_some() { "change" } else { "delete" },
            if c.entity.page { "page" } else { "offer" },
            c.entity.id
        )),
        None => Ok(()),
    }
}

/// The preview of a merge: the catalogue as it was, what the file changes, the interactions changed.
#[derive(Debug, Clone)]
pub struct Preview {
    pub current: BTreeMap<Entity, Value>,
    pub changes: Vec<Change>,
    pub interactions: Vec<InteractionChange>,
    /// Interaction changes left out because their furni is in use (placed or in an inventory).
    pub protected: Vec<InteractionChange>,
    /// Furni of the rip whose bundle is not in the folder (their interaction is not checked).
    pub without_bundle: usize,
    /// The database has the catalogue history (so the merge can be undone).
    pub history: bool,
}

/// Reads the catalogue and the rip's furni, and works out the changes; nothing is written. `furniture`: the folder of
/// the owner's bundles (None: no interaction changes). A furni in use keeps its interaction.
pub async fn preview(session: &SqlSession, database: &str, sql: &str, items: &BTreeSet<i64>, furniture: Option<&Path>) -> Result<Preview> {
    let current = journal::capture_all(session, database).await?;
    let changes = catalogue_changes(&current, sql).map_err(ServerError)?;
    let (interactions, without_bundle) = match furniture {
        Some(folder) => {
            let rows = read_items(session, database, &items.iter().copied().collect::<Vec<_>>()).await?;
            let folder: PathBuf = folder.to_path_buf();
            tokio::task::spawn_blocking(move || {
                let missing = std::sync::atomic::AtomicUsize::new(0);
                let read = |name: &str| {
                    let bundle = furni_import::read_bundle_in(&folder, name);
                    if bundle.is_none() {
                        missing.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    }
                    bundle
                };
                let list = propose(&rows, &read);
                (list, missing.into_inner())
            })
            .await
            .map_err(|e| ServerError(e.to_string()))?
        }
        None => (Vec::new(), 0),
    };
    let ids: Vec<i64> = interactions.iter().map(|c| c.item_id).collect();
    let in_use = if ids.is_empty() { BTreeSet::new() } else { read_in_use(session, database, &ids).await? };
    let (interactions, protected) = protect_in_use(interactions, &in_use);
    let history = journal::has_history(session, database).await;
    Ok(Preview { current, changes, interactions, protected, without_bundle, history })
}

/// The record of the changes, as [`RECORD_TABLE`] keeps it.
pub fn record_json(changes: &[InteractionChange]) -> String {
    Value::Array(changes.iter().map(|c| json!({"id": c.item_id, "name": c.item_name, "before": c.before, "after": c.after})).collect()).to_string()
}

/// Reads a record back.
pub fn parse_record(text: &str) -> Vec<InteractionChange> {
    let Ok(Value::Array(list)) = serde_json::from_str::<Value>(text) else { return Vec::new() };
    list.iter()
        .filter_map(|v| {
            Some(InteractionChange {
                item_id: v.get("id")?.as_i64()?,
                item_name: v.get("name").and_then(Value::as_str).unwrap_or("").to_string(),
                before: v.get("before").and_then(Value::as_str).map(str::to_string),
                after: v.get("after")?.as_str()?.to_string(),
            })
        })
        .collect()
}

fn param(value: Option<&String>) -> SqlValue {
    value.map(|v| SqlValue::Text(v.clone())).unwrap_or(SqlValue::Null)
}

/// The UPDATEs of the interaction changes, each only while the row still holds the value it had and no `items` row
/// uses the furni (checked in the statement itself, so a furni placed after the last check is left alone too).
pub fn interaction_statements(database: &str, changes: &[InteractionChange]) -> Vec<(String, Vec<SqlValue>)> {
    let db = quote(database);
    changes
        .iter()
        .map(|c| {
            (
                format!(
                    "UPDATE {db}.items_base SET interaction_type = ? WHERE id = ? AND interaction_type <=> ? \
                     AND NOT EXISTS (SELECT 1 FROM {db}.items WHERE item_id = ?)"
                ),
                vec![SqlValue::Text(c.after.clone()), SqlValue::Int(c.item_id), param(c.before.as_ref()), SqlValue::Int(c.item_id)],
            )
        })
        .collect()
}

/// The interaction changes split by the rows their UPDATE changed (`changed`, one per change, in order): the ones
/// written and the ones left alone (the furni was taken into use, or changed, meanwhile).
pub fn written_interactions(changes: &[InteractionChange], changed: &[u64]) -> (Vec<InteractionChange>, Vec<InteractionChange>) {
    let (written, skipped): (Vec<_>, Vec<_>) = changes.iter().zip(changed.iter().copied().chain(std::iter::repeat(0))).partition(|(_, rows)| *rows > 0);
    (written.into_iter().map(|(c, _)| c.clone()).collect(), skipped.into_iter().map(|(c, _)| c.clone()).collect())
}

/// The statement that creates [`RECORD_TABLE`] when it is not there (before the transaction: DDL commits).
pub fn record_table_sql(database: &str) -> String {
    format!(
        "CREATE TABLE IF NOT EXISTS {}.{RECORD_TABLE} (id INT UNSIGNED NOT NULL AUTO_INCREMENT PRIMARY KEY, revision BIGINT NOT NULL, \
         changes_json LONGTEXT NOT NULL, undone TINYINT(1) NOT NULL DEFAULT 0, created_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP, \
         KEY revision (revision)) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4",
        quote(database)
    )
}

/// The record row, with the revision the history row of the same transaction got (it comes after it).
pub fn record_statement(database: &str, changes: &[InteractionChange]) -> (String, Vec<SqlValue>) {
    let db = quote(database);
    (
        format!("INSERT INTO {db}.{RECORD_TABLE} (revision, changes_json) SELECT revision, ? FROM {db}.catalog_manager_state WHERE singleton_id = 1"),
        vec![SqlValue::Text(record_json(changes))],
    )
}

/// The catalogue changes with their history row, then the interactions (last, one per change).
pub fn change_statements(database: &str, preview: &Preview, summary: &str) -> Vec<(String, Vec<SqlValue>)> {
    let mut statements = catalog_transfer::apply_statements(database, &preview.changes, preview.history.then_some(summary));
    statements.extend(interaction_statements(database, &preview.interactions));
    statements
}

/// The record of the interactions `written` (with the history only: there is nothing to undo with without it).
pub fn record_statements(database: &str, preview: &Preview, written: &[InteractionChange]) -> Vec<(String, Vec<SqlValue>)> {
    if preview.history && !written.is_empty() {
        vec![record_statement(database, written)]
    } else {
        Vec::new()
    }
}

/// Every statement of a merge whose interactions are all written, in order: the catalogue changes with their history
/// row, the interactions, the record.
pub fn apply_statements(database: &str, preview: &Preview, summary: &str) -> Vec<(String, Vec<SqlValue>)> {
    let mut statements = change_statements(database, preview, summary);
    statements.extend(record_statements(database, preview, &preview.interactions));
    statements
}

/// The interactions that are no longer as `expect` says (`after`: as the merge left them; else as before it).
fn moved_on(changes: &[InteractionChange], now: &[ItemRow], after: bool) -> Option<String> {
    let now: HashMap<i64, Option<&str>> = now.iter().map(|r| (r.id, r.interaction_type.as_deref())).collect();
    changes.iter().find_map(|c| {
        let expected = if after { Some(c.after.as_str()) } else { c.before.as_deref() };
        let value = now.get(&c.item_id).copied().flatten();
        (value != expected).then(|| format!("items_base #{} ({}) is now '{}'", c.item_id, c.item_name, value.unwrap_or("NULL")))
    })
}

/// Writes the previewed merge in one transaction, when the catalogue and the furni are still as at the preview.
/// Returns the interaction changes left alone because their furni was taken into use (or changed) at the last moment;
/// only the ones written are recorded for undo.
pub async fn apply(session: &SqlSession, database: &str, preview: &Preview, summary: &str) -> Result<Vec<InteractionChange>> {
    only_creations(&preview.changes).map_err(ServerError)?;
    if journal::capture_all(session, database).await? != preview.current {
        return Err(ServerError("The catalogue changed since the preview: preview the merge again.".into()).into());
    }
    if !preview.interactions.is_empty() {
        let ids: Vec<i64> = preview.interactions.iter().map(|c| c.item_id).collect();
        if let Some(problem) = moved_on(&preview.interactions, &read_items(session, database, &ids).await?, false) {
            return Err(ServerError(format!("A furni changed since the preview ({problem}): preview the merge again.")).into());
        }
        if let Some(id) = read_in_use(session, database, &ids).await?.first() {
            return Err(ServerError(format!("items_base #{id} is in use since the preview (placed or in an inventory): preview the merge again.")).into());
        }
        if preview.history {
            if let Err(error) = session.execute(&[(record_table_sql(database), Vec::new())]).await {
                return Err(record_table_error(error));
            }
        }
    }
    let statements = change_statements(database, preview, summary);
    let first = statements.len() - preview.interactions.len();
    let record = |changed: &[u64]| {
        let (written, _) = written_interactions(&preview.interactions, &changed[first..]);
        record_statements(database, preview, &written)
    };
    let changed = session.execute_then(&statements, &record).await?;
    Ok(written_interactions(&preview.interactions, &changed[first..]).1)
}

/// The error of creating [`RECORD_TABLE`], said plainly when the MariaDB account may not create tables.
fn record_table_error(error: anyhow::Error) -> anyhow::Error {
    let denied = matches!(crate::sql_session::server_error_code(&error), Some(1142 | 1044)) || format!("{error:#}").contains("command denied");
    if denied {
        return ServerError(format!(
            "The MariaDB account may not create the table {RECORD_TABLE}, which keeps the old furni interactions so the merge can be undone \
             (it needs the CREATE privilege on the hotel database). Log in to MariaDB with an account that may create tables, or untick \
             \"Also fix interactions\" to merge without changing interactions. Nothing was written. ({error:#})"
        ))
        .into();
    }
    error.context(format!("creating {RECORD_TABLE}"))
}

/// The min_rank a separate branch's root gets when its ranks cannot be read (Arcturus' administrator).
pub const FALLBACK_RANK: i64 = 7;

/// The rank a separate branch's root is hidden behind: the hotel's highest (true), else [`FALLBACK_RANK`] (false).
pub fn staff_rank(ranks: &[crate::players_admin::Rank]) -> (i64, bool) {
    match ranks.iter().map(|r| r.id).max() {
        Some(rank) if rank >= 1 => (rank, true),
        _ => (FALLBACK_RANK, false),
    }
}

/// The backup made before a merge: the files on the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeBackup {
    /// The catalogue tables, as a catalogue backup (rolled back from the Backups tab).
    pub catalogue: String,
    /// items_base, on its own (a catalogue rollback must not put the furni back).
    pub items_base: String,
}

const MERGE_BACKUP: &str = r#"set -o pipefail
{{DatabaseName}}
client=$(command -v mariadb || command -v mysql) || fail "Neither mariadb nor mysql (the MariaDB client) is installed on this server."
dump=$(command -v mariadb-dump || command -v mysqldump) || fail "Neither mariadb-dump nor mysqldump is installed on this server."
"$client" -N "$db" -e 'SELECT 1' >/dev/null 2>&1 || fail "Database $db does not exist or MariaDB does not run."
install -d -m 700 {{Folder}}
tables=
for t in {{Tables}}; do
  [ "$("$client" -N -e "SELECT COUNT(*) FROM information_schema.tables WHERE table_schema = '$db' AND table_name = '$t'")" = 1 ] && tables="$tables $t"
done
[ -n "$tables" ] || fail "No catalogue tables in $db."
stamp=$(date +%Y%m%d-%H%M%S)
file={{Folder}}/$db-catalogue-$stamp-before-merge.sql.gz
items={{Folder}}/$db-items_base-$stamp-before-merge.sql.gz
umask 077
# Both files or none: a catalogue file without its items_base must not look like a whole backup.
drop() { rm -f "$file" "$items"; fail "$1"; }
"$dump" --single-transaction --quick --hex-blob --add-drop-table "$db" $tables | gzip -6 > "$file" || drop "The dump of the catalogue stopped (see above)."
gzip -t "$file" || drop "The catalogue backup was damaged and is removed."
"$dump" --single-transaction --quick --hex-blob --add-drop-table "$db" items_base | gzip -6 > "$items" || drop "The dump of items_base stopped (see above)."
gzip -t "$items" || drop "The items_base backup was damaged and is removed."
echo "FILE=$file"
echo "ITEMS=$items"
"#;

/// The script that dumps the catalogue tables that exist and items_base to two files in the catalogue backups folder
/// and prints `FILE=` and `ITEMS=` with their paths.
pub fn backup_script() -> String {
    crate::script::fill(
        MERGE_BACKUP,
        &[
            ("DatabaseName", &crate::server_tools::database_name()),
            ("Folder", &crate::server::shell_quote(&crate::catalog_admin::backup_folder())),
            ("Tables", &crate::catalog_admin::BACKUP_TABLES.join(" ")),
        ],
    )
}

/// The backup's files from the script's output: both, or None.
pub fn parse_backup(output: &str) -> Option<MergeBackup> {
    let value = |key: &str| output.lines().find_map(|l| l.trim().strip_prefix(key)).map(str::trim).filter(|v| !v.is_empty()).map(str::to_string);
    Some(MergeBackup { catalogue: value("FILE=")?, items_base: value("ITEMS=")? })
}

/// Backs up the catalogue and items_base on the server before a merge.
pub async fn backup(server: &dyn Server) -> Result<MergeBackup> {
    let result = server.run_as_root(&crate::script::with_prelude(&backup_script())).await?;
    if !result.succeeded() {
        let reason = result.output.lines().find_map(|l| l.strip_prefix("ERROR: ")).map(str::to_string).unwrap_or_else(|| result.error.trim().to_string());
        return Err(ServerError(format!("The backup before the merge failed: {reason}")).into());
    }
    parse_backup(&result.output).ok_or_else(|| ServerError("The backup before the merge did not say its files.".into()).into())
}

/// Whether a merge may be written: something must undo it, the catalogue history or the backup just made (`backup`:
/// its files, or why it failed).
pub fn may_apply(history: bool, backup: &std::result::Result<MergeBackup, String>) -> std::result::Result<(), String> {
    match backup {
        Err(problem) if !history => Err(format!(
            "this database has no catalogue history and the backup failed ({problem}), so nothing could undo the merge. Nothing was written."
        )),
        _ => Ok(()),
    }
}

/// The bundle names in a listing of file names: `chair.nitro` and `chair.hab` give `chair`; other files none.
pub fn bundle_names(listing: &str) -> HashSet<String> {
    listing
        .lines()
        .map(str::trim)
        .filter_map(|name| name.strip_suffix(".nitro").or_else(|| name.strip_suffix(".hab")))
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .collect()
}

/// The bundles (.nitro / .hab) in the server's gamedata furniture folder, by name as on disk (the web server is
/// case-sensitive).
pub async fn furniture_bundles(server: &dyn Server) -> Result<HashSet<String>> {
    let script = format!(
        "d={}
[ -d \"$d\" ] || {{ echo \"$d does not exist\" >&2; exit 1; }}
find \"$d\" -maxdepth 1 -type f \\( -name '*.nitro' -o -name '*.hab' \\) -printf '%f\\n'
",
        crate::server::shell_quote(&crate::octane::gamedata_path("furniture"))
    );
    let output = crate::script::root_output(server, &script, "Listing the server's furniture bundles failed").await?;
    Ok(bundle_names(&output))
}

/// The interaction records not undone yet, by history revision: none when the table is not there (MariaDB 1146, no
/// merge changed interactions yet); any other error is returned (then nothing may be undone: an undo without the
/// record would leave the interactions behind).
pub async fn records(session: &SqlSession, database: &str) -> Result<BTreeMap<i64, Vec<InteractionChange>>> {
    let sql = format!("SELECT revision, changes_json FROM {}.{RECORD_TABLE} WHERE undone = 0", quote(database));
    let rows = match session.select(&sql, Vec::new()).await {
        Ok(rows) => rows,
        Err(error) if crate::sql_session::server_error_code(&error) == Some(1146) => return Ok(BTreeMap::new()),
        Err(error) => return Err(error.context(format!("reading {RECORD_TABLE}"))),
    };
    Ok(rows.iter().map(|r| (int(r.first()), parse_record(&text(r.get(1)).unwrap_or_default()))).filter(|(_, c)| !c.is_empty()).collect())
}

/// What an undo of an operation (with its interaction record) can do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UndoPlan {
    /// Pages, offers and interactions back.
    Whole,
    /// The pages and offers are already back as they were (undone in Octane's Catalog Studio): only the interactions.
    InteractionsOnly,
    /// Why it cannot be undone.
    Blocked(String),
}

/// The undo plan from the operation's entries as they are `now`, and its furni as they are `items`.
pub fn plan_undo(operation: &Operation, now: &BTreeMap<Entity, Option<Value>>, interactions: &[InteractionChange], items: &[ItemRow]) -> UndoPlan {
    let mut last: BTreeMap<Entity, (Option<Value>, Option<Value>)> = BTreeMap::new();
    for change in &operation.entries {
        let entry = last.entry(change.entity).or_insert((change.before.clone(), None));
        entry.1 = change.after.clone();
    }
    let state = |e: &Entity| now.get(e).and_then(Option::as_ref);
    let as_left = last.iter().all(|(e, (_, after))| journal::still_as_left(after.as_ref(), state(e)));
    let back = !last.is_empty() && last.iter().all(|(e, (before, _))| journal::still_as_left(before.as_ref(), state(e)));
    if let Some(problem) = moved_on(interactions, items, true) {
        return UndoPlan::Blocked(format!("{problem}, not what the merge wrote: change it back by hand first."));
    }
    if as_left {
        UndoPlan::Whole
    } else if back && !interactions.is_empty() {
        UndoPlan::InteractionsOnly
    } else {
        let changed = last.iter().find(|(e, (_, after))| !journal::still_as_left(after.as_ref(), state(e))).map(|(e, _)| *e);
        let what = changed.map(|e| format!("{} #{}", if e.page { "Page" } else { "Offer" }, e.id)).unwrap_or_default();
        UndoPlan::Blocked(format!("{what} was changed after this operation: undo that first, or change it back by hand."))
    }
}

/// What an undo of the operation can do now.
pub async fn undo_plan(session: &SqlSession, database: &str, operation: &Operation, interactions: &[InteractionChange]) -> Result<UndoPlan> {
    let entities: Vec<Entity> = operation.entries.iter().map(|c| c.entity).collect::<BTreeSet<_>>().into_iter().collect();
    let now = if entities.is_empty() {
        BTreeMap::new()
    } else {
        match journal::capture(session, database, &entities).await {
            Some(now) => now,
            None => return Ok(UndoPlan::Blocked("The catalogue's history cannot be read.".into())),
        }
    };
    let ids: Vec<i64> = interactions.iter().map(|c| c.item_id).collect();
    let items = if ids.is_empty() { Vec::new() } else { read_items(session, database, &ids).await? };
    Ok(plan_undo(operation, &now, interactions, &items))
}

/// The statements that undo the operation and its interaction changes in one transaction; with
/// [`UndoPlan::InteractionsOnly`] only the interactions (the pages and offers are back already).
pub fn undo_statements(database: &str, operation: &Operation, interactions: &[InteractionChange], plan: &UndoPlan) -> Vec<(String, Vec<SqlValue>)> {
    let db = quote(database);
    let mut statements: Vec<(String, Vec<SqlValue>)> = interactions
        .iter()
        .map(|c| {
            (
                format!("UPDATE {db}.items_base SET interaction_type = ? WHERE id = ? AND interaction_type = ?"),
                vec![param(c.before.as_ref()), SqlValue::Int(c.item_id), SqlValue::Text(c.after.clone())],
            )
        })
        .collect();
    if !interactions.is_empty() {
        statements.push((format!("UPDATE {db}.{RECORD_TABLE} SET undone = 1 WHERE revision = ?"), vec![SqlValue::Int(operation.revision)]));
    }
    if *plan == UndoPlan::Whole {
        statements.extend(journal::undo_statements(database, operation));
    }
    statements
}

/// Undoes the operation and its interaction changes as `plan` ([`undo_plan`]) says; a blocked plan writes nothing.
pub async fn undo(session: &SqlSession, database: &str, operation: &Operation, interactions: &[InteractionChange], plan: &UndoPlan) -> Result<()> {
    if let UndoPlan::Blocked(problem) = plan {
        return Err(ServerError(problem.clone()).into());
    }
    session.execute(&undo_statements(database, operation, interactions, plan)).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: i64, name: &str, interaction: Option<&str>) -> ItemRow {
        ItemRow { id, item_name: name.into(), interaction_type: interaction.map(str::to_string) }
    }

    fn bundle(interaction: Option<&'static str>) -> Bundle {
        Bundle { width: 1.0, length: 1.0, height: 1.0, modes: 2, multiheight: None, interaction }
    }

    fn bundles(name: &str) -> Option<Bundle> {
        match name {
            "dice_master" => Some(bundle(Some("dice"))),
            "trophy_gold" => Some(bundle(Some("trophy"))),
            "chair_plain" => Some(bundle(None)),
            _ => None,
        }
    }

    #[test]
    fn interactions_change_only_where_default() {
        let rows = [
            row(1, "dice_master", Some("default")),
            row(2, "dice_master*2", Some("")),
            row(3, "trophy_gold", None),
            row(4, "dice_master*3", Some("wf_trg_state_changed")),
            row(5, "trophy_gold*1", Some("trophy")),
            row(6, "chair_plain", Some("default")),
            row(7, "not_in_folder", Some("default")),
            row(8, "DICE_MASTER*4", Some("DEFAULT")),
        ];
        let reads = std::cell::Cell::new(0);
        let read = |name: &str| {
            reads.set(reads.get() + 1);
            bundles(&name.to_lowercase())
        };
        let found = propose(&rows, &read);
        let ids: Vec<(i64, &str)> = found.iter().map(|c| (c.item_id, c.after.as_str())).collect();
        // A specific type (4) is never replaced, not even downgraded; 'default' in the bundle (6) changes nothing.
        assert_eq!(ids, vec![(1, "dice"), (2, "dice"), (3, "trophy"), (8, "dice")]);
        assert_eq!(found[2].before, None);
        assert_eq!(found[1].before.as_deref(), Some(""));
        assert_eq!(reads.get(), 4, "one read per bundle: dice_master, trophy_gold, chair_plain, not_in_folder");
    }

    #[test]
    fn records_read_back_and_undo_restores_the_old_values() {
        let changes = vec![
            InteractionChange { item_id: 1, item_name: "dice_master".into(), before: Some("default".into()), after: "dice".into() },
            InteractionChange { item_id: 3, item_name: "trophy_gold".into(), before: None, after: "trophy".into() },
        ];
        assert_eq!(parse_record(&record_json(&changes)), changes);

        let preview = Preview { current: BTreeMap::new(), changes: Vec::new(), interactions: changes.clone(), protected: Vec::new(), without_bundle: 0, history: true };
        let statements = apply_statements("hotel", &preview, "All-in-1 Manager: merge");
        let updates: Vec<&(String, Vec<SqlValue>)> = statements.iter().filter(|(s, _)| s.contains("items_base")).collect();
        assert_eq!(updates.len(), 2);
        assert_eq!(updates[0].1, vec![SqlValue::Text("dice".into()), SqlValue::Int(1), SqlValue::Text("default".into()), SqlValue::Int(1)]);
        assert_eq!(updates[1].1[2], SqlValue::Null, "a NULL before is matched with <=>");
        // The record comes after the history row, so it gets that row's revision.
        let history = statements.iter().position(|(s, _)| s.contains("catalog_manager_history")).unwrap();
        let record = statements.iter().position(|(s, _)| s.contains(RECORD_TABLE)).unwrap();
        assert!(history < record);
        // Without the history there is nothing to undo with: no record.
        let without = Preview { history: false, ..preview.clone() };
        assert!(!apply_statements("hotel", &without, "x").iter().any(|(s, _)| s.contains(RECORD_TABLE) || s.contains("catalog_manager_history")));

        let operation = Operation { id: 9, revision: 41, actor: String::new(), summary: "merge".into(), source: "SQL".into(), created_at: String::new(), entries: Vec::new() };
        let undo = undo_statements("hotel", &operation, &changes, &UndoPlan::Whole);
        assert_eq!(undo[0].0, "UPDATE `hotel`.items_base SET interaction_type = ? WHERE id = ? AND interaction_type = ?");
        assert_eq!(undo[0].1, vec![SqlValue::Text("default".into()), SqlValue::Int(1), SqlValue::Text("dice".into())]);
        assert_eq!(undo[1].1[0], SqlValue::Null, "back to NULL");
        assert!(undo[2].0.contains("SET undone = 1") && undo[2].1 == vec![SqlValue::Int(41)]);
        assert!(undo.iter().any(|(s, _)| s.contains("'UNDO'")), "recorded as an undo in the history");

        // Undo only while items_base holds what the merge wrote.
        assert_eq!(moved_on(&changes, &[row(1, "dice_master", Some("dice")), row(3, "trophy_gold", Some("trophy"))], true), None);
        assert!(moved_on(&changes, &[row(1, "dice_master", Some("dice")), row(3, "trophy_gold", Some("default"))], true).unwrap().contains("#3"));
        // Apply only while it holds what the preview read.
        assert_eq!(moved_on(&changes, &[row(1, "dice_master", Some("default")), row(3, "trophy_gold", None)], false), None);
    }

    #[test]
    fn a_rip_already_merged_changes_nothing() {
        let file = "-- Catalog Studio restricted SQL export.\n-- skipped: NORMAL offer 1 'x' on page 2: page 7 already sells items_base 5\n";
        assert_eq!(catalogue_changes(&BTreeMap::new(), file).unwrap(), Vec::new());
        assert!(catalogue_changes(&BTreeMap::new(), "DROP TABLE x").is_err());
    }

    fn snapshot(caption: &str) -> Value {
        json!({"catalogType": "NORMAL", "pageId": 7, "parentId": -1, "caption": caption})
    }

    #[test]
    fn a_missing_create_privilege_is_said_plainly() {
        let error = record_table_error(anyhow::anyhow!("ERROR 1142 (42000): CREATE command denied to user 'hotel'@'localhost' for table 'aio_manager_items_history'"));
        let text = format!("{error:#}");
        assert!(text.contains("CREATE privilege") && text.contains("Nothing was written") && text.contains("Also fix interactions"), "{text}");
        let other = format!("{:#}", record_table_error(anyhow::anyhow!("lost connection")));
        assert!(!other.contains("CREATE privilege") && other.contains("creating aio_manager_items_history"), "{other}");
    }

    #[test]
    fn a_merge_never_changes_or_deletes_the_hotels_rows() {
        let page = Entity { builders: false, page: true, id: 7 };
        let current = BTreeMap::from([(page, snapshot("Mine"))]);
        let error = catalogue_changes(&current, "UPDATE catalog_pages SET caption = 'Theirs' WHERE id = 7").unwrap_err();
        assert!(error.contains("would change the hotel's page #7"), "{error}");
        assert!(catalogue_changes(&current, "DELETE FROM catalog_pages WHERE id = 7").unwrap_err().contains("delete"));
        assert_eq!(catalogue_changes(&current, "INSERT INTO catalog_pages (id, caption) VALUES (8, 'New')").unwrap().len(), 1);
    }

    #[test]
    fn undo_after_octane_undid_the_pages_puts_back_the_interactions_only() {
        let page = Entity { builders: false, page: true, id: 8 };
        let operation = Operation {
            id: 9,
            revision: 41,
            actor: String::new(),
            summary: "merge".into(),
            source: "SQL".into(),
            created_at: String::new(),
            entries: vec![Change { entity: page, operation: "CREATE".into(), before: None, after: Some(snapshot("New")) }],
        };
        let changes = vec![InteractionChange { item_id: 1, item_name: "dice_master".into(), before: Some("default".into()), after: "dice".into() }];
        let merged = [row(1, "dice_master", Some("dice"))];
        let still = BTreeMap::from([(page, Some(snapshot("New")))]);
        let gone = BTreeMap::from([(page, None)]);
        let edited = BTreeMap::from([(page, Some(snapshot("Edited")))]);
        assert_eq!(plan_undo(&operation, &still, &changes, &merged), UndoPlan::Whole);
        // Octane undid the pages: the interactions alone go back, without another catalogue undo.
        let only = plan_undo(&operation, &gone, &changes, &merged);
        assert_eq!(only, UndoPlan::InteractionsOnly);
        let statements = undo_statements("hotel", &operation, &changes, &only);
        assert_eq!(statements.len(), 2, "{statements:?}");
        assert!(statements[0].0.contains("items_base") && statements[1].0.contains("SET undone = 1"));
        // Pages changed since, or a furni no longer as the merge left it: nothing.
        assert!(matches!(plan_undo(&operation, &edited, &changes, &merged), UndoPlan::Blocked(p) if p.contains("Page #8")));
        assert!(matches!(plan_undo(&operation, &still, &changes, &[row(1, "dice_master", Some("wf_x"))]), UndoPlan::Blocked(p) if p.contains("#1")));
        // Without interactions an operation already undone is not "undone" again.
        assert!(matches!(plan_undo(&operation, &gone, &[], &[]), UndoPlan::Blocked(_)));
    }

    #[test]
    fn furni_in_use_keep_their_interaction() {
        let change = |id: i64| InteractionChange { item_id: id, item_name: format!("furni_{id}"), before: Some("default".into()), after: "dice".into() };
        let in_use = BTreeSet::from([2, 4]);
        let (kept, protected) = protect_in_use(vec![change(1), change(2), change(3), change(4)], &in_use);
        assert_eq!(kept.iter().map(|c| c.item_id).collect::<Vec<_>>(), vec![1, 3]);
        assert_eq!(protected.iter().map(|c| c.item_id).collect::<Vec<_>>(), vec![2, 4], "listed as skipped: furni in use");
        // Nothing protected writes nothing for them.
        let preview = Preview { current: BTreeMap::new(), changes: Vec::new(), interactions: kept, protected, without_bundle: 0, history: false };
        let written: Vec<i64> = apply_statements("hotel", &preview, "x")
            .iter()
            .filter(|(s, _)| s.contains("items_base"))
            .map(|(_, p)| match p[1] { SqlValue::Int(id) => id, _ => 0 })
            .collect();
        assert_eq!(written, vec![1, 3]);
    }

    #[test]
    fn an_interaction_update_never_touches_a_furni_in_use() {
        let change = InteractionChange { item_id: 7, item_name: "dice_master".into(), before: None, after: "dice".into() };
        let (sql, params) = &interaction_statements("hotel", std::slice::from_ref(&change))[0];
        assert!(sql.contains("AND NOT EXISTS (SELECT 1 FROM `hotel`.items WHERE item_id = ?)"), "{sql}");
        assert_eq!(params.last(), Some(&SqlValue::Int(7)));
        // A furni placed between the check and the write: its UPDATE changes no row, so it is reported and not recorded.
        let other = InteractionChange { item_id: 8, ..change.clone() };
        let (written, skipped) = written_interactions(&[change.clone(), other.clone()], &[1, 0]);
        assert_eq!((written, skipped.clone()), (vec![change.clone()], vec![other.clone()]));
        let preview = Preview { current: BTreeMap::new(), changes: Vec::new(), interactions: vec![change.clone(), other], protected: Vec::new(), without_bundle: 0, history: true };
        let record = record_statements("hotel", &preview, std::slice::from_ref(&change));
        assert_eq!(record.len(), 1);
        assert_eq!(parse_record(match &record[0].1[0] { SqlValue::Text(t) => t, _ => "" }), vec![change]);
        assert!(record_statements("hotel", &preview, &[]).is_empty(), "nothing written, nothing recorded");
    }

    #[test]
    fn in_use_is_read_in_windows() {
        let ids: Vec<i64> = (1..=1_200).collect();
        let statements = in_use_statements("hotel", &ids);
        assert_eq!(statements.len(), 3);
        assert!(statements[0].0.starts_with("SELECT DISTINCT item_id FROM `hotel`.items WHERE item_id IN (?"), "{}", statements[0].0);
        assert_eq!(statements[0].1.len(), 500);
        assert_eq!(statements[2].1.len(), 200);
        assert!(in_use_statements("hotel", &[]).is_empty());
    }

    #[test]
    fn apply_needs_a_backup_or_the_history() {
        let backup = MergeBackup { catalogue: "/root/backups/catalogue/hotel-catalogue-x-before-merge.sql.gz".into(), items_base: "/root/backups/catalogue/hotel-items_base-x-before-merge.sql.gz".into() };
        assert!(may_apply(false, &Err("mariadb-dump: command not found".into())).unwrap_err().contains("Nothing was written"));
        assert_eq!(may_apply(false, &Ok(backup.clone())), Ok(()));
        assert_eq!(may_apply(true, &Err("no SSH".into())), Ok(()), "the history undoes it");
        assert_eq!(may_apply(true, &Ok(backup)), Ok(()));
    }

    #[test]
    fn a_separate_branch_is_hidden_behind_the_highest_rank() {
        let rank = |id: i64| crate::players_admin::Rank { id, name: format!("rank {id}") };
        assert_eq!(staff_rank(&[rank(1), rank(9), rank(4)]), (9, true));
        // No ranks could be read: 7 (Arcturus' administrator), and the preview says so.
        assert_eq!(staff_rank(&[]), (FALLBACK_RANK, false));
        assert_eq!(FALLBACK_RANK, 7);
    }

    #[test]
    fn bundle_names_are_the_file_names_without_extension() {
        let names = bundle_names("chair.nitro\nLeet_Sofa.hab\nreadme.txt\n.nitro\n");
        assert_eq!(names, HashSet::from(["chair".to_string(), "Leet_Sofa".to_string()]));
    }

    #[test]
    fn the_backup_holds_the_catalogue_and_items_base() {
        let script = backup_script();
        for table in ["catalog_pages", "catalog_items", "catalog_pages_bc", "catalog_items_bc"] {
            assert!(script.contains(table), "{table}");
        }
        assert!(script.contains("items_base") && script.contains("before-merge"), "{script}");
        // mysqldump / mysql where the MariaDB names are missing; a broken half is never left behind.
        assert!(script.contains("command -v mariadb-dump || command -v mysqldump") && script.contains("command -v mariadb || command -v mysql"), "{script}");
        assert!(script.contains(r#"rm -f "$file" "$items""#), "{script}");
        assert!(!script.contains("\nmariadb-dump "), "the dump goes through $dump: {script}");
        let output = "> dump\nFILE=/root/backups/catalogue/hotel-catalogue-1-before-merge.sql.gz\nITEMS=/root/backups/catalogue/hotel-items_base-1-before-merge.sql.gz\n";
        let backup = parse_backup(output).unwrap();
        assert!(backup.catalogue.ends_with("catalogue-1-before-merge.sql.gz") && backup.items_base.contains("items_base"));
        assert_eq!(parse_backup("FILE=/x.sql.gz\n"), None, "both files or none");
    }
}
