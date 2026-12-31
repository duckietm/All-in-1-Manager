//! The emulator's own settings (`emulator_settings`: `key`, `value`, `comment`), the whole table as the hotel has it.
//!
//! Other windows each name the handful of keys they need (the hotel view's widgets, the currencies), which leaves
//! every key a newer Polaris adds out of the manager until someone writes it down here too. This module names none:
//! it reads the rows the hotel really has, so a key an emulator update brings is in the window the next time it is
//! opened, and a key the hotel does not have cannot be edited into a row the emulator never reads.
//!
//! The emulator reads these settings when it starts; `:update_config` (sent over RCON `executecommand` as an online
//! staff player, like the hotel view's own reload) makes it read again the ones it can pick up while it runs. The
//! others wait for a restart, which the window says.

use crate::rcon::{self, Answer};
use crate::server::{Result, Server};
use crate::sql_session::{quote, SqlSession, SqlValue};

/// The command that makes the emulator read its settings again (`commands.keys.cmd_update_config`).
pub const RELOAD_COMMAND: &str = ":update_config";

/// The longest value the column holds (`TEXT`); a longer one is refused before it reaches the database.
pub const VALUE_MAX: usize = 65_535;

/// One row of `emulator_settings`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Setting {
    pub key: String,
    pub value: String,
    /// What the emulator's own seed says the key is for; often empty.
    pub comment: String,
}

impl Setting {
    /// The part before the first dot (`hotel.marketplace.enabled` -> `hotel`), which groups the keys in the window.
    /// A key without a dot is its own group, under its whole name.
    pub fn group(&self) -> &str {
        self.key.split('.').next().unwrap_or(&self.key)
    }
}

pub fn settings_sql(database: &str) -> String {
    format!("SELECT `key`, `value`, COALESCE(`comment`, '') FROM {}.`emulator_settings` ORDER BY `key`", quote(database))
}

pub fn save_sql(database: &str) -> String {
    format!("UPDATE {}.`emulator_settings` SET `value` = ? WHERE `key` = ?", quote(database))
}

fn cell(value: Option<&SqlValue>) -> String {
    match value {
        Some(SqlValue::Int(v)) => v.to_string(),
        Some(SqlValue::UInt(v)) => v.to_string(),
        Some(SqlValue::Text(t)) | Some(SqlValue::Decimal(t)) => t.clone(),
        Some(SqlValue::Bytes(b)) => String::from_utf8_lossy(b).into_owned(),
        _ => String::new(),
    }
}

pub fn setting_from(row: &[SqlValue]) -> Setting {
    Setting { key: cell(row.first()), value: cell(row.get(1)), comment: cell(row.get(2)) }
}

/// The groups in the order the window lists them, each with how many keys it holds.
pub fn groups(settings: &[Setting]) -> Vec<(String, usize)> {
    // Counted in a sorted map, not by searching a list once per setting (the window does this every frame).
    let mut groups: std::collections::BTreeMap<&str, usize> = std::collections::BTreeMap::new();
    for setting in settings {
        *groups.entry(setting.group()).or_default() += 1;
    }
    groups.into_iter().map(|(name, count)| (name.to_string(), count)).collect()
}

/// The index of each setting of one group, or of every group when it is None, that holds `search` in its key, value
/// or comment. Indexes, not the settings themselves: the window draws these rows every frame and keeps its edits in a
/// list of the same order, which it would otherwise have to search through once per row.
pub fn matching(settings: &[Setting], group: Option<&str>, search: &str) -> Vec<usize> {
    let search = search.trim().to_lowercase();
    settings
        .iter()
        .enumerate()
        .filter(|(_, setting)| group.is_none_or(|name| setting.group() == name))
        .filter(|(_, setting)| {
            search.is_empty()
                || setting.key.to_lowercase().contains(&search)
                || setting.value.to_lowercase().contains(&search)
                || setting.comment.to_lowercase().contains(&search)
        })
        .map(|(index, _)| index)
        .collect()
}

/// Why the value cannot be saved, or None. The emulator reads every setting as text and parses it itself, so the
/// only thing the window can tell is what the column cannot hold.
pub fn problem(value: &str) -> Option<String> {
    if value.chars().count() > VALUE_MAX {
        return Some(format!("At most {VALUE_MAX} characters."));
    }
    None
}

/// The last word of a key that, together with a stored 0 or 1, makes the setting a switch.
///
/// Both halves are needed, and that is the whole point. Of the 155 keys Polaris' own migrations seed, 69 hold 0 or
/// 1, and they are not all switches: `new_user_credits`, `recycler.ducket_cost`, `marketplace.tokens.price`,
/// `wheel.free_spins_per_day` and `gamecenter.snowwar.pve.players.min` are amounts that happen to sit at 0 or 1. A
/// tick box for those would turn "how many credits a new user gets" into a switch and write 0 or 1 where a number
/// belongs, so a guess from the value alone is not allowed. The words here are the ones that mean a switch and
/// nothing else; no key Polaris seeds with a number other than 0 or 1 ends in any of them. A switch this list does
/// not know (`smtp.use_tls`, `debug_sso`) simply keeps its text box, which costs nothing.
const SWITCH_WORDS: [&str; 10] = ["enabled", "disabled", "active", "allowed", "required", "visible", "shown", "enable", "disable", "useimage"];

/// What a value looks like, which is what the window offers to edit it with and what it holds a new value to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// 0 or 1, under a key whose last word means a switch.
    Switch,
    /// A whole number, including one that is 0 or 1 under any other key.
    Number,
    Text,
}

/// The shape of a setting as it stands in the hotel's own table. The stored value is the only evidence there is:
/// the emulator publishes no type for a key, so what a hotel already has is what a new value is measured against.
pub fn shape(key: &str, value: &str) -> Shape {
    let last = key.rsplit('.').next().unwrap_or(key);
    if (value == "0" || value == "1") && SWITCH_WORDS.contains(&last) {
        return Shape::Switch;
    }
    if !value.is_empty() && value.strip_prefix('-').unwrap_or(value).chars().all(|c| c.is_ascii_digit()) {
        return Shape::Number;
    }
    Shape::Text
}

/// What is odd about a new value next to the one the hotel has, or None. It warns and never refuses: the emulator,
/// not this window, decides what it accepts, and a hotel may well have a reason to put text where a number was.
pub fn doubt(key: &str, stored: &str, value: &str) -> Option<String> {
    match shape(key, stored) {
        Shape::Switch if value != "0" && value != "1" => Some(format!("This setting was {stored}; the emulator reads it as 0 or 1.")),
        Shape::Number if shape(key, value) != Shape::Number => {
            Some(format!("This setting was the number {stored}, and the new value is not a number."))
        }
        _ => None,
    }
}

pub async fn load(session: &SqlSession, database: &str) -> Result<Vec<Setting>> {
    let rows = session.select(&settings_sql(database), Vec::new()).await?;
    Ok(rows.iter().map(|row| setting_from(row)).collect())
}

/// Writes one setting. Returns how many rows changed: 0 when the hotel has no such key, which the window reports
/// rather than adding a key the emulator would never read.
pub async fn save(session: &SqlSession, database: &str, key: &str, value: &str) -> Result<u64> {
    let statement = (save_sql(database), vec![SqlValue::Text(value.trim().to_string()), SqlValue::Text(key.to_string())]);
    Ok(session.execute(&[statement]).await?.0)
}

/// The RCON request that runs [`RELOAD_COMMAND`] as the staff player with this id.
pub fn reload_request(user_id: i64) -> String {
    rcon::request("executecommand", serde_json::json!({ "user_id": user_id, "command": RELOAD_COMMAND }))
}

pub async fn reload(server: &dyn Server, user_id: i64) -> Result<Answer> {
    rcon::send(server, &reload_request(user_id)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setting(key: &str, value: &str) -> Setting {
        Setting { key: key.into(), value: value.into(), comment: String::new() }
    }

    #[test]
    fn statements_read_the_whole_table_and_write_one_row() {
        assert!(settings_sql("hotel").contains("`hotel`.`emulator_settings`"));
        // No key is named: a setting a newer emulator adds is read without the manager knowing about it.
        assert!(!settings_sql("hotel").contains("WHERE"));
        assert!(settings_sql("ho`tel").contains("`ho``tel`"));
        assert_eq!(save_sql("hotel").matches('?').count(), 2);
    }

    #[test]
    fn a_key_belongs_to_the_group_before_its_first_dot() {
        assert_eq!(setting("hotel.marketplace.private.enabled", "1").group(), "hotel");
        assert_eq!(setting("gamecenter.snowwar.pve.enabled", "1").group(), "gamecenter");
        assert_eq!(setting("debug", "0").group(), "debug");
        assert_eq!(setting("", "").group(), "");
    }

    #[test]
    fn a_switch_needs_both_the_value_and_the_word() {
        // Real keys Polaris seeds, with the values it seeds them with.
        assert_eq!(shape("hotel.maintenance.enabled", "0"), Shape::Switch);
        assert_eq!(shape("bubblealerts.notif_friendonline.useimage", "1"), Shape::Switch);
        // Amounts that sit at 0 or 1 stay numbers: a tick box here would write a switch over a quantity.
        assert_eq!(shape("new_user_credits", "0"), Shape::Number);
        assert_eq!(shape("marketplace.tokens.price", "1"), Shape::Number);
        assert_eq!(shape("wheel.free_spins_per_day", "1"), Shape::Number);
        assert_eq!(shape("gamecenter.snowwar.pve.players.min", "1"), Shape::Number);
        // A switch word with a value that is not 0 or 1 is not a switch either.
        assert_eq!(shape("hotel.maintenance.enabled", "2"), Shape::Number);
        assert_eq!(shape("hotel.maintenance.enabled", "yes"), Shape::Text);
        // The rest.
        assert_eq!(shape("hotel.room.wallfurni.max", "4000"), Shape::Number);
        assert_eq!(shape("apollyon.cooldown.amount", "-1"), Shape::Number);
        assert_eq!(shape("hotel.chat.flood.mode", "mute"), Shape::Text);
        assert_eq!(shape("camera.url", ""), Shape::Text);
    }

    #[test]
    fn the_doubt_warns_and_never_refuses() {
        assert_eq!(doubt("hotel.room.wallfurni.max", "4000", "8000"), None);
        assert_eq!(doubt("hotel.chat.flood.mode", "mute", "budget"), None);
        assert_eq!(doubt("hotel.maintenance.enabled", "0", "1"), None);
        // A number that becomes text, and a switch that becomes neither 0 nor 1.
        assert!(doubt("hotel.room.wallfurni.max", "4000", "lots").is_some());
        assert!(doubt("hotel.maintenance.enabled", "0", "true").is_some());
        // Text may become anything: only the hotel knows what that key holds.
        assert_eq!(doubt("camera.url", "http://example.com/", "42"), None);
    }

    #[test]
    fn groups_are_counted_and_sorted() {
        let settings = vec![
            setting("wired.user_effect.allowed", "1"),
            setting("hotel.marketplace.private.enabled", "1"),
            setting("hotel.name", "Polaris"),
            setting("gamecenter.snowwar.pve.enabled", "0"),
        ];
        assert_eq!(groups(&settings), [("gamecenter".to_string(), 1), ("hotel".to_string(), 2), ("wired".to_string(), 1)]);
        assert!(groups(&[]).is_empty());
    }

    #[test]
    fn the_search_reads_the_key_the_value_and_the_comment() {
        let mut settings = vec![setting("hotel.marketplace.private.enabled", "1"), setting("users.name_change.paid.credits", "50")];
        settings[1].comment = "What a name change costs".into();
        let keys = |group, search| matching(&settings, group, search).iter().map(|i| settings[*i].key.clone()).collect::<Vec<_>>();
        assert_eq!(keys(None, "").len(), 2);
        assert_eq!(keys(None, "marketplace"), ["hotel.marketplace.private.enabled"]);
        // By value, and by what the comment says, so a key whose name does not say it is still found.
        assert_eq!(keys(None, "50"), ["users.name_change.paid.credits"]);
        assert_eq!(keys(None, "COSTS"), ["users.name_change.paid.credits"]);
        assert_eq!(keys(Some("hotel"), ""), ["hotel.marketplace.private.enabled"]);
        assert!(keys(Some("hotel"), "50").is_empty());
    }

    #[test]
    fn only_a_value_the_column_cannot_hold_is_refused() {
        assert!(problem("").is_none());
        assert!(problem("1").is_none());
        assert!(problem(&"x".repeat(VALUE_MAX)).is_none());
        assert!(problem(&"x".repeat(VALUE_MAX + 1)).is_some());
    }

    #[test]
    fn rows_read_as_text_whatever_the_driver_returns() {
        let row = vec![SqlValue::Text("hotel.name".into()), SqlValue::Int(7), SqlValue::Bytes(b"a note".to_vec())];
        let setting = setting_from(&row);
        assert_eq!((setting.key.as_str(), setting.value.as_str(), setting.comment.as_str()), ("hotel.name", "7", "a note"));
        assert_eq!(setting_from(&[]), Setting::default());
    }

    #[test]
    fn the_reload_runs_the_command_as_the_player() {
        let request: serde_json::Value = serde_json::from_str(&reload_request(42)).unwrap();
        assert_eq!(request["key"], "executecommand");
        assert_eq!(request["data"]["user_id"], 42);
        assert_eq!(request["data"]["command"], RELOAD_COMMAND);
    }
}
