//! Addons → Development server: a second hotel on a name of its own (dev.example.com) in /var/www/develop, for trying
//! out changes without touching the live hotel. It has its own Octane-Emulator, the release or a dev build (service
//! emulator-dev, RCON 3011, websocket 2097), its own copy of the database (<database>_dev), and its own Octane and
//! Octane-Renderer clones and build. It shares the hotel's gamedata to save space: its NGINX site serves
//! /var/www/develop/gamedata first and the hotel's gamedata for everything not there. Everything the dev emulator
//! writes (camera photos, badges, profile images, the furniture editor's furnidata) goes to /var/www/develop/gamedata,
//! so the live hotel's files are never changed. With the hotel's Octane CMS it can have its own copy of that too
//! (service octane-cms-dev on 127.0.0.1:3013, on the dev database), with Octane on /client/ as on the hotel.

use crate::script::{self, fill, sql_literal, ScriptValues};
use crate::server::{shell_quote, Log, Result, Server};
use crate::web_access::{self, WebAccessSettings};

/// The development server's root: its clones, logs, gamedata overlay and settings live here.
pub const ROOT: &str = "/var/www/develop";
pub const SERVICE: &str = "emulator-dev";
pub const RCON_PORT: &str = "3011";
/// The dev emulator's websocket and API port (the hotel's is 2096).
pub const WS_PORT: &str = "2097";
/// The dev copy of Octane CMS: its systemd service and the port its Node server listens on (the hotel's is 3003).
pub const CMS_SERVICE: &str = "octane-cms-dev";
pub const CMS_PORT: &str = "3013";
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

/// The dev emulator's folder (/var/www/develop/emulator); a Polaris clone there from before is left as it is.
pub fn emulator_repository() -> String {
    format!("{ROOT}/{}", base_name(&crate::emulator::repository()))
}

/// The dev emulator's directory, with its program, config.ini and the start script.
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

/// The dev copy of Octane CMS (/var/www/develop/octane-cms).
pub fn cms_directory() -> String {
    format!("{ROOT}/{}", base_name(crate::octane_cms::directory()))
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

/// The dev site as the client and Polaris see it: the dev name, with the hotel's https and Cloudflare, through
/// Traefik. With `cms` the dev Octane CMS is the site and Octane is on /client/; without, Octane is the site.
pub fn dev_site(address: &str, hotel: &WebAccessSettings, cms: bool) -> WebAccessSettings {
    WebAccessSettings { octane_cms: cms, ..WebAccessSettings::new(address, hotel.https, hotel.cloudflare) }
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
    /// The development server has its own Octane CMS.
    pub cms: bool,
    /// The hotel runs Octane CMS (installed and built, with its service): the development server can have a copy.
    pub hotel_cms: bool,
}

const INSPECT: &str = r#"[ -f {{SettingsFile}} ] && sed 's/^/dev_/' {{SettingsFile}}
prod=$(grep -sE '^db.database=' {{HotelEmulator}}/config.ini | cut -d= -f2 | tr -d '[:space:]')
echo "proddb=$prod"
dev=$(grep -sE '^db.database=' {{Emulator}}/config.ini | cut -d= -f2 | tr -d '[:space:]')
[ -n "$dev" ] || dev="${prod:+${prod}_dev}"
echo "devdb=$dev"
[ -n "$dev" ] && echo "devdbthere=$(mariadb -N -e "SELECT 1 FROM information_schema.SCHEMATA WHERE SCHEMA_NAME = '$dev'" 2>/dev/null)"
echo "emulator=$([ -x {{Emulator}}/{{Program}} ] && echo yes)"
echo "octane=$([ -f {{Octane}}/package.json ] && echo yes)"
echo "built=$([ -f {{Octane}}/dist/index.html ] && [ -x {{Emulator}}/{{Program}} ] && echo yes)"
echo "running=$(systemctl is-active --quiet {{Service}} 2>/dev/null && echo yes)"
echo "hotelcms=$([ -f {{HotelCms}}/.env ] && [ -f {{HotelCms}}/build/index.js ] && [ -f {{HotelCmsUnit}} ] && echo yes)""#;

pub async fn inspect(server: &dyn Server) -> Result<DevelopState> {
    let dirs = client_dirs();
    let command = fill(
        INSPECT,
        &[
            ("SettingsFile", &settings_file()),
            ("HotelEmulator", &crate::emulator::directory()),
            ("Emulator", &emulator_directory()),
            ("Program", crate::emulator::PROGRAM),
            ("Octane", &dirs.octane),
            ("Service", SERVICE),
            ("HotelCms", crate::octane_cms::directory()),
            ("HotelCmsUnit", crate::octane_cms::SERVICE_FILE),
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
        cms: values.yes("dev_CMS"),
        hotel_cms: values.yes("hotelcms"),
    }
}

const CHECK: &str = r#"[ -d /run/systemd/system ] || fail "The development server runs its emulator as the service {{Service}}: this server has no systemd."
[ -f {{HotelEmulator}}/config.ini ] || fail "The emulator is not set up yet: run the Emulator step first."
! grep -qs 'jar-with-dependencies' {{HotelEmulator}}/emulator || fail "The hotel still runs Polaris: migrate it to Octane-Emulator first (the window after logging in, or the Emulator step)."
[ -f {{HotelOctane}}/package.json ] || fail "Octane is not cloned yet: run the Octane steps first."
for p in {{RconPort}} {{WsPort}} ; do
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
# A repository that moved: the dev clone pulls from its new address (the old one still answers, with its old
# branches), its branch following the new remote's of the same name ("Dev" there, "dev" here). Its files stay;
# the next git pull brings the new commits.
o=$(g -C "$dst" remote get-url origin 2>/dev/null | tr 'A-Z' 'a-z')
case "${o%.git}" in
{{Moved}}
  *) from= ;;
esac
# Moved only once the new address answered, so a run that could not reach it tries again the next time.
if [ -n "$from" ]; then
  echo "> $dst: git fetch $from  (the repository moved)"
  if timeout 60 git -c safe.directory='*' -C "$dst" fetch -q --prune "$from" '+refs/heads/*:refs/remotes/origin/*' 2>/dev/null; then
    g -C "$dst" remote set-url origin "$from"
    echo "  git remote set-url origin $from"
    now=$(g -C "$dst" rev-parse --abbrev-ref HEAD)
    up=$(g -C "$dst" for-each-ref --format='%(refname:lstrip=3)' refs/remotes/origin | grep -ix "$now" | head -1)
    if [ -n "$up" ]; then
      g -C "$dst" branch -q --set-upstream-to "origin/$up"
      echo "  $now follows origin/$up: $(g -C "$dst" rev-list --count "HEAD..origin/$up") new commit(s) for a git pull"
    fi
  else
    echo "  It could not be reached now: the dev clone keeps its old address until the next time."
  fi
fi
{{owner}}"#;

async fn clone(server: &dyn Server, source: &str, target: &str, owner: &str, log: Log<'_>) -> Result<()> {
    let owner = if owner.is_empty() { String::new() } else { format!("chown -R {owner} \"$dst\"") };
    let body = fill(
        CLONE,
        &[("source", &shell_quote(source)), ("target", &shell_quote(target)), ("Root", ROOT), ("owner", &owner), ("Moved", &crate::git_clone::moved_addresses())],
    );
    script::run(server, &script::with_prelude(&body), log, &format!("Cloning {source} to {target} failed"), None).await
}

/// The dev emulator: Octane-Emulator's release, or the dev branch built on the server, in the development server's
/// own folder (owned by the emulator account). The live hotel's program is not touched.
pub async fn install_emulator(server: &dyn Server, source: crate::emulator::EmulatorSource, log: Log<'_>) -> Result<crate::emulator::Installed> {
    crate::emulator::install_in(server, source, &emulator_directory(), log).await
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
    let replace_urls: String = hotel_urls(hotel)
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
[ -x "$d/{{Program}}" ] || fail "$d/{{Program}} is missing: getting Octane-Emulator failed."

echo "> $d/config.ini: the hotel's, with database $db, RCON {{RconPort}}, websocket {{WsPort}}"
# A config.ini kept from a Polaris development server is replaced by the hotel's (kept as config.ini.polaris).
if [ -f "$d/config.ini" ] && [ -f "$d/pom.xml" ] && [ ! -f "$d/config.ini.polaris" ]; then mv "$d/config.ini" "$d/config.ini.polaris"; fi
[ -f "$d/config.ini" ] || install -m 0640 -o {{Account}} -g www-data "$src/config.ini" "$d/config.ini"
set_key() {
  if grep -qE "^$1[[:space:]]*=" "$d/config.ini"; then sed -i -E "s#^$1[[:space:]]*=.*#$1=$2#" "$d/config.ini"; else echo "$1=$2" >> "$d/config.ini"; fi
}
set_key db.database "$db"
set_key db.ssl.mode disable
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
sed -E "s#^Description=.*#Description=Octane-Emulator (development server)#; s#^WorkingDirectory=.*#WorkingDirectory=$d#; s#^ExecStart=.*#ExecStart=$d/emulator#" \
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
# It copies the development database and brings it up to date first.
for i in $(seq 1 900); do
  sleep 2
  if grep -qE 'successfully loaded|the hotel is open' "$log" 2>/dev/null; then echo "  loaded after $((i * 2)) seconds"; break; fi
  if grep -qE 'startup was aborted|the hotel is not open' "$log" 2>/dev/null || ! systemctl is-active --quiet {{Service}}; then
    [ $i -gt 3 ] || continue
    echo "  --- last lines of $log ---"; tail -25 "$log" 2>/dev/null | sed 's/^/  /'
    fail "The development emulator stopped during startup. See $log."
  fi
  [ $i -lt 900 ] || fail "The development emulator did not finish loading within 30 minutes. See $log."
done
grep -F 'the hotel is open' "$log" | tail -1 | sed 's/^/  /'"#;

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
            ("Program", crate::emulator::PROGRAM),
            ("Database", database),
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
    let replace = replace_hotel_address(dev, hotel);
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

const CMS: &str = r#"{{Environment}}
src={{HotelCms}}
d={{Cms}}
db={{Database}}
pg={{HotelGamedata}}
dg={{DevGamedata}}
[ -f "$src/.env" ] && [ -f {{HotelUnit}} ] || fail "The hotel's Octane CMS is not installed: install it (Addons → CMS → Octane CMS) or set up the development server without a CMS."
cd "$d"
if [ -f .env ]; then echo "> $d/.env: kept, with the development server's settings"; else cp -p "$src/.env" .env; echo "> $d/.env: the hotel's, with the development server's settings"; fi
{{helpers}}
env_set ORIGIN "$(q {{Url}})"
env_set PORT {{Port}}
env_set DB_DATABASE "$db"
[ -n "$(env_get RCON_PORT)" ] && env_set RCON_PORT {{RconPort}}
# What the CMS writes (drawn badges, room ads): the development server's gamedata.
for k in DRAWN_BADGES_DIR ROOM_ADS_DIR; do
  v=$(env_get $k)
  case "$v" in "$pg"|"$pg"/*) v="$dg${v#$pg}"; env_set $k "$(q "$v")"; install -d -m 2775 -o www-data -g www-data "$v" ;; esac
done
sed -i -E {{replace}} .env
chmod 640 .env
chown www-data:www-data .env

# Its database login on the dev database too (the same rights it has on the hotel's), for every host the account
# has (an account from AtomCMS or made by hand can be '%' or another host instead of localhost).
user=$(env_get DB_USERNAME)
case "$user" in ''|*[!A-Za-z0-9_.-]*) echo "  DB_USERNAME '$user': give it access to $db yourself" ;; *)
  for h in $(mariadb -N -e "SELECT Host FROM mysql.user WHERE User = '$user'"); do
    mariadb -e "GRANT {{CmsPrivileges}} ON \`$db\`.* TO '$user'@'$h'; FLUSH PRIVILEGES;"
    echo "  $user@$h may use $db"
  done ;;
esac
# The CMS' own login on the dev database, over TCP as Node connects; a refusal now is clearer than its 503 later.
host=$(env_get DB_HOST)
case "$host" in ''|localhost) host=127.0.0.1 ;; esac
port=$(env_get DB_PORT)
if ! out=$(MYSQL_PWD="$(env_get DB_PASSWORD)" mariadb --protocol=TCP -h "$host" -P "${port:-3306}" -u "$user" "$db" -N -e 'SELECT 1' 2>&1); then
  echo "  $out"
  fail "Octane CMS' database login ($user, DB_USERNAME in $d/.env) cannot use $db (above): give it access, e.g. GRANT ALL PRIVILEGES ON \`$db\`.* TO '$user'@'%';, and run this step again."
fi
echo "  $user signs in to $db"

# The website settings in the dev database: the dev name, its gamedata and RCON port.
if mariadb -N "$db" -e 'SELECT 1 FROM website_settings LIMIT 1' >/dev/null 2>&1; then
  echo "> website_settings in $db"
  mariadb "$db" <<'SQL'
{{settings}}
SQL
fi"#;

const CMS_SERVICE_SCRIPT: &str = r#"d={{Cms}}
echo "> /etc/systemd/system/{{Service}}.service"
sed -e "s#{{HotelCms}}#$d#g" -e "s#^Description=.*#Description=Octane CMS (development server)#" -e "s#^\# Octane CMS (written.*#\# Octane CMS of the development server (written by All-in-1 Manager, Addons → Development server).#" \
  {{HotelUnit}} > /etc/systemd/system/{{Service}}.service
grep -q "$d" /etc/systemd/system/{{Service}}.service || fail "{{HotelUnit}} does not name {{HotelCms}}: set the CMS up again in Addons → CMS."
chmod 644 /etc/systemd/system/{{Service}}.service
systemctl daemon-reload
systemctl enable {{Service}} >/dev/null 2>&1
systemctl restart {{Service}}
for i in $(seq 1 60); do
  code=$(curl -s --noproxy '*' -o /dev/null --max-time 5 -w '%{http_code}' http://127.0.0.1:{{Port}}/ || true)
  [ -n "$code" ] && [ "$code" != 000 ] && break
  sleep 2
done
if [ -z "$code" ] || [ "$code" = 000 ]; then
  journalctl -u {{Service}} -n 30 --no-pager 2>/dev/null | sed 's/^/  /'
  fail "The development Octane CMS does not answer on 127.0.0.1:{{Port}} after 2 minutes (its log is above)."
fi
# 503 is its answer when its database is not usable (the migrations at its start failed).
if [ "$code" = 503 ]; then
  sleep 3
  journalctl -u {{Service}} -n 30 --no-pager 2>/dev/null | sed 's/^/  /'
  fail "The development Octane CMS answers HTTP 503: it cannot use its database (its log is above, see \"database not ready\")."
fi
echo "  http://127.0.0.1:{{Port}}/ answers HTTP $code""#;

const CMS_OFF: &str = r#"if [ -f /etc/systemd/system/{{Service}}.service ]; then
  echo "> {{Service}}: stopped and removed (the development server has no CMS now; {{Cms}} stays)"
  systemctl disable --now {{Service}} >/dev/null 2>&1 || true
  rm -f /etc/systemd/system/{{Service}}.service
  systemctl daemon-reload
fi"#;

/// The SQL that points the dev database's Octane CMS website settings at the development server.
pub fn cms_settings_sql(dev: &WebAccessSettings, hotel: &WebAccessSettings) -> String {
    let hotel_gamedata = crate::octane::gamedata().trim_end_matches('/').to_string();
    let (from, slash, to) = (sql_literal(&hotel_gamedata), sql_literal(&format!("{hotel_gamedata}/")), sql_literal(&gamedata()));
    let mut sql = format!(
        "UPDATE website_settings SET `value` = CONCAT({to}, SUBSTRING(`value`, CHAR_LENGTH({from}) + 1)) WHERE `key` IN ('badge_path_filesystem', 'ads_path_filesystem') AND (`value` = {from} OR LEFT(`value`, CHAR_LENGTH({slash})) = {slash});\n\
         UPDATE website_settings SET `value` = '{RCON_PORT}' WHERE `key` = 'rcon_port';\n"
    );
    for url in hotel_urls(hotel) {
        sql.push_str(&format!(
            "UPDATE website_settings SET `value` = REPLACE(`value`, {u}, {d}) WHERE LOCATE({u}, `value`) > 0;\n",
            u = sql_literal(&url),
            d = sql_literal(&dev.url())
        ));
    }
    sql
}

/// The hotel's URLs: its address, and its www name.
fn hotel_urls(hotel: &WebAccessSettings) -> Vec<String> {
    let mut urls = vec![hotel.url()];
    if let Some(alias) = hotel.www_alias() {
        urls.push(format!("{}://{alias}", hotel.scheme()));
    }
    urls
}

/// sed -E expressions that put the dev name in place of the hotel's address (and its www name) after http(s):// and
/// ws(s)://.
fn replace_hotel_address(dev: &WebAccessSettings, hotel: &WebAccessSettings) -> String {
    let mut hosts = vec![hotel.address.clone()];
    hosts.extend(hotel.www_alias());
    hosts
        .iter()
        .map(|host| format!("-e {}", shell_quote(&format!("s#(https?|wss?)://{}#\\1://{}#g", crate::hotel_site::regex_escape(host), dev.address))))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The dev Octane CMS: a clone of the hotel's, its .env (the hotel's, copied once) on the dev name, port 3013 and the
/// dev database, its login allowed on the dev database, the website settings in the dev database, the build, and the
/// service octane-cms-dev.
pub async fn set_up_cms(server: &dyn Server, dev: &WebAccessSettings, hotel: &WebAccessSettings, database: &str, log: Log<'_>) -> Result<()> {
    let cms = cms_directory();
    clone(server, crate::octane_cms::directory(), &cms, "www-data:www-data", log).await?;
    let text = fill(
        CMS,
        &[
            ("Environment", crate::octane_cms::ENVIRONMENT),
            ("HotelCms", crate::octane_cms::directory()),
            ("Cms", &cms),
            ("Database", database),
            ("HotelGamedata", crate::octane::gamedata().trim_end_matches('/')),
            ("DevGamedata", &gamedata()),
            ("HotelUnit", crate::octane_cms::SERVICE_FILE),
            ("Url", &shell_quote(&dev.url())),
            ("Port", CMS_PORT),
            ("RconPort", RCON_PORT),
            ("CmsPrivileges", crate::mariadb::CMS_PRIVILEGES),
        ],
    );
    let body = fill(
        &text,
        &[("helpers", crate::octane_cms::ENV_HELPERS), ("replace", &replace_hotel_address(dev, hotel)), ("settings", &cms_settings_sql(dev, hotel))],
    );
    script::run(server, &script::with_prelude(&body), log, "Setting up the development Octane CMS failed", None).await?;
    crate::octane_cms::build_in(server, &cms, log).await?;
    let body = fill(
        CMS_SERVICE_SCRIPT,
        &[("Cms", &cms), ("Service", CMS_SERVICE), ("HotelCms", crate::octane_cms::directory()), ("HotelUnit", crate::octane_cms::SERVICE_FILE), ("Port", CMS_PORT)],
    );
    script::run(server, &script::with_prelude(&body), log, "Starting the development Octane CMS failed", None).await
}

/// The development server without a CMS (again): its Octane CMS service is stopped and removed, its files stay.
pub async fn cms_off(server: &dyn Server, log: Log<'_>) -> Result<()> {
    let body = fill(CMS_OFF, &[("Service", CMS_SERVICE), ("Cms", &cms_directory())]);
    script::run(server, &script::with_prelude(&body), log, "Stopping the development Octane CMS failed", None).await
}

const SITE: &str = r#"# The development server (written by All-in-1 Manager, Addons → Development server).
# Traefik answers for {{Url}} and passes it to 127.0.0.1:@PORT@; /ws and /api go to the development emulator
# on 127.0.0.1:{{WsPort}}. /gamedata is {{DevGamedata}} first (what the development emulator writes), then the
# hotel's {{Gamedata}}.

{{cmsHttp}}map $http_origin $develop_cors_origin {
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

{{gzip}}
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

    # Room ads and other custom files: the development server's first, then the hotel's.
    location /custom/ {
        root {{Root}};
        try_files /gamedata$uri @hotel_custom;
    }

    location @hotel_custom {
        root {{Gamedata}};
    }
}"#;

const GZIP: &str = r#"    gzip            on;
    gzip_vary       on;
    gzip_comp_level 5;
    gzip_min_length 1024;
    gzip_types      application/json application/javascript text/css text/plain text/xml application/xml image/svg+xml font/ttf font/otf application/wasm;
"#;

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
    // With the CMS: Octane on /client/, the rest to the dev Octane CMS (its locations bring gzip and the file cache).
    let (cms_http, locations, gzip) = if dev.has_cms() {
        let (http, cms) = crate::cms_site::proxy_parts("develop", &cms_directory(), &format!("127.0.0.1:{CMS_PORT}"));
        let client = fill(crate::hotel_site::CLIENT_LOCATIONS, &[("Dist", &client_dirs().dist())]);
        (format!("{http}\n"), format!("{client}\n\n{cms}"), "")
    } else {
        (String::new(), crate::hotel_site::OCTANE_LOCATIONS.to_string(), GZIP)
    };
    fill(&text, &[("cmsHttp", &cms_http), ("gzip", gzip), ("noPhp", crate::hotel_site::NO_PHP), ("locations", &locations), ("preflight", &preflight)])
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
echo "> $t/dynamic/develop.yml: {{Url}}: {{polarisWhat}} to the development emulator, the rest to NGINX"
cat > "$t/dynamic/develop.yml" <<EOF
# The development server's routes (written by All-in-1 Manager, Addons → Development server).
http:
  routers:
    develop-polaris:
      rule: "Host(\`{{Address}}\`) && ({{polaris}})"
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
CMS={{cms}}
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
            ("cms", if dev.has_cms() { "yes" } else { "no" }),
            ("polarisWhat", if dev.has_cms() { "/ws and Polaris' /api paths" } else { "/ws and /api" }),
        ],
    );
    // With the CMS, which has its own /api, only Polaris' paths go to the emulator (as on the hotel). The backticks
    // are escaped for the unquoted heredoc.
    let polaris = if dev.has_cms() {
        format!("PathPrefix(`/ws`) || PathPrefix(`/nitro-sec`) || PathRegexp(`^/api/({})(/|$)`)", web_access::POLARIS_API_PATHS.join("|"))
    } else {
        "PathPrefix(`/ws`) || PathPrefix(`/api`)".to_string()
    }
    .replace('`', "\\`")
    .replace('$', "\\$");
    let text = fill(&text, &[("polaris", &polaris)]);
    let body = fill(&text, &[("PortFunctions", &crate::local_ports::functions()), ("Config", &site_config(dev))]);
    script::run(server, &script::with_prelude(&body), log, "Publishing the development server failed", None).await
}

const TEST: &str = r#"c() { curl -s --noproxy '*' -k --max-time 15 --resolve "{{Address}}:{{port}}:127.0.0.1" "$@"; }
url={{Url}}
{{cmsTest}}echo "> $url{{ClientPath}} (Octane, through Traefik)"
ok=
for i in $(seq 1 15); do
  page=$(c "$url{{ClientPath}}" || true)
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

const CMS_TEST: &str = r#"echo "> $url/ (the development Octane CMS)"
code=$(c -o /dev/null -w '%{http_code}' "$url/" || true)
echo "  HTTP $code"
case "$code" in 2*|3*) echo "CMS=yes" ;; esac
"#;

/// What [`test`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DevelopTest {
    pub site: bool,
    pub socket: bool,
    /// The dev Octane CMS answers on / (with a CMS).
    pub cms: bool,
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
            ("ClientPath", dev.client_path()),
            ("cmsTest", if dev.has_cms() { CMS_TEST } else { "" }),
        ],
    );
    let values = script::run_capturing(server, &script::with_prelude(&body), log, "Testing the development server failed", &["SITE", "SOCKET", "CMS"], None).await?;
    Ok(DevelopTest { site: values.yes("SITE"), socket: values.yes("SOCKET"), cms: values.yes("CMS") })
}

const REMOVE: &str = r#"for s in {{Service}} {{CmsService}}; do
  if [ -f /etc/systemd/system/$s.service ]; then
    echo "> Stopping and removing $s"
    systemctl disable --now $s >/dev/null 2>&1 || true
    rm -f /etc/systemd/system/$s.service
    systemctl daemon-reload
  fi
done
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
            ("CmsService", CMS_SERVICE),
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
        assert_eq!((dirs.octane.as_str(), dirs.renderer.as_str()), ("/var/www/develop/Octane-UI", "/var/www/develop/Octane-Renderer"));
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
        let dev = dev_site("dev.example.com", &hotel, false);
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
        let dev = dev_site("dev.example.com", &WebAccessSettings::new("example.com", true, false), false);
        let config = site_config(&dev);
        assert!(config.contains("root /var/www/develop;\n"));
        assert!(config.contains("try_files $uri @hotel_gamedata;"));
        assert!(config.contains("root /var/www/gamedata;"));
        assert!(config.contains("root /var/www/develop/Octane-UI/dist;"));
        assert!(!config.contains("{{") && !config.contains("$hotel_cors_origin"));
    }
}
