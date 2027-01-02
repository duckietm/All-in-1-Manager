//! yarn install, Octane's configuration and the gamedata folders, yarn build, and serving dist/. (OctaneInstaller.cs)
//!
//! PORTING: the items above the line are used by other modules; keep their names and signatures.

use aio_core::ServerLayout;

pub fn octane() -> String {
    ServerLayout::current().octane.clone()
}

/// Moves Octane UI from its old folder (`/var/www/Octane`, and the development server's `Octane`) to the one the
/// layout names now, when only the old one is there and holds an Octane clone. NGINX sites, systemd units, cron files
/// and the scripts in /usr/local that name the old path are changed with it (copies in /root/octane-ui-move-<time>); when NGINX
/// does not accept the result, everything is put back. The site keeps running: NGINX is reloaded, not restarted.
const MOVE_FOLDER: &str = r#"moved=
for pair in {{Pairs}}; do
  old=${pair%%=*}; new=${pair#*=}
  [ -d "$old/.git" ] && [ ! -e "$new" ] || continue
  origin=$(git -c safe.directory="$old" -C "$old" remote get-url origin 2>/dev/null | tr 'A-Z' 'a-z')
  case "${origin%.git}" in *duckietm/octane|*octane-emulator/octane-ui) ;; *) continue ;; esac
  echo "> mv $old $new"
  mv "$old" "$new" || continue
  # The old path as a whole name: not $old-Renderer, not $old-UI.
  re=$(printf '%s' "$old" | sed 's/[.[\*^$]/\\&/g')
  files=$(grep -rlsE "$re([/;\"' ]|$)" /etc/nginx /etc/systemd/system /etc/cron.d /usr/local/bin /usr/local/sbin "$new/build.sh" 2>/dev/null)
  # The files as they were, in a folder of their own (a copy beside a site in sites-enabled would be loaded too).
  keep=/root/octane-ui-move-$(date +%Y%m%d-%H%M%S)
  for f in $files; do
    install -d -m 700 "$keep$(dirname "$f")"
    cp -p "$f" "$keep$f"
    sed -i -E "s#$re([/;\"' ]|$)#$new\1#g" "$f"
    echo "  $f: $old is now $new"
  done
  if command -v nginx >/dev/null 2>&1 && ! nginx -t >/dev/null 2>&1; then
    echo "  NGINX does not accept the changed sites: putting $old back"
    for f in $files; do cp -p "$keep$f" "$f"; done
    mv "$new" "$old"
    continue
  fi
  [ -z "$files" ] || echo "  The files as they were: $keep"
  moved="$moved $new"
done
if [ -n "$moved" ]; then
  systemctl daemon-reload 2>/dev/null || true
  systemctl reload nginx 2>/dev/null || true
  echo "MOVED=${moved# }"
fi
true"#;

/// Runs [`MOVE_FOLDER`] for the hotel's Octane UI and the development server's; returns the folders it moved to.
pub async fn move_to_new_folder(server: &dyn Server, log: Log<'_>) -> Result<Vec<String>> {
    let new = octane();
    let Some(parent) = new.trim_end_matches('/').rsplit_once('/').map(|(p, _)| p.to_string()) else { return Ok(Vec::new()) };
    // Only when the layout uses the new standard name, so a folder chosen by hand is never touched.
    if !new.trim_end_matches('/').ends_with("/Octane-UI") {
        return Ok(Vec::new());
    }
    let pairs = [
        format!("{parent}/Octane={new}"),
        format!("{root}/Octane={root}/Octane-UI", root = crate::develop::ROOT),
    ];
    let pairs: Vec<String> = pairs.iter().map(|p| shell_quote(p)).collect();
    let body = fill(MOVE_FOLDER, &[("Pairs", &pairs.join(" "))]);
    let values = script::run_capturing(server, &script::with_prelude(&body), log, "Moving Octane UI to its new folder failed", &["MOVED"], None).await?;
    Ok(values.string("MOVED").map(|m| m.split(' ').map(str::to_string).collect()).unwrap_or_default())
}

pub fn renderer() -> String {
    ServerLayout::current().renderer.clone()
}

pub fn gamedata() -> String {
    ServerLayout::current().gamedata.clone()
}

/// The server path of a gamedata file or folder (Settings → Gamedata layout): `furnidata`, `external_texts`,
/// `furniture`, `icons`, ...
pub fn gamedata_path(key: &str) -> String {
    ServerLayout::current().gamedata_path(key)
}

/// The web path of a gamedata folder (served on /gamedata): `/gamedata/<place>` for a place inside gamedata. A place
/// outside it has no web path of its own, so the standard one is given.
pub fn gamedata_url(key: &str) -> String {
    let value = ServerLayout::current().gamedata_layout.get(key).to_string();
    let place = if value.starts_with('/') { aio_core::GamedataLayout::standard(key) } else { value };
    format!("/gamedata/{}", place.trim_matches('/'))
}

/// FurnitureData.json on the server.
pub fn furnidata() -> String {
    gamedata_path("furnidata")
}

/// The folder a gamedata file is in (its parent).
pub fn parent_folder(path: &str) -> String {
    match path.rsplit_once('/') {
        Some(("", _)) => "/".into(),
        Some((folder, _)) => folder.into(),
        None => ".".into(),
    }
}

pub fn dist() -> String {
    format!("{}/dist", octane())
}

pub fn configuration_directory() -> String {
    format!("{}/public/configuration", octane())
}

pub const PERMISSIONS_SCRIPT: &str = "/usr/local/sbin/gamedata-permissions";

/// Where an Octane client and its emulator live: the hotel's (Settings → Server layout), or the development server's
/// own copies (Addons → Development server).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientDirs {
    pub octane: String,
    pub renderer: String,
    /// The emulator's directory with config.ini (for the timezone).
    pub emulator: String,
}

impl ClientDirs {
    pub fn production() -> Self {
        Self { octane: octane(), renderer: renderer(), emulator: crate::emulator::directory() }
    }

    pub fn dist(&self) -> String {
        format!("{}/dist", self.octane)
    }

    pub fn configuration(&self) -> String {
        format!("{}/public/configuration", self.octane)
    }
}

// ---------------------------------------------------------------------------------------------------------------

use crate::git_clone;
use crate::script::{self, fill, ScriptValues};
use crate::server::{shell_quote, Log, Result, Server};
use crate::web_access::{self, WebAccessSettings};

/// Octane state before the step runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OctaneState {
    pub site: Option<WebAccessSettings>,
    pub octane_present: bool,
    pub renderer_present: bool,
    pub node_version: Option<String>,
    pub configured_socket_url: Option<String>,
    pub built: bool,
    pub site_serves_octane: bool,
    pub gamedata_present: bool,
    pub ui_camera_url: Option<String>,
    pub emulator_imager: Option<String>,
    pub config_base_url: Option<String>,
}

impl OctaneState {
    pub fn expected_socket_url(&self) -> Option<String> {
        self.site.as_ref().map(socket_url)
    }

    /// Both ui-config.json and the emulator's imager settings point at gamedata/camera.
    pub fn camera_configured(&self) -> bool {
        self.site.as_ref().is_some_and(|site| {
            self.ui_camera_url.as_deref() == Some(format!("{}/gamedata/camera", site.url()).as_str())
                && self.emulator_imager.as_deref() == Some(crate::emulator::imager_settings_line(&site.url()).as_str())
        })
    }

    /// client-mode.json uses /configuration/, or /client/configuration/ with a CMS.
    pub fn layout_configured(&self) -> bool {
        self.site.as_ref().is_some_and(|site| self.config_base_url.as_deref() == Some(format!("{}configuration/", site.client_url()).as_str()))
    }

    pub fn is_complete(&self) -> bool {
        self.site.is_some()
            && self.built
            && self.site_serves_octane
            && self.gamedata_present
            && self.configured_socket_url == self.expected_socket_url()
            && self.camera_configured()
            && self.layout_configured()
    }
}

/// Files the manual install renames from .example to .json.
pub const CONFIGURATION_FILES: [&str; 6] = ["client-mode", "hotlooks", "infostand_backgrounds", "news", "renderer-config", "ui-config"];

// Use Node.js 26 from /usr/bin, never an older copy in /usr/local/bin.
const ENVIRONMENT: &str = "export PATH=/usr/sbin:/usr/bin:/sbin:/bin COREPACK_ENABLE_DOWNLOAD_PROMPT=0 CI=1 NO_COLOR=1 FORCE_COLOR=0 HOME=/root";

/// Sets or removes vite's --base in the start and build scripts of package.json, as the AtomCMS guide does. The
/// Octane clone step undoes it before a git pull.
pub fn package_base_command(site: &WebAccessSettings) -> String {
    let mut command = String::from(r#"sed -i -E -e 's#("(start|build)": "vite) --base=[^ "]+#\1#'"#);
    if site.has_cms() {
        command.push_str(&format!(r#" -e 's#("(start|build)": "vite)( |")#\1 --base={}\3#'"#, site.client_path()));
    }
    command.push_str(" package.json");
    command
}

/// Polaris' API as the client calls it: the site, or the websocket proxy's name when there is one.
pub fn api_url(site: &WebAccessSettings) -> String {
    match &site.ws_host {
        Some(host) => format!("https://{host}"),
        None => site.url(),
    }
}

pub fn socket_url(site: &WebAccessSettings) -> String {
    // Through the owner's own proxy (Addons → Websocket proxy), which does the TLS.
    if let Some(host) = &site.ws_host {
        return format!("wss://{host}");
    }
    let url = site.url();
    let rest = &url[url.find("://").map_or(0, |i| i + 3)..];
    format!("{}://{}/ws", if site.https { "wss" } else { "ws" }, rest)
}

const INSPECT: &str = r#"{{Environment}}
[ -f {{TraefikDirectory}}/hotel.env ] && sed 's/^/conf_/' {{TraefikDirectory}}/hotel.env
echo "octane=$([ -f {{Octane}}/package.json ] && echo yes)"
echo "renderer=$([ -f {{Renderer}}/package.json ] && echo yes)"
echo "node=$(node -v 2>/dev/null)"
echo "socket=$(node -e '{{ConfigValue}}' {{ConfigurationDirectory}} socket.url 2>/dev/null)"
echo "built=$([ -f {{Dist}}/index.html ] && echo yes)"
echo "site=$(grep -Eqs '(root|alias) {{Dist}}/?;' {{SiteFile}} && echo yes)"
echo "configbase=$(node -e 'try { console.log(JSON.parse(require("fs").readFileSync(process.argv[1], "utf8"))["plainConfigBaseUrl"] || "") } catch { }' {{ConfigurationDirectory}}/client-mode.json 2>/dev/null)"
echo "gamedata=$([ -d {{Gamedata}}/config ] && echo yes)"
echo "uicamera=$(node -e '{{ConfigValue}}' {{ConfigurationDirectory}} camera.url 2>/dev/null)"
db=$(grep -sE '^db.database=' {{EmulatorDirectory}}/config.ini | cut -d= -f2)
[ -n "$db" ] && echo "emuimager=$(mariadb -N "$db" -e "SELECT GROUP_CONCAT(\`key\`, '=', \`value\` ORDER BY \`key\` SEPARATOR ',') FROM emulator_settings WHERE \`key\` IN ({{ImagerKeysSql}})" 2>/dev/null)""#;

/// `node -e` with a configuration directory and a key: the key's value as the client loads it. With config.jsonc
/// that is the last of the files it lists that sets the key, else renderer-config.json overlaid by ui-config.json.
const CONFIG_VALUE: &str = r#"const fs = require("fs"), path = require("path"), [dir, key] = process.argv.slice(1);
const read = f => { const t = fs.readFileSync(path.join(dir, f), "utf8"); try { return JSON.parse(t); } catch { return JSON.parse(t.replace(/("(?:[^"\\]|\\.)*")|\/\*[\s\S]*?\*\/|\/\/[^\n]*/g, (m, s) => s ?? "").replace(/,(\s*[}\]])/g, "$1")); } };
let value = "";
try { const files = fs.existsSync(path.join(dir, "config.jsonc")) ? read("config.jsonc")["config.files"] : ["renderer-config.json", "ui-config.json"];
  for (const f of files) { try { const c = read(f); if (c[key] !== undefined) value = c[key]; } catch { } } } catch { }
console.log(value)"#;

pub async fn inspect(server: &dyn Server) -> Result<OctaneState> {
    let text = fill(INSPECT, &[("ConfigValue", CONFIG_VALUE)]);
    let script = fill(
        &text,
        &[
            ("Environment", ENVIRONMENT),
            ("TraefikDirectory", web_access::traefik_directory()),
            ("Octane", &octane()),
            ("Renderer", &renderer()),
            ("ConfigurationDirectory", &configuration_directory()),
            ("Dist", &dist()),
            ("SiteFile", web_access::site_file()),
            ("Gamedata", &gamedata()),
            ("EmulatorDirectory", &crate::emulator::directory()),
            ("ImagerKeysSql", &crate::emulator::imager_keys_sql()),
        ],
    );
    let result = server.run_as_root(&script).await?;
    Ok(parse_state(&ScriptValues::parse(&result.output)))
}

fn parse_state(values: &ScriptValues) -> OctaneState {
    OctaneState {
        site: WebAccessSettings::from_hotel_env(values),
        octane_present: values.yes("octane"),
        renderer_present: values.yes("renderer"),
        node_version: values.string("node"),
        configured_socket_url: values.string("socket"),
        built: values.yes("built"),
        site_serves_octane: values.yes("site"),
        gamedata_present: values.yes("gamedata"),
        ui_camera_url: values.string("uicamera"),
        emulator_imager: values.string("emuimager"),
        config_base_url: values.string("configbase"),
    }
}

const YARN_INSTALL: &str = r#"{{Environment}}
set -o pipefail
command -v node >/dev/null && command -v yarn >/dev/null || fail "Node.js and Yarn are missing in /usr/bin. Run the Node.js step first."
cd {{directory}}
{{fresh}}
echo "> cd {{directory}} && yarn install   (node $(node -v), yarn $(yarn --version))"
# Filter Yarn's step frames, but keep its exit code.
rc=$(mktemp)
(yarn install 2>&1; echo $? > "$rc") | grep -vE '^➤ YN0000: [│┌└]|^➤ YN0007|^➤ YN0085' || true
code=$(cat "$rc"); rm -f "$rc"
[ "$code" = 0 ] || fail "yarn install in {{directory}} stopped with exit code $code (see above).""#;

const FRESH: &str = r#"echo "> rm -rf node_modules"
rm -rf node_modules
# The repository's yarn.lock names the versions its CI tested: keep it, and let Yarn stop if package.json no longer
# matches it. Resolving again from scratch installs untested versions, and npmMinimalAgeGate in .yarnrc.yml refuses
# any just published, which stops the update for days. Only a clone without one in git gets a new one.
if git -c safe.directory="$PWD" ls-files --error-unmatch yarn.lock >/dev/null 2>&1; then
  echo "  yarn.lock: the repository's is kept, so the install takes the versions it names"
  export YARN_ENABLE_IMMUTABLE_INSTALLS=true
else
  rm -f yarn.lock
  export YARN_ENABLE_IMMUTABLE_INSTALLS=false
fi"#;

/// Uses Yarn 4 through Corepack, as package.json pins it. The update tool passes `fresh` to remove node_modules first
/// and install exactly what the repository's yarn.lock names.
pub async fn yarn_install(server: &dyn Server, directory: &str, log: Log<'_>, fresh: bool) -> Result<()> {
    let body = fill(YARN_INSTALL, &[("Environment", ENVIRONMENT), ("directory", directory), ("fresh", if fresh { FRESH } else { "" })]);
    script::run(server, &script::with_prelude(&body), log, &format!("yarn install in {directory} failed"), None).await
}

/// Polaris' websocket encryption, for the client's crypto.ws.* settings: `$crypto_ws` and `$crypto_signing` (true,
/// false, or empty when unknown) from emulator_settings crypto.ws.enabled and crypto.ws.signing.enabled, and
/// `$signing_key` from crypto.ws.signing.public_key. Polaris makes the key pair the first time it is asked for it:
/// while the setting is empty, its /api/auth/server-key is asked once (the emulator running), then the database is
/// read again.
const SIGNING_KEY: &str = r#"emu_db=$(grep -sE '^db.database=' {{EmulatorDirectory}}/config.ini | head -1 | cut -d= -f2 | tr -d '[:space:]')
signing_key= crypto_ws= crypto_signing=
if [ -n "$emu_db" ] && command -v mariadb >/dev/null 2>&1; then
  emu_setting() { mariadb -N "$emu_db" -e "SELECT \`value\` FROM emulator_settings WHERE \`key\` = '$1'" 2>/dev/null | head -1 | tr -d '[:space:]'; }
  # Polaris' getBoolean: 1 or true is on.
  emu_flag() { case "$(emu_setting "$1" | tr '[:upper:]' '[:lower:]')" in 1|true) echo true ;; 0|false) echo false ;; esac; }
  crypto_ws=$(emu_flag crypto.ws.enabled)
  crypto_signing=$(emu_flag crypto.ws.signing.enabled)
  if [ -n "$crypto_ws" ]; then
    echo "> Polaris' websocket encryption ($emu_db): crypto.ws.enabled = $crypto_ws, crypto.ws.signing.enabled = ${crypto_signing:-false}: the client follows it"
    [ "$crypto_ws" = true ] && [ "{{https}}" != yes ] && echo "  ! The hotel is on http: browsers only encrypt on an https page, so players cannot connect. Turn crypto.ws.enabled off in emulator_settings, or put the hotel on https (Web access)."
  fi
  signing_key=$(emu_setting crypto.ws.signing.public_key)
  if [ -z "$signing_key" ]; then
    ws_port=$(emu_setting ws.port)
    [ -n "$ws_port" ] || ws_port=$(grep -sE '^ws.port=' {{EmulatorDirectory}}/config.ini | head -1 | cut -d= -f2 | tr -d '[:space:]')
    curl -s --noproxy '*' --max-time 10 -o /dev/null "http://127.0.0.1:${ws_port:-2096}/api/auth/server-key" 2>/dev/null || true
    signing_key=$(emu_setting crypto.ws.signing.public_key)
  fi
  case "$signing_key" in *[!A-Za-z0-9+/=_-]*) echo "  crypto.ws.signing.public_key in $emu_db is not base64: not pinned"; signing_key= ;; esac
  if [ -n "$signing_key" ]; then
    echo "> Polaris' websocket signing key ($emu_db, crypto.ws.signing.public_key): pinned in the client"
  else
    echo "> Polaris has no websocket signing key yet (start the emulator and run this again): the client fetches it from login.server_key.endpoint"
  fi
fi"#;

const CONFIGURE: &str = r#"{{Environment}}
# The emulator's timezone (config.ini) for timezone.settings in a new renderer-config.json.
# An Octane with config.example.jsonc loads config.jsonc + config/*.jsonc instead of renderer-config.json and
# ui-config.json: an old hotel is moved over with Octane's yarn config:split, and yarn config:sync reports on it.
# serverTimezone is the older name of timezone in db.params, still read when it is the only one there.
tz=$(grep -oE '[?&]timezone=[^&[:space:]]+' {{EmulatorDirectory}}/config.ini 2>/dev/null | cut -d= -f2 | head -1)
[ -n "$tz" ] || tz=$(grep -oE '[?&]serverTimezone=[^&[:space:]]+' {{EmulatorDirectory}}/config.ini 2>/dev/null | cut -d= -f2 | head -1)
{{SigningKey}}
echo "> {{ConfigurationDirectory}}: {{fileList}}"
SIGNING_KEY="$signing_key" CRYPTO_WS="$crypto_ws" CRYPTO_SIGNING="$crypto_signing" EXAMPLE_DIR="{{ExampleDir}}" SITE_URL='{{Url}}' CLIENT_URL='{{ClientUrl}}' CLIENT_PATH='{{ClientPath}}' ATOM='{{atom}}' LOGIN_SCREEN='{{loginScreen}}' SOCKET_URL='{{SocketUrl}}' API_URL='{{ApiUrl}}' CONFIG_DIR='{{ConfigurationDirectory}}' GAMEDATA_DIR='{{Gamedata}}' OCTANE_DIR='{{Octane}}' RENDERER_DIR='{{Renderer}}' UI_TEXTS='{{UiTexts}}' \
  FILES='{{files}}' TIMEZONE="$tz" node - <<'JS'
{{ConfigureScript}}
JS
echo "> {{Octane}}/package.json: {{base}}"
cd {{Octane}}
{{PackageBaseCommand}}
grep -E '"(start|build)": ' package.json | sed 's/^ */  /'
# The emulator, in group www-data, writes custom badges to c_images/album1584 and edits config/*.json.
# Default ACLs keep files copied in later, by the download tool or WinSCP, writable for it too.
command -v setfacl >/dev/null 2>&1 || { echo "> Installing acl (setfacl)"; apt_update >/dev/null; apt-get install -y acl >/dev/null; }
cat > {{PermissionsScript}} <<'PERMS'
{{PermissionsScriptContent}}
PERMS
chmod 755 {{PermissionsScript}}
echo "> {{PermissionsScript}}"
{{PermissionsScript}}

# A welcome message for the login screen news (login.news.url). Existing news is never overwritten.
install -d -m 2775 -o www-data -g www-data {{Gamedata}}/news
if [ -f {{Gamedata}}/news/news.json ]; then
  echo "> {{Gamedata}}/news/news.json: already there, kept"
else
  cat > {{Gamedata}}/news/news.json <<'NEWS'
{{WelcomeNews}}
NEWS
  chown www-data:www-data {{Gamedata}}/news/news.json
  chmod 664 {{Gamedata}}/news/news.json
  echo "> {{Gamedata}}/news/news.json: welcome message created"
fi"#;

/// Creates missing .json files from .example and sets the URL keys, backing up existing files first. Also creates
/// the asset folders they reference. `restore_login_screen`: after removing a CMS, Octane's own login screen on again.
pub async fn configure(server: &dyn Server, site: &WebAccessSettings, log: Log<'_>, restore_login_screen: bool) -> Result<()> {
    configure_in(server, &ClientDirs::production(), site, log, restore_login_screen).await
}

/// [`configure`] for the client in `dirs`.
pub async fn configure_in(server: &dyn Server, dirs: &ClientDirs, site: &WebAccessSettings, log: Log<'_>, restore_login_screen: bool) -> Result<()> {
    let body = configure_body_in(dirs, site, restore_login_screen, "");
    script::run(server, &script::with_prelude(&body), log, "Writing the Octane configuration failed", None).await
}

const FETCH_EXAMPLES: &str = r#"o={{Octane}}
examples=$(mktemp -d)
trap 'rm -rf "$examples"' EXIT
branch={{Branch}}
[ -n "$branch" ] || branch=$(git -C "$o" rev-parse --abbrev-ref HEAD 2>/dev/null)
echo "> The newest configuration examples of Octane's $branch branch (git fetch; the code on the server is not changed)"
# A clone made before Octane UI moved fetches from the new address: the old repository still has its old branches.
from=$(git -C "$o" config --get remote.origin.url 2>/dev/null | tr 'A-Z' 'a-z')
case "${from%.git}" in
{{Moved}}
  *) from=origin ;;
esac
# The branch as that remote writes it ("dev" there, "Dev" in the old one).
b=$(timeout 30 git -C "$o" ls-remote --heads "$from" 2>/dev/null | sed 's#.*refs/heads/##' | grep -ix "$branch" | head -1)
[ -z "$b" ] || branch=$b
if git -C "$o" fetch -q "$from" "+refs/heads/$branch:refs/remotes/origin/$branch" >/dev/null 2>&1 \
   && git -C "$o" archive "origin/$branch" public/configuration 2>/dev/null | tar -x -C "$examples" --strip-components=2 --wildcards '*example*' 2>/dev/null; then
  echo "  $(find "$examples" -type f | wc -l) example files"
else
  echo "  They could not be fetched: the examples on the server are used."
  examples=
fi"#;

const COPY_TO_DIST: &str = r#"p={{ConfigurationDirectory}}
d={{Dist}}/configuration
if [ -d "$d" ]; then
  for f in "$p"/*.json "$p"/*.jsonc; do [ -f "$f" ] && cp -p "$f" "$d/"; done
  if [ -d "$p/config" ]; then
    mkdir -p "$d/config"
    for f in "$p"/config/*.jsonc; do [ -f "$f" ] && cp -p "$f" "$d/config/"; done
  fi
  echo "> $d: the served copy is updated, players get it when they reload the hotel (no build needed)"
else
  echo "  Octane is not built yet ($d is missing): Update Octane builds it."
fi"#;

/// Copies Octane's configuration (public/configuration) to what the hotel serves (dist/configuration, no-store), so a
/// change is live without a build: players get it when they reload the hotel.
pub async fn serve_configuration(server: &dyn Server, log: Log<'_>) -> Result<()> {
    let body = fill(COPY_TO_DIST, &[("ConfigurationDirectory", &configuration_directory()), ("Dist", &dist())]);
    script::run(server, &script::with_prelude(&body), log, "Serving Octane's configuration failed", None).await
}

/// Adds the settings the newest examples of `branch` (fetched, without changing the code on the server) have and the
/// hotel's files lack, with the rest of the configuration step (URLs, missing files), and makes them live in
/// dist/configuration. The hotel's own values stay.
pub async fn sync_configuration(server: &dyn Server, site: &WebAccessSettings, branch: Option<&str>, log: Log<'_>) -> Result<()> {
    let fetch = fill(FETCH_EXAMPLES, &[("Octane", &shell_quote(&octane())), ("Branch", &shell_quote(branch.unwrap_or(""))), ("Moved", &git_clone::moved_addresses())]);
    let copy = fill(COPY_TO_DIST, &[("ConfigurationDirectory", &configuration_directory()), ("Dist", &dist())]);
    let body = format!("{fetch}\n{}\n{copy}", configure_body(site, false, "$examples"));
    script::run(server, &script::with_prelude(&body), log, "Syncing the Octane configuration failed", None).await
}

/// The configuration step's script; `examples`: where the examples are read (empty: public/configuration).
fn configure_body(site: &WebAccessSettings, restore_login_screen: bool, examples: &str) -> String {
    configure_body_in(&ClientDirs::production(), site, restore_login_screen, examples)
}

fn configure_body_in(dirs: &ClientDirs, site: &WebAccessSettings, restore_login_screen: bool, examples: &str) -> String {
    let file_list = CONFIGURATION_FILES.iter().map(|f| format!("{f}.json")).collect::<Vec<_>>().join(", ");
    let base = if site.has_cms() {
        format!("vite --base={} (Octane on {})", site.client_path(), site.client_path())
    } else {
        "vite without --base (Octane on /)".to_string()
    };
    let text = fill(
        CONFIGURE,
        &[
            ("Environment", ENVIRONMENT),
            ("EmulatorDirectory", &dirs.emulator),
            ("ConfigurationDirectory", &dirs.configuration()),
            ("fileList", &file_list),
            ("Url", &site.url()),
            ("ClientUrl", &site.client_url()),
            ("ClientPath", site.client_path()),
            ("atom", if site.has_cms() { "yes" } else { "" }),
            ("loginScreen", if restore_login_screen && !site.has_cms() { "yes" } else { "" }),
            ("SocketUrl", &socket_url(site)),
            ("ApiUrl", &api_url(site)),
            ("Gamedata", &gamedata()),
            ("files", &CONFIGURATION_FILES.join(" ")),
            ("Octane", &dirs.octane),
            ("Renderer", &dirs.renderer),
            ("base", &base),
            ("PermissionsScript", PERMISSIONS_SCRIPT),
            ("ExampleDir", examples),
            // The live hotel's interface texts: not from a development client, which shares the gamedata.
            ("UiTexts", &if *dirs == ClientDirs::production() { crate::ui_texts::target() } else { String::new() }),
        ],
    );
    fill(
        &text,
        &[
            ("ConfigureScript", CONFIGURE_SCRIPT),
            ("SigningKey", &fill(SIGNING_KEY, &[("EmulatorDirectory", &dirs.emulator), ("https", if site.https { "yes" } else { "" })])),
            ("PackageBaseCommand", &package_base_command(site)),
            ("PermissionsScriptContent", &permissions_script_content()),
            ("WelcomeNews", &welcome_news(site)),
        ],
    )
}

const PERMISSIONS_SCRIPT_CONTENT: &str = r#"#!/bin/sh
# Read/write access to {{Gamedata}} for the www-data group (written by All-in-1 Manager).
# The emulator (a member of www-data) writes custom badges to c_images/album1584 and edits config/*.json;
# NGINX reads everything. The default ACLs give files and folders created later the same rights, also when
# they are copied in as root or another user. Run this again when an upload changed the permissions.
# Only what is not right yet is changed: one read-only walk finds it, so after an upload of a few files this takes a
# moment instead of rewriting every one of the (often 100 000+) files. The first run, or one without the default ACL
# on the folder itself, sets everything.
set -e
d={{Gamedata}}
[ -d "$d" ] || exit 0
acl="-m g:www-data:rwX -m d:g:www-data:rwX -m d:u::rwX -m d:o::rX"
if ! getfacl -p "$d" 2>/dev/null | grep -q '^default:group:www-data:rwx'; then
  chgrp -R www-data "$d"
  find "$d" -type d -exec chmod 2775 {} +
  find "$d" -type f -exec chmod ug+rw,o+r {} +
  setfacl -R $acl "$d"
  echo "  $d: group www-data can read and write (also new files: default ACL), others can read"
  exit 0
fi
list=$(mktemp)
trap 'rm -f "$list"' EXIT
find "$d" \( ! -group www-data -o \( -type d ! -perm 2775 \) -o \( -type f ! -perm -664 \) \) -print0 > "$list"
n=$(tr -cd '\0' < "$list" | wc -c)
if [ "$n" -gt 0 ]; then
  xargs -0 -r chgrp www-data < "$list"
  # Folders: their own rights and the default ACL; files: their rights and the ACL.
  find "$d" -type d ! -perm 2775 -exec chmod 2775 {} +
  xargs -0 -r chmod ug+rw,o+r < "$list"
  xargs -0 -r setfacl $acl < "$list" 2>/dev/null || true
fi
echo "  $d: group www-data can read and write (also new files: default ACL), others can read ($n fixed)""#;

/// Sets `gamedata.version` (Octane's config/server.jsonc) to the current Unix time, in public/configuration and in
/// what the hotel serves: Octane asks for the gamedata with that version, so after a change every client loads it
/// again at its next start, and otherwise gets a quick "not modified" from the browser cache. Returns the version
/// (None when Octane is not installed or has no configuration file).
pub async fn refresh_gamedata_version(server: &dyn Server, log: Log<'_>) -> Result<Option<String>> {
    let body = fill(
        GAMEDATA_VERSION,
        &[("Environment", ENVIRONMENT), ("ConfigurationDirectory", &configuration_directory()), ("Served", &format!("{}/configuration", dist())), ("JsoncJs", JSONC_JS)],
    );
    let values = script::run_capturing(server, &script::with_prelude(&body), log, "Refreshing the client cache failed", &["VERSION"], None).await?;
    Ok(values.string("VERSION"))
}

/// [`refresh_gamedata_version`] after a step that changed gamedata or the client: a failure is only logged, the step
/// itself went well.
pub async fn refresh_gamedata_version_after(server: &dyn Server, log: Log<'_>) {
    if let Err(error) = refresh_gamedata_version(server, log).await {
        log(&format!("  ! The client cache was not refreshed: {error}. Use Refresh client cache on the dashboard."));
    }
}

/// Restores www-data read/write access to gamedata; [`PERMISSIONS_SCRIPT`] holds it. Run it again after copying
/// assets in.
pub fn permissions_script_content() -> String {
    fill(PERMISSIONS_SCRIPT_CONTENT, &[("Gamedata", &gamedata())])
}

/// Contents of /gamedata/news/news.json.
pub fn welcome_news(site: &WebAccessSettings) -> String {
    WELCOME_NEWS_TEMPLATE.replace("@ADDRESS@", &site.address)
}

const WELCOME_NEWS_TEMPLATE: &str = r#"{
    "news": [
        {
            "id": 1,
            "title": "Welcome to @ADDRESS@!",
            "body": "The doors are open! Octane is the brand-new client of this hotel: create your avatar, decorate your own room, meet new friends and explore everything the hotel has to offer. Grab a drink in the lobby, say hello and make yourself at home. Have fun, and see you in the hotel!",
            "image": "",
            "link": "",
            "linkText": "Read more"
        }
    ]
}"#;

/// What [`set_ws_encryption`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WsEncryption {
    /// On in Polaris and in the client, with Polaris' signing key pinned.
    On,
    /// Off in Polaris and in the client (the setting is off).
    Off,
    /// Off: the hotel is on http, and browsers only encrypt on an https page.
    OffHttp,
    /// Off: this Octane has no crypto.ws settings (an older client); Update Octane brings them.
    OffOldClient,
    /// Octane is not installed: nothing was changed.
    NoClient,
    /// The emulator is not set up (no emulator_settings): nothing was changed in Polaris.
    NoEmulator,
}

/// The installer's setting for the websocket encryption (Settings → Game connection; on by default).
pub fn ws_encryption_setting() -> bool {
    !aio_core::InstallerSettings::load().ws_encryption_off
}

const CLIENT_HAS_CRYPTO: &str = r#"dir={{ConfigurationDirectory}}
if [ ! -d "$dir" ]; then echo "CLIENT=none"
elif grep -qs '"crypto.ws.enabled"' "$dir"/config/*.jsonc "$dir"/renderer-config.json "$dir"/renderer-config.jsonc; then echo "CLIENT=yes"
else echo "CLIENT=old"; fi"#;

const CLIENT_CRYPTO: &str = r#"{{Environment}}
dir={{ConfigurationDirectory}}
served={{Served}}
command -v node >/dev/null 2>&1 || fail "Node.js is missing: run the Dev tools step first."
{{SigningKey}}
js=$(mktemp)
trap 'rm -f "$js"' EXIT
cat > "$js" <<'JS'
const fs = require('fs');
const path = require('path');
const [dir] = process.argv.slice(2);
const { SIGNING_KEY: signingKey, CRYPTO_WS: cryptoWs, CRYPTO_SIGNING: cryptoSigning } = process.env;
{{JsoncJs}}
let files = [];
try { files = parse(fs.readFileSync(path.join(dir, 'config.jsonc'), 'utf8'))['config.files'] || []; } catch { }
if (!files.length) files = ['renderer-config.json'];
files = files.filter(f => fs.existsSync(path.join(dir, f)));
const has = (f, key) => { try { return Object.prototype.hasOwnProperty.call(parse(fs.readFileSync(path.join(dir, f), 'utf8')), key); } catch { return false; } };
const home = files.find(f => has(f, 'crypto.ws.enabled'));
if (!home) { console.log('  This Octane has no crypto.ws settings: nothing set in the client'); process.exit(0); }
const wanted = {
    'crypto.ws.enabled': cryptoWs === 'true',
    'crypto.ws.signing.enabled': cryptoWs === 'true' && cryptoSigning === 'true',
    ...(signingKey ? { 'crypto.ws.signing.public_key': signingKey } : {})
};
for (const [key, value] of Object.entries(wanted)) {
    const target = [...files].reverse().find(f => has(f, key)) || home;
    const file = path.join(dir, target);
    const text = fs.readFileSync(file, 'utf8');
    if (parse(text)[key] === value) continue;
    fs.writeFileSync(file, setJsonc(text, key, value));
    console.log(`  ${target}: ${key} = ${JSON.stringify(value)}`);
    console.log(`FILE=${target}`);
}
JS
out=$(CRYPTO_WS="$crypto_ws" CRYPTO_SIGNING="$crypto_signing" SIGNING_KEY="$signing_key" node "$js" "$dir") || fail "Setting the client's crypto.ws settings failed (see above)."
echo "$out" | grep -v '^FILE=' || true
changed=$(echo "$out" | sed -n 's/^FILE=//p' | sort -u)
[ -n "$changed" ] || echo "  The client already has these settings"
# What the hotel serves (dist/configuration, no-store): live at once, no build needed.
if [ -n "$changed" ] && [ -d "$served" ]; then
  for f in $changed; do install -d "$(dirname "$served/$f")"; cp -p "$dir/$f" "$served/$f"; done
  echo "  $served: updated, players get it when they reload the hotel (no build needed)"
fi"#;

/// Turns Polaris' websocket encryption on or off with a signed hello (emulator_settings crypto.ws.enabled and
/// crypto.ws.signing.enabled; the emulator is restarted when it runs and something changed, and makes its signing
/// key at that start), then sets the client the same way with the key pinned. On only when `on`, the hotel is on
/// https (browsers only encrypt on a secure page) and this Octane has the settings: Polaris with encryption on and a
/// client without it could not connect.
pub async fn set_ws_encryption(server: &dyn Server, site: &WebAccessSettings, on: bool, log: Log<'_>) -> Result<WsEncryption> {
    let client = script::run_capturing(
        server,
        &script::with_prelude(&fill(CLIENT_HAS_CRYPTO, &[("ConfigurationDirectory", &configuration_directory())])),
        log,
        "Reading Octane's configuration failed",
        &["CLIENT"],
        None,
    )
    .await?;
    let client = client.string("CLIENT").unwrap_or_default();
    if client == "none" {
        log("  Octane is not installed: its install sets the websocket encryption");
        return Ok(WsEncryption::NoClient);
    }
    let outcome = match (on, site.https, client == "yes") {
        (false, _, _) => WsEncryption::Off,
        (true, false, _) => WsEncryption::OffHttp,
        (true, true, false) => WsEncryption::OffOldClient,
        (true, true, true) => WsEncryption::On,
    };
    match outcome {
        WsEncryption::OffHttp => log("  The hotel is on http: browsers only encrypt on an https page, so the websocket encryption stays off"),
        WsEncryption::OffOldClient => log("  This Octane has no crypto.ws settings yet (Update Octane brings them): the websocket encryption stays off"),
        _ => {}
    }
    let value = if outcome == WsEncryption::On { "1" } else { "0" };
    let settings = [("crypto.ws.enabled".to_string(), value.to_string()), ("crypto.ws.signing.enabled".to_string(), value.to_string())];
    let polaris = crate::emulator::set_settings(server, &settings, "websocket encryption", log, "").await?;
    let body = fill(
        CLIENT_CRYPTO,
        &[
            ("Environment", ENVIRONMENT),
            ("ConfigurationDirectory", &configuration_directory()),
            ("Served", &format!("{}/configuration", dist())),
            ("SigningKey", &fill(SIGNING_KEY, &[("EmulatorDirectory", &crate::emulator::directory()), ("https", if site.https { "yes" } else { "" })])),
        ],
    );
    let body = fill(&body, &[("JsoncJs", JSONC_JS)]);
    script::run(server, &script::with_prelude(&body), log, "Setting the client's websocket encryption failed", None).await?;
    Ok(if polaris { outcome } else { WsEncryption::NoEmulator })
}

/// JavaScript: JSON/JSONC `parse` and `setJsonc`, which sets a top-level key in place (comments and layout stay).
const JSONC_JS: &str = r#"// JSON, or JSONC (comments, trailing commas).
const parse = text => {
    try { return JSON.parse(text); } catch { }
    return JSON.parse(text.replace(/("(?:[^"\\]|\\.)*")|\/\*[\s\S]*?\*\/|\/\/[^\n]*/g, (m, s) => s ?? '').replace(/,(\s*[}\]])/g, '$1'));
};
// Sets a top-level key in place, so the file's comments and layout stay (as the configure script does).
const setJsonc = (text, key, value) => {
    const name = JSON.stringify(key).replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
    const literal = '"(?:[^"\\\\]|\\\\.)*"|true|false|null|-?\\d+(?:\\.\\d+)?(?:[eE][+-]?\\d+)?';
    const pattern = new RegExp(`(${name}\\s*:\\s*)(?:${literal})`);
    if (pattern.test(text)) return text.replace(pattern, (_, head) => head + JSON.stringify(value));
    const close = text.lastIndexOf('}');
    const before = text.slice(0, close).replace(/\s*$/, '');
    const indent = (text.match(/\n([ \t]+)"/) || [null, '    '])[1];
    const comma = /[{,]$/.test(before.replace(/\/\/[^\n]*$/, '').trimEnd()) ? '' : ',';
    return `${before}${comma}\n${indent}${JSON.stringify(key)}: ${JSON.stringify(value)}\n${text.slice(close)}`;
};
"#;

const GAMEDATA_VERSION: &str = r#"{{Environment}}
dir={{ConfigurationDirectory}}
served={{Served}}
if [ ! -d "$dir" ]; then
  echo "> gamedata.version: Octane is not installed yet (no $dir), nothing to refresh"
  exit 0
fi
command -v node >/dev/null 2>&1 || fail "Node.js is missing: run the Dev tools step first."
version=$(date +%s)
js=$(mktemp)
trap 'rm -f "$js"' EXIT
cat > "$js" <<'JS'
const fs = require('fs');
const path = require('path');
const [dir, version] = process.argv.slice(2);
{{JsoncJs}}// The files the client reads: those config.jsonc lists, else (an older Octane) renderer-config.json.
let files = [];
try { files = parse(fs.readFileSync(path.join(dir, 'config.jsonc'), 'utf8'))['config.files'] || []; } catch { }
if (!files.length) files = ['renderer-config.json'];
files = files.filter(f => fs.existsSync(path.join(dir, f)));
const has = (f, key) => { try { return Object.prototype.hasOwnProperty.call(parse(fs.readFileSync(path.join(dir, f), 'utf8')), key); } catch { return false; } };
// Where it is already, else next to socket.url (config/server.jsonc), else the first file.
const target = files.find(f => has(f, 'gamedata.version')) || files.find(f => has(f, 'socket.url')) || files[0];
if (!target) { console.log('NONE='); process.exit(0); }
const file = path.join(dir, target);
fs.writeFileSync(file, setJsonc(fs.readFileSync(file, 'utf8'), 'gamedata.version', version));
console.log(`FILE=${target}`);
JS
out=$(node "$js" "$dir" "$version") || fail "Setting gamedata.version failed (see above)."
file=$(echo "$out" | sed -n 's/^FILE=//p')
if [ -z "$file" ]; then
  echo "> gamedata.version: no configuration file of the client was found in $dir"
  exit 0
fi
# What the hotel serves (dist/configuration, no-store): live at once, no build needed.
if [ -d "$served" ]; then
  install -d "$(dirname "$served/$file")"
  cp -p "$dir/$file" "$served/$file"
fi
echo "> gamedata.version = $version ($file): every client loads the gamedata again at its next start"
echo "VERSION=$version""#;

const CONFIGURE_SCRIPT: &str = r#"const fs = require('fs');
const path = require('path');
const { spawnSync } = require('child_process');
const { pathToFileURL } = require('url');
const { SIGNING_KEY: signingKey, CRYPTO_WS: cryptoWs, CRYPTO_SIGNING: cryptoSigning, SITE_URL: site, CLIENT_URL: client, CLIENT_PATH: clientPath, ATOM: atom, LOGIN_SCREEN: loginScreen, SOCKET_URL: socket, API_URL: api, CONFIG_DIR: dir, GAMEDATA_DIR: gamedata, OCTANE_DIR: octaneDir, TIMEZONE: timezone } = process.env;
// Where the examples are read: the newest of the branch when Sync Octane configuration fetched them, else Octane's own.
const examples = process.env.EXAMPLE_DIR || dir;
// An example file: the fetched one when there is one, else the one in public/configuration.
// A file's name for the log, the fetched examples' relative to their folder.
const label = f => path.relative(f.startsWith(dir) ? dir : examples, f);
const exampleFile = name => [path.join(examples, name), path.join(dir, name)].find(f => fs.existsSync(f)) ?? path.join(dir, name);

// Always set: the hotel's URLs. Only in a file created from the .example: the folder layout and modes.
const urls = {
    'renderer-config': {
        'socket.url': socket,
        // Polaris' API: the site, or the websocket proxy's name (Addons → Websocket proxy).
        'api.url': api,
        'asset.url': `${site}/gamedata`,
        'image.library.url': `${site}/gamedata/c_images/`,
        'hof.furni.url': site,
        'furni.asset.icon.url': `${site}/gamedata/icons/%libname%%param%_icon.png`,
        'badge.asset.group.url': `${site}/gamedata/c_images/groupbadge/badge/%badgedata%`,
        'badge.asset.grouparts.url': `${site}/gamedata/c_images/groupbadge/badgeparts/badgepart_%part%.png`,
        'group.badge.url': '%imagerdata%',
        // Octane's own public/habbicons, so under /client/ with AtomCMS.
        'habbicons.asset.root': `${clientPath}habbicons`,
        // With a CMS the CMS logs in and opens the client with an SSO ticket. Without one again (the CMS was
        // removed), Octane's own login screen comes back.
        ...(atom ? { 'login.screen.enabled': false } : loginScreen ? { 'login.screen.enabled': true } : {})
    },
    'ui-config': {
        'camera.url': `${site}/gamedata/camera`,
        'thumbnails.url': `${site}/gamedata/camera/thumb/%thumbnail%.png`,
        // The default for a new client (the emulator needs camera.render.assets.* for "server"); the Camera tool
        // switches it, and an update keeps what is set.
        'camera.render.mode': 'upload'
    },
    'client-mode': {
        'apiBaseUrl': api,
        'plainConfigBaseUrl': `${client}configuration/`,
        'plainGamedataBaseUrl': `${site}/gamedata/`
    }
};
const defaults = {
    'renderer-config': {
        ...(timezone ? { 'timezone.settings': timezone } : {})
    },
    'client-mode': { 'distObfuscationEnabled': false, 'secureAssetsEnabled': false, 'secureApiEnabled': false }
};

// JSON, or JSONC (comments, trailing commas) when the file was edited that way.
const parse = (file, text) => {
    try { return JSON.parse(text); } catch { }
    const stripped = text
        .replace(/("(?:[^"\\]|\\.)*")|\/\*[\s\S]*?\*\/|\/\/[^\n]*/g, (m, s) => s ?? '')
        .replace(/,(\s*[}\]])/g, '$1');
    try { return JSON.parse(stripped); } catch (e) { throw new Error(`${file} is not valid JSON(C): ${e.message}`); }
};
// A report line with a long list ("...: a (f), b (f), ...") keeps its first items.
const short = line => {
    const at = line.indexOf(': ');
    const items = at < 0 ? [] : line.slice(at + 2).split(', ');
    return items.length <= 8 ? line : `${line.slice(0, at + 2)}${items.slice(0, 6).join(', ')}, ... (${items.length - 6} more)`;
};
const read = file => fs.readFileSync(file, 'utf8');
const stamp = () => new Date().toISOString().replace(/\D/g, '').slice(0, 14);

// A file's example, by the names Octane has used: ui-config.example, client-mode.example.json, x.example.jsonc.
const exampleOf = name => [`${name}.example`, `${name}.example.json`, `${name}.example.jsonc`].map(exampleFile).find(f => fs.existsSync(f));

// Sets a top-level key of a JSONC text in place, so its comments and layout stay: the value after an existing key is
// replaced, a key that is not there goes in before the closing brace, at the indent of the keys above it.
const setJsonc = (text, key, value) => {
    const name = JSON.stringify(key).replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
    const literal = '"(?:[^"\\\\]|\\\\.)*"|true|false|null|-?\\d+(?:\\.\\d+)?(?:[eE][+-]?\\d+)?';
    const pattern = new RegExp(`(${name}\\s*:\\s*)(?:${literal})`);
    if (pattern.test(text)) return text.replace(pattern, (_, head) => head + JSON.stringify(value));
    const close = text.lastIndexOf('}');
    const before = text.slice(0, close).replace(/\s*$/, '');
    const indent = (text.match(/\n([ \t]+)"/) || [null, '    '])[1];
    const comma = /[{,]$/.test(before.replace(/\/\/[^\n]*$/, '').trimEnd()) ? '' : ',';
    return `${before}${comma}\n${indent}${JSON.stringify(key)}: ${JSON.stringify(value)}\n${text.slice(close)}`;
};

// Every folder the asset URLs point to, e.g. ${asset.url}/furniture/%libname%.hab -> furniture.
const makeAssetFolders = settings => {
    const expand = (value, depth = 0) => depth > 8 ? value
        : value.replace(/\$\{([^}]+)\}/g, (m, key) => typeof settings[key] === 'string' ? expand(settings[key], depth + 1) : m);
    const folders = new Set();
    const visit = value => {
        if (Array.isArray(value)) return value.forEach(visit);
        if (value && typeof value === 'object') return Object.values(value).forEach(visit);
        if (typeof value !== 'string' || !value) return;
        let url = expand(value);
        for (const prefix of [`${site}/gamedata/`, '/gamedata/']) {
            if (!url.startsWith(prefix)) continue;
            const parts = url.slice(prefix.length).split(/[?#]/)[0].split('/').filter(Boolean);
            const cut = parts.findIndex(p => p.includes('%') || p.includes('${'));
            const kept = cut < 0 ? parts : parts.slice(0, cut);
            if (cut < 0 && kept.length && kept[kept.length - 1].includes('.')) kept.pop();
            if (kept.length) folders.add(kept.join('/'));
            break;
        }
    };
    visit(settings);
    let made = 0;
    for (const folder of [...folders].sort()) {
        const full = path.join(gamedata, folder);
        if (!full.startsWith(gamedata + '/')) continue;
        if (!fs.existsSync(full)) { fs.mkdirSync(full, { recursive: true }); made++; }
    }
    fs.mkdirSync(gamedata, { recursive: true });
    console.log(`> ${gamedata}: ${folders.size} asset folders (${made} new): ${[...folders].sort().join(', ')}`);
};

// The settings files follow their .example: keys a newer Octane (or you, in the .example) added come in with the
// example's value, in the example's order; keys only the .json has stay after them. A value already in the .json is
// never changed, and a list stays as it is. The data files (news, hotlooks, ...) are left alone: their entries
// are the hotel's own.
const FOLLOW_EXAMPLE = new Set(['renderer-config', 'ui-config', 'client-mode']);
const isObject = v => v !== null && typeof v === 'object' && !Array.isArray(v);
const followExample = (example, current, added, prefix = '') => {
    if (!isObject(example) || !isObject(current)) return current;
    const out = {};
    for (const [key, value] of Object.entries(example)) {
        if (Object.prototype.hasOwnProperty.call(current, key)) {
            out[key] = isObject(value) && isObject(current[key]) ? followExample(value, current[key], added, `${prefix}${key}.`) : current[key];
        } else {
            out[key] = value;
            added.push(`${prefix}${key}`);
        }
    }
    for (const [key, value] of Object.entries(current)) if (!(key in out)) out[key] = value;
    return out;
};

// refreshDefaults for a parsed file (a .json without comments): a value the hotel never chose (one an older example
// had) takes the example's; inside objects field by field. `changed` gets "key: old -> new".
const refreshValues = (example, current, history, changed, prefix = '') => {
    if (!isObject(example) || !isObject(current)) return current;
    const out = { ...current };
    for (const [key, value] of Object.entries(example)) {
        if (!Object.prototype.hasOwnProperty.call(current, key)) continue;
        const own = current[key];
        if (JSON.stringify(own) === JSON.stringify(value)) continue;
        if (isObject(value) && isObject(own)) out[key] = refreshValues(value, own, history, changed, `${prefix}${key}.`);
        else if (history.get(prefix + key)?.has(JSON.stringify(own))) {
            out[key] = value;
            changed.push(`${prefix}${key}: ${JSON.stringify(own)} -> ${JSON.stringify(value)}`);
        }
    }
    return out;
};

// UITexts.jsonc (Deploy -> UITexts installs it from one language's example): the texts a newer Octane added come in,
// and texts and comments the hotel never changed take Octane's new wording; texts the hotel wrote stay. The language
// is the example that shares the most texts with it.
const syncUiTexts = () => {
    const target = process.env.UI_TEXTS;
    if (!target || !fs.existsSync(target)) return;
    const name = path.basename(target);
    const found = new Set();
    for (const folder of [examples, dir]) {
        try { for (const f of fs.readdirSync(folder)) if (/^UITexts_[A-Za-z_-]+\.jsonc\.example$/.test(f)) found.add(f); } catch { }
    }
    if (!found.size) return;
    let text = read(target), own;
    try { own = parse(target, text); } catch (e) { console.log(`  ${name}: ${e.message}; not synced`); return; }
    const score = f => {
        try { const theirs = parse(f, read(exampleFile(f))); return Object.keys(own).filter(k => JSON.stringify(own[k]) === JSON.stringify(theirs[k])).length; } catch { return -1; }
    };
    const [language] = [...found].map(f => [f, score(f)]).sort((a, b) => b[1] - a[1])[0];
    const example = read(exampleFile(language));
    const history = exampleHistory(language);
    const notes = [];
    const list = keys => keys.length > 12 ? `${keys.slice(0, 12).join(', ')}, ... (${keys.length - 12} more)` : keys.join(', ');
    const added = addMissingKeys(text, example);
    if (added.added.length) notes.push(`${added.added.length} new text(s) added: ${list(added.added)}`);
    const refreshed = refreshDefaults(added.text, example, history);
    if (refreshed.changed.length) notes.push(`${refreshed.changed.length} text(s) Octane reworded, you had not changed them: ${list(refreshed.changed.map(c => c.split(':')[0]))}`);
    const reworded = refreshComments(refreshed.text, example, history.comments);
    if (reworded.changed.length) notes.push(`${reworded.changed.length} comment(s) Octane reworded: ${list(reworded.changed)}`);
    const pruned = removeDroppedKeys(reworded.text, example, history);
    if (pruned.removed.length) notes.push(`${pruned.removed.length} text(s) Octane dropped, you had not changed them, taken out: ${list(pruned.removed)}`);
    if (!notes.length) { console.log(`  ${name} (${language}): already up to date`); return; }
    parse(target, pruned.text);
    fs.copyFileSync(target, `${target}.bak-${stamp()}`);
    fs.writeFileSync(target, pruned.text);
    console.log(`  ${name} (${language}): updated (old file kept as .bak-<time>)`);
    for (const note of notes) console.log(`    ${note}`);
};

// The old layout: one .json per file, made from its example, with the URL keys set.
const oneFile = (name, configs) => {
    const file = path.join(dir, `${name}.json`);
    const example = exampleOf(name);
    let created = false, config;
    if (fs.existsSync(file)) config = parse(file, read(file));
    else if (example) { config = parse(example, read(example)); created = true; }
    else { console.log(`  ${name}.json: no example of it in this Octane version, skipped`); return; }

    const changes = [];
    let layout = false;
    if (!created && FOLLOW_EXAMPLE.has(name) && example) {
        const added = [];
        const before = JSON.stringify(config);
        config = followExample(parse(example, read(example)), config, added);
        for (const key of added) changes.push(`${key} added from ${path.basename(example)}`);
        layout = added.length === 0 && JSON.stringify(config) !== before;
        // Defaults Octane changed since: a value the hotel never chose follows the example.
        const refreshed = [];
        config = refreshValues(parse(example, read(example)), config, exampleHistory(path.basename(example)), refreshed);
        for (const change of refreshed) changes.push(`${change} (an older default; Octane's new one)`);
        // client-mode.json, and renderer-config.json and ui-config.json of the old layout: a setting Octane dropped, at
        // a value an older example gave it, that the code no longer names (git grep in the source files of Octane, and
        // for the old layout's files also of Octane-Renderer), goes. Where that cannot be checked (a clone missing) it
        // stays.
        const renderer = [octaneDir, process.env.RENDERER_DIR];
        const readers = { 'client-mode': [octaneDir], 'ui-config': renderer, 'renderer-config': renderer }[name];
        if (readers) {
            const history = exampleHistory(path.basename(example));
            const theirs = parse(example, read(example));
            const named = key => readers.some(repo => !repo || spawnSync('git', ['-c', `safe.directory=${repo}`, '-C', repo, 'grep', '-q', '-F', '-e', key, '--', '*.ts', '*.tsx', '*.js', '*.mjs', '*.cjs'], { encoding: 'utf8' }).status !== 1);
            for (const key of Object.keys(config)) {
                if (key in theirs || !history.get(key)?.has(JSON.stringify(config[key])) || named(key)) continue;
                changes.push(`${key} taken out: Octane dropped it and you had not changed it`);
                delete config[key];
            }
        }
    }
    for (const [key, value] of Object.entries({ ...(created ? defaults[name] : {}), ...urls[name] })) {
        if (key === 'camera.render.mode' && !created && key in config) continue;
        if (config[key] !== value) { changes.push(`${key} = ${JSON.stringify(value)}`); config[key] = value; }
    }
    if (layout) changes.push(`keys put in the order of ${path.basename(example)}`);
    if (created || changes.length > 0) {
        if (!created) fs.copyFileSync(file, `${file}.bak-${stamp()}`);
        fs.writeFileSync(file, JSON.stringify(config, null, 4) + '\n');
    }
    console.log(`  ${name}.json: ${created ? `created from ${path.basename(example)}` : changes.length ? 'updated (old file kept as .bak-<time>)' : 'already up to date'}`);
    for (const change of changes) console.log(`    ${change}`);
    configs[name] = config;
};

// The new layout (Octane with config.example.jsonc): config.jsonc lists config/server.jsonc, hotel, features and
// data, loaded in that order. A hotel still on renderer-config.json + ui-config.json is moved over by Octane's own
// yarn config:split (the old files, which no longer load, are then renamed to .old); a new hotel gets the examples. Every file
// config.jsonc lists must be there, and the hotel's URL keys are set in the file that holds each one, comments kept.
// The top-level entries of a JSONC object, in order: key, where its block starts (its own comment lines right above
// it), where its value ends, and whether a comma follows. Strings, // and /* */ comments are skipped over.
const jsoncEntries = text => {
    const entries = [];
    let i = text.indexOf('{');
    if (i < 0) return { entries, close: -1 };
    i++;
    let depth = 1, close = -1;
    let pendingKey = null, keyStart = -1, valueStart = -1;
    const skipString = at => {
        let j = at + 1;
        while (j < text.length && text[j] !== '"') j += text[j] === '\\' ? 2 : 1;
        return j + 1;
    };
    const finish = (end, comma) => {
        if (pendingKey !== null && valueStart >= 0) entries.push({ key: pendingKey, keyStart, valueStart, end, comma });
        pendingKey = null; valueStart = -1;
    };
    while (i < text.length) {
        const c = text[i];
        if (c === '/' && text[i + 1] === '/') { const n = text.indexOf('\n', i); i = n < 0 ? text.length : n; continue; }
        if (c === '/' && text[i + 1] === '*') { const n = text.indexOf('*/', i + 2); i = n < 0 ? text.length : n + 2; continue; }
        if (c === '"') {
            const end = skipString(i);
            if (depth === 1 && pendingKey === null) {
                let j = end;
                while (/\s/.test(text[j] || '')) j++;
                if (text[j] === ':') { pendingKey = JSON.parse(text.slice(i, end)); keyStart = i; i = j + 1; valueStart = i; continue; }
            }
            i = end; continue;
        }
        if (c === '{' || c === '[') depth++;
        else if (c === '}' || c === ']') {
            depth--;
            if (depth === 0) {
                // The value ends at its last non-space character before the closing brace.
                let end = i;
                while (end > 0 && /\s/.test(text[end - 1])) end--;
                finish(end, false);
                close = i;
                break;
            }
        } else if (c === ',' && depth === 1) { finish(i, true); }
        i++;
    }
    // Each entry's block starts at the comment lines right above its key (no blank line between).
    for (const entry of entries) {
        let start = text.lastIndexOf('\n', entry.keyStart - 1) + 1;
        for (;;) {
            if (start === 0) break;
            const prevStart = text.lastIndexOf('\n', start - 2) + 1;
            const line = text.slice(prevStart, start - 1).trim();
            if (line.startsWith('//') && !/^\/\/\s*====/.test(line)) start = prevStart; else break;
        }
        entry.start = start;
        // Without the trailing comma: the key, its value, and comments on the same line.
        entry.block = text.slice(start, entry.end);
    }
    return { entries, close };
};

// Moves the hotel's own value from a setting's older name to the name that replaced it, in place: the key is
// rewritten where it stands, with its comments, and an `inverted` switch (hc.disabled -> hc.enabled) gets the opposite
// value, so the setting keeps meaning what the hotel chose. Without this the sync below would add the new name with
// the example's default next to the old one, and the client, which reads the new name when both are there, would
// quietly drop the hotel's choice. `taken` holds the keys already set (in any file) or already renamed: a new name
// the hotel set itself is never overwritten. Returns what moved, and what was left for the client to read as the
// older name (a switch whose value is not true/false, and a name that became one field of an object). `valueOf` gives
// the value a key has in the hotel's files: an older name set next to the name that replaced it, with the same meaning,
// is taken out (the client only reads the new name, so nothing changes); `removed` names those.
const renameOldKeys = (text, renames, taken, example, valueOf = () => undefined) => {
    const moved = [], kept = [], dead = [], removed = [];
    // The comment above a renamed switch describes the older name ("On: everyone counts as VIP"), so it says the
    // opposite of what the new name now holds: the example's own comment for the new name takes its place.
    const commentOf = key => {
        if (!example) return null;
        const theirs = jsoncEntries(example).entries.find(e => e.key === key);
        if (!theirs) return null;
        const line = example.lastIndexOf('\n', theirs.keyStart - 1) + 1;
        return line > theirs.start ? example.slice(theirs.start, line) : null;
    };
    for (;;) {
        const { entries } = jsoncEntries(text);
        const entry = entries.find(e => renames.has(e.key) && !taken.has(e.key));
        if (!entry) return { text, moved, kept, dead, removed };
        const target = renames.get(entry.key);
        // The hotel set the name that replaced it as well. The client reads that one, so this older name is not read
        // at all any more. Where both say the same it goes; where they differ it is named rather than changed, since
        // only the hotel knows which of the two it meant.
        if (taken.has(target.key)) {
            taken.add(entry.key);
            const older = valueOf(entry.key), newer = valueOf(target.key);
            const same = target.field ? false
                : target.inverted ? typeof older === 'boolean' && newer === !older
                : older !== undefined && JSON.stringify(older) === JSON.stringify(newer);
            if (!same) { dead.push(`${entry.key} (${target.key} is set too)`); continue; }
            const { entries: all } = jsoncEntries(text);
            const previous = all[all.indexOf(entry) - 1];
            let from = entry.start, to = entry.end;
            if (entry.comma) {
                // Up to the next entry's line, so no second blank line is left behind.
                to = entry.end + 1;
                while (text[to] === ' ' || text[to] === '\t') to++;
                if (text[to] === '\n') to++;
                while (/^[ \t]*\n/.test(text.slice(to, to + 200))) to = text.indexOf('\n', to) + 1;
            } else if (previous && previous.comma) {
                // The last entry: the comma before it goes with it.
                from = text.indexOf(',', previous.end);
            }
            text = text.slice(0, from) + text.slice(to);
            removed.push(`${entry.key} (${target.key} says the same)`);
            continue;
        }
        // The key was folded into one field of an object (loginview.images.background): the value does not move on its
        // own, and the client still reads the older name.
        if (target.field) { taken.add(entry.key); kept.push(`${entry.key} -> ${target.key}`); continue; }
        const quoted = JSON.stringify(entry.key);
        const at = text.indexOf(quoted, entry.start);
        if (at < 0 || at >= entry.end) { taken.add(entry.key); kept.push(`${entry.key} -> ${target.key}`); continue; }
        const colon = text.indexOf(':', at + quoted.length);
        const value = text.slice(colon + 1, entry.end);
        const trimmed = value.trim();
        if (target.inverted && trimmed !== 'true' && trimmed !== 'false') {
            // Not a switch after all: inverting it would be a guess, so it stays and the client reads the older name.
            taken.add(entry.key);
            kept.push(`${entry.key} -> ${target.key}`);
            continue;
        }
        const newValue = target.inverted ? value.replace(trimmed, trimmed === 'true' ? 'false' : 'true') : value;
        text = text.slice(0, at) + JSON.stringify(target.key) + text.slice(at + quoted.length, colon + 1) + newValue + text.slice(entry.end);
        // Its comment, after the key moved (the offsets above still hold: the comment sits before them).
        const comment = commentOf(target.key);
        const lineStart = text.lastIndexOf('\n', at - 1) + 1;
        if (comment !== null && lineStart > entry.start) text = text.slice(0, entry.start) + comment + text.slice(lineStart);
        taken.add(entry.key);
        taken.add(target.key);
        moved.push(`${entry.key} -> ${target.key}${target.inverted ? ` (${trimmed} -> ${trimmed === 'true' ? 'false' : 'true'})` : ''}`);
    }
};

// The entries of a text by key, scanned again only after the text changed (a UITexts file has thousands).
const entriesOf = () => {
    let seen = null, scanned = null;
    return text => {
        if (text !== seen) {
            const { entries, close } = jsoncEntries(text);
            scanned = { entries, close, byKey: new Map(entries.map(e => [e.key, e])) };
            seen = text;
        }
        return scanned;
    };
};

// Adds the keys of `example` that `text` lacks, each with its comment, after the key it follows in the example (else
// before the first entry, else before the closing brace). Nothing of `text` changes otherwise. The same goes inside a
// setting that is an object in both (catalog.links gets a new link), unless the hotel emptied it. Returns the new text
// and the keys added, a field as "setting.field".
const addMissingKeys = (text, example, prefix = '') => {
    const theirs = jsoncEntries(example).entries;
    const added = [];
    const scan = entriesOf();
    // Settings stand apart by a blank line, the fields of an object do not.
    const gap = prefix ? '\n' : '\n\n';
    for (let n = 0; n < theirs.length; n++) {
        const entry = theirs[n];
        const mine = scan(text);
        if (mine.close < 0) break;
        if (mine.byKey.has(entry.key)) continue;
        const block = entry.block.replace(/^\n+/, '');
        // The first entry of a section (its comment holds a // ---- heading) the text already has: it goes right
        // under that heading, which stays where it is.
        const comment = commentAbove(example, entry);
        if (/\/\/\s*-{4,}/.test(comment.raw)) {
            const holder = mine.entries.find(e => commentAbove(text, e).normal === comment.normal);
            if (holder) {
                const under = commentAbove(text, holder).end;
                text = `${text.slice(0, under)}${example.slice(comment.end, entry.end)},\n${text.slice(under)}`;
                added.push(prefix + entry.key);
                continue;
            }
        }
        // A blank line before it where the example has one (UITexts lists its texts without).
        const sep = n > 0 ? (/\n[ \t]*\n/.test(example.slice(theirs[n - 1].end, entry.start)) ? '\n\n' : '\n') : gap;
        let previous = null;
        for (let p = n - 1; p >= 0 && !previous; p--) previous = mine.byKey.get(theirs[p].key) || null;
        if (previous) {
            if (previous.comma) {
                const at = text.indexOf(',', previous.end) + 1;
                // A comma after it: another entry follows, or the file ends its last entry with one too.
                text = `${text.slice(0, at)}${sep}${block},${text.slice(at)}`;
            } else {
                text = `${text.slice(0, previous.end)},${sep}${block}${text.slice(previous.end)}`;
            }
        } else if (mine.entries.length) {
            const first = mine.entries[0];
            text = `${text.slice(0, first.start)}${block},${gap}${text.slice(first.start)}`;
        } else {
            let at = mine.close;
            while (at > 0 && /\s/.test(text[at - 1])) at--;
            text = `${text.slice(0, at)}\n${block}\n${text.slice(at)}`;
        }
        added.push(prefix + entry.key);
    }
    for (const entry of theirs) {
        const value = example.slice(entry.valueStart, entry.end);
        if (!value.trimStart().startsWith('{')) continue;
        const mine = scan(text).byKey.get(entry.key);
        if (!mine) continue;
        const own = text.slice(mine.valueStart, mine.end);
        if (!own.trimStart().startsWith('{') || !jsoncEntries(own).entries.length) continue;
        const inner = addMissingKeys(own, value, `${prefix}${entry.key}.`);
        if (!inner.added.length) continue;
        text = text.slice(0, mine.valueStart) + inner.text + text.slice(mine.end);
        added.push(...inner.added);
    }
    return { text, added };
};

// The values a setting had in the example before (Octane's git history of it): path -> JSON texts, a field of an
// object as "setting.field"; and in `history.comments`, the comments above it (path -> texts, as commentAbove gives
// them). Empty where there is no history.
const exampleHistory = relative => {
    const history = new Map();
    history.comments = new Map();
    const recordComments = (text, prefix) => {
        for (const entry of jsoncEntries(text).entries) {
            const at = prefix + entry.key;
            if (!history.comments.has(at)) history.comments.set(at, new Set());
            history.comments.get(at).add(commentAbove(text, entry).normal);
            const value = text.slice(entry.valueStart, entry.end);
            if (value.trimStart().startsWith('{')) recordComments(value, `${at}.`);
        }
    };
    const record = (value, prefix) => {
        if (!value || typeof value !== 'object' || Array.isArray(value)) return;
        for (const [key, v] of Object.entries(value)) {
            const at = prefix + key;
            if (!history.has(at)) history.set(at, new Set());
            history.get(at).add(JSON.stringify(v));
            record(v, `${at}.`);
        }
    };
    const git = args => spawnSync('git', ['-c', `safe.directory=${octaneDir}`, '-C', octaneDir, ...args], { encoding: 'utf8', maxBuffer: 64 << 20 });
    const log = git(['log', '--all', '--format=%H', '-n', '200', '--', `public/configuration/${relative}`]);
    if (log.status !== 0) return history;
    for (const commit of log.stdout.split('\n').filter(Boolean)) {
        const shown = git(['show', `${commit}:public/configuration/${relative}`]);
        if (shown.status !== 0) continue;
        try { record(parse(relative, shown.stdout), ''); recordComments(shown.stdout, ''); } catch { }
    }
    return history;
};

// The comment lines right above a setting: where they start and end in `text`, the text, and its words without the
// // marks and indents (to compare).
const commentAbove = (text, entry) => {
    const end = text.lastIndexOf('\n', entry.keyStart - 1) + 1;
    const raw = text.slice(entry.start, end);
    const normal = raw.split('\n').map(l => l.trim().replace(/^\/\/\s?/, '')).filter(Boolean).join(' ');
    return { start: entry.start, end, raw, normal };
};

// A setting whose comment is still one an older example had (the hotel did not write it) gets the example's reworded
// comment; inside an object setting field by field. Comments the hotel wrote stay. Returns the new text and the
// settings whose comment changed.
const refreshComments = (text, example, comments, prefix = '') => {
    const changed = [];
    const scan = entriesOf();
    for (const entry of jsoncEntries(example).entries) {
        const path = prefix + entry.key;
        const mine = scan(text).byKey.get(entry.key);
        if (!mine) continue;
        const theirs = commentAbove(example, entry), own = commentAbove(text, mine);
        if (own.normal !== theirs.normal && comments.get(path)?.has(own.normal)) {
            // The example's comment at the hotel's indent for this setting.
            const indent = text.slice(own.end, mine.keyStart);
            const lines = theirs.raw.split('\n').filter(l => l.trim()).map(l => indent + l.trim());
            text = text.slice(0, own.start) + lines.map(l => `${l}\n`).join('') + text.slice(own.end);
            changed.push(path);
        }
        const value = example.slice(entry.valueStart, entry.end);
        const current = scan(text).byKey.get(entry.key);
        const ownValue = text.slice(current.valueStart, current.end);
        if (!value.trimStart().startsWith('{') || !ownValue.trimStart().startsWith('{')) continue;
        const inner = refreshComments(ownValue, value, comments, `${path}.`);
        if (!inner.changed.length) continue;
        text = text.slice(0, current.valueStart) + inner.text + text.slice(current.end);
        changed.push(...inner.changed);
    }
    return { text, changed };
};

// Takes out the entries the example no longer has whose value is one an older example had (the hotel never changed
// them), with their comment; a section heading (// ----) above one stays when the entry after it stays. Entries the
// hotel added or changed stay. Returns the new text and the keys taken out.
const removeDroppedKeys = (text, example, history, keep = () => false) => {
    const theirs = new Set(jsoncEntries(example).entries.map(e => e.key));
    const valueOf = slice => { try { return JSON.stringify(parse('', `{"v":${slice}}`).v); } catch { return undefined; } };
    const scan = entriesOf();
    const dropped = scan(text).entries.filter(e => !theirs.has(e.key) && !keep(e.key) && history.get(e.key)?.has(valueOf(text.slice(e.valueStart, e.end)))).map(e => e.key);
    const gone = new Set(dropped);
    for (const key of dropped) {
        const { entries } = scan(text);
        const at = entries.findIndex(e => e.key === key);
        const entry = entries[at], next = entries[at + 1], previous = entries[at - 1];
        let start, end;
        if (entry.comma) {
            const comment = commentAbove(text, entry);
            // The heading stays while a later entry of its section (up to the next heading) stays.
            const isHeading = e => /\/\/\s*-{4,}/.test(commentAbove(text, e).raw);
            let keep = false;
            for (let n = at + 1; n < entries.length && !isHeading(entries[n]); n++) if (!gone.has(entries[n].key)) { keep = true; break; }
            const heading = isHeading(entry) && keep;
            start = heading ? comment.end : entry.start;
            const comma = text.indexOf(',', entry.end);
            const newline = text.indexOf('\n', comma);
            end = newline < 0 ? comma + 1 : newline + 1;
        } else if (previous) {
            // The last entry: the comma of the one before goes with it.
            start = previous.end;
            end = entry.end;
        } else {
            start = entry.start;
            end = entry.end;
        }
        let after = text.slice(end);
        // No two blank lines where a whole section went.
        if (/\n[ \t]*\n$/.test(text.slice(0, start)) && /^[ \t]*\n/.test(after)) after = after.replace(/^[ \t]*\n/, '');
        text = text.slice(0, start) + after;
    }
    return { text, removed: dropped };
};

// A setting the hotel still has at a value an older example gave it (so the hotel never chose it) takes the newer
// example's value, with the example's text for it; inside an object setting field by field. Settings the hotel chose
// stay as they are. Returns the new text and the settings changed.
const refreshDefaults = (text, example, history, prefix = '') => {
    const changed = [];
    const valueOf = slice => { try { return parse('', `{"v":${slice}}`).v; } catch { return undefined; } };
    const scan = entriesOf();
    for (const entry of jsoncEntries(example).entries) {
        const path = prefix + entry.key;
        const mine = scan(text).byKey.get(entry.key);
        if (!mine) continue;
        const theirText = example.slice(entry.valueStart, entry.end);
        const ownText = text.slice(mine.valueStart, mine.end);
        const theirs = valueOf(theirText), own = valueOf(ownText);
        if (theirs === undefined || own === undefined || JSON.stringify(theirs) === JSON.stringify(own)) continue;
        const isObject = v => v && typeof v === 'object' && !Array.isArray(v);
        if (isObject(theirs) && isObject(own)) {
            const inner = refreshDefaults(ownText, theirText, history, `${path}.`);
            if (!inner.changed.length) continue;
            text = text.slice(0, mine.valueStart) + inner.text + text.slice(mine.end);
            changed.push(...inner.changed);
        } else if (history.get(path)?.has(JSON.stringify(own))) {
            // The example's value, without the comment that may follow it on its line.
            const value = theirText.replace(/\s*\/\/[^\n]*$/, '').trimEnd();
            const tail = ownText.length - ownText.replace(/\s*\/\/[^\n]*$/, '').trimEnd().length;
            text = text.slice(0, mine.valueStart) + value + text.slice(mine.end - tail);
            changed.push(`${path}: ${JSON.stringify(own)} -> ${JSON.stringify(theirs)}`);
        }
    }
    return { text, changed };
};

// The files config.example.jsonc lists that config.jsonc lacks (a newer Octane added one): added to config.jsonc in the
// example's order, a backup kept. Returns the names added.
const addListedFiles = base => {
    const exampleBase = exampleFile('config.example.jsonc');
    if (!fs.existsSync(exampleBase)) return [];
    const theirs = parse(exampleBase, read(exampleBase))['config.files'];
    const text = read(base);
    const mine = parse(base, text)['config.files'];
    if (!Array.isArray(theirs) || !Array.isArray(mine)) return [];
    const missing = theirs.filter(f => typeof f === 'string' && !mine.includes(f));
    if (!missing.length) return [];
    const list = [...mine];
    for (const file of missing) {
        const after = theirs.slice(0, theirs.indexOf(file)).reverse().find(f => list.includes(f));
        list.splice(after === undefined ? 0 : list.indexOf(after) + 1, 0, file);
    }
    const array = `[\n${list.map(f => `        ${JSON.stringify(f)}`).join(',\n')}\n    ]`;
    const updated = text.replace(/("config\.files"\s*:\s*)\[[^\]]*\]/, (_, head) => head + array);
    if (updated === text) return [];
    parse(base, updated);
    fs.copyFileSync(base, `${base}.bak-${stamp()}`);
    fs.writeFileSync(base, updated);
    return missing;
};

const layered = async () => {
    const base = path.join(dir, 'config.jsonc');
    let fresh = false, split = false;
    if (!fs.existsSync(base)) {
        const old = ['renderer-config.json', 'ui-config.json'].filter(f => fs.existsSync(path.join(dir, f)));
        if (old.length) {
            console.log(`  config.jsonc: this Octane loads config.jsonc + config/; moving ${old.join(' + ')} into it (yarn config:split)`);
            const result = spawnSync('node', ['scripts/config-split.mjs'], { cwd: octaneDir, encoding: 'utf8' });
            for (const line of `${result.stdout || ''}${result.stderr || ''}`.split('\n').filter(Boolean)) console.log(`    ${short(line)}`);
            if (result.status !== 0 || !fs.existsSync(base)) throw new Error('yarn config:split did not finish (see above): the old renderer-config.json and ui-config.json are as they were.');
            split = true;
        } else {
            fs.copyFileSync(exampleFile('config.example.jsonc'), base);
            fresh = true;
            console.log('  config.jsonc: created from config.example.jsonc');
        }
    }
    if (!fresh && !split) {
        const added = addListedFiles(base);
        if (added.length) console.log(`  config.jsonc: ${added.join(', ')} added to the files it loads, as config.example.jsonc lists them (old file kept as .bak-<time>)`);
    }
    const listed = parse(base, read(base))['config.files'];
    const files = (Array.isArray(listed) ? listed : []).filter(f => typeof f === 'string' && /^[A-Za-z0-9_./-]+\.jsonc?$/.test(f) && !f.split('/').includes('..'));
    if (!files.length) throw new Error(`${base} lists no configuration files ("config.files").`);
    // Files the split just wrote need no .bak copy.
    const created = new Set(split ? files : []);
    for (const file of files) {
        const target = path.join(dir, file);
        if (fs.existsSync(target)) continue;
        const example = exampleFile(file.replace(/^config\//, 'config.example/'));
        if (!fs.existsSync(example)) throw new Error(`${file} is listed in config.jsonc but missing, and Octane has no example of it: the client would not load its configuration.`);
        fs.mkdirSync(path.dirname(target), { recursive: true });
        fs.copyFileSync(example, target);
        created.add(file);
        console.log(`  ${file}: created from ${label(example)}`);
    }

    // Where a key goes: the last listed file that sets it (it wins), else the file of its section in Octane's
    // configuration-keys.json, else config/server.jsonc.
    let fileOfKey = () => null, known = () => true, renamedKeys = new Map();
    try {
        const registry = await import(pathToFileURL(path.join(octaneDir, 'scripts/config-registry.mjs')).href);
        const sections = registry.loadRegistry();
        const owner = new Map();
        for (const [category, entries] of Object.entries(sections)) {
            const spec = registry.fileOfCategory(category);
            if (!spec) continue;
            for (const entry of entries) if (entry && entry.key) owner.set(entry.key, registry.configFilePath(spec));
        }
        fileOfKey = key => owner.get(key) ?? null;
        known = key => owner.has(key);
        // The settings this Octane renamed, by their older name. An Octane from before the registry named them has no
        // oldNames: then nothing is renamed, as before.
        if (typeof registry.oldNames === 'function') renamedKeys = registry.oldNames(sections);
    } catch (e) { console.log(`  (configuration-keys.json not read: ${e.message}; new keys go to config/server.jsonc)`); }

    const texts = new Map(files.map(file => [file, read(path.join(dir, file))]));
    const changes = new Map();
    const note = (file, line) => changes.set(file, [...(changes.get(file) ?? []), line]);
    // A setting this Octane renamed keeps the hotel's own value: it moves to the new name before the new names are
    // added from the example below, which would otherwise bring in the default next to it.
    if (renamedKeys.size) {
        const taken = new Set();
        const current = {};
        for (const file of files) Object.assign(current, parse(file, texts.get(file)));
        for (const key of Object.keys(current)) if (!renamedKeys.has(key)) taken.add(key);
        for (const file of files) {
            if (created.has(file)) continue;
            const theirs = exampleFile(file.replace(/^config\//, 'config.example/'));
            const sameFile = theirs === path.join(dir, file) || !fs.existsSync(theirs);
            const { text, moved, kept, dead, removed } = renameOldKeys(texts.get(file), renamedKeys, taken, sameFile ? null : read(theirs), key => current[key]);
            if (moved.length || removed.length) {
                parse(file, text);
                texts.set(file, text);
                if (moved.length) note(file, `${moved.length} renamed setting(s) kept with their value: ${moved.join(', ')}`);
                if (removed.length) note(file, `${removed.length} older name(s) taken out, the name that replaced them was set too: ${removed.join(', ')}`);
            }
            if (kept.length) note(file, `${kept.length} older name(s) left as they are, still read by the client: ${kept.join(', ')}`);
            if (dead.length) note(file, `${dead.length} older name(s) the client no longer reads, yours to take out: ${dead.join(', ')}`);
        }
    }
    // The settings a newer Octane added to config.example/ come in, with their comment and the example's value, after
    // the setting they follow there. The hotel's own values, comments and settings stay as they are.
    for (const file of files) {
        if (created.has(file)) continue;
        const example = exampleFile(file.replace(/^config\//, 'config.example/'));
        if (example === path.join(dir, file) || !fs.existsSync(example)) continue;
        const { text, added } = addMissingKeys(texts.get(file), read(example));
        if (added.length) {
            parse(file, text);
            texts.set(file, text);
            note(file, `${added.length} new setting(s) added from ${label(example)}: ${added.length > 12 ? `${added.slice(0, 12).join(', ')}, ...` : added.join(', ')}`);
        }
        // Defaults Octane changed since: a value the hotel never chose follows the example.
        const history = exampleHistory(file.replace(/^config\//, 'config.example/'));
        const refreshed = refreshDefaults(texts.get(file), read(example), history);
        if (refreshed.changed.length) {
            parse(file, refreshed.text);
            texts.set(file, refreshed.text);
            note(file, `${refreshed.changed.length} setting(s) at an older default now have Octane's new one: ${refreshed.changed.join(', ')}`);
        }
        // Comments Octane reworded: one the hotel did not write follows the example.
        const reworded = refreshComments(texts.get(file), read(example), history.comments);
        if (reworded.changed.length) {
            parse(file, reworded.text);
            texts.set(file, reworded.text);
            note(file, `${reworded.changed.length} comment(s) Octane reworded: ${reworded.changed.join(', ')}`);
        }
        // Settings Octane dropped: one no code reads any more (configuration-keys.json), not an older name the client
        // still reads, at a value an older example gave it, goes. Without the registry nothing is taken out.
        const pruned = removeDroppedKeys(texts.get(file), read(example), history, key => known(key) || renamedKeys.has(key) || key === 'config.files');
        if (pruned.removed.length) {
            parse(file, pruned.text);
            texts.set(file, pruned.text);
            note(file, `${pruned.removed.length} setting(s) Octane dropped, you had not changed them, taken out: ${pruned.removed.join(', ')}`);
        }
    }
    const values = new Map(files.map(file => [file, parse(file, texts.get(file))]));
    // Polaris' websocket encryption: on or off as Polaris has it (the client waits for an encrypted hello the server
    // only sends with crypto.ws.enabled, and checks its signature with crypto.ws.signing.enabled), with Polaris'
    // signing key pinned. Only an Octane that has these settings reads them.
    const signing = {
        ...(cryptoWs ? { 'crypto.ws.enabled': cryptoWs === 'true' } : {}),
        ...(cryptoWs ? { 'crypto.ws.signing.enabled': cryptoWs === 'true' && cryptoSigning === 'true' } : {}),
        ...(signingKey ? { 'crypto.ws.signing.public_key': signingKey } : {})
    };
    const wanted = { ...(fresh ? defaults['renderer-config'] : {}), ...urls['renderer-config'], ...urls['ui-config'], ...signing };
    const unread = Object.keys(wanted).filter(key => !known(key));
    if (unread.length) console.log(`  not set, this client does not read them: ${unread.join(', ')}`);
    for (const [key, value] of Object.entries(wanted)) {
        if (!known(key)) continue;
        const holder = [...files].reverse().find(file => Object.prototype.hasOwnProperty.call(values.get(file), key));
        // Who draws the photos is the Camera tool's choice: only a file made from its example just now gets the default.
        if (key === 'camera.render.mode' && holder && (split || !created.has(holder))) continue;
        const target = holder ?? (files.includes(fileOfKey(key)) ? fileOfKey(key) : files.find(f => f.endsWith('server.jsonc')) ?? files[0]);
        if (values.get(target)[key] === value) continue;
        texts.set(target, setJsonc(texts.get(target), key, value));
        values.get(target)[key] = value;
        if (!changes.has(target)) changes.set(target, []);
        changes.get(target).push(`${key} = ${JSON.stringify(value)}`);
    }
    for (const file of files) {
        const list = changes.get(file);
        if (!list) { if (!created.has(file)) console.log(`  ${file}: already up to date`); continue; }
        const full = path.join(dir, file);
        parse(file, texts.get(file));
        if (!created.has(file)) fs.copyFileSync(full, `${full}.bak-${stamp()}`);
        fs.writeFileSync(full, texts.get(file));
        console.log(`  ${file}: ${created.has(file) ? 'URLs set' : 'updated (old file kept as .bak-<time>)'}`);
        for (const change of list) console.log(`    ${change}`);
    }

    // Octane's own check (yarn config:sync): it only reports.
    if (fs.existsSync(path.join(octaneDir, 'scripts/sync-config.mjs'))) {
        const sync = spawnSync('node', ['scripts/sync-config.mjs'], { cwd: octaneDir, encoding: 'utf8' });
        const lines = `${sync.stdout || ''}${sync.stderr || ''}`.split('\n').filter(Boolean);
        if (lines.length) {
            console.log('> yarn config:sync (what Octane says about this configuration; it changes nothing)');
            for (const line of lines) console.log(`    ${short(line)}`);
            console.log(`    (the full list: cd ${octaneDir} && yarn config:sync)`);
        }
    }
    // The old files no longer load: once everything above went well they are renamed to .old (an older .old is kept
    // too, as .old-<time>), so nobody edits a file the client does not read.
    for (const name of ['renderer-config.json', 'ui-config.json', 'renderer-config.jsonc', 'ui-config.jsonc']) {
        const file = path.join(dir, name);
        if (!fs.existsSync(file)) continue;
        const target = fs.existsSync(`${file}.old`) ? `${file}.old-${stamp()}` : `${file}.old`;
        fs.renameSync(file, target);
        console.log(`  ${name}: no longer loaded (its values are in config/), renamed to ${path.basename(target)}`);
    }
    const merged = {};
    for (const file of files) Object.assign(merged, values.get(file));
    return merged;
};

(async () => {
    const configs = {};
    const newLayout = fs.existsSync(path.join(dir, 'config.example.jsonc'));
    let settings;
    if (newLayout) {
        console.log('> config.jsonc + config/ (this Octane splits renderer-config and ui-config into four files)');
        settings = await layered();
        for (const name of process.env.FILES.split(' ').filter(n => n !== 'renderer-config' && n !== 'ui-config')) oneFile(name, configs);
    } else {
        for (const name of process.env.FILES.split(' ')) oneFile(name, configs);
        settings = { ...configs['renderer-config'], ...configs['ui-config'] };
    }
    syncUiTexts();
    makeAssetFolders(settings);
})().catch(e => { console.error(`ERROR: ${e.message}`); process.exit(1); });"#;

const BUILD: &str = r#"{{Environment}}
set -o pipefail
cat > {{Octane}}/build.sh <<'BUILD'
#!/bin/sh
# Builds the Octane client into dist/ (written by All-in-1 Manager). Run it after changing
# public/configuration or after a git pull of Octane or Octane-Renderer.
set -e
export PATH=/usr/sbin:/usr/bin:/sbin:/bin COREPACK_ENABLE_DOWNLOAD_PROMPT=0 CI=1
cd {{Renderer}} && yarn install
cd {{Octane}}
# Octane on {{ClientPath}}: keeps package.json's --base right after a git pull.
{{PackageBaseCommand}}
yarn install && yarn build
BUILD
chmod 755 {{Octane}}/build.sh
cd {{Octane}}
# What the build is made from: both clones (commit and local changes), the configuration, package.json, Node.js and
# the client path. The same as last time and dist/ is there: the build is skipped (a re-run of a step, or a CMS step
# that only had to put the CMS back). A git pull, a changed setting or a deleted dist/ builds again.
tree() { git -c safe.directory="$1" -C "$1" rev-parse 'HEAD^{tree}' 2>/dev/null; git -c safe.directory="$1" -C "$1" status --porcelain 2>/dev/null; git -c safe.directory="$1" -C "$1" diff HEAD 2>/dev/null; }
stamp=$({ tree {{Octane}}; tree {{Renderer}}; find {{Octane}}/public/configuration {{Octane}}/package.json -type f -exec sha256sum {} + 2>/dev/null | sort; node -v; echo {{ClientPath}}; } | sha256sum | cut -c1-32)
if [ -f {{Dist}}/index.html ] && [ "$(cat {{Octane}}/.git/all-in-1-build 2>/dev/null)" = "$stamp" ]; then
  echo "> yarn build skipped: Octane, Octane-Renderer and the configuration are unchanged since the last build ({{Dist}})"
else
  echo "> cd {{Octane}} && yarn build"
  start=$(date +%s)
  rc=$(mktemp)
  (yarn build </dev/null 2>&1; echo $? > "$rc") | grep -vE '^dist/|^\s*$|computing gzip|transforming|rendering chunks' || true
  code=$(cat "$rc"); rm -f "$rc"
  [ "$code" = 0 ] || fail "yarn build stopped with exit code $code (see above)."
  [ -f {{Dist}}/index.html ] || fail "yarn build did not create {{Dist}}/index.html (see above)."
  echo "$stamp" > {{Octane}}/.git/all-in-1-build
  echo "  dist/ is $(du -sh {{Dist}} | cut -f1), built in $(( $(date +%s) - start )) seconds"
fi"#;

/// Writes build.sh for later rebuilds, then builds.
pub async fn build(server: &dyn Server, site: &WebAccessSettings, log: Log<'_>) -> Result<()> {
    build_in(server, &ClientDirs::production(), site, log).await
}

/// [`build`] for the client in `dirs`.
pub async fn build_in(server: &dyn Server, dirs: &ClientDirs, site: &WebAccessSettings, log: Log<'_>) -> Result<()> {
    let text = fill(
        BUILD,
        &[
            ("Environment", ENVIRONMENT),
            ("Octane", &dirs.octane),
            ("Renderer", &dirs.renderer),
            ("ClientPath", site.client_path()),
            ("Dist", &dirs.dist()),
        ],
    );
    let body = fill(&text, &[("PackageBaseCommand", &package_base_command(site))]);
    script::run(server, &script::with_prelude(&body), log, "Building Octane failed", None).await
}

const PUBLISH: &str = r#"{{WriteScript}}

url="{{Scheme}}://{{name}}"
c() { curl -s --noproxy '*' -k --max-time 10 --resolve "{{name}}:{{port}}:127.0.0.1" "$@"; }
client="$url{{ClientPath}}"
echo "> $client (Octane)"
# The NGINX reload above finishes in the background, so give the new workers a moment.
for i in 1 2 3 4 5 6 7 8 9 10; do
  page=$(c "$client" || true)
  echo "$page" | grep -q 'configuration/bootstrap.js' && break
  sleep 1
done
echo "$page" | grep -q 'configuration/bootstrap.js' || fail "$client does not serve Octane's dist/index.html."
echo "  index.html OK"
# config.jsonc and the files it lists, or (an older Octane) renderer-config.json. A missing file can come back as
# index.html, so the check is on the content.
base=$(c "${client}configuration/config.jsonc" || true)
if echo "$base" | grep -q '"config.files"'; then
  echo "> ${client}configuration/config.jsonc"
  files=$(echo "$base" | grep -vE '^[[:space:]]*//' | grep -oE '"[A-Za-z0-9_./-]+\.jsonc?"' | tr -d '"')
  [ -n "$files" ] || fail "${client}configuration/config.jsonc lists no configuration files."
  socket=""
  for f in $files; do
    body=$(c "${client}configuration/$f" || true)
    echo "$body" | grep -q '^[[:space:]]*[{]' || fail "${client}configuration/$f is not served, but config.jsonc lists it: the client cannot load its configuration."
    found=$(echo "$body" | grep -oE '"socket.url": *"[^"]*"' || true)
    [ -n "$found" ] && socket=$found
    echo "  $f OK"
  done
  [ -n "$socket" ] || fail "socket.url is in none of the files config.jsonc lists."
else
  echo "> ${client}configuration/renderer-config.json"
  socket=$(c "${client}configuration/renderer-config.json" | grep -oE '"socket.url": *"[^"]*"' || true)
  [ -n "$socket" ] || fail "${client}configuration/renderer-config.json is not served."
fi
echo "  $socket"
echo "> $url/gamedata/"
echo "  HTTP $(c -o /dev/null -w '%{http_code}' "$url/gamedata/config/" || true) (403/404 until the assets are copied in)""#;

/// Points the hotel site at dist/ and checks it through Traefik.
pub async fn publish(server: &dyn Server, site: &WebAccessSettings, log: Log<'_>) -> Result<()> {
    let name = if site.is_ip_address() { "127.0.0.1".to_string() } else { site.address.clone() };
    let text = fill(
        PUBLISH,
        &[
            ("Scheme", site.scheme()),
            ("name", &name),
            ("port", if site.https { "443" } else { "80" }),
            ("ClientPath", site.client_path()),
        ],
    );
    let body = fill(&text, &[("WriteScript", &crate::hotel_site::write_script(site, Some(&dist())))]);
    script::run(server, &script::with_prelude(&body), log, "Publishing Octane failed", None).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_and_state() {
        let site = WebAccessSettings::new("hotel.example.com", true, false);
        assert_eq!(socket_url(&site), "wss://hotel.example.com/ws");
        assert_eq!(socket_url(&WebAccessSettings::new("2001:db8::1", false, false)), "ws://[2001:db8::1]/ws");
        assert_eq!(package_base_command(&site), r#"sed -i -E -e 's#("(start|build)": "vite) --base=[^ "]+#\1#' package.json"#);
        let atom = WebAccessSettings { atom_cms: true, ..site.clone() };
        assert!(package_base_command(&atom).contains(r#" -e 's#("(start|build)": "vite)( |")#\1 --base=/client/\3#' package.json"#));

        let values = ScriptValues::parse(
            "conf_ADDRESS=hotel.example.com\nconf_SCHEME=https\nconf_CLOUDFLARE=no\nconf_CMS=none\noctane=yes\nrenderer=yes\nnode=v26.1.0\n\
             socket=wss://hotel.example.com/ws\nbuilt=yes\nsite=yes\nconfigbase=https://hotel.example.com/configuration/\ngamedata=yes\n\
             uicamera=https://hotel.example.com/gamedata/camera\nemuimager=\n",
        );
        let state = parse_state(&values);
        assert_eq!(state.site, Some(site));
        assert_eq!(state.node_version.as_deref(), Some("v26.1.0"));
        assert!(state.layout_configured());
        assert_eq!(state.expected_socket_url(), state.configured_socket_url);
        assert_eq!(state.emulator_imager, None);
        let empty = parse_state(&ScriptValues::parse(""));
        assert!(!empty.is_complete() && !empty.camera_configured() && !empty.layout_configured());
    }

    /// The configuration step's `renameOldKeys`, run by node as the step runs it: a hotel that uses the older names of
    /// settings Octane renamed keeps its own values, inverted where the older switch meant the opposite, and the new
    /// names are not added with the example's defaults next to them. Skipped where there is no node.
    #[test]
    fn renamed_settings_keep_the_hotel_value() {
        let Some(node) = node_for_tests() else { return };
        let dir = std::env::temp_dir().join(format!("aio-octane-rename-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("rename.mjs");
        // The script's own functions, the rename table of the three settings below, and what they do to a hotel file.
        std::fs::write(
            &script,
            format!(
                r#"const SCRIPT = {script};
const take = name => {{ const at = SCRIPT.indexOf(`const ${{name}} = `); return SCRIPT.slice(at, SCRIPT.indexOf('\n}};', at) + 3); }};
const {{ renameOldKeys, addMissingKeys }} = new Function(`${{take('jsoncEntries')}}\n${{take('entriesOf')}}\n${{take('renameOldKeys')}}\n${{take('commentAbove')}}\n${{take('addMissingKeys')}}\nreturn {{ renameOldKeys, addMissingKeys }};`)();
const renames = new Map([
    ['hc.disabled', {{ key: 'hc.enabled', inverted: true }}],
    ['chat.styles.disabled', {{ key: 'chat.styles.excluded' }}],
    ['login_background', {{ key: 'loginview', field: ['images', 'background'] }}],
    ['radio.url', {{ key: 'radio.stations.url' }}],
    ['toolbar.hide.quests', {{ key: 'toolbar.quests.enabled', inverted: true }}],
    ['safety_quiz.disabled', {{ key: 'safety.quiz.enabled', inverted: true }}],
]);
const hotel = '{{\n    // On: everyone is VIP.\n    "hc.disabled": true,\n\n    "chat.styles.disabled": [2, 9],\n\n    "login_background": "blue.png",\n\n    "radio.url": "a",\n\n    "radio.stations.url": "b",\n\n    // Old.\n    "toolbar.hide.quests": false,\n\n    "toolbar.quests.enabled": true,\n\n    "safety.quiz.enabled": false,\n\n    "safety_quiz.disabled": true\n}}\n';
const example = '{{\n    // Off: everyone is VIP.\n    "hc.enabled": true,\n\n    "chat.styles.excluded": [],\n\n    "brand.new": 42\n}}\n';
const parseJsonc = text => JSON.parse(text.replace(/^\s*\/\/.*$/gm, '').replace(/,(\s*[}}\]])/g, '$1'));
// The keys the hotel already sets, as the step fills them in before renaming: a new name it set itself wins.
const taken = new Set(Object.keys(parseJsonc(hotel)).filter(k => !renames.has(k)));
const renamed = renameOldKeys(hotel, renames, taken, example, key => parseJsonc(hotel)[key]);
const after = addMissingKeys(renamed.text, example);
const values = parseJsonc(after.text);
console.log(JSON.stringify({{ values, moved: renamed.moved, kept: renamed.kept, dead: renamed.dead, removed: renamed.removed, added: after.added, text: after.text }}));
"#,
                script = serde_json::to_string(CONFIGURE_SCRIPT).unwrap()
            ),
        )
        .unwrap();
        let out = std::process::Command::new(&node).arg(&script).output().unwrap();
        assert!(out.status.success(), "node: {}", String::from_utf8_lossy(&out.stderr));
        let answer: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        let _ = std::fs::remove_dir_all(&dir);

        // The switch keeps what the hotel meant, under the name that replaced it, and its comment is the new one.
        assert_eq!(answer["values"]["hc.enabled"], serde_json::json!(false));
        assert!(answer["values"].get("hc.disabled").is_none());
        assert!(answer["text"].as_str().unwrap().contains("// Off: everyone is VIP."));
        // A plain rename keeps the list as it is.
        assert_eq!(answer["values"]["chat.styles.excluded"], serde_json::json!([2, 9]));
        // A name folded into an object is left alone: the client still reads it.
        assert_eq!(answer["values"]["login_background"], serde_json::json!("blue.png"));
        assert_eq!(answer["kept"], serde_json::json!(["login_background -> loginview"]));
        // The hotel set the name that replaced it as well: that one stands, and the older one is named as dead rather
        // than changed, because only the hotel knows which of the two it meant.
        assert_eq!(answer["values"]["radio.stations.url"], serde_json::json!("b"));
        assert_eq!(answer["dead"], serde_json::json!(["radio.url (radio.stations.url is set too)"]));
        // An older name next to the one that replaced it, meaning the same, goes (the middle entry and the last one,
        // whose comma before it goes too); the file stays valid.
        assert_eq!(
            answer["removed"],
            serde_json::json!(["toolbar.hide.quests (toolbar.quests.enabled says the same)", "safety_quiz.disabled (safety.quiz.enabled says the same)"])
        );
        assert!(answer["values"].get("toolbar.hide.quests").is_none() && answer["values"].get("safety_quiz.disabled").is_none());
        assert_eq!(answer["values"]["toolbar.quests.enabled"], serde_json::json!(true));
        assert_eq!(answer["values"]["safety.quiz.enabled"], serde_json::json!(false));
        assert!(!answer["text"].as_str().unwrap().contains("// Old."));
        // Only a genuinely new setting is added, never a new name whose value just moved.
        assert_eq!(answer["added"], serde_json::json!(["brand.new"]));
    }

    /// The configuration step's `addMissingKeys` and `refreshDefaults`, run by node: a new field of an object setting
    /// comes in, a value still at an older default follows the example, a value the hotel chose stays. Skipped where
    /// there is no node.
    #[test]
    fn object_fields_and_changed_defaults_come_in() {
        let Some(node) = node_for_tests() else { return };
        let dir = std::env::temp_dir().join(format!("aio-octane-defaults-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("defaults.mjs");
        std::fs::write(
            &script,
            format!(
                r#"const SCRIPT = {script};
const take = name => {{ const at = SCRIPT.indexOf(`const ${{name}} = `); return SCRIPT.slice(at, SCRIPT.indexOf('\n}};', at) + 3); }};
const {{ addMissingKeys, refreshDefaults, refreshComments, refreshValues, removeDroppedKeys }} = new Function(`const parse = (f, t) => JSON.parse(t.replace(/^\\s*\\/\\/.*$/gm, ''));\n${{take('jsoncEntries')}}\n${{take('entriesOf')}}\n${{take('addMissingKeys')}}\n${{take('commentAbove')}}\n${{take('refreshComments')}}\n${{take('refreshDefaults')}}\nconst isObject = v => v !== null && typeof v === 'object' && !Array.isArray(v);\n${{take('refreshValues')}}\n${{take('removeDroppedKeys')}}\nreturn {{ addMissingKeys, refreshDefaults, refreshComments, refreshValues, removeDroppedKeys }};`)();
const hotel = '{{\n    // Old words.\n    "catalog.links": {{\n        "hc.buy_hc": "habbo_club",\n        "pets.buy_food": "my_food"\n    }},\n\n    // Mine.\n    "motto.max.length": 50,\n\n    "room.zoom": false\n}}\n';
const example = '{{\n    // New words,\n    // on two lines.\n    "catalog.links": {{\n        "hc.buy_hc": "hc_membership|habbo_club",\n        "avatar.costumes": "costumes",\n        "pets.buy_food": "pet_accessories"\n    }},\n\n    // Motto.\n    "motto.max.length": 38,\n\n    // Zoom.\n    "room.zoom": true\n}}\n';
const history = new Map([['catalog.links.hc.buy_hc', new Set(['"habbo_club"'])], ['catalog.links.pets.buy_food', new Set(['"pet_food"'])], ['motto.max.length', new Set(['38'])], ['room.zoom', new Set(['false'])]]);
const added = addMissingKeys(hotel, example);
const refreshed = refreshDefaults(added.text, example, history);
const comments = new Map([['catalog.links', new Set(['Old words.'])], ['motto.max.length', new Set(['Motto.'])], ['room.zoom', new Set([''])]]);
const reworded = refreshComments(refreshed.text, example, comments);
const values = JSON.parse(reworded.text.replace(/^\s*\/\/.*$/gm, ''));
// The same for a .json file (client-mode.json): parsed values, no comments.
const json = [];
const plain = refreshValues({{ mode: 'new', links: {{ a: 'x2', b: 'y2' }} }}, {{ mode: 'old', links: {{ a: 'x1', b: 'mine' }}, extra: 1 }}, new Map([['mode', new Set(['"old"'])], ['links.a', new Set(['"x1"'])], ['links.b', new Set(['"y1"'])]]), json);
// UITexts: texts Octane dropped go unless changed; a section heading stays while a text under it stays.
const texts = '{{\n    // ----\n    // game\n    // ----\n    "game.a": "A",\n    "game.b": "Mine",\n\n    // ----\n    // radio\n    // ----\n    "radio.a": "R",\n\n    // ----\n    // zoo\n    // ----\n    "zoo.a": "Z",\n    "zoo.b": "Old"\n}}\n';
const now = '{{\n    // ----\n    // zoo\n    // ----\n    "zoo.a": "Z",\n    "zoo.new": "N"\n}}\n';
const said = new Map([['game.a', new Set(['"A"'])], ['game.b', new Set(['"B"'])], ['radio.a', new Set(['"R"'])], ['zoo.b', new Set(['"Old"'])]]);
const pruned = removeDroppedKeys(texts, now, said);
const grown = addMissingKeys(pruned.text, now);
// A setting the client still reads (keep) stays though the example dropped it.
const read = removeDroppedKeys(texts, now, said, key => key === 'radio.a').removed;
console.log(JSON.stringify({{ added: added.added, changed: refreshed.changed, values, reworded: reworded.changed, text: reworded.text, plain, json, removed: pruned.removed, texts: grown.text, read }}));
"#,
                script = serde_json::to_string(CONFIGURE_SCRIPT).unwrap()
            ),
        )
        .unwrap();
        let out = std::process::Command::new(&node).arg(&script).output().unwrap();
        assert!(out.status.success(), "node: {}", String::from_utf8_lossy(&out.stderr));
        let answer: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(answer["added"], serde_json::json!(["catalog.links.avatar.costumes"]));
        let values = &answer["values"];
        assert_eq!(values["catalog.links"]["avatar.costumes"], "costumes");
        assert_eq!(values["catalog.links"]["hc.buy_hc"], "hc_membership|habbo_club", "an older default follows the example");
        assert_eq!(values["catalog.links"]["pets.buy_food"], "my_food", "the hotel's own choice stays");
        assert_eq!(values["motto.max.length"], 50);
        assert_eq!(values["room.zoom"], true);
        assert_eq!(answer["changed"].as_array().unwrap().len(), 2);
        // A reworded comment and one the older example lacked follow the example; the hotel's own stays.
        assert_eq!(answer["reworded"], serde_json::json!(["catalog.links", "room.zoom"]));
        let text = answer["text"].as_str().unwrap();
        assert!(text.contains("    // New words,\n    // on two lines.\n    \"catalog.links\"") && !text.contains("Old words"), "{text}");
        assert!(text.contains("    // Mine.\n    \"motto.max.length\"") && text.contains("    // Zoom.\n    \"room.zoom\""), "{text}");
        assert_eq!(answer["plain"], serde_json::json!({ "mode": "new", "links": { "a": "x2", "b": "mine" }, "extra": 1 }));
        assert_eq!(answer["json"].as_array().unwrap().len(), 2);
        assert_eq!(answer["removed"], serde_json::json!(["game.a", "radio.a", "zoo.b"]));
        assert_eq!(answer["read"], serde_json::json!(["game.a", "zoo.b"]));
        assert_eq!(
            answer["texts"],
            "{\n    // ----\n    // game\n    // ----\n    \"game.b\": \"Mine\",\n\n    // ----\n    // zoo\n    // ----\n    \"zoo.a\": \"Z\",\n    \"zoo.new\": \"N\"\n}\n"
        );
    }

    /// node, where the machine running the tests has it; the step itself needs node on the server, not here.
    fn node_for_tests() -> Option<std::path::PathBuf> {
        let name = if cfg!(windows) { "node.exe" } else { "node" };
        std::env::split_paths(&std::env::var_os("PATH")?).map(|p| p.join(name)).find(|p| p.is_file())
    }
}
