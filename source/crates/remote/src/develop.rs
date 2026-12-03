//! Addons → Development server: a second hotel on a name of its own (dev.example.com) in /var/www/develop, for trying
//! out changes without touching the live hotel. It has its own emulator clone and build (service emulator-dev, game
//! port 3010, RCON 3011, websocket 2097), its own copy of the database (<database>_dev), and its own Octane and
//! Octane-Renderer clones and build. It shares the hotel's gamedata to save space: its NGINX site serves
//! /var/www/develop/gamedata first and the hotel's gamedata for everything not there. Everything the dev emulator
//! writes (camera photos, badges, profile images, the furniture editor's furnidata) goes to /var/www/develop/gamedata,
//! so the live hotel's files are never changed.

use crate::script::{self, fill, sql_literal, ScriptValues};
use crate::server::{shell_quote, Log, Result, Server};
use crate::web_access::{self, WebAccessSettings};

/// The development server's root: its clones, logs, gamedata overlay and settings live here.
pub const ROOT: &str = "/var/www/develop";
pub const SERVICE: &str = "emulator-dev";
pub const GAME_PORT: &str = "3010";
pub const RCON_PORT: &str = "3011";
/// Polaris' websocket and API port of the dev emulator (the hotel's is 2096).
pub const WS_PORT: &str = "2097";
/// The dev settings (address, NGINX port, database), read back by [`inspect`].
pub fn settings_file() -> String {
    format!("{ROOT}/develop.env")
}

/// The emulator settings that name a place the emulator writes: they go to the dev gamedata.
pub const WRITABLE_SETTINGS: [&str; 5] =
    ["imager.location.output.camera", "imager.location.output.thumbnail", "imager.location.output.badges", "profile.images.location", "items.furnidata.path"];

fn base_name(path: &str) -> &str {
    path.trim_end_matches('/').rsplit('/').next().unwrap_or(path)
}

/// The dev clone of the emulator repository (/var/www/develop/emulator).
pub fn emulator_repository() -> String {
    format!("{ROOT}/{}", base_name(&crate::emulator::repository()))
}

/// The dev emulator's directory, with config.ini and the start script.
pub fn emulator_directory() -> String {
    format!("{}/Emulator", emulator_repository())
}

pub fn log_directory() -> String {
    format!("{ROOT}/logs")
}

/// The gamedata the dev emulator writes to, served before the hotel's gamedata.
pub fn gamedata() -> String {
    format!("{ROOT}/gamedata")
}

/// The dev Octane and Octane-Renderer clones (same folder names as the hotel's, so Octane finds its renderer).
pub fn client_dirs() -> crate::octane::ClientDirs {
    crate::octane::ClientDirs {
        octane: format!("{ROOT}/{}", base_name(&crate::octane::octane())),
        renderer: format!("{ROOT}/{}", base_name(&crate::octane::renderer())),
        emulator: emulator_directory(),
    }
}

/// The dev site's NGINX file, next to the hotel's.
pub fn site_file() -> String {
    let hotel = crate::hotel_site::file();
    let folder = crate::octane::parent_folder(hotel);
    let conf = if hotel.ends_with(".conf") { ".conf" } else { "" };
    format!("{folder}/hotel-develop{conf}")
}

pub fn routes_file() -> String {
    format!("{}/dynamic/develop.yml", web_access::traefik_directory())
}

/// The dev site as the client and Polaris see it: the dev name, with the hotel's https and Cloudflare, without a CMS
/// (Octane is the site) and through Traefik.
pub fn dev_site(address: &str, hotel: &WebAccessSettings) -> WebAccessSettings {
    WebAccessSettings::new(address, hotel.https, hotel.cloudflare)
}

/// A dev site file's gamedata path for a hotel gamedata path: the same place under /var/www/develop/gamedata. None
/// for a path outside the hotel's gamedata.
pub fn overlay_path(path: &str) -> Option<String> {
    let hotel = crate::octane::gamedata();
    let hotel = hotel.trim_end_matches('/');
    if path == hotel {
        return Some(gamedata());
    }
    path.strip_prefix(&format!("{hotel}/")).map(|rest| format!("{}/{rest}", gamedata()))
}

/// What is wrong with the dev name: a host name of its own (not the hotel's address, its www name or the websocket
/// proxy's name).
pub fn address_problem(address: &str, hotel: &WebAccessSettings) -> Option<&'static str> {
    if let Some(problem) = crate::ws_proxy::host_problem(address, hotel) {
        return Some(problem);
    }
    if hotel.ws_host.as_deref().is_some_and(|h| h.eq_ignore_ascii_case(address.trim())) {
        return Some("That is the websocket proxy's name: the development server needs a name of its own.");
    }
    None
}

/// The development server as it is on the server.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DevelopState {
    /// The dev name, when it is set up.
    pub address: Option<String>,
    pub database: Option<String>,
    pub database_present: bool,
    pub emulator_present: bool,
    pub octane_present: bool,
    pub built: bool,
    pub running: bool,
    /// The hotel's database (production), from its config.ini.
    pub hotel_database: Option<String>,
}

const INSPECT: &str = r#"[ -f {{SettingsFile}} ] && sed 's/^/dev_/' {{SettingsFile}}
prod=$(grep -sE '^db.database=' {{HotelEmulator}}/config.ini | cut -d= -f2 | tr -d '[:space:]')
echo "proddb=$prod"
dev=$(grep -sE '^db.database=' {{Emulator}}/config.ini | cut -d= -f2 | tr -d '[:space:]')
[ -n "$dev" ] || dev="${prod:+${prod}_dev}"
echo "devdb=$dev"
[ -n "$dev" ] && echo "devdbthere=$(mariadb -N -e "SELECT 1 FROM information_schema.SCHEMATA WHERE SCHEMA_NAME = '$dev'" 2>/dev/null)"
echo "emulator=$([ -f {{Emulator}}/pom.xml ] && echo yes)"
echo "octane=$([ -f {{Octane}}/package.json ] && echo yes)"
echo "built=$([ -f {{Octane}}/dist/index.html ] && ls {{Emulator}}/target/*-jar-with-dependencies.jar >/dev/null 2>&1 && echo yes)"
echo "running=$(systemctl is-active --quiet {{Service}} 2>/dev/null && echo yes)""#;

pub async fn inspect(server: &dyn Server) -> Result<DevelopState> {
    let dirs = client_dirs();
    let command = fill(
        INSPECT,
        &[
            ("SettingsFile", &settings_file()),
            ("HotelEmulator", &crate::emulator::directory()),
            ("Emulator", &emulator_directory()),
            ("Octane", &dirs.octane),
            ("Service", SERVICE),
        ],
    );
    let output = server.run_as_root(&command).await?.output;
    Ok(parse_state(&ScriptValues::parse(&output)))
}

fn parse_state(values: &ScriptValues) -> DevelopState {
    DevelopState {
        address: values.string("dev_ADDRESS"),
        database: values.string("devdb"),
        database_present: values.get("devdbthere") == Some("1"),
        emulator_present: values.yes("emulator"),
        octane_present: values.yes("octane"),
        built: values.yes("built"),
        running: values.yes("running"),
        hotel_database: values.string("proddb"),
    }
}

const CHECK: &str = r#"[ -d /run/systemd/system ] || fail "The development server runs its emulator as the service {{Service}}: this server has no systemd."
[ -f {{HotelEmulator}}/config.ini ] || fail "The emulator is not set up yet: run the Emulator step first."
[ -f {{HotelOctane}}/package.json ] || fail "Octane is not cloned yet: run the Octane steps first."
for p in {{GamePort}} {{RconPort}} {{WsPort}} ; do
  if ss -Hltn "sport = :$p" 2>/dev/null | grep -q . && ! systemctl is-active --quiet {{Service}}; then
    fail "Port $p, which the development emulator uses, is in use by another program: $(ss -Hltnp "sport = :$p" | grep -oE 'users:\(\("[^"]+"' | head -1 | cut -d'"' -f2)"
  fi
done
free=$(df -Pm {{Parent}} | awk 'NR == 2 {print $4}')
echo "> {{Parent}}: ${free} MB free"
[ "${free:-0}" -ge 2048 ] || fail "Less than 2 GB is free on {{Parent}}: the clones, builds and database copy need more."
if getent ahosts {{Address}} >/dev/null 2>&1; then
  echo "> {{Address}}: $(getent ahosts {{Address}} | awk '{print $1}' | sort -u | tr '\n' ' ')"
else
  echo "> {{Address}} has no DNS record yet: point it at this server (like {{HotelAddress}}), or the certificate cannot be issued."
fi"#;

/// Checks the hotel parts the development server is made from, the ports and the disk.
pub async fn check(server: &dyn Server, address: &str, hotel: &WebAccessSettings, log: Log<'_>) -> Result<()> {
    let body = fill(
        CHECK,
        &[
            ("Service", SERVICE),
            ("HotelEmulator", &crate::emulator::directory()),
            ("HotelOctane", &crate::octane::octane()),
            ("GamePort", GAME_PORT),
            ("RconPort", RCON_PORT),
            ("WsPort", WS_PORT),
            ("Parent", &crate::octane::parent_folder(ROOT)),
            ("Address", address),
            ("HotelAddress", &hotel.address),
        ],
    );
    script::run(server, &script::with_prelude(&body), log, "Checking the server for the development server failed", None).await
}

// A clone of a hotel repository on the server itself (no download), with the same branch, and origin set to the
// hotel's origin so a git pull in the dev clone fetches from the same place. An existing dev clone is kept.
const CLONE: &str = r#"src={{source}}
dst={{target}}
g() { git -c safe.directory='*' "$@"; }
[ -d "$src/.git" ] || fail "$src is not a git clone."
install -d -m 755 {{Root}}
if [ -d "$dst/.git" ]; then
  echo "> $dst: already there, kept ($(g -C "$dst" rev-parse --abbrev-ref HEAD) $(g -C "$dst" log -1 --format=%h))"
else
  branch=$(g -C "$src" rev-parse --abbrev-ref HEAD)
  origin=$(g -C "$src" remote get-url origin 2>/dev/null || true)
  echo "> git clone $src ($branch) $dst"
  rm -rf "$dst"
  g clone -q --no-hardlinks --branch "$branch" "$src" "$dst"
  [ -n "$origin" ] && g -C "$dst" remote set-url origin "$origin"
  echo "  $(g -C "$dst" log -1 --format='%h %s')${origin:+, origin $origin}"
fi
{{owner}}"#;

async fn clone(server: &dyn Server, source: &str, target: &str, owner: &str, log: Log<'_>) -> Result<()> {
    let owner = if owner.is_empty() { String::new() } else { format!("chown -R {owner} \"$dst\"") };
    let body = fill(CLONE, &[("source", &shell_quote(source)), ("target", &shell_quote(target)), ("Root", ROOT), ("owner", &owner)]);
    script::run(server, &script::with_prelude(&body), log, &format!("Cloning {source} to {target} failed"), None).await
}

/// The dev emulator: a clone of the hotel's emulator repository, owned by the emulator account, built with its JDK.
/// Returns the built JAR.
pub async fn clone_and_build_emulator(server: &dyn Server, java_home: &str, log: Log<'_>) -> Result<String> {
    let owner = format!("{}:www-data", crate::emulator::account());
    clone(server, &crate::emulator::repository(), &emulator_repository(), &owner, log).await?;
    crate::emulator::build_in(server, &emulator_directory(), java_home, log).await
}

/// The dev Octane and Octane-Renderer clones.
pub async fn clone_client(server: &dyn Server, log: Log<'_>) -> Result<()> {
    let dirs = client_dirs();
    clone(server, &crate::octane::renderer(), &dirs.renderer, "", log).await?;
    clone(server, &crate::octane::octane(), &dirs.octane, "", log).await
}

const DATABASE: &str = r#"prod=$(grep -sE '^db.database=' {{HotelEmulator}}/config.ini | cut -d= -f2 | tr -d '[:space:]')
user=$(grep -sE '^db.username=' {{HotelEmulator}}/config.ini | cut -d= -f2 | tr -d '[:space:]')
[ -n "$prod" ] || fail "{{HotelEmulator}}/config.ini has no db.database: run the Emulator step first."
case "$prod$user" in *[!A-Za-z0-9_]*) fail "The database or user name in config.ini has characters this step does not handle ($prod, $user)." ;; esac
dev="${prod}_dev"
there=$(mariadb -N -e "SELECT 1 FROM information_schema.SCHEMATA WHERE SCHEMA_NAME = '$dev'")
if [ "$there" = 1 ] && [ {{refresh}} != yes ]; then
  echo "> Database $dev: already there, kept ($(mariadb -N -e "SELECT COUNT(*) FROM information_schema.TABLES WHERE TABLE_SCHEMA = '$dev'") tables)"
else
  if systemctl is-active --quiet {{Service}}; then echo "> Stopping {{Service}}"; systemctl stop {{Service}}; fi
  charset=$(mariadb -N -e "SELECT CONCAT(DEFAULT_CHARACTER_SET_NAME, ' COLLATE ', DEFAULT_COLLATION_NAME) FROM information_schema.SCHEMATA WHERE SCHEMA_NAME = '$prod'")
  echo "> Database $dev: a copy of $prod ($(mariadb -N -e "SELECT ROUND(SUM(DATA_LENGTH + INDEX_LENGTH) / 1048576) FROM information_schema.TABLES WHERE TABLE_SCHEMA = '$prod'") MB, the hotel keeps running)"
  mariadb -e "DROP DATABASE IF EXISTS \`$dev\`; CREATE DATABASE \`$dev\` CHARACTER SET $charset;"
  set -o pipefail
  start=$(date +%s)
  mariadb-dump --single-transaction --quick --routines --triggers --events "$prod" | mariadb "$dev" || fail "Copying $prod to $dev failed (see above)."
  echo "  $(mariadb -N -e "SELECT COUNT(*) FROM information_schema.TABLES WHERE TABLE_SCHEMA = '$dev'") tables copied in $(( $(date +%s) - start )) seconds"
  echo "COPIED=yes"
fi
[ -n "$user" ] && mariadb -e "GRANT ALL PRIVILEGES ON \`$dev\`.* TO '$user'@'localhost'; FLUSH PRIVILEGES;" && echo "  $user@localhost may use $dev"
echo "DATABASE=$dev""#;

/// The dev database (<hotel database>_dev): a copy of the hotel's, made once or again with `refresh`, with the
/// emulator's database account allowed on it. Returns its name and whether it was copied now.
pub async fn copy_database(server: &dyn Server, refresh: bool, log: Log<'_>) -> Result<(String, bool)> {
    let body = fill(
        DATABASE,
        &[("HotelEmulator", &crate::emulator::directory()), ("refresh", if refresh { "yes" } else { "no" }), ("Service", SERVICE)],
    );
    let values = script::run_capturing(server, &script::with_prelude(&body), log, "Copying the database failed", &["DATABASE", "COPIED"], None).await?;
    Ok((values.or_empty("DATABASE").to_string(), values.yes("COPIED")))
}

/// The SQL that points the dev database's settings at the development server: the dev name instead of the hotel's
/// URL, the dev gamedata for every place the emulator writes, the dev Octane for the furniture editor, the dev
/// websocket port and whitelist.
pub fn settings_sql(dev: &WebAccessSettings, hotel: &WebAccessSettings) -> String {
    let hotel_gamedata = crate::octane::gamedata().trim_end_matches('/').to_string();
    let hotel_root = crate::octane::parent_folder(&hotel_gamedata);
    let hotel_octane = crate::octane::octane();
    let writable = WRITABLE_SETTINGS.iter().map(|k| sql_literal(k)).collect::<Vec<_>>().join(", ");
    let whitelist = sql_literal(&crate::harden::whitelist_host(dev));
    let mut urls = vec![hotel.url()];
    if let Some(alias) = hotel.www_alias() {
        urls.push(format!("{}://{alias}", hotel.scheme()));
    }
    let replace_urls: String = urls
        .iter()
        .map(|url| {
            format!(
                "UPDATE emulator_settings SET `value` = REPLACE(`value`, {u}, {d}) WHERE LOCATE({u}, `value`) > 0;\n",
                u = sql_literal(url),
                d = sql_literal(&dev.url())
            )
        })
        .collect();
    let move_prefix = |column: &str, from: &str, to: &str| {
        let (from, slash, to) = (sql_literal(from), sql_literal(&format!("{from}/")), sql_literal(to));
        format!(
            "{column} = CONCAT({to}, SUBSTRING({column}, CHAR_LENGTH({from}) + 1)) WHERE ({column} = {from} OR LEFT({column}, CHAR_LENGTH({slash})) = {slash})"
        )
    };
    format!(
        "-- The places the emulator writes: the development server's gamedata.\n\
         UPDATE emulator_settings SET {gamedata} AND `key` IN ({writable});\n\
         -- The furniture editor: the dev Octane's configuration, and the dev root for the paths of its URLs.\n\
         UPDATE emulator_settings SET {octane} AND `key` = 'furni.editor.renderer.config.path';\n\
         UPDATE emulator_settings SET `value` = {root} WHERE `key` = 'furni.editor.asset.base.path' AND TRIM(TRAILING '/' FROM `value`) = {hotel_root};\n\
         UPDATE emulator_settings SET {asset_base} AND `key` = 'furni.editor.asset.base.path';\n\
         -- The hotel's address: the dev name.\n\
         {replace_urls}\
         DELETE FROM emulator_settings WHERE `key` IN ('ws.whitelist', 'websockets.whitelist', 'ws.port');\n\
         INSERT INTO emulator_settings (`key`, `value`) VALUES ('ws.whitelist', {whitelist}), ('websockets.whitelist', {whitelist}), ('ws.port', '{port}');\n\
         UPDATE emulator_settings SET `value` = '{port}' WHERE `key` = 'ws.nitro.port';\n",
        gamedata = move_prefix("`value`", &hotel_gamedata, &gamedata()),
        octane = move_prefix("`value`", &hotel_octane, &client_dirs().octane),
        root = sql_literal(ROOT),
        hotel_root = sql_literal(&hotel_root),
        asset_base = move_prefix("`value`", &hotel_gamedata, &gamedata()),
        port = WS_PORT,
    )
    + &format!(
        "-- Custom badges (a table of its own).\n\
         UPDATE users_custom_badge_settings SET {badges};\n",
        badges = move_prefix("badge_path", &hotel_gamedata, &gamedata())
    )
}

const CONFIGURE: &str = r#"sql=$(mktemp)
trap 'rm -f "$sql"' EXIT
cat > "$sql"
src={{HotelEmulator}}
d={{Emulator}}
db={{Database}}
[ -f "$d/pom.xml" ] || fail "$d is missing: the emulator clone failed."

echo "> $d/config.ini: the hotel's, with database $db, game port {{GamePort}}, RCON {{RconPort}}, websocket {{WsPort}}"
[ -f "$d/config.ini" ] || install -m 0640 -o {{Account}} -g www-data "$src/config.ini" "$d/config.ini"
set_key() {
  if grep -qE "^$1[[:space:]]*=" "$d/config.ini"; then sed -i -E "s#^$1[[:space:]]*=.*#$1=$2#" "$d/config.ini"; else echo "$1=$2" >> "$d/config.ini"; fi
}
set_key db.database "$db"
set_key game.port {{GamePort}}
set_key rcon.port {{RconPort}}
set_key ws.port {{WsPort}}
chown {{Account}}:www-data "$d/config.ini"
chmod 640 "$d/config.ini"

echo "> $d/emulator (logs in {{Logs}})"
install -d -m 2750 -o {{Account}} -g www-data {{Logs}}
[ -f "$src/emulator" ] || fail "$src/emulator is missing: run the Emulator step first."
sed -E "s#^LOG_DIR=.*#LOG_DIR={{Logs}}#; s#used by emulator.service#used by {{Service}}.service (the development server)#" "$src/emulator" > "$d/emulator"
chown {{Account}}:www-data "$d/emulator"
chmod 755 "$d/emulator"

echo "> /etc/systemd/system/{{Service}}.service"
sed -E "s#^Description=.*#Description=Polaris emulator (development server)#; s#^WorkingDirectory=.*#WorkingDirectory=$d#; s#^ExecStart=.*#ExecStart=$d/emulator#" \
  /etc/systemd/system/emulator.service > /etc/systemd/system/{{Service}}.service
grep -q "^ExecStart=$d/emulator" /etc/systemd/system/{{Service}}.service || fail "emulator.service is missing: run the Emulator step first."
chmod 644 /etc/systemd/system/{{Service}}.service
systemctl daemon-reload
systemctl enable {{Service}} >/dev/null 2>&1

echo "> {{Gamedata}}: what the development emulator writes (the rest comes from {{HotelGamedata}})"
install -d -m 2775 -o www-data -g www-data {{Gamedata}} {{folders}}
furni={{Furnidata}}
devfurni={{DevFurnidata}}
if [ -n "$devfurni" ] && [ -e "$furni" ] && { [ ! -e "$devfurni" ] || [ {{refresh}} = yes ]; }; then
  install -d -m 2775 -o www-data -g www-data "$(dirname "$devfurni")"
  rm -rf "$devfurni"
  cp -a "$furni" "$devfurni"
  chown -R www-data:www-data "$devfurni"
  chmod -R g+w "$devfurni"
  echo "  $devfurni: a copy of the hotel's, for the furniture editor"
fi

echo "> emulator_settings in $db"
mariadb "$db" < "$sql" 2>&1 | grep -v "users_custom_badge_settings' doesn't exist" || true
mariadb -N "$db" -e "SELECT \`key\`, \`value\` FROM emulator_settings WHERE \`key\` IN ({{shown}}) ORDER BY \`key\`" | sed 's/^/    /; s/\t/ = /'

echo "> Starting {{Service}}"
log={{Logs}}/emulator.log
[ -f "$log" ] && mv "$log" "$log.$(date +%H%M%S_%d-%m-%Y)"
systemctl restart {{Service}}
for i in $(seq 1 300); do
  sleep 2
  if grep -q 'successfully loaded' "$log" 2>/dev/null; then echo "  loaded after $((i * 2)) seconds"; break; fi
  if grep -q 'startup was aborted' "$log" 2>/dev/null || ! systemctl is-active --quiet {{Service}}; then
    [ $i -gt 3 ] || continue
    echo "  --- last lines of $log ---"; tail -25 "$log" 2>/dev/null | sed 's/^/  /'
    fail "The development emulator stopped during startup. See $log."
  fi
  [ $i -lt 300 ] || fail "The development emulator did not finish loading within 10 minutes. See $log."
done
grep -E 'Started (Game|RCON) Server' "$log" | sed 's/^.*| /  /'"#;

/// config.ini (the hotel's with the dev database and ports), the start script and emulator-dev.service, the gamedata
/// overlay with a copy of the furnidata, the dev settings in the dev database, then starts the dev emulator.
pub async fn configure_emulator(server: &dyn Server, dev: &WebAccessSettings, hotel: &WebAccessSettings, database: &str, refresh: bool, log: Log<'_>) -> Result<()> {
    let folders = WRITABLE_SETTINGS[..3]
        .iter()
        .filter_map(|key| {
            let path = match *key {
                "imager.location.output.camera" => crate::hotel_site::camera(),
                "imager.location.output.thumbnail" => format!("{}/thumb", crate::hotel_site::camera()),
                _ => crate::octane::gamedata_path("badges"),
            };
            overlay_path(&path)
        })
        .collect::<Vec<_>>()
        .join(" ");
    let furnidata = crate::octane::furnidata();
    let dev_furnidata = overlay_path(&furnidata).unwrap_or_default();
    let shown = ["ws.port", "ws.whitelist", "camera.url", "imager.location.output.camera", "imager.location.output.badges", "items.furnidata.path", "furni.editor.renderer.config.path"]
        .iter()
        .map(|k| sql_literal(k))
        .collect::<Vec<_>>()
        .join(", ");
    let body = fill(
        CONFIGURE,
        &[
            ("HotelEmulator", &crate::emulator::directory()),
            ("Emulator", &emulator_directory()),
            ("Database", database),
            ("GamePort", GAME_PORT),
            ("RconPort", RCON_PORT),
            ("WsPort", WS_PORT),
            ("Account", &crate::emulator::account()),
            ("Logs", &log_directory()),
            ("Service", SERVICE),
            ("Gamedata", &gamedata()),
            ("HotelGamedata", &crate::octane::gamedata()),
            ("folders", &folders),
            ("Furnidata", &shell_quote(&furnidata)),
            ("DevFurnidata", &shell_quote(&dev_furnidata)),
            ("refresh", if refresh { "yes" } else { "no" }),
            ("shown", &shown),
        ],
    );
    let sql = settings_sql(dev, hotel);
    script::run(server, &script::with_prelude(&body), log, "Setting up the development emulator failed", Some(&sql)).await
}

const CLIENT_CONFIGURATION: &str = r#"src={{HotelConfiguration}}
dst={{Configuration}}
[ -d "$dst" ] || fail "$dst is missing: the Octane clone failed."
# The hotel's own configuration (not in git) for the files the dev client does not have yet; the dev name instead of
# the hotel's address in them. The configuration step then sets the dev URLs.
n=0
for f in "$src"/*.json "$src"/*.jsonc "$src"/config/*.jsonc; do
  [ -f "$f" ] || continue
  rel=${f#$src/}
  case "$rel" in *example*) continue ;; esac
  [ -e "$dst/$rel" ] && continue
  install -d "$(dirname "$dst/$rel")"
  cp -p "$f" "$dst/$rel"
  n=$((n + 1))
done
echo "> $dst: $n file(s) of the hotel's configuration copied"
for f in "$dst"/*.json "$dst"/*.jsonc "$dst"/config/*.jsonc; do
  [ -f "$f" ] || continue
  sed -i -E {{replace}} "$f"
done"#;

/// The dev client: the hotel's configuration (copied once) on the dev name, Octane's configuration step for the dev
/// site (its own login screen, no CMS), yarn install and the build.
pub async fn configure_and_build_client(server: &dyn Server, dev: &WebAccessSettings, hotel: &WebAccessSettings, log: Log<'_>) -> Result<()> {
    let dirs = client_dirs();
    // http(s):// and ws(s):// on the hotel's address (and its www name) become the dev name.
    let mut hosts = vec![hotel.address.clone()];
    hosts.extend(hotel.www_alias());
    let replace = hosts
        .iter()
        .map(|host| format!("-e {}", shell_quote(&format!("s#(https?|wss?)://{}#\\1://{}#g", crate::hotel_site::regex_escape(host), dev.address))))
        .collect::<Vec<_>>()
        .join(" ");
    let body = fill(
        CLIENT_CONFIGURATION,
        &[("HotelConfiguration", &crate::octane::configuration_directory()), ("Configuration", &dirs.configuration()), ("replace", &replace)],
    );
    script::run(server, &script::with_prelude(&body), log, "Copying the hotel's Octane configuration failed", None).await?;
    crate::octane::yarn_install(server, &dirs.renderer, log, false).await?;
    crate::octane::yarn_install(server, &dirs.octane, log, false).await?;
    crate::octane::configure_in(server, &dirs, dev, log, true).await?;
    crate::octane::build_in(server, &dirs, dev, log).await
}

const SITE: &str = r#"# The development server (written by All-in-1 Manager, Addons → Development server).
# Traefik answers for {{Url}} and passes it to 127.0.0.1:@PORT@; /ws and /api go to the development emulator
# on 127.0.0.1:{{WsPort}}. /gamedata is {{DevGamedata}} first (what the development emulator writes), then the
# hotel's {{Gamedata}}.

map $http_origin $develop_cors_origin {
    default "";
    "~^https?://{{originHost}}$" $http_origin;
}

server {
    listen 127.0.0.1:@PORT@;
    server_name {{Address}};

    root {{Dist}};
    index index.html;

    autoindex     off;
    server_tokens off;
{{noPhp}}
    include {{RealIpFile}};
    real_ip_header    X-Forwarded-For;
    real_ip_recursive on;

    add_header X-Content-Type-Options "nosniff" always;
    add_header X-Robots-Tag           "noindex, nofollow" always;

    gzip            on;
    gzip_vary       on;
    gzip_comp_level 5;
    gzip_min_length 1024;
    gzip_types      application/json application/javascript text/css text/plain text/xml application/xml image/svg+xml font/ttf font/otf application/wasm;

    access_log {{LogDirectory}}/develop-access.log;
    error_log  {{LogDirectory}}/develop-error.log;

{{locations}}

    # The development server's own gamedata first, then the hotel's.
    location /gamedata/ {
        root {{Root}};
{{preflight}}
        add_header Access-Control-Allow-Origin $develop_cors_origin always;
        add_header Vary                        Origin               always;
        try_files $uri @hotel_gamedata;
    }

    location @hotel_gamedata {
        rewrite ^/gamedata/(.*)$ /$1 break;
        root {{Gamedata}};
        add_header Access-Control-Allow-Origin $develop_cors_origin always;
        add_header Vary                        Origin               always;
    }

    location /custom/ {
        alias {{Gamedata}}/custom/;
    }
}"#;

/// The dev site's NGINX configuration; @PORT@ is set on the server.
pub fn site_config(dev: &WebAccessSettings) -> String {
    let preflight = crate::hotel_site::PREFLIGHT.replace("$hotel_cors_origin", "$develop_cors_origin");
    let text = fill(
        SITE,
        &[
            ("Url", &dev.url()),
            ("WsPort", WS_PORT),
            ("DevGamedata", &gamedata()),
            ("Gamedata", crate::octane::gamedata().trim_end_matches('/')),
            ("originHost", &crate::hotel_site::regex_escape(&dev.address)),
            ("Address", &dev.address),
            ("Dist", &client_dirs().dist()),
            ("RealIpFile", crate::hotel_site::REAL_IP_FILE),
            ("LogDirectory", crate::hotel_site::log_directory()),
            ("Root", ROOT),
        ],
    );
    fill(&text, &[("noPhp", crate::hotel_site::NO_PHP), ("locations", crate::hotel_site::OCTANE_LOCATIONS), ("preflight", &preflight)])
}

const PUBLISH: &str = r#"{{PortFunctions}}
f={{SiteFile}}
self_file=$f
previous=$(grep -sE '^PORT=' {{SettingsFile}} | cut -d= -f2)
pick_port "$previous"
echo "> $f: 127.0.0.1:$port"
cat > "$f" <<'SITE'
{{Config}}
SITE
sed -i "s#@PORT@#$port#g" "$f"
case "$f" in /etc/nginx/sites-available/*) ln -sfn "$f" "/etc/nginx/sites-enabled/$(basename "$f")" ;; esac
nginx -t 2>&1 | sed 's/^/  /'
nginx -t >/dev/null 2>&1 || fail "nginx -t refuses the configuration (see above)."
systemctl reload nginx || systemctl restart nginx

t={{TraefikDirectory}}
[ -d "$t/dynamic" ] || fail "Traefik is not set up in $t. Run the Web access step first."
echo "> $t/dynamic/develop.yml: {{Url}}: /ws and /api to the development emulator, the rest to NGINX"
cat > "$t/dynamic/develop.yml" <<EOF
# The development server's routes (written by All-in-1 Manager, Addons → Development server).
http:
  routers:
    develop-polaris:
      rule: "Host(\`{{Address}}\`) && (PathPrefix(\`/ws\`) || PathPrefix(\`/api\`))"
      entryPoints: [{{entryPoint}}]
      service: develop-polaris
      # Above the hotel's routes (100 and below), which for a hotel on an IP address match any name.
      priority: 210{{tls}}
    develop:
      rule: "Host(\`{{Address}}\`)"
      entryPoints: [{{entryPoint}}]
      service: develop-nginx
      priority: 200{{tls}}
  services:
    develop-polaris:
      loadBalancer:
        servers:
          - url: "http://127.0.0.1:{{WsPort}}"
    develop-nginx:
      loadBalancer:
        servers:
          - url: "http://127.0.0.1:$port"
EOF

cat > {{SettingsFile}} <<EOF
# The development server (written by All-in-1 Manager).
ADDRESS={{Address}}
PORT=$port
DATABASE={{Database}}
EOF"#;

/// The dev site on the first free local port (85-95, or the one it had) and its Traefik routes.
pub async fn publish(server: &dyn Server, dev: &WebAccessSettings, database: &str, log: Log<'_>) -> Result<()> {
    let tls = if dev.https { "\n      tls:\n        certResolver: letsencrypt" } else { "" };
    let text = fill(
        PUBLISH,
        &[
            ("SiteFile", &site_file()),
            ("SettingsFile", &settings_file()),
            ("TraefikDirectory", web_access::traefik_directory()),
            ("Url", &dev.url()),
            ("Address", &dev.address),
            ("entryPoint", if dev.https { "websecure" } else { "web" }),
            ("tls", tls),
            ("WsPort", WS_PORT),
            ("Database", database),
        ],
    );
    let body = fill(&text, &[("PortFunctions", &crate::local_ports::functions()), ("Config", &site_config(dev))]);
    script::run(server, &script::with_prelude(&body), log, "Publishing the development server failed", None).await
}

const TEST: &str = r#"c() { curl -s --noproxy '*' -k --max-time 15 --resolve "{{Address}}:{{port}}:127.0.0.1" "$@"; }
url={{Url}}
echo "> $url/ (Octane, through Traefik)"
ok=
for i in $(seq 1 15); do
  page=$(c "$url/" || true)
  echo "$page" | grep -q 'configuration/bootstrap.js' && { ok=yes; break; }
  sleep 2
done
[ -n "$ok" ] && echo "  index.html OK" && echo "SITE=yes" || echo "  Not yet (a new certificate can take a minute; is {{Address}}'s DNS record there?)"
echo "> $url/gamedata/{{furni}}"
echo "  HTTP $(c -o /dev/null -w '%{http_code}' "$url/gamedata/{{furni}}" || true)"
echo "> The development emulator on 127.0.0.1:{{WsPort}} (websocket upgrade)"
status=$(curl -s --noproxy '*' --http1.1 -o /dev/null -w '%{http_code}' --max-time 8 -H 'Connection: Upgrade' -H 'Upgrade: websocket' -H 'Sec-WebSocket-Version: 13' -H 'Sec-WebSocket-Key: SGVsbG8sIGhvdGVsIHRlc3Qh' -H "Origin: $url" "http://127.0.0.1:{{WsPort}}/" || true)
echo "  HTTP $status"
[ "$status" = 101 ] && echo "SOCKET=yes"
true"#;

/// What [`test`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DevelopTest {
    pub site: bool,
    pub socket: bool,
}

/// The dev site through Traefik and the dev emulator's websocket.
pub async fn test(server: &dyn Server, dev: &WebAccessSettings, log: Log<'_>) -> Result<DevelopTest> {
    let furni = crate::octane::gamedata_url("furnidata");
    let body = fill(
        TEST,
        &[
            ("Address", &dev.address),
            ("port", if dev.https { "443" } else { "80" }),
            ("Url", &dev.url()),
            ("furni", furni.trim_start_matches("/gamedata/")),
            ("WsPort", WS_PORT),
        ],
    );
    let values = script::run_capturing(server, &script::with_prelude(&body), log, "Testing the development server failed", &["SITE", "SOCKET"], None).await?;
    Ok(DevelopTest { site: values.yes("SITE"), socket: values.yes("SOCKET") })
}

const REMOVE: &str = r#"if [ -f /etc/systemd/system/{{Service}}.service ]; then
  echo "> Stopping and removing {{Service}}"
  systemctl disable --now {{Service}} >/dev/null 2>&1 || true
  rm -f /etc/systemd/system/{{Service}}.service
  systemctl daemon-reload
fi
f={{SiteFile}}
if [ -f "$f" ]; then
  echo "> Removing $f"
  rm -f "$f" "/etc/nginx/sites-enabled/$(basename "$f")"
  nginx -t >/dev/null 2>&1 && { systemctl reload nginx || true; }
fi
[ -f {{RoutesFile}} ] && echo "> Removing {{RoutesFile}}" && rm -f {{RoutesFile}}
if [ {{everything}} = yes ]; then
  db=$(grep -sE '^DATABASE=' {{SettingsFile}} | cut -d= -f2)
  case "$db" in *_dev)
    echo "> Deleting the database $db"
    mariadb -e "DROP DATABASE IF EXISTS \`$db\`" ;;
  esac
  echo "> Deleting {{Root}}"
  rm -rf {{Root}}
else
  echo "  {{Root}} and the dev database are kept: setting the development server up again uses them."
fi"#;

/// Stops and removes the dev emulator service, the dev site and its routes; with `everything` also /var/www/develop
/// and the dev database.
pub async fn remove(server: &dyn Server, everything: bool, log: Log<'_>) -> Result<()> {
    let body = fill(
        REMOVE,
        &[
            ("Service", SERVICE),
            ("SiteFile", &site_file()),
            ("RoutesFile", &routes_file()),
            ("everything", if everything { "yes" } else { "no" }),
            ("SettingsFile", &settings_file()),
            ("Root", ROOT),
        ],
    );
    script::run(server, &script::with_prelude(&body), log, "Removing the development server failed", None).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_mirror_the_hotel() {
        assert_eq!(emulator_directory(), "/var/www/develop/emulator/Emulator");
        let dirs = client_dirs();
        assert_eq!((dirs.octane.as_str(), dirs.renderer.as_str()), ("/var/www/develop/Octane", "/var/www/develop/Octane-Renderer"));
        assert_eq!(overlay_path("/var/www/gamedata/camera").as_deref(), Some("/var/www/develop/gamedata/camera"));
        assert_eq!(overlay_path("/var/www/gamedata").as_deref(), Some("/var/www/develop/gamedata"));
        assert_eq!(overlay_path("/var/www/gamedataX/a"), None);
        assert_eq!(overlay_path("/srv/other"), None);
    }

    #[test]
    fn the_dev_name_is_its_own() {
        let mut hotel = WebAccessSettings::new("example.com", true, false);
        hotel.ws_host = Some("ws.example.com".into());
        assert_eq!(address_problem("dev.example.com", &hotel), None);
        assert!(address_problem("example.com", &hotel).is_some());
        assert!(address_problem("ws.example.com", &hotel).is_some());
    }

    #[test]
    fn settings_point_at_the_development_server() {
        let hotel = WebAccessSettings::new("example.com", true, false);
        let dev = dev_site("dev.example.com", &hotel);
        let sql = settings_sql(&dev, &hotel);
        assert!(sql.contains("REPLACE(`value`, 'https://example.com', 'https://dev.example.com')"));
        assert!(sql.contains("REPLACE(`value`, 'https://www.example.com', 'https://dev.example.com')"));
        assert!(sql.contains("CONCAT('/var/www/develop/gamedata', SUBSTRING(`value`, CHAR_LENGTH('/var/www/gamedata') + 1))"));
        assert!(sql.contains("('ws.port', '2097')"));
        assert!(sql.contains("('ws.whitelist', 'dev.example.com')"));
        assert!(sql.contains("UPDATE users_custom_badge_settings SET badge_path = CONCAT('/var/www/develop/gamedata'"));
    }

    #[test]
    fn the_site_overlays_the_gamedata() {
        let dev = dev_site("dev.example.com", &WebAccessSettings::new("example.com", true, false));
        let config = site_config(&dev);
        assert!(config.contains("root /var/www/develop;\n"));
        assert!(config.contains("try_files $uri @hotel_gamedata;"));
        assert!(config.contains("root /var/www/gamedata;"));
        assert!(config.contains("root /var/www/develop/Octane/dist;"));
        assert!(!config.contains("{{") && !config.contains("$hotel_cors_origin"));
    }
}
