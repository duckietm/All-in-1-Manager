//! Octane CMS (github.com/duckietm/Octane-CMS): the hotel's website in SvelteKit on Node.js, on the hotel database
//! (it makes its own website_* tables on first start). Cloned to /var/www/octane-cms on the branch chosen in Settings
//! (main or dev), built with npm, and run by systemd as www-data on 127.0.0.1:3003. Its NGINX site on a free port from
//! 85 to 95 passes the visitors to it; Octane is on /client/. It replaces EpicNext CMS, which an earlier version set
//! up: [`remove_old_epicnext`] takes that away.

use aio_core::DatabaseCredentials;

use crate::atom_cms::{self, AtomCmsState};
use crate::script::{self, fill, ScriptValues};
use crate::server::{shell_quote, Log, Result, Server};
use crate::web_access::WebAccessSettings;
use crate::{emulator, mariadb, octane};

pub const NAME: &str = "Octane CMS";
/// The CMS' NGINX site is cms-octanecms; hotel.env says CMS=octanecms.
pub const SITE_NAME: &str = "octanecms";
pub const SERVICE: &str = "octane-cms";
pub const REPOSITORY: &str = "https://github.com/duckietm/Octane-CMS.git";
/// The repository as Settings → Repository branches knows it (main or dev).
pub const GITHUB: &str = "duckietm/Octane-CMS";
pub const SERVICE_FILE: &str = "/etc/systemd/system/octane-cms.service";
/// Above the emulator (3000), its RCON (3001) and EpicNext's 3002, so the two never meet while one replaces the other.
pub const PORT: u16 = 3003;
pub const UPSTREAM: &str = "http://127.0.0.1:3003";
/// package.json engines: node >= 22.
pub const NODE_MINIMUM: u32 = 22;
const LOG_FILE: &str = "/var/log/octane-cms.log";

/// The CMS folder (Settings → Server layout).
pub fn directory() -> &'static str {
    &aio_core::ServerLayout::current().octane_cms
}

pub(crate) const ENVIRONMENT: &str = "export PATH=/usr/sbin:/usr/bin:/sbin:/bin HOME=/root CI=1 NO_COLOR=1 npm_config_fund=false npm_config_audit=false npm_config_update_notifier=false";

/// What the server has for Octane CMS before the step runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OctaneCmsState {
    pub server: AtomCmsState,
    pub hotel_name: Option<String>,
    pub origin: Option<String>,
    pub branch: Option<String>,
    pub built: bool,
    pub service_installed: bool,
    pub service_running: bool,
    /// EpicNext CMS of an earlier version is on the server (its service).
    pub old_epicnext: bool,
}

impl OctaneCmsState {
    pub fn site(&self) -> Option<&WebAccessSettings> {
        self.server.site.as_ref()
    }

    pub fn installed(&self) -> bool {
        self.site().is_some_and(|s| s.octane_cms) && self.built && self.service_running
    }
}

const INSPECT: &str = r#"d={{Directory}}
echo "origin=$(git -c safe.directory="$d" -C "$d" remote get-url origin 2>/dev/null)"
echo "branch=$(git -c safe.directory="$d" -C "$d" rev-parse --abbrev-ref HEAD 2>/dev/null)"
echo "built=$([ -f "$d/build/index.js" ] && echo yes)"
echo "service=$([ -f {{ServiceFile}} ] && echo yes)"
echo "running=$(curl -s --noproxy '*' -o /dev/null --max-time 5 -w '%{http_code}' {{Upstream}}/ 2>/dev/null | grep -qvE '^(000)?$' && echo yes)"
echo "epicnext=$([ -f /etc/systemd/system/epicnext-cms.service ] && echo yes)"
db=$(grep -sE '^db.database=' {{EmulatorDirectory}}/config.ini | cut -d= -f2 | tr -d '[:space:]')
[ -n "$db" ] && echo "name=$(mariadb -N "$db" -e "SELECT value FROM website_settings WHERE \`key\` = 'hotel_name' LIMIT 1" 2>/dev/null)"
true"#;

pub async fn inspect(server: &dyn Server) -> Result<OctaneCmsState> {
    let state = atom_cms::inspect(server).await?;
    let script = fill(
        INSPECT,
        &[("Directory", directory()), ("ServiceFile", SERVICE_FILE), ("Upstream", UPSTREAM), ("EmulatorDirectory", &emulator::directory())],
    );
    let values = ScriptValues::parse(&server.run_as_root(&script).await?.output);
    Ok(OctaneCmsState {
        server: state,
        hotel_name: values.string("name"),
        origin: values.string("origin"),
        branch: values.string("branch"),
        built: values.yes("built"),
        service_installed: values.yes("service"),
        service_running: values.yes("running"),
        old_epicnext: values.yes("epicnext"),
    })
}

const REMOVE_OLD_EPICNEXT: &str = r#"if [ -f /etc/systemd/system/epicnext-cms.service ] || [ -e /etc/nginx/sites-available/cms-epicnext ]; then
  echo "> EpicNext CMS (of an earlier version) is taken away: Octane CMS replaces it"
  if [ -d /run/systemd/system ]; then systemctl disable --now epicnext-cms >/dev/null 2>&1 || true; else pkill -u www-data -f '/node_modules/next/' 2>/dev/null || true; fi
  rm -f /etc/systemd/system/epicnext-cms.service
  [ -d /run/systemd/system ] && systemctl daemon-reload
  echo "  the epicnext-cms service is stopped and deleted"
  rm -f /etc/nginx/sites-enabled/cms-epicnext /etc/nginx/sites-available/cms-epicnext
  echo "  its NGINX site cms-epicnext is deleted"
  [ -L /var/www/Gamedata ] && rm -f /var/www/Gamedata
  for d in {{OldSource}} /var/www/epicnext-src; do [ -d "$d/.git" ] && rm -rf "$d" && echo "  $d (its git checkout) deleted"; done
  [ -d {{OldDirectory}} ] && echo "  {{OldDirectory}} stays (its .env and uploads); delete it yourself when you no longer need it"
fi
true"#;

/// Stops and deletes the EpicNext CMS service, its NGINX site and its git checkout, which an earlier version of the
/// Manager set up. Its folder (with its .env and uploads) stays.
pub async fn remove_old_epicnext(server: &dyn Server, log: Log<'_>) -> Result<()> {
    let body = fill(REMOVE_OLD_EPICNEXT, &[("OldSource", "/var/www/epicnext-src"), ("OldDirectory", "/var/www/epicnext")]);
    script::run(server, &script::with_prelude(&body), log, "Removing EpicNext CMS failed", None).await
}

const PREPARE_TOOLS: &str = r#"{{Environment}}
v=$(node -v 2>/dev/null | tr -d v)
[ -n "$v" ] || fail "Node.js is missing: run the Dev tools step first."
[ "${v%%.*}" -ge {{NodeMinimum}} ] || fail "Node.js $v is installed; Octane CMS needs Node.js {{NodeMinimum}} or newer. Run the Dev tools step first."
command -v npm >/dev/null 2>&1 || fail "npm is missing (it comes with Node.js): run the Dev tools step first."
echo "  Node.js $v, npm $(npm -v)""#;

/// Node.js 22 or newer and npm.
pub async fn prepare_tools(server: &dyn Server, log: Log<'_>) -> Result<()> {
    let body = fill(PREPARE_TOOLS, &[("Environment", ENVIRONMENT), ("NodeMinimum", &NODE_MINIMUM.to_string())]);
    script::run(server, &script::with_prelude(&body), log, "Checking Node.js failed", None).await
}

const CONFIGURE_ENV: &str = r#"{{Environment}}
cd {{Directory}}
if [ -f .env ]; then
  cp -p .env ".env.bak-$(date +%Y%m%d-%H%M%S)"
  echo "> {{Directory}}/.env (the old one is kept as .env.bak-<time>)"
elif [ -f .env.example ]; then
  cp .env.example .env
  echo "> {{Directory}}/.env from .env.example"
else
  : > .env
  echo "> {{Directory}}/.env (new: the clone has no .env.example)"
fi
{{helpers}}
{{merge}}
{{sets}}
{{preload}}
ini={{EmulatorDirectory}}/config.ini
secret=$(grep -sE '^rcon.secret=' "$ini" | cut -d= -f2- | tr -d '\r')
if [ -n "$secret" ]; then env_set RCON_SECRET "$(q "$secret")"; else echo "  RCON_SECRET left empty (the emulator's rcon.secret is not set)"; fi

# The database login: over TCP to 127.0.0.1, as Octane CMS connects.
db=$(grep -sE '^db.database=' "$ini" | cut -d= -f2 | tr -d '[:space:]')
[ -n "$db" ] || fail "No db.database in $ini: run the Emulator step first."
# The emulator's port is MariaDB's: not always 3306.
port=$(grep -sE '^db.port=' "$ini" | cut -d= -f2 | tr -d '[:space:]')
case "$port" in ''|*[!0-9]*) port=3306 ;; esac
db_ok() { [ -n "$1" ] && [ -n "$2" ] && MYSQL_PWD="$2" mariadb --protocol=tcp -h 127.0.0.1 -P "$port" -u "$1" -N -e 'SELECT 1 FROM users LIMIT 1' "$db" >/dev/null 2>&1; }
dbuser= dbpass= from=
try_login() { if [ -z "$from" ] && db_ok "$1" "$2"; then dbuser=$1 dbpass=$2 from=$3; fi; }
try_login {{CmsUser}} {{CmsPassword}} "the cms login saved on this computer"
try_login "$(env_get DB_USERNAME)" "$(env_get DB_PASSWORD)" "the login already in .env"
atom={{AtomDirectory}}/.env
value() { grep -sE "^$1=" "$atom" | head -1 | cut -d= -f2- | sed -E 's/^"(.*)"$/\1/' | tr -d '\r'; }
try_login "$(value DB_USERNAME)" "$(value DB_PASSWORD)" "AtomCMS' cms login ($atom)"
if [ -z "$from" ]; then
  # An account of its own, made with root (the socket login), with the cms account's rights on the hotel database only.
  pw=$(openssl rand -hex 24)
  mariadb <<SQL || fail "Making the MariaDB account octanecms failed (see above). Set DB_USERNAME and DB_PASSWORD in {{Directory}}/.env yourself and run this step again."
CREATE USER IF NOT EXISTS 'octanecms'@'localhost' IDENTIFIED BY '$pw';
ALTER USER 'octanecms'@'localhost' IDENTIFIED BY '$pw';
CREATE USER IF NOT EXISTS 'octanecms'@'127.0.0.1' IDENTIFIED BY '$pw';
ALTER USER 'octanecms'@'127.0.0.1' IDENTIFIED BY '$pw';
GRANT {{CmsPrivileges}} ON \`$db\`.* TO 'octanecms'@'localhost', 'octanecms'@'127.0.0.1';
FLUSH PRIVILEGES;
SQL
  try_login octanecms "$pw" "a new MariaDB account octanecms (only on $db)"
  [ -n "$from" ] || fail "The new MariaDB account octanecms cannot log in on 127.0.0.1:$port."
fi
echo "  Database login: $from"
env_set DB_HOST 127.0.0.1
env_set DB_PORT "$port"
env_set DB_DATABASE "$db"
env_set DB_USERNAME "$(q "$dbuser")"
env_set DB_PASSWORD "$(q "$dbpass")"
# The site's key signs its cookies and encrypts two-factor secrets: kept once set. A hotel moving from AtomCMS takes
# AtomCMS' key, so its players' two-factor setups keep working.
key=$(env_get APP_KEY)
if [ -n "$key" ]; then
  echo "  APP_KEY kept"
elif [ -n "$(value APP_KEY)" ]; then
  env_set APP_KEY "$(value APP_KEY)"
  echo "  (APP_KEY taken from AtomCMS, so two-factor setups keep working)"
else
  env_set APP_KEY "base64:$(openssl rand -base64 32)"
fi
{{checks}}
install -d -o www-data -g www-data -m 755 storage
chmod 640 .env
chown www-data:www-data .env"#;

/// The .env helpers both scripts use.
pub(crate) const ENV_HELPERS: &str = r#"# A value as Node's --env-file reads it: single quotes keep it as it is.
q() { case "$1" in *"'"*) printf '"%s"' "$1" ;; *) printf "'%s'" "$1" ;; esac; }
env_get() { grep -sE "^$1=" .env | head -1 | cut -d= -f2- | sed -E "s/^'(.*)'\$/\\1/; s/^\"(.*)\"\$/\\1/"; }
env_set() {
  if grep -q "^$1=" .env; then
    KEY="$1" VALUE="$2" awk 'index($0, ENVIRON["KEY"] "=") == 1 { print ENVIRON["KEY"] "=" ENVIRON["VALUE"]; next } { print }' .env > .env.new
    cat .env.new > .env && rm -f .env.new
  else
    printf '%s=%s\n' "$1" "$2" >> .env
  fi
  case "$1" in *PASSWORD*|*SECRET*|APP_KEY) echo "  $1=***" ;; *) echo "  $1=$2" ;; esac
}
# Only when empty or missing: what the owner filled in stays.
env_default() { [ -n "$(env_get "$1")" ] || env_set "$1" "$2"; }
in_example() { grep -qsE "^$1=" .env.example; }"#;

/// Settings a newer Octane CMS brings in .env.example that this .env lacks: added with the example's value and the
/// comment above it, so `node --env-file` and the owner see them.
const MERGE_EXAMPLE: &str = r#"if [ -f .env.example ]; then
  new=$(awk 'NR == FNR { if (match($0, /^[A-Za-z_][A-Za-z0-9_]*=/)) have[substr($0, 1, RLENGTH - 1)] = 1; next }
    /^[ \t]*$/ { block = ""; next }
    /^[ \t]*#/ { block = block $0 "\n"; next }
    match($0, /^[A-Za-z_][A-Za-z0-9_]*=/) { k = substr($0, 1, RLENGTH - 1); if (!(k in have)) { if (block != "" && shown) printf "\n"; printf "%s%s\n", block, $0; shown = 1 } block = ""; next }' .env .env.example)
  if [ -n "$new" ]; then
    printf '\n# Added from .env.example (%s)\n%s\n' "$(date +%Y-%m-%d)" "$new" >> .env
    echo "> New settings from .env.example:"
    printf '%s\n' "$new" | grep -E '^[A-Za-z_]' | cut -d= -f1 | sed 's/^/  + /'
  else
    echo "> .env has every setting of .env.example"
  fi
fi"#;

/// The check after every change: the settings the site cannot run without, and the files and folders of this server.
const CHECK_ENV: &str = r#"echo "> Checking .env"
empty=
for k in {{Required}}; do [ -n "$(env_get $k)" ] || empty="$empty $k"; done
[ -z "$empty" ] || fail "These settings in {{Directory}}/.env are empty:$empty. Fill them in, or run Addons → CMS → Octane CMS again."
dupes=$(grep -oE '^[A-Za-z_][A-Za-z0-9_]*=' .env | sort | uniq -d | tr -d '=' | tr '\n' ' ')
[ -z "$dupes" ] || echo "  WARNING: set more than once in .env (the first one counts): $dupes"
warnings=0
check_path() {
  v=$(env_get "$1"); [ -n "$v" ] || return 0
  case "$2" in
    file) [ -f "$v" ] || { echo "  WARNING: $1=$v: there is no such file"; warnings=$((warnings + 1)); } ;;
    folder) [ -d "$v" ] || { echo "  WARNING: $1=$v: there is no such folder"; warnings=$((warnings + 1)); } ;;
    writable)
      if [ ! -d "$v" ]; then echo "  WARNING: $1=$v: there is no such folder"; warnings=$((warnings + 1))
      elif ! runuser -u www-data -- test -w "$v" 2>/dev/null; then echo "  WARNING: $1=$v: www-data (Octane CMS) cannot write there"; warnings=$((warnings + 1)); fi ;;
  esac
}
{{paths}}
if [ "$warnings" -eq 0 ]; then echo "  OK: the required settings are set and every path exists"; else echo "  $warnings path(s) to look at (above): the site runs, but those features may not work"; fi"#;

/// What a setting of [`standard_env`] is: a plain value, or a path the check looks for on the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnvKind {
    Value,
    File,
    Folder,
    /// A folder Octane CMS writes to (as www-data).
    Writable,
}

/// A setting this server decides. `with_example`: only once Octane CMS' .env.example has it (a feature of a newer
/// version), so an older checkout's .env stays as it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvValue {
    pub key: &'static str,
    pub value: String,
    pub kind: EnvKind,
    pub with_example: bool,
}

fn env_value(key: &'static str, value: String, kind: EnvKind, with_example: bool) -> EnvValue {
    EnvValue { key, value, kind, with_example }
}

/// The settings that are the same on every server of this layout: where it listens behind NGINX and Traefik, and the
/// gamedata files and folders (Settings → Server layout), including those of features a newer Octane CMS brings (the
/// avatar generation). ORIGIN comes with the site, when it is known.
pub fn standard_env(site: Option<&WebAccessSettings>) -> Vec<EnvValue> {
    use EnvKind::*;
    let mut list = Vec::new();
    if let Some(site) = site {
        list.push(env_value("ORIGIN", site.url(), Value, false));
    }
    list.extend([
        env_value("HOST", "127.0.0.1".into(), Value, false),
        env_value("PORT", PORT.to_string(), Value, false),
        // One proxy in front (NGINX, which puts the visitor's address as Traefik and Cloudflare gave it).
        env_value("ADDRESS_HEADER", "X-Forwarded-For".into(), Value, false),
        env_value("XFF_DEPTH", "1".into(), Value, false),
        env_value("BODY_SIZE_LIMIT", "6M".into(), Value, false),
        // A stop waits this long for open requests: systemd's stop (TimeoutStopSec) is longer, so it never hangs.
        env_value("SHUTDOWN_TIMEOUT", "5".into(), Value, false),
        env_value("DRAWN_BADGES_DIR", octane::gamedata_path("badges"), Writable, false),
        env_value("NITRO_EXTERNAL_TEXTS_FILE", octane::gamedata_path("external_texts"), File, false),
        env_value("ROOM_ADS_DIR", format!("{}/custom", octane::gamedata()), Writable, false),
        // The avatar generation (figure images on the site itself).
        env_value("AVATAR_FIGUREDATA", octane::gamedata_path("figuredata"), File, true),
        env_value("AVATAR_FIGUREMAP", octane::gamedata_path("figuremap"), File, true),
        env_value("AVATAR_ACTIONS", octane::gamedata_path("avatar_actions"), File, true),
        env_value("AVATAR_CLOTHES", octane::gamedata_path("clothes"), Folder, true),
        env_value("AVATAR_EFFECTMAP", octane::gamedata_path("effectmap"), File, true),
        env_value("AVATAR_EFFECTS", octane::gamedata_path("effects"), Folder, true),
    ]);
    list
}

/// CLIENT_PRELOAD as Settings choose it (on unless turned off there): always written, also on an update, with
/// the comment Octane CMS documents it with when the key is new.
const PRELOAD: &str = r#"if grep -q '^CLIENT_PRELOAD=' .env; then
  env_set CLIENT_PRELOAD {{value}}
else
  printf '\n# While a visitor is on the site, the client (app.js, app.css and the files of its index.html) and gamedata\n# (FurnitureData, texts, figure map, ... from its configuration/config.jsonc) are fetched in the background, so\n# entering the hotel is faster. 0 turns this off (Settings of All-in-1 Manager).\nCLIENT_PRELOAD={{value}}\n' >> .env
  echo "  CLIENT_PRELOAD={{value}} (added)"
fi"#;

/// "1" or "0", from Settings.
pub fn client_preload() -> &'static str {
    if aio_core::InstallerSettings::load().client_preload_off { "0" } else { "1" }
}

fn preload_lines(value: &str) -> String {
    fill(PRELOAD, &[("value", value)])
}

const SET_PRELOAD: &str = r#"{{Environment}}
cd {{Directory}} 2>/dev/null || { echo "NOTINSTALLED=yes"; exit 0; }
[ -f .env ] || { echo "NOTINSTALLED=yes"; exit 0; }
{{helpers}}
echo "> {{Directory}}/.env"
{{preload}}
chmod 640 .env
chown www-data:www-data .env
if [ -d /run/systemd/system ] && systemctl is-active --quiet {{Service}}; then
  echo "> systemctl restart {{Service}} (it reads .env when it starts)"
  systemctl restart {{Service}}
fi"#;

/// Writes CLIENT_PRELOAD (`on`) into Octane CMS' .env and restarts it (Settings, while logged in). False when Octane
/// CMS is not installed on this server.
pub async fn set_client_preload(server: &dyn Server, on: bool, log: Log<'_>) -> Result<bool> {
    let body = fill(
        SET_PRELOAD,
        &[("Environment", ENVIRONMENT), ("Directory", directory()), ("helpers", ENV_HELPERS), ("preload", &preload_lines(if on { "1" } else { "0" })), ("Service", SERVICE)],
    );
    let values = script::run_capturing(server, &script::with_prelude(&body), log, "Setting CLIENT_PRELOAD failed", &["NOTINSTALLED"], None).await?;
    Ok(!values.yes("NOTINSTALLED"))
}

/// What the site cannot start without.
const REQUIRED: &str = "ORIGIN HOST PORT DB_HOST DB_DATABASE DB_USERNAME APP_KEY";

/// Shell lines that write the standard settings: `always` on install (this server decides them), else only where they
/// are empty or missing (an update keeps what the owner changed).
fn env_sets(values: &[EnvValue], always: bool) -> String {
    values
        .iter()
        .map(|v| {
            let set = format!("{} {} \"$(q {})\"", if always { "env_set" } else { "env_default" }, v.key, shell_quote(&v.value));
            if v.with_example { format!("in_example {} && {set}", v.key) } else { set }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn env_checks(values: &[EnvValue]) -> String {
    let paths = values
        .iter()
        .filter_map(|v| {
            let kind = match v.kind {
                EnvKind::Value => return None,
                EnvKind::File => "file",
                EnvKind::Folder => "folder",
                EnvKind::Writable => "writable",
            };
            Some(format!("check_path {} {kind}", v.key))
        })
        .collect::<Vec<_>>()
        .join("\n");
    fill(CHECK_ENV, &[("Required", REQUIRED), ("Directory", directory()), ("paths", &paths)])
}

const SYNC_ENV: &str = r#"{{Environment}}
cd {{Directory}}
[ -f .env ] || fail "{{Directory}}/.env is missing: run Addons → CMS → Octane CMS."
# A copy first: it stays when the check below stops the update.
bak=".env.bak-$(date +%Y%m%d-%H%M%S)"
cp -p .env "$bak"
{{helpers}}
{{merge}}
echo "> This server's settings where they are empty"
{{sets}}
{{preload}}
{{checks}}
if cmp -s .env "$bak"; then
  rm -f "$bak"
  echo "  .env unchanged"
else
  echo "  .env updated (the old one is kept as $bak)"
fi
chmod 640 .env
chown www-data:www-data .env"#;

/// After an update (a new push): the settings the new .env.example has and .env lacks are added, this server's
/// standard settings filled in where they are empty (the owner's own values stay), and the result checked: the
/// required settings set, the gamedata files and folders there. Stops before the build when a required one is empty.
pub async fn sync_env(server: &dyn Server, site: Option<&WebAccessSettings>, log: Log<'_>) -> Result<()> {
    let values = standard_env(site);
    let body = fill(
        SYNC_ENV,
        &[
            ("Environment", ENVIRONMENT),
            ("Directory", directory()),
            ("helpers", ENV_HELPERS),
            ("merge", MERGE_EXAMPLE),
            ("sets", &env_sets(&values, false)),
            ("preload", &preload_lines(client_preload())),
            ("checks", &env_checks(&values)),
        ],
    );
    script::run(server, &script::with_prelude(&body), log, "Updating Octane CMS' .env failed", None).await
}

/// .env from .env.example when it is missing, with what this server decides: the site's address (ORIGIN), where it
/// listens (127.0.0.1:3003 behind NGINX and Traefik, the visitor's address from X-Forwarded-For), the hotel database,
/// RCON's secret, the badge, room ad and texts folders of gamedata, and a random APP_KEY once (AtomCMS' when the hotel
/// had it). The database login is the first that works of: the cms login saved on this computer, the one already in
/// .env, AtomCMS' cms login, or else a MariaDB account of its own (octanecms, only on the hotel database) made with
/// root.
pub async fn configure_env(server: &dyn Server, site: &WebAccessSettings, credentials: Option<&DatabaseCredentials>, log: Log<'_>) -> Result<()> {
    let values = standard_env(Some(site));
    let sets = env_sets(&values, true);
    let body = fill(
        CONFIGURE_ENV,
        &[
            ("Environment", ENVIRONMENT),
            ("Directory", directory()),
            ("helpers", ENV_HELPERS),
            ("merge", MERGE_EXAMPLE),
            ("sets", &sets),
            ("preload", &preload_lines(client_preload())),
            ("checks", &env_checks(&values)),
            ("EmulatorDirectory", &emulator::directory()),
            ("CmsUser", &shell_quote(credentials.map(|c| c.cms_user.as_str()).unwrap_or(""))),
            ("CmsPassword", &shell_quote(credentials.map(|c| c.cms_password.as_str()).unwrap_or(""))),
            ("AtomDirectory", &atom_cms::directory()),
            ("CmsPrivileges", mariadb::CMS_PRIVILEGES),
        ],
    );
    script::run(server, &script::with_prelude(&body), log, "Writing Octane CMS' .env failed", None).await
}

const BUILD: &str = r#"{{Environment}}
cd {{Directory}}
# Runs a command with its output as it comes (without empty lines), and returns the command's own exit code.
run() {
  rc=$(mktemp)
  ("$@" 2>&1; echo $? > "$rc") | grep --line-buffered -vE '^\s*$' || true
  code=$(cat "$rc"); rm -f "$rc"
  return "$code"
}
free_mb=$(df -Pm {{Directory}} | awk 'NR == 2 {print $4}')
[ "$free_mb" -ge 1024 ] || fail "Only $free_mb MB free on the disk of {{Directory}}; npm install and the build need at least 1 GB. Make room and run this step again."
# A build is skipped when the code, .env and Node.js are what the current build was made from (a re-run that only
# changed settings, or an update without new commits). The theme is chosen at build time (THEME in .env).
tree=$(git -c safe.directory="$PWD" rev-parse 'HEAD^{tree}' 2>/dev/null || true)
stamp="$tree $(sha256sum .env | cut -c1-16) $(node -v)"
if [ -n "$tree" ] && [ -f build/index.js ] && [ "$(cat build/.all-in-1-build 2>/dev/null)" = "$stamp" ]; then
  echo "> npm run build skipped: code, .env and Node.js are unchanged since the last build"
else
  # npm install, not npm ci: npm ci needs a package-lock.json, and Octane CMS' branches do not always have one. It
  # installs what package.json asks for (as package-lock.json pins it when there is one); the pull puts back a
  # package-lock.json it changes.
  {{CpuCheck}}
  echo "> npm install"
  run npm install --no-audit --no-fund || fail "npm install stopped (see above)."
  echo "> npm run build"
  run npm run build || fail "npm run build stopped (see above). The site keeps running its last build."
  [ -f build/index.js ] || fail "npm run build did not make build/index.js."
  [ -n "$tree" ] && echo "$stamp" > build/.all-in-1-build
fi
install -d storage
chown -R www-data:www-data {{Directory}}
chmod -R u+rwX,g+rX,o-w {{Directory}}"#;

/// npm install and npm run build (the SvelteKit Node server in build/). The running site keeps its build until the
/// service restarts.
pub async fn build(server: &dyn Server, log: Log<'_>) -> Result<()> {
    build_in(server, directory(), log).await
}

/// [`build`] for the Octane CMS in `dir` (the development server's copy).
pub async fn build_in(server: &dyn Server, dir: &str, log: Log<'_>) -> Result<()> {
    let body = fill(BUILD, &[("Environment", ENVIRONMENT), ("Directory", dir), ("CpuCheck", &crate::cpu::NODE_BUILD_CHECK.replace('\n', "\n  "))]);
    script::run(server, &script::with_prelude(&body), log, "Building Octane CMS failed", None).await
}

const STOP_SERVICE: &str = r#"if [ -d /run/systemd/system ]; then systemctl stop {{Service}} 2>/dev/null || true
else pkill -u www-data -f '{{Directory}}/build' 2>/dev/null || true; fi"#;

fn stop_service() -> String {
    fill(STOP_SERVICE, &[("Service", SERVICE), ("Directory", directory())])
}

const START_SERVICE: &str = r#"{{Environment}}
listener() { ss -Hltnp "sport = :{{Port}}" 2>/dev/null | grep -oE 'pid=[0-9]+' | head -1 | cut -d= -f2; }
# Octane CMS of an earlier run: its service, or its server started from this folder, also when the folder was deleted
# and cloned again since (the old process keeps running from the deleted files, "(deleted)" after its folder).
ours() {
  grep -qs '{{Service}}\.service' "/proc/$1/cgroup" ||
    tr '\0' ' ' < "/proc/$1/cmdline" 2>/dev/null | grep -qF '{{Directory}}/build' ||
    readlink "/proc/$1/cwd" 2>/dev/null | grep -q '^{{Directory}}\( (deleted)\)\?$'
}
pid=$(listener)
if [ -n "$pid" ]; then
  if ours "$pid"; then
    echo "> Port {{Port}}: the Octane CMS that ran before (pid $pid) is stopped first"
    {{StopService}}
    for i in $(seq 1 10); do [ -z "$(listener)" ] && break; sleep 1; done
    pid=$(listener)
    if [ -n "$pid" ] && ours "$pid"; then kill "$pid" 2>/dev/null; sleep 2; kill -9 "$pid" 2>/dev/null || true; fi
  fi
  pid=$(listener)
  if [ -n "$pid" ]; then
    ps -o pid=,user=,args= -p "$pid" | sed 's/^/  /'
    fail "Port {{Port}} is used by another program (above): Octane CMS runs on 127.0.0.1:{{Port}}. Stop that program first."
  fi
fi
echo "> {{ServiceFile}}"
cat > {{ServiceFile}} <<'UNIT'
# Octane CMS (written by All-in-1 Manager, Addons → CMS). NGINX (cms-{{SiteName}}) passes the site here.
[Unit]
Description=Octane CMS
After=network-online.target mariadb.service
Wants=network-online.target

[Service]
Type=simple
User=www-data
Group=www-data
WorkingDirectory={{Directory}}
Environment=NODE_ENV=production
ExecStart={{start}}
Restart=always
RestartSec=5
# A stop (also at shutdown or reboot) sends SIGTERM: Octane CMS closes its server and its database connections
# (SHUTDOWN_TIMEOUT=5 in .env) and ends. Whatever still runs after 20 seconds is killed, so a stop never hangs, and
# the exit code of a stop by SIGTERM counts as a clean one.
KillMode=mixed
TimeoutStopSec=20
SuccessExitStatus=143

[Install]
WantedBy=multi-user.target
UNIT
chmod 644 {{ServiceFile}}
if [ -d /run/systemd/system ]; then
  systemctl daemon-reload
  systemctl enable {{Service}} >/dev/null 2>&1
  systemctl restart {{Service}}
  echo "  {{Service}} enabled and (re)started"
else
  {{StopService}}
  touch {{LogFile}} && chown www-data {{LogFile}}
  # Only the server itself in the background, with no handle on this session's output (it would keep it open).
  cd {{Directory}}
  setsid runuser -u www-data -- env NODE_ENV=production {{start}} </dev/null >>{{LogFile}} 2>&1 &
  echo "  (no systemd on this machine: started directly, not at boot; log {{LogFile}})"
fi
# On its first start it sets up its tables in the hotel database.
for i in $(seq 1 60); do
  code=$(curl -s --noproxy '*' -o /dev/null --max-time 5 -w '%{http_code}' {{Upstream}}/ || true)
  [ -n "$code" ] && [ "$code" != 000 ] && break
  sleep 2
done
if [ -z "$code" ] || [ "$code" = 000 ]; then
  if [ -d /run/systemd/system ]; then journalctl -u {{Service}} -n 30 --no-pager 2>/dev/null | sed 's/^/  /'; else tail -30 {{LogFile}} | sed 's/^/  /'; fi
  fail "Octane CMS does not answer on {{Upstream}} after 2 minutes (its log is above)."
fi
echo "  {{Upstream}}/ answers HTTP $code"

# The website settings of this server's layout, once its tables are there: the hotel name, Octane on /client, the
# gamedata paths and RCON. Staff change them later in the housekeeping (Website settings).
db=$(grep -sE '^db.database=' {{EmulatorDirectory}}/config.ini | cut -d= -f2 | tr -d '[:space:]')
for i in $(seq 1 15); do mariadb -N "$db" -e 'SELECT 1 FROM website_settings LIMIT 1' >/dev/null 2>&1 && break; sleep 2; done
rcon=$(grep -sE '^rcon.port=' {{EmulatorDirectory}}/config.ini | cut -d= -f2 | tr -d '[:space:]')
echo "> website_settings: hotel name, nitro_path /client, the gamedata paths and RCON"
mariadb "$db" <<'SQL' || fail "Setting Octane CMS' website settings failed (see above)."
{{settings}}
SQL
mariadb "$db" -e "UPDATE website_settings SET \`value\` = '${rcon:-3001}' WHERE \`key\` = 'rcon_port'"
mariadb -N "$db" -e "SELECT CONCAT('  ', \`key\`, ' = ', \`value\`) FROM website_settings WHERE \`key\` IN ('hotel_name', 'nitro_path', 'badges_path', 'group_badge_path', 'furniture_icons_path', 'rcon_ip', 'rcon_port')""#;

/// The systemd service (as www-data, on 127.0.0.1:3003, at boot, with a stop that never hangs), started and waited
/// for; then the website settings of this server's layout.
pub async fn start_service(server: &dyn Server, hotel_name: &str, log: Log<'_>) -> Result<()> {
    let start = format!("/usr/bin/node --env-file={0}/.env {0}/build/index.js", directory());
    let settings = website_settings(hotel_name)
        .iter()
        .map(|(k, v)| format!("UPDATE website_settings SET `value` = {} WHERE `key` = {};", script::sql_literal(v), script::sql_literal(k)))
        .collect::<Vec<_>>()
        .join("\n");
    let text = fill(
        START_SERVICE,
        &[
            ("Environment", ENVIRONMENT),
            ("Port", &PORT.to_string()),
            ("Directory", directory()),
            ("ServiceFile", SERVICE_FILE),
            ("SiteName", SITE_NAME),
            ("start", &start),
            ("Service", SERVICE),
            ("StopService", &stop_service()),
            ("LogFile", LOG_FILE),
            ("Upstream", UPSTREAM),
            ("EmulatorDirectory", &emulator::directory()),
        ],
    );
    let body = fill(&text, &[("settings", &settings)]);
    script::run(server, &script::with_prelude(&body), log, "Starting Octane CMS failed", None).await
}

/// The website settings this server decides (the same paths as AtomCMS gets).
pub fn website_settings(hotel_name: &str) -> Vec<(String, String)> {
    atom_cms::website_settings(hotel_name).into_iter().filter(|(k, _)| k != "theme").collect()
}

const RESTART: &str = r#"if [ -d /run/systemd/system ] && [ -f {{ServiceFile}} ]; then
  echo "> systemctl restart {{Service}}"
  systemctl restart {{Service}}
  for i in $(seq 1 30); do
    code=$(curl -s --noproxy '*' -o /dev/null --max-time 5 -w '%{http_code}' {{Upstream}}/ || true)
    [ -n "$code" ] && [ "$code" != 000 ] && break
    sleep 2
  done
  [ -n "$code" ] && [ "$code" != 000 ] || { journalctl -u {{Service}} -n 30 --no-pager 2>/dev/null | sed 's/^/  /'; fail "Octane CMS does not answer after the restart (its log is above)."; }
  echo "  {{Upstream}}/ answers HTTP $code"
fi"#;

/// Restarts the service on a new build (Tools → Update Octane CMS).
pub async fn restart(server: &dyn Server, log: Log<'_>) -> Result<()> {
    let body = fill(RESTART, &[("ServiceFile", SERVICE_FILE), ("Service", SERVICE), ("Upstream", UPSTREAM)]);
    script::run(server, &script::with_prelude(&body), log, "Restarting Octane CMS failed", None).await
}

const REMOVE_SERVICE: &str = r#"{{StopService}}
if [ -d /run/systemd/system ]; then systemctl disable {{Service}} >/dev/null 2>&1 || true; fi
echo "> {{Service}} stopped and off at boot"
if [ {{delete}} = yes ]; then
  rm -f {{ServiceFile}}
  [ -d /run/systemd/system ] && systemctl daemon-reload
  echo "  {{ServiceFile}} deleted"
fi
true"#;

/// Stops and disables the service; with `delete` also its unit. (Used by the Remove CMS step.)
pub async fn remove_service(server: &dyn Server, delete: bool, log: Log<'_>) -> Result<()> {
    let body = fill(
        REMOVE_SERVICE,
        &[("StopService", &stop_service()), ("Service", SERVICE), ("delete", if delete { "yes" } else { "no" }), ("ServiceFile", SERVICE_FILE)],
    );
    script::run(server, &script::with_prelude(&body), log, "Stopping Octane CMS failed", None).await
}

const TEST: &str = r#"url="{{Scheme}}://{{name}}"
c() { curl -s --noproxy '*' -k --max-time 20 --resolve "{{name}}:{{port}}:127.0.0.1" "$@"; }
echo "> $url/ (Octane CMS)"
code=$(c -o /dev/null -w '%{http_code}' "$url/" || true)
echo "  HTTP $code"
case "$code" in
  2*|3*) ;;
  000|"") fail "Nothing answers on $url/." ;;
  502|504) fail "$url/ answers HTTP $code: NGINX does not reach Octane CMS on {{Upstream}}." ;;
  *) echo "  Octane CMS answers HTTP $code: see its log (journalctl -u {{Service}})." ;;
esac
echo "> $url/client/ (Octane)"
c "$url/client/" | grep -q 'configuration/bootstrap.js' || fail "$url/client/ does not serve Octane."
echo "  index.html OK"
echo "> $url/api/health (Polaris)"
echo "  HTTP $(c -o /dev/null -w '%{http_code}' "$url/api/health" || true)""#;

/// Checks through Traefik that the CMS on /, Octane on /client/ and Polaris' /api/health answer.
pub async fn test(server: &dyn Server, site: &WebAccessSettings, log: Log<'_>) -> Result<()> {
    let (name, port) = atom_cms::traefik_target(site);
    let body = fill(TEST, &[("Scheme", site.scheme()), ("name", &name), ("port", port), ("Upstream", UPSTREAM), ("Service", SERVICE)]);
    script::run(server, &script::with_prelude(&body), log, "Testing Octane CMS failed", None).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_settings_follow_atomcms_without_its_theme() {
        let settings = website_settings("Habbo");
        assert!(settings.iter().any(|(k, v)| k == "nitro_path" && v == "/client"));
        assert!(settings.iter().any(|(k, v)| k == "hotel_name" && v == "Habbo"));
        assert!(!settings.iter().any(|(k, _)| k == "theme"));
    }

    #[test]
    fn avatar_paths_follow_the_layout_and_wait_for_the_example() {
        let values = standard_env(None);
        let get = |key: &str| values.iter().find(|v| v.key == key).cloned().unwrap();
        assert_eq!(get("AVATAR_FIGUREDATA").value, octane::gamedata_path("figuredata"));
        assert_eq!(get("AVATAR_FIGUREMAP").value, octane::gamedata_path("figuremap"));
        assert_eq!(get("AVATAR_ACTIONS").value, octane::gamedata_path("avatar_actions"));
        assert_eq!(get("AVATAR_CLOTHES").value, octane::gamedata_path("clothes"));
        assert_eq!(get("AVATAR_EFFECTMAP").value, octane::gamedata_path("effectmap"));
        assert_eq!(get("AVATAR_EFFECTS").value, octane::gamedata_path("effects"));
        assert!(get("AVATAR_EFFECTS").with_example);
        assert!(get("AVATAR_CLOTHES").with_example);
        assert!(!values.iter().any(|v| v.key == "ORIGIN"));
        let sets = env_sets(&values, false);
        assert!(sets.contains("in_example AVATAR_FIGUREDATA && env_default AVATAR_FIGUREDATA"));
        assert!(sets.contains("env_default PORT \"$(q '3003')\""));
        assert!(env_checks(&values).contains("check_path AVATAR_CLOTHES folder"));
    }

    #[test]
    fn the_unit_stops_without_hanging() {
        assert!(START_SERVICE.contains("KillMode=mixed\nTimeoutStopSec=20\nSuccessExitStatus=143"));
    }
}
