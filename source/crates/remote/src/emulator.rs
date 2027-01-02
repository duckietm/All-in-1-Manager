//! The hotel's emulator: Octane-Emulator (Rust), from its GitHub release or built on the server from the dev branch,
//! with the emulator account, the database account, config.ini, the systemd service and the first start. A server
//! that still runs Polaris (Java) is moved over by [`migrate`]: the database is the same. The Java parts (JDK 25,
//! build.sh) stay for the development server, which still builds Polaris. (EmulatorInstaller.cs)
//!
//! PORTING: the items above the line are used by other modules; keep their names and signatures.

use aio_core::{DatabaseCredentials, ServerLayout};

use crate::script::{self, fill, sql_literal, ScriptValues};
use crate::server::{Log, Result, Server};

pub fn repository() -> String {
    ServerLayout::current().emulator_repository.clone()
}

pub fn directory() -> String {
    format!("{}/Emulator", repository())
}

pub fn log_directory() -> String {
    ServerLayout::current().emulator_logs.clone()
}

pub fn account() -> String {
    ServerLayout::current().emulator_account.clone()
}

/// The emulator's GitHub repository: its releases, and the dev branch to build from.
pub const OCTANE_EMULATOR: &str = "Octane-Emulator/Octane-Emulator";
/// The release file of the program (the release workflow keeps this name).
pub const RELEASE_FILE: &str = "octane-emulator-linux-x64";
/// The program in [`directory`], whichever way it came.
pub const PROGRAM: &str = "octane-emulator";
/// Where the program came from: "release v1.05" or "dev <commit>", beside it.
/// The folder beside the program with its schema contract (`contract.json`) and its migrations' table statements
/// (`statements.sql`), read by the health check's schema comparison.
pub const SCHEMA_FOLDER: &str = "schema";
/// RAM and swap (MB) a dev build of Octane-Emulator is given at least: a server with less gets [`SWAP_FILE`].
pub const BUILD_MEMORY_MB: &str = "6144";
/// The swap file a dev build makes on a server with too little memory, kept and switched on at boot.
pub const SWAP_FILE: &str = "/swapfile-all-in-1";
/// The folder beside the program with the hotel images of its version (`Assets/` of Octane-Emulator), the source of
/// [`crate::emulator_assets`] on the server.
pub const ASSETS_FOLDER: &str = "Assets";
pub const SOURCE_FILE: &str = "octane-emulator.source";
/// The branch that is built on the server; any other choice takes the release.
pub const DEV_BRANCH: &str = "dev";

/// Where the dev branch is cloned and built: beside the emulator's folder, not in it (that may be a Polaris clone).
pub fn source_directory() -> String {
    format!("{}-source", repository())
}

/// How Octane-Emulator gets on the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EmulatorSource {
    /// The newest release's program, built by the emulator's own workflow (nothing is compiled on the server).
    #[default]
    Release,
    /// The dev branch, cloned and compiled on the server with Rust.
    Dev,
}

impl EmulatorSource {
    /// What a program installed before came from ([`SOURCE_FILE`]'s first word).
    pub fn of(installed: Option<&str>) -> Option<Self> {
        match installed?.split_whitespace().next()? {
            "release" => Some(Self::Release),
            "dev" => Some(Self::Dev),
            _ => None,
        }
    }
}

// The distribution's OpenJDK 25, or Temurin 25.
pub const FIND_JAVA: &str = "ls -d /usr/lib/jvm/java-25-openjdk-* /usr/lib/jvm/temurin-25-jdk-* 2>/dev/null | head -1";

const CONTROL_FUNCTIONS: &str = r#"emulator_running() { {{RunningCheck}}; }
stop_emulator() {
  # pkill fails when nothing runs, which would end the script under set -e.
  if [ -d /run/systemd/system ]; then systemctl stop emulator; else pkill -u {{Account}} -f 'jar-with-dependencies' || true; pkill -u {{Account}} -x {{Program}} || true; fi
  for i in $(seq 1 30); do emulator_running || return 0; sleep 1; done
  fail "The emulator did not stop within 30 seconds."
}
start_emulator() {
  # Start with an empty log so only this start counts.
  [ -f "$log" ] && mv "$log" "$log.$(date +%H%M%S_%d-%m-%Y)"
  if [ -d /run/systemd/system ]; then
    systemctl restart emulator
  else
    stop_emulator
    setsid runuser -u {{Account}} -- "$d/emulator" </dev/null >/dev/null 2>&1 &
  fi
}
wait_loaded() {
  # Octane-Emulator copies and migrates the database before it opens, which takes a while on a big hotel.
  for i in $(seq 1 900); do
    sleep 2
    if grep -qE 'successfully loaded|the hotel is open' "$log" 2>/dev/null; then echo "  loaded after $((i * 2)) seconds"; return 0; fi
    if grep -qE 'startup was aborted|the hotel is not open' "$log" 2>/dev/null || ! emulator_running; then
      [ $i -gt 3 ] || continue
      echo "  --- last lines of $log ---"; tail -25 "$log" 2>/dev/null | sed 's/^/  /'
      fail "The emulator stopped during startup. See $log."
    fi
  done
  fail "The emulator did not finish loading within 30 minutes. See $log."
}"#;

/// Shell helpers that control the emulator (`emulator_running`, `stop_emulator`, `start_emulator` ...). The calling
/// script must set $d and $log. (ControlFunctions)
pub fn control_functions() -> String {
    fill(CONTROL_FUNCTIONS, &[("RunningCheck", &running_check()), ("Account", &account()), ("Program", PROGRAM)])
}

const SET_SETTINGS: &str = r#"d={{Directory}}
log={{LogDirectory}}/emulator.log
db=$(grep -sE '^db.database=' "$d/config.ini" | cut -d= -f2)
if [ -z "$db" ] || ! mariadb -N "$db" -e "SELECT 1 FROM emulator_settings LIMIT 1" >/dev/null 2>&1; then
  echo "  The emulator is not set up yet (no emulator_settings): run the Emulator step, then this step again."
  echo "SETTINGS=no"
  exit 0
fi
{{setup}}
current=$(mariadb -N "$db" -e "SELECT GROUP_CONCAT(\`key\`, '=', \`value\` ORDER BY \`key\` SEPARATOR ',') FROM emulator_settings WHERE \`key\` IN ({{keys}})")
if [ "$current" = '{{wanted}}' ]; then
  echo "  {{what}} settings are already set"
  echo "SETTINGS=yes"
  exit 0
fi

{{ControlFunctions}}
was_running=
if emulator_running; then
  was_running=yes
  echo "> Stopping the emulator"
  stop_emulator
fi

echo "> emulator_settings: {{names}}"
mariadb "$db" <<'SQL'
{{sql}}
SQL
mariadb -N "$db" -e "SELECT \`key\`, \`value\` FROM emulator_settings WHERE \`key\` IN ({{keys}}) ORDER BY \`key\`" | sed 's/^/    /; s/\t/ = /'

if [ -n "$was_running" ]; then
  echo "> Starting the emulator"
  start_emulator
  wait_loaded
else
  echo "  The emulator was not running: the settings apply when it starts."
fi
echo "SETTINGS=yes""#;

/// Writes `emulator_settings` rows (stopping the emulator while they are written when it runs). Returns true when
/// something changed. (SetSettingsAsync)
///
/// Stops a running emulator while writing so it cannot write its own values back. Does nothing when the values are
/// already set, and returns false when the emulator is not set up yet.
pub async fn set_settings(server: &dyn Server, settings: &[(String, String)], what: &str, log: Log<'_>, setup: &str) -> Result<bool> {
    let keys = settings.iter().map(|(k, _)| sql_literal(k)).collect::<Vec<_>>().join(", ");
    let sql: String = settings
        .iter()
        // The row's value changes in place, so its comment (what the emulator's own seed says the key is for) stays;
        // a key the hotel does not have yet is added.
        .map(|(k, v)| {
            let (k, v) = (sql_literal(k), sql_literal(v));
            format!(
                "UPDATE emulator_settings SET `value` = {v} WHERE `key` = {k};\n\
                 INSERT INTO emulator_settings (`key`, `value`) SELECT {k}, {v} FROM DUAL WHERE NOT EXISTS (SELECT 1 FROM emulator_settings WHERE `key` = {k});\n"
            )
        })
        .collect();
    let wanted = settings_line(settings);
    let names = settings.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>().join(", ");
    let body = fill(
        SET_SETTINGS,
        &[
            ("Directory", &directory()),
            ("LogDirectory", &log_directory()),
            ("ControlFunctions", &control_functions()),
            ("names", &names),
            ("keys", &keys),
            ("wanted", &wanted),
            ("what", what),
            ("sql", &sql),
            ("setup", setup),
        ],
    );
    let result = script::run_capturing(
        server,
        &script::with_prelude(&body),
        log,
        &format!("Setting the {what} in emulator_settings failed"),
        &["SETTINGS"],
        None,
    )
    .await?;
    Ok(result.yes("SETTINGS"))
}

const READ_SETTING: &str = r#"db=$(grep -sE '^db.database=' {{Directory}}/config.ini | cut -d= -f2)
[ -n "$db" ] && mariadb -N "$db" -e "SELECT \`value\` FROM emulator_settings WHERE \`key\` = {{key}}" 2>/dev/null"#;

/// One `emulator_settings` value, or None when the key is unset or the emulator is not set up. (ReadSettingAsync)
pub async fn read_setting(server: &dyn Server, key: &str) -> Result<Option<String>> {
    let command = fill(READ_SETTING, &[("Directory", &directory()), ("key", &sql_literal(key))]);
    let value = server.run_as_root(&command).await?.output.trim().to_string();
    Ok(if value.is_empty() { None } else { Some(value) })
}

/// Where the emulator finds the client's FigureData.json: a set with sellable off there is free to wear, also when a
/// clothing furni unlocks it. Empty, the emulator looks beside the furnidata.
pub const FIGUREDATA_SETTING: &str = "items.figuredata.path";

const WRITE_SETTING: &str = r#"db=$(grep -sE '^db.database=' {{Directory}}/config.ini | cut -d= -f2)
if [ -z "$db" ] || ! mariadb -N "$db" -e "SELECT 1 FROM emulator_settings LIMIT 1" >/dev/null 2>&1; then
  echo "  The emulator is not set up yet (no emulator_settings): {{key}} is set by the Octane step later."
  echo "CHANGED=no"
  exit 0
fi
if [ "$(mariadb -N "$db" -e "SELECT COUNT(*) FROM emulator_settings WHERE \`key\` = '{{key}}' AND \`value\` = {{value}}")" != 0 ]; then
  echo "  {{key}} is already {{shown}}"
  echo "CHANGED=no"
  exit 0
fi
mariadb "$db" <<'SQL'
{{sql}}
SQL
echo "> emulator_settings: {{key}} = {{shown}} (read at the emulator's next start)"
echo "CHANGED=yes""#;

/// Points [`FIGUREDATA_SETTING`] at the FigureData.json of the gamedata layout (Settings > Server layout > Gamedata
/// layout, `figuredata`), so it follows a hotel whose config lives elsewhere; an http(s) URL the hotel set itself
/// stays. Written while the emulator runs (it never writes this key back itself): it reads it at its next start, so
/// the caller restarts it. True when the value changed.
pub async fn write_figuredata_path(server: &dyn Server, log: Log<'_>) -> Result<bool> {
    let Some((key, value)) = figuredata_setting(server, log).await? else { return Ok(false) };
    let (k, v) = (sql_literal(&key), sql_literal(&value));
    let sql = format!(
        "UPDATE emulator_settings SET `value` = {v} WHERE `key` = {k};\n\
         INSERT INTO emulator_settings (`key`, `value`) SELECT {k}, {v} FROM DUAL WHERE NOT EXISTS (SELECT 1 FROM emulator_settings WHERE `key` = {k});"
    );
    let body = fill(WRITE_SETTING, &[("Directory", &directory()), ("key", &key), ("value", &shell_sql(&v)), ("shown", &value), ("sql", &sql)]);
    let values = script::run_capturing(server, &script::with_prelude(&body), log, "Setting the FigureData.json path failed", &["CHANGED"], None).await?;
    Ok(values.yes("CHANGED"))
}

/// An SQL literal inside the double-quoted `mariadb -e "..."` of a script: `"`, `$`, `\` and `` ` `` escaped for the shell.
fn shell_sql(literal: &str) -> String {
    literal.chars().fold(String::new(), |mut out, c| {
        if matches!(c, '"' | '$' | '\\' | '`') {
            out.push('\\');
        }
        out.push(c);
        out
    })
}

/// The [`FIGUREDATA_SETTING`] row to write, or None when the hotel set its own URL (said in the log).
async fn figuredata_setting(server: &dyn Server, log: Log<'_>) -> Result<Option<(String, String)>> {
    if let Some(url) = read_setting(server, FIGUREDATA_SETTING).await?.filter(|v| is_url(v)) {
        log(&format!("  {FIGUREDATA_SETTING} stays {url} (the hotel's own address)"));
        return Ok(None);
    }
    Ok(Some((FIGUREDATA_SETTING.into(), crate::octane::gamedata_path("figuredata"))))
}

fn is_url(value: &str) -> bool {
    let value = value.trim().to_ascii_lowercase();
    value.starts_with("http://") || value.starts_with("https://")
}

/// "key=value,..." sorted by key, as the server's GROUP_CONCAT of the imager keys prints it. (ImagerSettingsLine)
pub fn imager_settings_line(site_url: &str) -> String {
    settings_line(&imager_settings(site_url))
}

/// The imager keys as SQL literals, comma separated. (ImagerKeysSql)
pub fn imager_keys_sql() -> String {
    imager_settings("").iter().map(|(k, _)| sql_literal(k)).collect::<Vec<_>>().join(", ")
}

// ---------------------------------------------------------------------------------------------------------------

/// The home folder a new account gets; an existing account (root, a person's account) keeps its own.
pub fn account_home() -> String {
    ServerLayout::current().emulator_home()
}

/// Adoptium's signing key, used for Temurin where the distribution has no OpenJDK 25.
pub const ADOPTIUM_KEY_FINGERPRINT: &str = "3B04D753C9050D9A5D343F39843C48A565F8F04B";

// Without systemd, look for the process instead.
fn running_check() -> String {
    format!(
        "if [ -d /run/systemd/system ]; then systemctl is-active --quiet emulator; else pgrep -u {account} -x {PROGRAM} >/dev/null || pgrep -u {account} -f 'jar-with-dependencies' >/dev/null; fi",
        account = account()
    )
}

/// Prints `yes` when the emulator may be running: its service or process ([`running_check`]), any
/// `jar-with-dependencies` process, or anything accepting connections on its RCON port (config.ini `rcon.port`,
/// default 30001 for Octane-Emulator and 3001 for Polaris) or its websocket port (`ws.port`, default 2096). `[j]ar` keeps pgrep from finding the shell that runs this script, whose command line holds the
/// pattern.
pub fn maybe_running_script() -> String {
    format!(
        r#"if {check}; then echo yes; exit 0; fi
# Any emulator process, except the development server's (Addons → Development server), which has its own database.
for pid in $(pgrep -f '[j]ar-with-dependencies') $(pgrep -x {program}); do
  case "$(readlink /proc/$pid/cwd 2>/dev/null)" in {develop}/*) ;; *) echo yes; exit 0 ;; esac
done
rcon=$(grep -sE '^rcon.port=' {dir}/config.ini | cut -d= -f2 | tr -d '[:space:]') || true
if [ -z "$rcon" ]; then if [ -x {dir}/{program} ]; then rcon=30001; else rcon=3001; fi; fi
ws=$(grep -sE '^ws.port=' {dir}/config.ini | cut -d= -f2 | tr -d '[:space:]') || true
for port in "$rcon" "${{ws:-2096}}"; do
  if timeout 3 bash -c "exec 3<>/dev/tcp/127.0.0.1/$port" 2>/dev/null; then echo yes; exit 0; fi
done
true"#,
        check = running_check(),
        dir = directory(),
        develop = crate::develop::ROOT,
        program = PROGRAM
    )
}

/// Whether the emulator may be running ([`maybe_running_script`]), for a tool that may go on only when it surely is
/// not.
pub async fn maybe_running(server: &dyn Server) -> Result<bool> {
    let result = server.run_as_root(&maybe_running_script()).await?;
    Ok(result.output.lines().any(|line| line.trim() == "yes"))
}

/// "key=value,..." sorted by key (ordinal).
fn settings_line(settings: &[(String, String)]) -> String {
    let mut sorted: Vec<&(String, String)> = settings.iter().collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    sorted.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(",")
}

/// Emulator state on the server before the step runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmulatorState {
    pub repository_present: bool,
    pub java_home: Option<String>,
    pub account_ready: bool,
    pub jar: Option<String>,
    pub config_present: bool,
    pub running: bool,
    pub service_installed: bool,
    pub configured_timezone: Option<String>,
    pub configured_whitelist: Option<String>,
    pub configured_memory_mb: Option<i32>,
    pub ram_mb: i32,
    pub timezones: Vec<String>,
    /// Octane-Emulator's program is in the emulator's folder.
    pub program: bool,
    /// What it came from: "release v1.05" or "dev <commit>".
    pub source: Option<String>,
    /// For a dev build, the date and title of the commit it was built from ("2026-12-30 13:31 · Fix pets").
    pub built: Option<String>,
    /// The start script still runs Polaris (Java): the server has to be migrated.
    pub polaris: bool,
}

impl EmulatorState {
    /// Octane-Emulator is installed, configured and running.
    pub fn is_complete(&self) -> bool {
        self.program && !self.polaris && self.account_ready && self.config_present && self.running
    }

    /// Polaris was built here (a jar, or a start script that runs one) and Octane-Emulator does not run it yet.
    pub fn needs_migration(&self) -> bool {
        self.polaris
    }
}

const INSPECT: &str = r#"d={{Directory}}
echo "repo=$([ -f "$d/pom.xml" ] && echo yes)"
echo "java=$({{FindJava}})"
echo "account=$(id -nG {{Account}} 2>/dev/null | grep -qw www-data && echo yes)"
echo "jar=$(ls -t "$d"/target/Polaris-*-jar-with-dependencies.jar "$d"/target/Habbo-*-jar-with-dependencies.jar 2>/dev/null | head -1)"
echo "config=$([ -f "$d/config.ini" ] && echo yes)"
echo "running=$({{RunningCheck}} && echo yes)"
echo "service=$([ -f /etc/systemd/system/emulator.service ] && echo yes)"
# db.params names the session time zone timezone; serverTimezone is the older name, still read when it is the
# only one there (the driver ignores it next to timezone, so timezone wins here too).
configtz=$(grep -oE '[?&]timezone=[^&[:space:]]+' "$d/config.ini" 2>/dev/null | cut -d= -f2 | head -1)
[ -n "$configtz" ] || configtz=$(grep -oE '[?&]serverTimezone=[^&[:space:]]+' "$d/config.ini" 2>/dev/null | cut -d= -f2 | head -1)
echo "configtz=$configtz"
echo "memory=$(grep -oE '^MEMORY_MB=[0-9]+|Xmx[0-9]+m' "$d/emulator" 2>/dev/null | head -1 | tr -dc 0-9)"
echo "whitelist=$(mariadb -N -e "SELECT value FROM habbo.emulator_settings WHERE \`key\` = 'ws.whitelist'" 2>/dev/null)"
echo "ram=$(awk '/MemTotal/ {print int($2/1024)}' /proc/meminfo)"
echo "program=$([ -x "$d/{{Program}}" ] && echo yes)"
src=$(head -1 "$d/{{SourceFile}}" 2>/dev/null)
echo "source=$src"
# A dev build: the date and title of the commit it was built from, from the source folder.
case "$src" in "dev "*)
  echo "built=$(git -c safe.directory={{Source}} -C {{Source}} log -1 --format='%cd · %s' --date=format:'%Y-%m-%d %H:%M' "${src#dev }" 2>/dev/null)" ;;
esac
echo "polaris=$(grep -qs 'jar-with-dependencies' "$d/emulator" && echo yes)"
echo "zones=$( (timedatectl list-timezones 2>/dev/null || (cd /usr/share/zoneinfo && find [A-Z]* -type f | grep -vE '^(posix|right|Etc/)' | sort)) | tr '\n' ' ')""#;

/// Lists (or, with apply=yes, packs into one archive and removes) what does not belong in the emulator's folders: in
/// the program's folder everything but what the manager put there and what Octane-Emulator writes beside config.ini
/// (and folders config.ini or emulator_settings name relative to it); in the folder above it, when that is still
/// Polaris' git clone, everything but the program's folder. Prints ITEM=<path>\t<KB> per item.
const CLEANUP: &str = r#"r={{Repository}}
d={{Directory}}
[ -x "$d/{{Program}}" ] || { echo "STOP=no-program"; exit 0; }
grep -qs 'jar-with-dependencies' "$d/emulator" && { echo "STOP=polaris"; exit 0; }
# What the manager puts beside the program, and what Octane-Emulator writes there (database copies, the audit).
keep=" {{Program}} config.ini config.example.ini {{SourceFile}} {{SchemaFolder}} {{AssetsFolder}} emulator backups logging "
# Folders the settings name relative to the program's folder (db.migrations.backup.directory=backups/database).
paths=$(grep -E '^[a-z][a-z0-9._-]*(path|dir|directory|folder|location[a-z._]*)[[:space:]]*=' "$d/config.ini" 2>/dev/null | cut -d= -f2- | tr -d '\r')
db=$(grep -sE '^db.database=' "$d/config.ini" | head -1 | cut -d= -f2 | tr -d '[:space:]')
if [ -n "$db" ] && command -v mariadb >/dev/null 2>&1; then
  paths="$paths
$(mariadb -N "$db" -e "SELECT \`value\` FROM emulator_settings WHERE \`key\` REGEXP '(path|dir|directory|folder|location)'" 2>/dev/null)"
fi
for v in $paths; do
  v=${v#./}
  case "$v" in /*|*://*|"") ;; *) keep="$keep${v%%/*} " ;; esac
done
list=$(mktemp)
for f in "$d"/* "$d"/.[!.]* "$d"/..?*; do
  [ -e "$f" ] || [ -L "$f" ] || continue
  case "$keep" in *" ${f##*/} "*) continue ;; esac
  echo "${d#"$r"/}/${f##*/}" >> "$list"
done
# The folder above is Polaris' clone still (its .git, Database, README ...): only the program's folder belongs there.
if [ "$d" = "$r/${d##*/}" ] && { [ -d "$r/.git" ] || [ -d "$r/Database" ]; }; then
  for f in "$r"/* "$r"/.[!.]* "$r"/..?*; do
    [ -e "$f" ] || [ -L "$f" ] || continue
    [ "$f" = "$d" ] && continue
    echo "${f##*/}" >> "$list"
  done
fi
total=0
while IFS= read -r p; do
  kb=$(du -sk "$r/$p" 2>/dev/null | cut -f1)
  total=$((total + ${kb:-0}))
  printf 'ITEM=%s\t%s\n' "$p" "${kb:-0}"
done < "$list"
echo "TOTAL=$total"
{{Apply}}
rm -f "$list""#;

/// The part of [`CLEANUP`] that packs the listed items into an archive in /root and removes them: only in the tool,
/// never in the health check's read-only listing.
const CLEANUP_APPLY: &str = r#"if [ -s "$list" ]; then
  archive=/root/emulator-cleanup-$(date +%Y%m%d-%H%M%S).tar.gz
  free=$(df -Pk /root | awk 'NR == 2 {print $4}')
  if [ "${free:-0}" -lt $((total + 102400)) ]; then
    echo "Not enough room in /root for the archive (${total} KB to pack, ${free} KB free): nothing was removed." >&2
    rm -f "$list"; exit 1
  fi
  echo "> Packing $(wc -l < "$list") item(s) into $archive"
  tar -czf "$archive" -C "$r" -T "$list" || { rm -f "$archive" "$list"; echo "Packing failed: nothing was removed." >&2; exit 1; }
  chmod 600 "$archive"
  while IFS= read -r p; do
    echo "  removing $r/$p"
    rm -rf -- "${r:?}/$p"
  done < "$list"
  echo "ARCHIVE=$archive"
fi"#;

/// What [`cleanup`] found: the items (path below the emulator's repository folder, KB), and the archive they were
/// packed into when it removed them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Cleanup {
    pub items: Vec<(String, u64)>,
    pub total_kb: u64,
    pub archive: Option<String>,
    /// Why nothing was looked at: "no-program" (Octane-Emulator is not installed) or "polaris" (not migrated yet).
    pub stopped: Option<String>,
}

pub fn cleanup_script(apply: bool) -> String {
    fill(
        CLEANUP,
        &[
            ("Repository", &crate::server::shell_quote(&repository())),
            ("Directory", &crate::server::shell_quote(&directory())),
            ("Apply", if apply { CLEANUP_APPLY } else { "" }),
            ("Program", PROGRAM),
            ("SourceFile", SOURCE_FILE),
            ("SchemaFolder", SCHEMA_FOLDER),
            ("AssetsFolder", ASSETS_FOLDER),
        ],
    )
}

pub fn parse_cleanup(output: &str) -> Cleanup {
    let mut cleanup = Cleanup::default();
    for line in output.lines() {
        if let Some(item) = line.strip_prefix("ITEM=") {
            let (path, kb) = item.rsplit_once('\t').unwrap_or((item, "0"));
            cleanup.items.push((path.to_string(), kb.trim().parse().unwrap_or(0)));
        } else if let Some(total) = line.strip_prefix("TOTAL=") {
            cleanup.total_kb = total.trim().parse().unwrap_or(0);
        } else if let Some(archive) = line.strip_prefix("ARCHIVE=") {
            cleanup.archive = Some(archive.trim().to_string());
        } else if let Some(stop) = line.strip_prefix("STOP=") {
            cleanup.stopped = Some(stop.trim().to_string());
        }
    }
    cleanup
}

/// Lists what does not belong in the emulator's folders (see [`CLEANUP`]); with `apply`, packs it into an archive in
/// /root and removes it. The emulator keeps running.
pub async fn cleanup(server: &dyn Server, apply: bool, log: Log<'_>) -> Result<Cleanup> {
    let output = if apply {
        let mut lines = String::new();
        script::run_with(
            server,
            &script::with_prelude(&cleanup_script(true)),
            &mut |line: &str| {
                let text = line.trim();
                if ["ITEM=", "TOTAL=", "ARCHIVE=", "STOP="].iter().any(|key| text.starts_with(key)) {
                    lines.push_str(line);
                    lines.push('\n');
                } else {
                    log(&format!("  {line}"));
                }
            },
            "Cleaning up the emulator folder failed",
            None,
        )
        .await?;
        lines
    } else {
        server.run_as_root(&cleanup_script(false)).await?.output
    };
    Ok(parse_cleanup(&output))
}

const RUNNING_BUILD: &str = r#"src=$(head -1 {{Directory}}/{{SourceFile}} 2>/dev/null)
echo "source=$src"
case "$src" in "dev "*)
  echo "built=$(git -c safe.directory={{Source}} -C {{Source}} log -1 --format='%cd · %s' --date=format:'%Y-%m-%d %H:%M' "${src#dev }" 2>/dev/null)" ;;
esac"#;

/// What the server runs, without the rest of [`inspect`]: "release v1.05" or "dev abc1234", and for a dev build the
/// date and title of its commit. None without Octane-Emulator.
pub async fn running_build(server: &dyn Server) -> Result<Option<(String, Option<String>)>> {
    let command = fill(
        RUNNING_BUILD,
        &[("Directory", &crate::server::shell_quote(&directory())), ("SourceFile", SOURCE_FILE), ("Source", &crate::server::shell_quote(&source_directory()))],
    );
    let values = ScriptValues::parse(&server.run_as_root(&command).await?.output);
    Ok(values.string("source").map(|source| (source, values.string("built"))))
}

pub async fn inspect(server: &dyn Server) -> Result<EmulatorState> {
    let command = fill(
        INSPECT,
        &[
            ("Directory", &directory()),
            ("FindJava", FIND_JAVA),
            ("Account", &account()),
            ("RunningCheck", &running_check()),
            ("Program", PROGRAM),
            ("SourceFile", SOURCE_FILE),
            ("Source", &crate::server::shell_quote(&source_directory())),
        ],
    );
    let result = server.run_as_root(&command).await?;
    Ok(parse_state(&result.output))
}

fn parse_state(output: &str) -> EmulatorState {
    let values = ScriptValues::parse(output);
    let zones: Vec<String> = values.or_empty("zones").split(' ').filter(|z| !z.is_empty()).map(str::to_string).collect();
    EmulatorState {
        repository_present: values.yes("repo"),
        java_home: values.string("java"),
        account_ready: values.yes("account"),
        jar: values.string("jar"),
        config_present: values.yes("config"),
        running: values.yes("running"),
        service_installed: values.yes("service"),
        configured_timezone: values.string("configtz"),
        configured_whitelist: values.string("whitelist"),
        configured_memory_mb: values.get("memory").and_then(|m| m.parse().ok()),
        ram_mb: values.get("ram").and_then(|m| m.parse().ok()).unwrap_or(0),
        timezones: if zones.is_empty() { vec!["Etc/UTC".to_string()] } else { zones },
        program: values.yes("program"),
        source: values.string("source"),
        built: values.string("built"),
        polaris: values.yes("polaris"),
    }
}

const INSTALL_JAVA: &str = r#"echo "> apt-get update"
apt_update
if apt-cache show openjdk-25-jdk-headless >/dev/null 2>&1; then
  echo "> apt-get install openjdk-25-jdk-headless"
  apt-get install -y openjdk-25-jdk-headless curl unzip ca-certificates
else
  echo "> $PRETTY_NAME has no OpenJDK 25: using Eclipse Temurin 25 from Adoptium"
  apt-get install -y --no-install-recommends curl gnupg ca-certificates unzip
  tmp=$(mktemp)
  trap 'rm -f "$tmp"' EXIT
  curl -fsSL https://packages.adoptium.net/artifactory/api/gpg/key/public -o "$tmp" || fail "Could not download the Adoptium signing key."
  fprs=$(gpg --show-keys --with-colons "$tmp" 2>/dev/null | awk -F: '/^pub/{p=1; next} /^fpr/ && p {print $10; p=0}')
  [ "$fprs" = "{{AdoptiumKeyFingerprint}}" ] || fail "The downloaded key is not the Adoptium key {{AdoptiumKeyFingerprint}} (found: $fprs)."
  echo "  key {{AdoptiumKeyFingerprint}} ok"
  install -d -m 0755 /etc/apt/keyrings
  gpg --dearmor --yes -o /etc/apt/keyrings/adoptium.gpg "$tmp"
  echo "deb [signed-by=/etc/apt/keyrings/adoptium.gpg] https://packages.adoptium.net/artifactory/deb $codename main" > /etc/apt/sources.list.d/adoptium.list
  apt_update
  apt-get install -y temurin-25-jdk
fi
java_home=$({{FindJava}})
[ -n "$java_home" ] || fail "JDK 25 is not in /usr/lib/jvm after installing."
"$java_home/bin/java" -version 2>&1 | head -1
echo "JAVA_HOME=$java_home""#;

/// Installs JDK 25, since the build needs 25 or 26. Uses Adoptium's Temurin where the distribution has none, as on
/// Debian 11 and 12. Returns JAVA_HOME.
pub async fn install_java(server: &dyn Server, log: Log<'_>) -> Result<String> {
    let body = fill(INSTALL_JAVA, &[("AdoptiumKeyFingerprint", ADOPTIUM_KEY_FINGERPRINT), ("FindJava", FIND_JAVA)]);
    let values = script::run_capturing(server, &script::with_prelude(&body), log, "Installing Java failed", &["JAVA_HOME"], None).await?;
    Ok(values.or_empty("JAVA_HOME").to_string())
}

const CREATE_ACCOUNT: &str = r#"getent group www-data >/dev/null || groupadd --system www-data
if ! id {{Account}} >/dev/null 2>&1; then
  useradd --system --user-group --home-dir {{AccountHome}} --create-home --shell /usr/sbin/nologin {{Account}}
  echo "  account {{Account}} created"
fi
usermod -aG www-data {{Account}}
echo "  $(id {{Account}})"
mkdir -p {{Directory}}
chown -R {{Account}}:www-data {{Repository}}
echo "  {{Repository}} belongs to {{Account}}:www-data"
# setgid so log files created here belong to group www-data and the website can read them.
install -d -m 2750 -o {{Account}} -g www-data {{LogDirectory}}
chmod 2750 {{LogDirectory}}
chown {{Account}}:www-data {{LogDirectory}}/emulator.log* 2>/dev/null || true
echo "  {{LogDirectory}}: $(stat -c '%A %U:%G' {{LogDirectory}})""#;

/// Creates a system account without a login shell, and the emulator's folder it owns.
pub async fn create_account(server: &dyn Server, log: Log<'_>) -> Result<()> {
    let body = fill(
        CREATE_ACCOUNT,
        &[
            ("Account", &account()),
            ("AccountHome", &account_home()),
            ("Repository", &repository()),
            ("Directory", &directory()),
            ("LogDirectory", &log_directory()),
        ],
    );
    script::run(server, &script::with_prelude(&body), log, "Creating the emulator account failed", None).await
}

const BUILD: &str = r#"d={{Directory}}
# mvnw downloads Maven silently and without a timeout, which can hang forever on a server with broken IPv6.
# Download the version it asks for here instead, with visible output and timeouts.
props="$d/.mvn/wrapper/maven-wrapper.properties"
url=$(sed -n 's/^distributionUrl=//p' "$props" 2>/dev/null | tr -d '\r')
sum=$(sed -n 's/^distributionSha256Sum=//p' "$props" 2>/dev/null | tr -d '\r')
maven=
if [ -n "$url" ]; then
  name=$(basename "$url" -bin.zip)
  maven=/opt/$name/bin/mvn
  if [ ! -x "$maven" ]; then
    echo "> Downloading $name (only the first build)"
    echo "  $url"
    tmp=$(mktemp -d)
    # New Maven releases can reach the Apache download servers before Maven Central, so try those too.
    version=${name#apache-maven-}
    apache="maven/maven-${version%%.*}/$version/binaries/$name-bin.zip"
    got=
    for from in "$url" "https://dlcdn.apache.org/$apache" "https://archive.apache.org/dist/$apache"; do
      if download "$from" "$tmp/maven.zip"; then got=$from; break; fi
      echo "  Not available from $(echo "$from" | cut -d/ -f3), trying the next server ..."
    done
    [ -n "$got" ] || { rm -rf "$tmp"; fail "Could not download $name. Check that the server can reach repo.maven.apache.org and dlcdn.apache.org (DNS, firewall, proxy)."; }
    [ "$got" = "$url" ] || echo "  from $got"
    echo "  $(du -h "$tmp/maven.zip" | cut -f1) downloaded"
    if [ -n "$sum" ] && ! echo "$sum  $tmp/maven.zip" | sha256sum -c --status; then
      rm -rf "$tmp"; fail "The downloaded Maven does not match the sha256 in maven-wrapper.properties."
    fi
    rm -rf "/opt/$name"
    unzip -q "$tmp/maven.zip" -d /opt
    rm -rf "$tmp"
    [ -x "$maven" ] || fail "$maven is missing after unpacking."
  fi
  echo "  $("$maven" -v 2>/dev/null | head -1 | sed 's/\x1b\[[0-9;]*m//g')"
fi
cat > "$d/build.sh" <<'BUILD'
#!/bin/sh
# Builds the Polaris emulator into target/ (written by All-in-1 Manager).
#   ./build.sh               build without the unit tests (about 1 minute)
#   ./build.sh --with-tests  also run the 4000+ unit tests (about 4 minutes)
# pom.xml needs Maven 3.9.11+ and JDK 25, newer than most distributions ship: the installer puts the
# Maven version of the Maven Wrapper in /opt; without it, mvnw downloads it.
set -e
cd "$(dirname "$0")"
export JAVA_HOME=JAVA_HOME_HERE
mvn=MAVEN_HERE
[ -x "$mvn" ] || mvn=./mvnw
tests=-DskipTests
[ "$1" = "--with-tests" ] && tests=
exec "$mvn" -B -ntp clean package $tests -f pom.xml
BUILD
sed -i -e "s#JAVA_HOME_HERE#{{javaHome}}#" -e "s#MAVEN_HERE#${maven:-./mvnw}#" "$d/build.sh"
chown {{Account}}:www-data "$d/build.sh"
chmod 755 "$d/build.sh" "$d/mvnw"
echo "> $d/build.sh (as {{Account}})"
# The account's real home (an existing account keeps its own), for Maven's ~/.m2.
home=$(getent passwd {{Account}} | cut -d: -f6)
home=${home:-{{AccountHome}}}
[ -d "$home/.m2/repository" ] || echo "  The first build downloads the libraries (about 150 MB): this takes a few minutes."
cd "$d"
# Maven prints little while it downloads, so report progress every 30 s and give up after 30 minutes.
start=$(date +%s)
timeout 1800 runuser -u {{Account}} -- env HOME="$home" "$d/build.sh" &
build=$!
(
  while sleep 30 </dev/null >/dev/null 2>&1; do
    kill -0 $build 2>/dev/null || exit 0
    echo "  ... still building: $(( ($(date +%s) - start) / 60 )) min, $(du -sm "$home/.m2" 2>/dev/null | cut -f1) MB in ~/.m2"
  done
) &
beat=$!
if wait $build; then rc=0; else rc=$?; fi
kill $beat 2>/dev/null || true
wait $beat 2>/dev/null || true
[ $rc -ne 124 ] || fail "The build did not finish within 30 minutes. Run $d/build.sh on the server to see where it stops."
[ $rc -eq 0 ] || fail "build.sh stopped with exit code $rc (see the Maven output above)."
jar=$(ls -t target/Polaris-*-jar-with-dependencies.jar target/Habbo-*-jar-with-dependencies.jar 2>/dev/null | head -1)
[ -n "$jar" ] || fail "The build finished, but there is no *-jar-with-dependencies.jar in $d/target."
echo "JAR=$d/$jar""#;

/// Runs Emulator/build.sh as the emulator account. Returns the built JAR.
pub async fn build(server: &dyn Server, java_home: &str, log: Log<'_>) -> Result<String> {
    build_in(server, &directory(), java_home, log).await
}

/// [`build`] for the emulator in `directory` (the development server's own clone).
pub async fn build_in(server: &dyn Server, directory: &str, java_home: &str, log: Log<'_>) -> Result<String> {
    let body = fill(
        BUILD,
        &[("Directory", directory), ("Account", &account()), ("AccountHome", &account_home()), ("javaHome", java_home)],
    );
    let values = script::run_capturing(server, &script::with_prelude(&body), log, "Building the emulator failed", &["JAR"], None).await?;
    Ok(values.or_empty("JAR").to_string())
}

const INSTALL_RELEASE: &str = r#"d={{Directory}}
install -d -o {{Account}} -g www-data "$d"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
# The schema contract and the migrations' table statements of this version, for the schema check (Tools → Health
# check): the program carries them inside, so a copy is kept beside it. Not having them only leaves that check out.
keep_schema() {
  s="$d/{{SchemaFolder}}"
  install -d -m 0755 -o {{Account}} -g www-data "$s"
  if [ ! -f "$1/contract.json" ]; then echo "  (no schema contract in $2: the health check does not compare the database)"; return 0; fi
  install -m 0644 -o {{Account}} -g www-data "$1/contract.json" "$s/contract.json"
  cat "$1"/migrations/*.sql 2>/dev/null | sed -e 's/--.*$//' | grep -iE '^[[:space:]]*[a-z]+[[:space:]]+table[[:space:]]' > "$s/statements.sql" || true
  echo "$2" > "$s/source"
  echo "  $s: the schema contract of $2"
}
# The hotel images of this version (Assets/ of Octane-Emulator), for Deploy Assets and the Octane step: copied into
# gamedata where a file is missing. Without them the manager's own Assets copy is used.
keep_assets() {
  a="$d/{{AssetsFolder}}"
  if [ ! -d "$1/Assets" ]; then echo "  (no Assets folder in $2: the manager's own copy of the images is used)"; return 0; fi
  rm -rf "${a:?}.new"
  cp -a "$1/Assets" "$a.new"
  chown -R {{Account}}:www-data "$a.new"
  rm -rf "${a:?}"
  mv "$a.new" "$a"
  echo "  $a: the hotel images of $2 ($(find "$a" -type f | wc -l) files)"
}
# The release's source holds them: only those files are unpacked.
release_schema() {
  [ "$(cat "$d/{{SchemaFolder}}/source" 2>/dev/null)" != "release $tag" ] || return 0
  echo "> The schema contract and hotel images of $tag"
  if ! download "https://github.com/{{Releases}}/archive/refs/tags/$tag.tar.gz" "$work/source.tar.gz"; then
    echo "  (could not download the source of $tag: the health check does not compare the database, and the manager's own images are used)"
    return 0
  fi
  mkdir -p "$work/source"
  # A pattern the source does not have (an older release without Assets/) only makes tar complain.
  tar -xzf "$work/source.tar.gz" -C "$work/source" --strip-components=1 --wildcards \
    '*/database/emulator/contract.json' '*/database/emulator/migrations/*' '*/Assets/*' 2>/dev/null || true
  keep_assets "$work/source" "release $tag"
  keep_schema "$work/source/database/emulator" "release $tag"
}
command -v curl >/dev/null 2>&1 || { apt_update; apt-get install -y curl ca-certificates; }
# The newest release's tag, from where github.com/<repository>/releases/latest leads.
latest=$(curl -fsSL --connect-timeout 20 --max-time 60 -o /dev/null -w '%{url_effective}' https://github.com/{{Releases}}/releases/latest) \
  || fail "Could not reach github.com/{{Releases}}/releases. Check that the server can reach github.com."
tag=${latest##*/tag/}
case "$tag" in v[0-9]*) ;; *) fail "github.com/{{Releases}} has no release yet.";; esac
echo "  newest release: $tag"
if [ -x "$d/{{Program}}" ] && [ "$(head -1 "$d/{{SourceFile}}" 2>/dev/null)" = "release $tag" ]; then
  echo "  $d/{{Program}} is $tag already"
  release_schema
  echo "VERSION=$tag"
  echo "CHANGED=no"
  exit 0
fi
base=https://github.com/{{Releases}}/releases/download/$tag
for file in {{File}} {{File}}.sha256 config.example.ini; do
  echo "> Downloading $file"
  download "$base/$file" "$work/$file" || fail "Could not download $base/$file."
done
want=$(cut -d' ' -f1 "$work/{{File}}.sha256")
got=$(sha256sum "$work/{{File}}" | cut -d' ' -f1)
[ -n "$want" ] && [ "$want" = "$got" ] || fail "The downloaded program does not match its SHA-256 ($got, the release says $want)."
echo "  SHA-256 $got matches"
install -m 0755 -o {{Account}} -g www-data "$work/{{File}}" "$d/{{Program}}.new"
mv -f "$d/{{Program}}.new" "$d/{{Program}}"
install -m 0640 -o {{Account}} -g www-data "$work/config.example.ini" "$d/config.example.ini"
echo "release $tag" > "$d/{{SourceFile}}"
chown {{Account}}:www-data "$d/{{SourceFile}}"
echo "  $d/{{Program}} ($(du -h "$d/{{Program}}" | cut -f1))"
release_schema
echo "VERSION=$tag"
echo "CHANGED=yes""#;

const BUILD_DEV: &str = r#"d={{Directory}}
install -d -o {{Account}} -g www-data "$d"
src={{Source}}
# The schema contract and the migrations' table statements of this version, for the schema check (Tools → Health
# check): the program carries them inside, so a copy is kept beside it. Not having them only leaves that check out.
keep_schema() {
  s="$d/{{SchemaFolder}}"
  install -d -m 0755 -o {{Account}} -g www-data "$s"
  if [ ! -f "$1/contract.json" ]; then echo "  (no schema contract in $2: the health check does not compare the database)"; return 0; fi
  install -m 0644 -o {{Account}} -g www-data "$1/contract.json" "$s/contract.json"
  cat "$1"/migrations/*.sql 2>/dev/null | sed -e 's/--.*$//' | grep -iE '^[[:space:]]*[a-z]+[[:space:]]+table[[:space:]]' > "$s/statements.sql" || true
  echo "$2" > "$s/source"
  echo "  $s: the schema contract of $2"
}
# The hotel images of this version (Assets/ of Octane-Emulator), for Deploy Assets and the Octane step: copied into
# gamedata where a file is missing. Without them the manager's own Assets copy is used.
keep_assets() {
  a="$d/{{AssetsFolder}}"
  if [ ! -d "$1/Assets" ]; then echo "  (no Assets folder in $2: the manager's own copy of the images is used)"; return 0; fi
  rm -rf "${a:?}.new"
  cp -a "$1/Assets" "$a.new"
  chown -R {{Account}}:www-data "$a.new"
  rm -rf "${a:?}"
  mv "$a.new" "$a"
  echo "  $a: the hotel images of $2 ($(find "$a" -type f | wc -l) files)"
}

echo "> Build tools (build-essential, pkg-config, git)"
missing=
for p in build-essential pkg-config git curl ca-certificates; do dpkg -s "$p" >/dev/null 2>&1 || missing="$missing $p"; done
if [ -n "$missing" ]; then apt_update; apt-get install -y $missing; fi
export RUSTUP_HOME=/opt/rust/rustup CARGO_HOME=/opt/rust/cargo
export PATH=/opt/rust/cargo/bin:$PATH
if [ ! -x /opt/rust/cargo/bin/cargo ]; then
  echo "> Installing Rust (rustup, in /opt/rust; only the first build)"
  download https://sh.rustup.rs "$src.rustup.sh" || fail "Could not download rustup from sh.rustup.rs."
  sh "$src.rustup.sh" -y --no-modify-path --profile minimal --default-toolchain stable
  rm -f "$src.rustup.sh"
fi
echo "> $src: branch {{Branch}} of github.com/{{Releases}}"
if [ -d "$src/.git" ]; then
  git -C "$src" fetch --depth 1 origin {{Branch}}
  git -C "$src" reset --hard FETCH_HEAD
else
  rm -rf "$src"
  git clone --depth 1 --branch {{Branch}} https://github.com/{{Releases}}.git "$src"
fi
commit=$(git -C "$src" rev-parse --short HEAD)
echo "  at $commit"
if [ -x "$d/{{Program}}" ] && [ "$(head -1 "$d/{{SourceFile}}" 2>/dev/null)" = "dev $commit" ]; then
  echo "  $d/{{Program}} is built from $commit already"
  [ "$(cat "$d/{{SchemaFolder}}/source" 2>/dev/null)" = "dev $commit" ] || { keep_assets "$src" "dev $commit"; keep_schema "$src/database/emulator" "dev $commit"; }
  echo "VERSION=dev $commit"
  echo "CHANGED=no"
  exit 0
fi
# The release build links in one go (codegen-units 1, thin LTO) and needs a few GB: a server with less memory and swap
# than {{BuildMemory}} MB gets a swap file, kept for later builds, and builds with fewer jobs at a time.
mem=$(awk '/^MemTotal:/ {print int($2 / 1024)}' /proc/meminfo)
swap=$(awk '/^SwapTotal:/ {print int($2 / 1024)}' /proc/meminfo)
echo "> Memory: ${mem} MB, swap ${swap} MB"
if [ $((mem + swap)) -lt {{BuildMemory}} ]; then
  sf={{SwapFile}}
  if [ -f "$sf" ] && ! grep -q "^$sf " /proc/swaps; then
    swapon "$sf" 2>/dev/null && echo "  $sf switched on again"
  fi
  swap=$(awk '/^SwapTotal:/ {print int($2 / 1024)}' /proc/meminfo)
  short=$(( {{BuildMemory}} - mem - swap ))
  if [ $short -gt 0 ] && [ ! -f "$sf" ]; then
    gb=$(( (short + 1023) / 1024 ))
    free=$(df -Pm "$(dirname "$sf")" | awk 'NR == 2 {print $4}')
    if [ "${free:-0}" -lt $(( gb * 1024 + 4096 )) ]; then
      echo "  Not enough disk for a ${gb} GB swap file (${free} MB free): the build may run out of memory."
    else
      echo "  Making a ${gb} GB swap file $sf (kept, and switched on at boot)"
      fallocate -l "${gb}G" "$sf" 2>/dev/null || dd if=/dev/zero of="$sf" bs=1M count=$(( gb * 1024 )) status=none
      chmod 600 "$sf"
      if mkswap "$sf" >/dev/null && swapon "$sf"; then
        grep -q "^$sf " /etc/fstab || echo "$sf none swap sw 0 0" >> /etc/fstab
      else
        rm -f "$sf"
        echo "  This server does not allow swap (a container?): the build may run out of memory."
      fi
    fi
  fi
  # Fewer jobs at a time: each one holds its own memory.
  jobs=$(( mem / 2048 ))
  [ $jobs -ge 1 ] || jobs=1
  export CARGO_BUILD_JOBS=$jobs
  echo "  building with $jobs job(s) at a time"
fi
cd "$src"
echo "> cargo build --release (the first build takes 10 minutes or more)"
echo "  $(rustc --version 2>/dev/null)"
start=$(date +%s)
OCTANE_VERSION="dev-$commit" timeout 5400 cargo build --release --locked -p octane-server --bin octane &
build=$!
(
  while sleep 60 </dev/null >/dev/null 2>&1; do
    kill -0 $build 2>/dev/null || exit 0
    echo "  ... still building: $(( ($(date +%s) - start) / 60 )) min"
  done
) &
beat=$!
if wait $build; then rc=0; else rc=$?; fi
kill $beat 2>/dev/null || true
wait $beat 2>/dev/null || true
[ $rc -ne 124 ] || fail "The build did not finish within 90 minutes."
[ $rc -eq 0 ] || fail "cargo build stopped with exit code $rc (see above). A server with little memory may need a swap file."
install -m 0755 -o {{Account}} -g www-data target/release/octane "$d/{{Program}}.new"
mv -f "$d/{{Program}}.new" "$d/{{Program}}"
install -m 0640 -o {{Account}} -g www-data example/config.ini "$d/config.example.ini"
echo "dev $commit" > "$d/{{SourceFile}}"
chown {{Account}}:www-data "$d/{{SourceFile}}"
echo "  built in $(( ($(date +%s) - start) / 60 )) min: $d/{{Program}}"
keep_assets "$src" "dev $commit"
keep_schema "$src/database/emulator" "dev $commit"
echo "VERSION=dev $commit"
echo "CHANGED=yes""#;

/// The program installed by [`install`]: what it is now, and whether it changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    /// "v1.05" for a release, "dev <commit>" for a build.
    pub version: String,
    pub changed: bool,
}

/// Puts Octane-Emulator's program (and its config.example.ini) in [`directory`]: the newest release, checked against
/// its SHA-256, or the dev branch built with Rust. Nothing is done when it is that version already.
pub async fn install(server: &dyn Server, source: EmulatorSource, log: Log<'_>) -> Result<Installed> {
    install_in(server, source, &directory(), log).await
}

/// [`install`] into another folder (the development server's); a dev build is made in the same
/// [`source_directory`].
pub async fn install_in(server: &dyn Server, source: EmulatorSource, directory: &str, log: Log<'_>) -> Result<Installed> {
    let (template, failed) = match source {
        EmulatorSource::Release => (INSTALL_RELEASE, "Downloading Octane-Emulator failed"),
        EmulatorSource::Dev => (BUILD_DEV, "Building Octane-Emulator failed"),
    };
    let body = fill(
        template,
        &[
            ("Directory", directory),
            ("SchemaFolder", SCHEMA_FOLDER),
            ("AssetsFolder", ASSETS_FOLDER),
            ("Source", &source_directory()),
            ("Account", &account()),
            ("Releases", OCTANE_EMULATOR),
            ("File", RELEASE_FILE),
            ("Program", PROGRAM),
            ("SourceFile", SOURCE_FILE),
            ("Branch", DEV_BRANCH),
            ("BuildMemory", BUILD_MEMORY_MB),
            ("SwapFile", SWAP_FILE),
        ],
    );
    let values = script::run_capturing(server, &script::with_prelude(&body), log, failed, &["VERSION", "CHANGED"], None).await?;
    Ok(Installed { version: values.or_empty("VERSION").to_string(), changed: values.yes("CHANGED") })
}

/// Octane CMS sends RCON requests with RCON_SECRET: the same as the emulator's rcon.secret, set (and the service
/// restarted) when it differs. Needs $d (the emulator folder) and $work (a scratch folder).
const SECRET_TO_CMS: &str = r#"# RCON's secret: Octane CMS has to send the same one, also when the emulator got it after the CMS was set up.
secret=$(grep -sE '^rcon.secret=' "$d/config.ini" | head -1 | cut -d= -f2- | tr -d '\r' | sed 's/^[[:space:]]*//; s/[[:space:]]*$//')
if [ -n "$secret" ]; then
  echo "  rcon.secret is set (the website has to send the same one)"
  cmsenv={{OctaneCms}}/.env
  case "$secret" in *"'"*) val="\"$secret\"" ;; *) val="'$secret'" ;; esac
  if [ -f "$cmsenv" ] && ! grep -qxF "RCON_SECRET=$val" "$cmsenv"; then
    if grep -q '^RCON_SECRET=' "$cmsenv"; then
      KEY=RCON_SECRET VALUE="$val" awk 'index($0, ENVIRON["KEY"] "=") == 1 { print ENVIRON["KEY"] "=" ENVIRON["VALUE"]; next } { print }' "$cmsenv" > "$work/cms.env"
      cat "$work/cms.env" > "$cmsenv"
    else
      printf 'RCON_SECRET=%s\n' "$val" >> "$cmsenv"
    fi
    echo "  $cmsenv: RCON_SECRET is now the emulator's"
    systemctl try-restart {{OctaneCmsService}} 2>/dev/null || true
  fi
fi"#;

fn secret_to_cms(cms: &str) -> String {
    fill(SECRET_TO_CMS, &[("OctaneCms", &crate::server::shell_quote(cms)), ("OctaneCmsService", crate::octane_cms::SERVICE)])
}

const CONFIGURE: &str = r#"umask 077
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cat > "$work/input"
awk -v dir="$work" '/^-----OVERRIDES-----$/ {part=1; next} { print > (dir "/" (part ? "overrides" : "sql")) }' "$work/input"
if [ -s "$work/sql" ]; then
  echo "> MariaDB account {{EmulatorUser}}@localhost (all privileges on {{Database}})"
  mariadb < "$work/sql"
fi
# The emulator copies the database with mariadb-dump before it migrates it.
command -v mariadb-dump >/dev/null 2>&1 || { apt_update; apt-get install -y mariadb-client; }

d={{Directory}}
base="$d/config.ini"
if [ -f "$base" ]; then
  cp -p "$base" "$base.bak-$(date +%Y%m%d-%H%M%S)"
  echo "> Updating the database settings in $base (a backup was made)"
else
  base="$d/config.example.ini"
  [ -f "$base" ] || fail "There is no config.example.ini in $d."
  echo "> Writing $d/config.ini from config.example.ini"
fi
# Atom CMS sends no RCON secret (its Arcturus RCON service has none), so the emulator would refuse it everything.
if [ -f {{AtomCms}}/artisan ] && grep -q '^?rcon\.secret=' "$work/overrides"; then
  sed -i '/^?rcon\.secret=/d' "$work/overrides"
  echo "  No rcon.secret: Atom CMS on this server sends none, and the emulator would refuse its RCON. RCON stays on 127.0.0.1."
fi
# key=value replaces the line of that key, or else the commented-out one of the example (#key=...); ?key=value only an
# empty or change-me value. What is left is added at the end. The file is read twice: first for the keys it sets, so a
# commented-out line is not used next to a key that is set.
awk -F'=' '
  FNR == NR { soft = ($0 ~ /^\?/); line = soft ? substr($0, 2) : $0; k = substr(line, 1, index(line, "=") - 1)
              ov[k] = line; isSoft[k] = soft; next }
  FNR == 1 { pass++ }
  pass == 1 { if ($0 ~ /^[ \t]*[A-Za-z0-9_.]+[ \t]*=/) { k = $1; gsub(/^[ \t]+|[ \t]+$/, "", k); present[k] = 1 }; next }
  /^#[A-Za-z0-9_.]+=/ { k = substr($0, 2, index($0, "=") - 2)
                        if ((k in ov) && !(k in done) && !(k in present)) { print ov[k]; done[k] = 1; next } }
  /^[ \t]*#/ || index($0, "=") == 0 { print; next }
  { k = $1; gsub(/[ \t]+$/, "", k); v = substr($0, index($0, "=") + 1); gsub(/^[ \t]+|[ \t]+$/, "", v)
    if ((k in ov) && (!isSoft[k] || v == "" || v ~ /change-me/)) { print ov[k]; done[k] = 1 }
    else { print; if (k in ov) done[k] = 1 } }
  END { for (k in ov) if (!(k in done)) print ov[k] }
' "$work/overrides" "$base" "$base" > "$work/config.ini"
install -m 0640 -o {{Account}} -g www-data "$work/config.ini" "$d/config.ini"
grep -E '^db\.(hostname|port|database|username|params|ssl\.mode)=' "$d/config.ini" | sed 's/^/  /'
{{SecretToCms}}

echo "> Writing the start script $d/emulator"
cat > "$d/emulator" <<'START'
#!/bin/sh
# Starts Octane-Emulator; used by emulator.service (written by All-in-1 Manager).
# The previous log is kept as emulator.log.<time>; kept logs older than 30 days are removed.
LOG_DIR={{LogDirectory}}
# Logs and database copies: writable by the emulator's account, readable by group www-data, not by others.
umask 027
cd "$(dirname "$0")"
[ -x ./{{Program}} ] || { echo "No {{Program}} in $(pwd): run the Emulator step of All-in-1 Manager." >&2; exit 1; }
if [ -f "$LOG_DIR/emulator.log" ]; then
  mv "$LOG_DIR/emulator.log" "$LOG_DIR/emulator.log.$(date +%H%M_%d-%m-%Y)"
fi
find "$LOG_DIR" -name 'emulator.log.*' -mtime +30 -delete 2>/dev/null
exec ./{{Program}} >> "$LOG_DIR/emulator.log" 2>&1
START
chown {{Account}}:www-data "$d/emulator"
chmod 755 "$d/emulator"

echo "> Writing /etc/systemd/system/emulator.service"
cat > /etc/systemd/system/emulator.service <<'UNIT'
[Unit]
Description=Octane-Emulator
# The database must be running before the emulator starts.
After=network-online.target mariadb.service
Wants=network-online.target
Requires=mariadb.service

[Service]
User={{Account}}
SupplementaryGroups=www-data
# config.ini, the program and its database copies (backups/) live here.
WorkingDirectory={{Directory}}
ExecStart={{Directory}}/emulator
TimeoutStopSec=30
Restart=on-failure
RestartSec=5

[Install]
WantedBy=multi-user.target
UNIT
chmod 644 /etc/systemd/system/emulator.service
if [ -d /run/systemd/system ]; then
  systemctl daemon-reload
  systemctl enable emulator
else
  echo "  (no systemd on this machine: the emulator is started directly, not at boot)"
fi"#;

/// What [`configure`] sends on stdin: the SQL for the database account, then the config.ini overrides.
/// "key=value" replaces the line in config.ini; "?key=value" only replaces an empty or change-me value. Without saved
/// credentials (a hotel set up elsewhere) the database settings already there stay, and only empty ones are filled.
fn configure_input(credentials: Option<&DatabaseCredentials>, timezone: Option<&str>) -> String {
    let new_password = aio_core::credentials::new_password;
    let mut sql = String::new();
    let mut overrides = Vec::new();
    match credentials {
        Some(credentials) => {
            let user = sql_literal(&credentials.emulator_user);
            let password = sql_literal(&credentials.emulator_password);
            let database = credentials.database.replace('`', "``");
            sql = format!(
                "CREATE USER IF NOT EXISTS {user}@'localhost' IDENTIFIED BY {password};\n\
                 ALTER USER {user}@'localhost' IDENTIFIED BY {password};\n\
                 CREATE SCHEMA IF NOT EXISTS `{database}`;\n\
                 GRANT ALL PRIVILEGES ON `{database}`.* TO {user}@'localhost';\n\
                 FLUSH PRIVILEGES;\n"
            );
            overrides.extend([
                "db.hostname=127.0.0.1".to_string(),
                format!("db.port={}", credentials.port),
                format!("db.database={}", credentials.database),
                format!("db.username={}", credentials.emulator_user),
                format!("db.password={}", credentials.emulator_password),
            ]);
        }
        None => overrides.extend(["?db.hostname=127.0.0.1".to_string(), "?db.port=3306".to_string(), "?db.database=habbo".to_string()]),
    }
    // The database is on this machine: no TLS (auto would want a certificate for any other host).
    overrides.push("db.ssl.mode=disable".to_string());
    // Octane-Emulator reads only the TLS options of db.params; the time zone is there for the manager's own tools
    // (and the hotel's CMS), as it was for Polaris.
    if let Some(timezone) = timezone {
        overrides.push(format!("db.params=?characterEncoding=utf8&timezone={timezone}"));
    }
    overrides.push(format!("?nitro.secure.master_key={}{}", new_password(), new_password()));
    overrides.push(format!("?login.remember.jwt.secret={}{}", new_password(), new_password()));
    // What RCON requests have to come with (the CMS sends the same, as RCON_SECRET); left out next to Atom CMS.
    overrides.push(format!("?rcon.secret={}{}", new_password(), new_password()));
    format!("{sql}-----OVERRIDES-----\n{}\n", overrides.join("\n"))
}

/// The database account, config.ini (from config.example.ini, or the one there with its database settings
/// renewed), the start script and emulator.service. Secrets go over stdin.
pub async fn configure(server: &dyn Server, credentials: Option<&DatabaseCredentials>, timezone: Option<&str>, log: Log<'_>) -> Result<()> {
    let stdin = configure_input(credentials, timezone);
    let (user, database) = credentials.map(|c| (c.emulator_user.clone(), c.database.clone())).unwrap_or_default();
    let body = fill(
        CONFIGURE,
        &[
            ("Directory", &directory()),
            ("Account", &account()),
            ("LogDirectory", &log_directory()),
            ("Program", PROGRAM),
            ("AtomCms", &crate::server::shell_quote(&crate::atom_cms::directory())),
            ("SecretToCms", &secret_to_cms(crate::octane_cms::directory())),
            ("EmulatorUser", &user),
            ("Database", &database),
        ],
    );
    script::run(server, &script::with_prelude(&body), log, "Configuring the emulator failed", Some(&stdin)).await
}

/// What [`set_rcon_secret`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RconSecret {
    /// config.ini had none: a new one is in it, and in Octane CMS. The emulator reads it at its next start.
    Set,
    /// config.ini had one already: Octane CMS got the same, when it differed.
    AlreadySet,
    /// Atom CMS is on this server: it sends no secret (its RCON service has none), so none is set.
    AtomCms,
}

const SET_RCON_SECRET: &str = r#"umask 077
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
d={{Directory}}
ini="$d/config.ini"
[ -f "$ini" ] || fail "$ini is missing: run the Emulator step first."
if [ -f {{AtomCms}}/artisan ]; then
  echo "  Atom CMS is on this server and sends no RCON secret: with one, the emulator would refuse its RCON."
  echo "RCON=atom"
  exit 0
fi
IFS= read -r new
secret=$(grep -sE '^rcon.secret=' "$ini" | head -1 | cut -d= -f2- | tr -d '\r' | sed 's/^[[:space:]]*//; s/[[:space:]]*$//')
if [ -n "$secret" ]; then
  echo "  $ini has an rcon.secret already: it stays"
  echo "RCON=kept"
else
  cp -p "$ini" "$ini.bak-$(date +%Y%m%d-%H%M%S)"
  # The empty line of the key, else the commented-out one of the example, else a new line at the end.
  VALUE="$new" awk '
    !done && /^[ \t]*rcon\.secret[ \t]*=/ { print "rcon.secret=" ENVIRON["VALUE"]; done = 1; next }
    { print }
    END { if (!done) print "__ADD__" }' "$ini" > "$work/config.ini"
  if grep -qx '__ADD__' "$work/config.ini"; then
    sed -i '/^__ADD__$/d' "$work/config.ini"
    VALUE="$new" awk '!done && /^#[ \t]*rcon\.secret[ \t]*=/ { print "rcon.secret=" ENVIRON["VALUE"]; done = 1; next } { print }
      END { if (!done) print "rcon.secret=" ENVIRON["VALUE"] }' "$work/config.ini" > "$work/config2.ini"
    mv "$work/config2.ini" "$work/config.ini"
  fi
  cat "$work/config.ini" > "$ini"
  echo "> rcon.secret set in $ini (a backup was made): RCON requests have to come with it"
  echo "RCON=set"
fi
{{SecretToCms}}"#;

/// The script of [`set_rcon_secret`] for these folders.
fn rcon_secret_script(emulator: &str, atom_cms: &str, octane_cms: &str) -> String {
    fill(
        SET_RCON_SECRET,
        &[("Directory", &crate::server::shell_quote(emulator)), ("AtomCms", &crate::server::shell_quote(atom_cms)), ("SecretToCms", &secret_to_cms(octane_cms))],
    )
}

/// Gives RCON a secret: a new long random `rcon.secret` in config.ini when it has none (Octane-Emulator warns that
/// anything reaching RCON may then do anything), and the same as Octane CMS' RCON_SECRET. The emulator still has to
/// restart to read it. Left alone next to Atom CMS, which sends no secret.
pub async fn set_rcon_secret(server: &dyn Server, log: Log<'_>) -> Result<RconSecret> {
    let body = rcon_secret_script(&directory(), &crate::atom_cms::directory(), crate::octane_cms::directory());
    let stdin = format!("{}{}\n", aio_core::credentials::new_password(), aio_core::credentials::new_password());
    let values = script::run_capturing(server, &script::with_prelude(&body), log, "Setting the RCON secret failed", &["RCON"], Some(&stdin)).await?;
    Ok(match values.or_empty("RCON") {
        "set" => RconSecret::Set,
        "atom" => RconSecret::AtomCms,
        _ => RconSecret::AlreadySet,
    })
}

const NEW_SETTINGS: &str = r#"ini={{Directory}}/config.ini
example="{{Directory}}/config.example.ini"
[ -f "$example" ] || example="{{Repository}}/config example/config.ini.example"
if [ ! -f "$ini" ] || [ ! -f "$example" ]; then
  echo "> config.ini: no config.ini or config.example.ini to compare, nothing added"
  exit 0
fi
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
# Every key=value of the example that config.ini lacks, with the comment lines right above it. A setting already in
# config.ini is never changed, also when the example has another value.
awk -v keys="$work/keys" '
  { sub(/\r$/, "") }
  FNR == NR { if ($0 !~ /^[ \t]*[#;]/ && index($0, "=") > 0) { k = substr($0, 1, index($0, "=") - 1); gsub(/^[ \t]+|[ \t]+$/, "", k); have[k] = 1 }
              next }
  /^[ \t]*[#;]/ { comment = comment $0 "\n"; next }
  index($0, "=") == 0 { comment = ""; next }
  { k = substr($0, 1, index($0, "=") - 1); gsub(/^[ \t]+|[ \t]+$/, "", k)
    if (k != "" && !(k in have) && !(k in added)) { printf "%s%s\n", comment, $0; added[k] = 1; print k > keys }
    comment = "" }
' "$ini" "$example" > "$work/new"
if [ ! -s "$work/keys" ]; then
  echo "> config.ini: has every setting of config.example.ini"
  exit 0
fi
cp -p "$ini" "$ini.bak-$(date +%Y%m%d-%H%M%S)"
{ printf '\n# Added by All-in-1 Manager from config.example.ini on %s\n' "$(date +%Y-%m-%d)"; cat "$work/new"; } >> "$ini"
echo "> config.ini: $(wc -l < "$work/keys") new setting(s) from config.example.ini added with the example's value (a backup was made):"
grep -vE '^[[:space:]]*[#;]' "$work/new" | sed 's/^/  /'
grep -qi 'change-me' "$work/new" && echo "  A new setting has a change-me value: set it in $ini and restart the emulator."
echo "ADDED=$(tr '\n' ' ' < "$work/keys")""#;

/// Adds the settings `config.example.ini` has and `config.ini` lacks (a newer emulator brought them), with the
/// example's value and comment, at the end of config.ini; the values already there stay. Returns the keys added.
pub async fn add_new_settings(server: &dyn Server, log: Log<'_>) -> Result<Vec<String>> {
    let body = fill(NEW_SETTINGS, &[("Directory", &directory()), ("Repository", &repository())]);
    let values = script::run_capturing(server, &script::with_prelude(&body), log, "Adding the new config.ini settings failed", &["ADDED"], None).await?;
    Ok(values.or_empty("ADDED").split_whitespace().map(str::to_string).collect())
}

/// Camera and badge imager settings for emulator_settings.
pub fn imager_settings(site_url: &str) -> Vec<(String, String)> {
    let camera = crate::hotel_site::camera();
    let badges = crate::octane::gamedata_path("badges");
    let images = crate::octane::gamedata_path("images");
    vec![
        ("camera.url".into(), format!("{site_url}/gamedata/camera/")),
        ("imager.location.output.camera".into(), camera.clone()),
        ("imager.location.output.thumbnail".into(), format!("{camera}/thumb/")),
        ("camera.render.mode".into(), "auto".into()),
        ("imager.location.output.badges".into(), format!("{badges}/")),
        ("imager.location.badgeparts".into(), format!("{images}/groupbadge/badgeparts/")),
    ]
}

const IMAGER_FOLDERS: &str = r#"install -d -m 2775 -o www-data -g www-data {{Camera}} {{Camera}}/thumb {{i}} {{b}} \
  {{i}}/groupbadge {{i}}/groupbadge/badge {{i}}/groupbadge/badgeparts"#;

/// Writes [`imager_settings`] via [`set_settings`] and creates their folders; [`FIGUREDATA_SETTING`] goes with them
/// (one restart for both), unless the hotel set its own URL there.
pub async fn configure_imager(server: &dyn Server, site_url: &str, log: Log<'_>) -> Result<bool> {
    let folders = fill(IMAGER_FOLDERS, &[("Camera", &crate::hotel_site::camera()), ("i", &crate::octane::gamedata_path("images")), ("b", &crate::octane::gamedata_path("badges"))]);
    let mut settings = imager_settings(site_url);
    settings.extend(figuredata_setting(server, log).await?);
    set_settings(server, &settings, "camera, badge imager and clothing", log, &folders).await
}

const START: &str = r#"umask 077
sql=$(mktemp)
trap 'rm -f "$sql"' EXIT
cat > "$sql"
d={{Directory}}
log={{LogDirectory}}/emulator.log
db=$(grep -E '^db.database=' "$d/config.ini" | cut -d= -f2)

{{ControlFunctions}}

echo "> Starting the emulator (it copies the database, then brings it up to date; a new one gets all its tables)"
start_emulator
wait_loaded

echo "> emulator_settings: ws.whitelist"
before=$(mariadb -N "$db" -e "SELECT GROUP_CONCAT(\`key\`, '=', \`value\` ORDER BY \`key\`) FROM emulator_settings WHERE \`key\` IN ('ws.whitelist', 'websockets.whitelist')")
mariadb "$db" < "$sql"
after=$(mariadb -N "$db" -e "SELECT GROUP_CONCAT(\`key\`, '=', \`value\` ORDER BY \`key\`) FROM emulator_settings WHERE \`key\` IN ('ws.whitelist', 'websockets.whitelist')")
echo "  $after"
if [ "$before" != "$after" ]; then
  echo "> Restarting the emulator to use the new settings"
  start_emulator
  wait_loaded
fi

grep -F 'the hotel is open' "$log" | tail -1 | sed 's/^/  /'
# The websocket port: the hotel's own setting goes first, as the emulator reads it.
port=$(mariadb -N "$db" -e "SELECT \`value\` FROM emulator_settings WHERE \`key\` = 'ws.port'" 2>/dev/null | tr -d '[:space:]')
[ -n "$port" ] || port=$(grep -sE '^ws.port=' "$d/config.ini" | cut -d= -f2 | tr -d '[:space:]')
port=${port:-2096}
ss -ltn 2>/dev/null | grep -q ":$port " || fail "The emulator is running, but nothing listens on port $port."
echo "ERRORS=$(grep -c ' ERROR ' "$log")"
echo "SYSTEMD=$([ -d /run/systemd/system ] && echo yes)"
echo "PORT=$port"
echo "VERSION=$(head -1 "$d/{{SourceFile}}" 2>/dev/null)""#;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmulatorStartResult {
    /// What runs: "release v1.05" or "dev <commit>".
    pub version: String,
    pub systemd: bool,
    pub errors: i64,
    /// The websocket port it listens on.
    pub port: String,
}

/// Restarts the emulator and waits until the hotel is open. The first start brings the database up to date (a new
/// one gets its tables). Then sets the websocket whitelist, restarting again if it changed.
pub async fn start(server: &dyn Server, whitelist: &str, log: Log<'_>) -> Result<EmulatorStartResult> {
    let w = sql_literal(whitelist);
    let settings = format!(
        "UPDATE emulator_settings SET `value` = {w} WHERE `key` IN ('ws.whitelist', 'websockets.whitelist');\n\
         INSERT INTO emulator_settings (`key`, `value`) SELECT 'ws.whitelist', {w} FROM DUAL\n  \
         WHERE NOT EXISTS (SELECT 1 FROM emulator_settings WHERE `key` = 'ws.whitelist');\n"
    );
    let body = fill(
        START,
        &[("Directory", &directory()), ("LogDirectory", &log_directory()), ("ControlFunctions", &control_functions()), ("SourceFile", SOURCE_FILE)],
    );
    let values = script::run_capturing(
        server,
        &script::with_prelude(&body),
        log,
        "Starting the emulator failed",
        &["ERRORS", "SYSTEMD", "PORT", "VERSION"],
        Some(&settings),
    )
    .await?;
    Ok(EmulatorStartResult {
        version: values.or_empty("VERSION").to_string(),
        systemd: values.yes("SYSTEMD"),
        errors: values.int("ERRORS"),
        port: values.or_empty("PORT").to_string(),
    })
}

const STOP_POLARIS: &str = r#"d={{Directory}}
log={{LogDirectory}}/emulator.log
{{ControlFunctions}}
if emulator_running; then
  echo "> Stopping Polaris"
  stop_emulator
else
  echo "  Polaris is not running"
fi
# Kept so it can be started by hand again: $d/emulator.polaris (the jar stays in target/).
if grep -qs 'jar-with-dependencies' "$d/emulator"; then
  cp -p "$d/emulator" "$d/emulator.polaris"
  echo "  The Polaris start script is kept as $d/emulator.polaris"
fi
[ -f /etc/systemd/system/emulator.service ] && cp -p /etc/systemd/system/emulator.service "$d/emulator.service.polaris"
echo "  Polaris' config.ini is kept as config.ini.polaris"
cp -p "$d/config.ini" "$d/config.ini.polaris" 2>/dev/null || true"#;

/// Stops Polaris and keeps its start script, service and config.ini beside them (`*.polaris`), before
/// [`install`], [`configure`] and [`start`] put Octane-Emulator in its place. The database stays as it is: the new
/// emulator copies it, then brings it up to date.
pub async fn stop_polaris(server: &dyn Server, log: Log<'_>) -> Result<()> {
    let body = fill(STOP_POLARIS, &[("Directory", &directory()), ("LogDirectory", &log_directory()), ("ControlFunctions", &control_functions())]);
    script::run(server, &script::with_prelude(&body), log, "Stopping Polaris failed", None).await
}

#[cfg(test)]
mod tests {
    use super::*;

    // The script runs on the Linux server (and Windows' bash is the WSL launcher); setting the program's mode is Unix.
    #[test]
    #[cfg(unix)]
    fn cleanup_lists_polaris_leftovers_and_keeps_what_the_emulator_uses() {
        let root = std::env::temp_dir().join(format!("aio-emulator-cleanup-{}", std::process::id()));
        let d = root.join("Emulator");
        for folder in [".git", "Database", "Emulator/target", "Emulator/src", "Emulator/schema", "Emulator/Assets", "Emulator/backups", "Emulator/photos"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        for file in ["README.md", "Emulator/pom.xml", "Emulator/emulator.polaris", "Emulator/config.example.ini", "Emulator/octane-emulator.source", "Emulator/emulator"] {
            std::fs::write(root.join(file), "").unwrap();
        }
        std::fs::write(d.join("config.ini"), "db.migrations.backup.directory=backups/database\ncamera.render.assets.figure_dir=./photos/x\n").unwrap();
        std::fs::write(d.join(PROGRAM), "").unwrap();
        let run = || {
            let script = fill(
                CLEANUP,
                &[
                    ("Repository", root.to_str().unwrap()),
                    ("Directory", d.to_str().unwrap()),
                    ("Apply", ""),
                    ("Program", PROGRAM),
                    ("SourceFile", SOURCE_FILE),
                    ("SchemaFolder", SCHEMA_FOLDER),
                    ("AssetsFolder", ASSETS_FOLDER),
                ],
            );
            parse_cleanup(&String::from_utf8(std::process::Command::new("bash").arg("-c").arg(&script).output().unwrap().stdout).unwrap())
        };
        // Not executable: Octane-Emulator is not installed, and nothing is looked at.
        let none = run();
        let mut perms = std::fs::metadata(d.join(PROGRAM)).unwrap().permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut perms, 0o755);
        std::fs::set_permissions(d.join(PROGRAM), perms).unwrap();
        let found = run();
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(none.stopped.as_deref(), Some("no-program"));
        let mut paths: Vec<&str> = found.items.iter().map(|(p, _)| p.as_str()).collect();
        paths.sort();
        assert_eq!(paths, [".git", "Database", "Emulator/emulator.polaris", "Emulator/pom.xml", "Emulator/src", "Emulator/target", "README.md"]);
        assert_eq!(found.stopped, None);
        assert_eq!(found.archive, None);
    }

    #[cfg(target_os = "linux")]
    fn rcon_secret_run(root: &std::path::Path, ini: &str, env: Option<&str>) -> (String, String, Option<String>) {
        let (emu, cms) = (root.join("emu"), root.join("cms"));
        std::fs::create_dir_all(&emu).unwrap();
        std::fs::write(emu.join("config.ini"), ini).unwrap();
        if let Some(env) = env {
            std::fs::create_dir_all(&cms).unwrap();
            std::fs::write(cms.join(".env"), env).unwrap();
        }
        let script = format!(
            "fail() {{ echo \"FAIL $*\"; exit 1; }}\n{}",
            rcon_secret_script(&emu.display().to_string(), &root.join("atom").display().to_string(), &cms.display().to_string())
        );
        let mut child = std::process::Command::new("bash")
            .arg("-c")
            .arg(script)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        use std::io::Write;
        child.stdin.take().unwrap().write_all(b"NewSecret123456789012345678901234\n").unwrap();
        let out = String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap();
        let ini = std::fs::read_to_string(emu.join("config.ini")).unwrap();
        let env = std::fs::read_to_string(cms.join(".env")).ok();
        (out, ini, env)
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn rcon_gets_a_secret_in_config_ini_and_octane_cms() {
        let dir = tempfile::tempdir().unwrap();
        let cases = [
            ("db.port=3306\n", "db.port=3306\nrcon.secret=NewSecret"),
            ("a=1\n#rcon.secret=\nb=2\n", "a=1\nrcon.secret=NewSecret"),
            ("rcon.secret=\n#rcon.secret=\n", "rcon.secret=NewSecret123456789012345678901234\n#rcon.secret=\n"),
        ];
        for (i, (before, after)) in cases.iter().enumerate() {
            let root = dir.path().join(i.to_string());
            let (out, ini, env) = rcon_secret_run(&root, before, Some("PORT=3000\nRCON_SECRET=''\n"));
            assert!(out.contains("RCON=set"), "{out}");
            assert!(ini.starts_with(after), "{ini}");
            assert_eq!(ini.matches("rcon.secret=NewSecret").count(), 1, "{ini}");
            assert_eq!(env.as_deref(), Some("PORT=3000\nRCON_SECRET='NewSecret123456789012345678901234'\n"));
            assert_eq!(std::fs::read_dir(root.join("emu")).unwrap().count(), 2, "config.ini and its backup");
        }
        // A secret that is there stays; the CMS gets it.
        let (out, ini, env) = rcon_secret_run(&dir.path().join("kept"), "rcon.secret=Old\n", Some("RCON_SECRET=''\n"));
        assert!(out.contains("RCON=kept"), "{out}");
        assert_eq!(ini, "rcon.secret=Old\n");
        assert_eq!(env.as_deref(), Some("RCON_SECRET='Old'\n"));
        // Next to Atom CMS nothing is set.
        let root = dir.path().join("atom");
        std::fs::create_dir_all(root.join("atom")).unwrap();
        std::fs::write(root.join("atom/artisan"), "").unwrap();
        let (out, ini, _) = rcon_secret_run(&root, "a=1\n", None);
        assert!(out.contains("RCON=atom"), "{out}");
        assert_eq!(ini, "a=1\n");
    }

    #[test]
    fn maybe_running_looks_at_the_service_any_jar_and_the_rcon_port() {
        let script = maybe_running_script();
        assert!(script.contains(&running_check()));
        assert!(script.contains("pgrep -f '[j]ar-with-dependencies'") && script.contains("/var/www/develop/*) ;;"));
        assert!(script.contains("rcon=30001") && script.contains("${ws:-2096}") && script.contains("/dev/tcp/127.0.0.1/$port"));
    }

    #[test]
    fn state_parsing() {
        let state = parse_state(
            "repo=yes\njava=/usr/lib/jvm/java-25-openjdk-amd64\naccount=yes\njar=/x.jar\nconfig=yes\nrunning=yes\nmemory=2048\nram=7900\nprogram=yes\nsource=release v1.05\npolaris=\nzones=Europe/Rome Etc/UTC \n",
        );
        assert!(state.is_complete() && !state.needs_migration());
        assert_eq!(EmulatorSource::of(state.source.as_deref()), Some(EmulatorSource::Release));
        assert_eq!(EmulatorSource::of(Some("dev abc1234")), Some(EmulatorSource::Dev));
        // Polaris' start script still runs the jar: the hotel has to be migrated, whatever else is there.
        let polaris = parse_state("account=yes\nconfig=yes\nrunning=yes\nprogram=yes\npolaris=yes\n");
        assert!(polaris.needs_migration() && !polaris.is_complete());
        assert_eq!(state.configured_memory_mb, Some(2048));
        assert_eq!(state.ram_mb, 7900);
        assert_eq!(state.timezones, vec!["Europe/Rome", "Etc/UTC"]);
        let empty = parse_state("memory=\nram=x");
        assert!(!empty.is_complete());
        assert_eq!(empty.configured_memory_mb, None);
        assert_eq!(empty.ram_mb, 0);
        assert_eq!(empty.timezones, vec!["Etc/UTC"]);
    }

    #[test]
    fn config_ini_gets_the_database_and_no_tls() {
        let mut credentials = DatabaseCredentials::new("127.0.0.1", 3307, "habbo", "root", "rootpw", "cms", "cmspw");
        credentials.emulator_password = "emu'pw".into();
        let input = configure_input(Some(&credentials), Some("Europe/Rome"));
        let (sql, overrides) = input.split_once("-----OVERRIDES-----\n").unwrap();
        assert!(sql.contains("GRANT ALL PRIVILEGES ON `habbo`.*"));
        for line in ["db.hostname=127.0.0.1", "db.port=3307", "db.database=habbo", "db.password=emu'pw", "db.ssl.mode=disable"] {
            assert!(overrides.lines().any(|l| l == line), "{line}");
        }
        // Without saved passwords nothing is granted, and only empty settings are filled.
        let kept = configure_input(None, None);
        let (sql, overrides) = kept.split_once("-----OVERRIDES-----\n").unwrap();
        assert!(sql.is_empty());
        assert!(overrides.lines().any(|l| l.starts_with("?rcon.secret=") && l.len() > "?rcon.secret=".len() + 20));
        assert!(overrides.contains("?db.database=habbo\n") && overrides.contains("db.ssl.mode=disable\n") && !overrides.contains("db.params"));
    }

    #[test]
    fn settings_lines() {
        let line = settings_line(&[("b".into(), "2".into()), ("a.b".into(), "1".into()), ("a".into(), "0".into())]);
        assert_eq!(line, "a=0,a.b=1,b=2");
        assert!(imager_keys_sql().starts_with("'camera.url', 'imager.location.output.camera'"));
        assert!(is_url(" HTTPS://cdn.example.com/FigureData.json") && is_url("http://a/b"));
        assert!(!is_url("/var/www/gamedata/config/FigureData.json") && !is_url(""));
    }
}
