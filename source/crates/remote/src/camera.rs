//! Who draws the photos of the camera: the players' browsers ("upload") or Octane-Emulator ("server").
//!
//! Octane UI reads `camera.render.mode` from its configuration (config/features.jsonc, or ui-config.json in the old
//! layout): "server" sends the room's scene, "upload" draws the photo in the browser and uploads the PNG. The
//! emulator reads the same key from emulator_settings (the database wins over config.ini) and refuses what the other
//! mode sends, so both are set together, with the emulator stopped while its row changes. To draw photos itself the
//! emulator needs the bundles the client loads: `camera.render.assets.*` point at the gamedata folders.

use serde_json::Value;

use crate::client_config;
use crate::emulator;
use crate::script::{self, fill};
use crate::server::{shell_quote, Log, Result, Server, ServerError};

/// The client setting and emulator setting.
pub const MODE_KEY: &str = "camera.render.mode";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CameraMode {
    /// The browser draws the photo and uploads it.
    Upload,
    /// The emulator draws it from the room's scene.
    Server,
}

impl CameraMode {
    pub fn value(self) -> &'static str {
        match self {
            CameraMode::Upload => "upload",
            CameraMode::Server => "server",
        }
    }
}

/// What the gamedata of this server has for the emulator to draw with.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Found {
    /// Why nothing can be set: `no-program` (no Octane-Emulator), `polaris` (Polaris still runs the hotel).
    pub stopped: Option<String>,
    /// The asset settings whose folder or file is there, with their path.
    pub settings: Vec<(String, String)>,
    /// The asset settings whose folder or file is missing, with the path looked for.
    pub missing: Vec<(String, String)>,
}

impl Found {
    /// The emulator can draw a photo: furniture, clothes, pets or the room bundle are there (as its `Assets::is_there`).
    pub fn can_draw(&self) -> bool {
        let has = |key: &str| self.settings.iter().any(|(k, _)| k == key);
        ["furniture_dir", "figure_dir", "pet_dir", "room_library"].iter().any(|key| has(&format!("camera.render.assets.{key}")))
    }
}

/// The asset settings and where they point: the gamedata layout's folders and files (the room's drawings come from
/// Octane-Renderer's source, see [`PROBE`]), and the camera's frames and filters in the image library (`Habbo-Stories/`, where
/// Octane-Renderer loads them).
pub fn asset_places() -> Vec<(&'static str, String)> {
    let path = crate::octane::gamedata_path;
    let images = path("images");
    vec![
        ("furniture_dir", path("furniture")),
        ("figure_dir", path("clothes")),
        ("figuremap", path("figuremap")),
        ("effect_dir", path("effects")),
        ("effectmap", path("effectmap")),
        ("pet_dir", path("pets")),
        ("effects_dir", format!("{}/Habbo-Stories", images.trim_end_matches('/'))),
    ]
}

const PROBE: &str = r#"d={{Directory}}
[ -x "$d/{{Program}}" ] || { echo "STOP=no-program"; exit 0; }
grep -qs 'jar-with-dependencies' "$d/emulator" && { echo "STOP=polaris"; exit 0; }
for p in {{Places}}; do
  if [ -e "${p#*=}" ]; then echo "HAVE ${p%%=*}=${p#*=}"; else echo "MISSING ${p%%=*}=${p#*=}"; fi
done
# Walls, floors and windows: Octane-Renderer carries them in its source (room.asset.json + images/), which the
# emulator reads as a folder; a room bundle in the furniture folder only when that is not there.
room=
for f in {{RendererRoom}} {{Furniture}}/room.nitro {{Furniture}}/room.hab; do
  [ -f "$f/room.asset.json" ] || [ -f "$f" ] && { room=$f; break; }
done
if [ -n "$room" ]; then echo "HAVE room_library=$room"; else echo "MISSING room_library="{{RendererRoom}}; fi
true"#;

/// The room's drawings in Octane-Renderer's clone.
pub fn renderer_room() -> String {
    format!("{}/{RENDERER_ROOM}", crate::octane::renderer().trim_end_matches('/'))
}

/// Where Octane-Renderer keeps the room's drawings (walls, floors, windows), in its source.
pub const RENDERER_ROOM: &str = "packages/assets/src/assets/room";

/// The probe script, for the tests.
pub fn probe_script() -> String {
    let places: Vec<String> = asset_places().iter().map(|(key, path)| shell_quote(&format!("{key}={path}"))).collect();
    fill(
        PROBE,
        &[
            ("Directory", &shell_quote(&emulator::directory())),
            ("Program", emulator::PROGRAM),
            ("Places", &places.join(" ")),
            ("Furniture", &shell_quote(&crate::octane::gamedata_path("furniture"))),
            ("RendererRoom", &shell_quote(&renderer_room())),
        ],
    )
}

pub fn parse_probe(output: &str) -> Found {
    let mut found = Found::default();
    // The frames and filters folder is made when missing ([`folders`]), so it is always set.
    const MADE: &str = "camera.render.assets.effects_dir";
    for line in output.lines().map(str::trim) {
        if let Some(stop) = line.strip_prefix("STOP=") {
            found.stopped = Some(stop.to_string());
        } else if let Some((there, rest)) = line.split_once(' ') {
            let Some((key, path)) = rest.split_once('=') else { continue };
            let entry = (format!("camera.render.assets.{key}"), path.to_string());
            match there {
                "HAVE" => found.settings.push(entry),
                "MISSING" if entry.0 == MADE => found.settings.push(entry),
                "MISSING" => found.missing.push(entry),
                _ => {}
            }
        }
    }
    found
}

/// Looks at the emulator and the gamedata.
pub async fn probe(server: &dyn Server) -> Result<Found> {
    let output = script::root_output(server, &probe_script(), "Looking at the camera's assets failed").await?;
    Ok(parse_probe(&output))
}

/// The folders photos are kept in, and the frames and filters folder (made when missing, for the web server).
fn folders() -> String {
    let images = crate::octane::gamedata_path("images");
    let camera = crate::hotel_site::camera();
    format!(
        "install -d -m 2775 -o www-data -g www-data {} {} {}",
        shell_quote(&camera),
        shell_quote(&format!("{}/thumb", camera.trim_end_matches('/'))),
        shell_quote(&format!("{}/Habbo-Stories", images.trim_end_matches('/'))),
    )
}

/// Sets the emulator's settings for `mode` (with the asset paths of `found` for "server"); stops and starts the
/// emulator when it runs. Returns true when something changed.
pub async fn set_emulator(server: &dyn Server, mode: CameraMode, found: &Found, log: Log<'_>) -> Result<bool> {
    let mut settings = vec![(MODE_KEY.to_string(), mode.value().to_string())];
    if mode == CameraMode::Server {
        settings.extend(found.settings.iter().cloned());
    }
    emulator::set_settings(server, &settings, "camera settings", log, &folders()).await
}

/// The files of Octane UI's configuration that may hold the setting, in the order the client loads them.
const CLIENT_FILES: [&str; 6] = ["ui-config.json", "ui-config.jsonc", "config/server.jsonc", "config/hotel.jsonc", "config/features.jsonc", "config/data.jsonc"];

/// `text` with the top-level string setting `key` set to `value`, comments and layout kept: its value replaced where
/// it is, or a line added at the top. None when the value already is that.
pub fn set_top_level(text: &str, key: &str, value: &str) -> Option<String> {
    let quoted_key = serde_json::to_string(key).ok()?;
    let quoted_value = serde_json::to_string(value).ok()?;
    let pattern = format!(r#"{}\s*:\s*"(?:[^"\\]|\\.)*""#, regex::escape(&quoted_key));
    let re = regex::Regex::new(&pattern).ok()?;
    if let Some(found) = re.find(text) {
        let wanted = format!("{quoted_key}: {quoted_value}");
        let current = found.as_str();
        let current_value = current.split_once(':').map(|(_, v)| v.trim()).unwrap_or_default();
        if current_value == quoted_value {
            return None;
        }
        return Some(format!("{}{}{}", &text[..found.start()], wanted, &text[found.end()..]));
    }
    let open = text.find('{')?;
    let rest = &text[open + 1..];
    let empty = rest.trim_start().starts_with('}');
    let indent = rest.lines().skip(1).find(|l| !l.trim().is_empty()).map(|l| &l[..l.len() - l.trim_start().len()]).unwrap_or("    ");
    let line = format!("\n{indent}{quoted_key}: {quoted_value}{}", if empty { "" } else { "," });
    Some(format!("{}{}{}", &text[..=open], line, rest))
}

/// Sets `camera.render.mode` in Octane UI's configuration: in every file that sets it, or else in
/// config/features.jsonc (ui-config.json in the old layout). Both public/configuration and what the hotel serves
/// change, so players get it when they reload. Returns the files changed.
pub async fn set_client(server: &dyn Server, mode: CameraMode, log: Log<'_>) -> Result<Vec<String>> {
    let there: Vec<String> = client_config::list(server).await?.into_iter().filter(|f| f.size.is_some()).map(|f| f.name).collect();
    let present: Vec<&str> = CLIENT_FILES.iter().copied().filter(|name| there.iter().any(|t| t == name)).collect();
    let mut holders = Vec::new();
    for name in &present {
        let loaded = client_config::load(server, name).await?;
        let holds = client_config::parse(name, &loaded.text).ok().is_some_and(|v: Value| v.get(MODE_KEY).is_some());
        if holds {
            holders.push(loaded);
        }
    }
    if holders.is_empty() {
        let Some(name) = ["config/features.jsonc", "ui-config.json", "ui-config.jsonc"].into_iter().find(|n| present.contains(n)) else {
            return Err(ServerError("Octane UI's configuration is not on the server: run the Octane UI step first.".into()).into());
        };
        holders.push(client_config::load(server, name).await?);
    }
    let mut changed = Vec::new();
    for loaded in holders {
        match set_top_level(&loaded.text, MODE_KEY, mode.value()) {
            Some(text) => {
                client_config::save(server, &loaded, &text, log).await?;
                log(&format!("  {}: {MODE_KEY} = \"{}\"", loaded.name, mode.value()));
                changed.push(loaded.name);
            }
            None => log(&format!("  {}: {MODE_KEY} is \"{}\" already", loaded.name, mode.value())),
        }
    }
    Ok(changed)
}

/// Who draws photos, as the server is set up now: Octane UI's camera.render.mode as the hotel serves it (its default
/// "server" when no file sets it), the emulator's (from emulator_settings, its default "server"), and how many of the
/// main camera.render.assets.* the emulator has. None for a side that is not there (no built client; Polaris or no
/// Octane-Emulator). Read only.
const STATE: &str = r#"# Who draws photos. The client: the last file it loads that sets camera.render.mode, as the hotel serves it.
served={{Served}}
if [ -d "$served" ]; then
  mode=server
  for f in "$served/ui-config.json" "$served/ui-config.jsonc" "$served/config/server.jsonc" "$served/config/hotel.jsonc" "$served/config/features.jsonc" "$served/config/data.jsonc"; do
    m=$(grep -soE '"camera\.render\.mode"[[:space:]]*:[[:space:]]*"[A-Za-z]*"' "$f" | tail -1 | sed -E 's/.*"([A-Za-z]*)"$/\1/')
    [ -n "$m" ] && mode=$m
  done
  echo "camera_client=$mode"
fi
# The emulator (Octane-Emulator only): its row, and the asset settings it draws with.
emu={{Emulator}}
emudb=$(grep -sE '^db.database=' "$emu/config.ini" | cut -d= -f2 | tr -d '[:space:]')
if [ -n "$emudb" ] && [ -x "$emu/{{Program}}" ] && ! grep -qs 'jar-with-dependencies' "$emu/emulator"; then
  m=$(mariadb -N "$emudb" -e "SELECT \`value\` FROM emulator_settings WHERE \`key\` = 'camera.render.mode'" 2>/dev/null | tr -d '[:space:]')
  echo "camera_emulator=${m:-server}"
  echo "camera_assets=$(mariadb -N "$emudb" -e "SELECT COUNT(*) FROM emulator_settings WHERE \`key\` IN ('camera.render.assets.furniture_dir', 'camera.render.assets.figure_dir', 'camera.render.assets.pet_dir', 'camera.render.assets.room_library') AND TRIM(\`value\`) <> ''" 2>/dev/null | tr -d '[:space:]')"
fi"#;

/// The read-only script for [`state`], also part of the health check.
pub fn state_script() -> String {
    fill(
        STATE,
        &[
            ("Served", &shell_quote(&format!("{}/configuration", crate::octane::dist()))),
            ("Program", emulator::PROGRAM),
            ("Emulator", &shell_quote(&emulator::directory())),
        ],
    )
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CameraState {
    pub client: Option<String>,
    pub emulator: Option<String>,
    pub assets: u32,
}

/// What [`CameraState`] means for the photos.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Nothing to say: neither side is there.
    Unknown,
    /// Photos work this way (as far as the settings go).
    Draws(CameraMode),
    /// The emulator refuses what the client sends.
    Differ { client: CameraMode, emulator: String },
    /// The server is to draw, but the emulator has nothing to draw with.
    NoAssets,
    /// The emulator's mode, without a built client.
    EmulatorOnly(String),
}

impl CameraState {
    pub fn from_values(v: &script::ScriptValues) -> Self {
        CameraState {
            client: v.string("camera_client").map(|m| m.to_lowercase()),
            emulator: v.string("camera_emulator").map(|m| m.to_lowercase()),
            assets: v.get("camera_assets").and_then(|x| x.trim().parse().ok()).unwrap_or(0),
        }
    }

    pub fn verdict(&self) -> Verdict {
        // Octane UI reads anything but "upload" as "server"; the emulator takes either with "auto".
        let client = self.client.as_deref().map(|m| if m == "upload" { CameraMode::Upload } else { CameraMode::Server });
        match (client, self.emulator.as_deref()) {
            (None, None) => Verdict::Unknown,
            (None, Some(mode)) => Verdict::EmulatorOnly(mode.to_string()),
            (Some(mode), None) => Verdict::Draws(mode),
            (Some(client), Some(emulator)) if emulator != client.value() && emulator != "auto" => Verdict::Differ { client, emulator: emulator.to_string() },
            (Some(CameraMode::Server), Some(_)) if self.assets == 0 => Verdict::NoAssets,
            (Some(mode), Some(_)) => Verdict::Draws(mode),
        }
    }
}

/// Reads [`CameraState`] (read only).
pub async fn state(server: &dyn Server) -> Result<CameraState> {
    let output = script::root_output(server, &state_script(), "Reading the camera mode failed").await?;
    Ok(CameraState::from_values(&script::ScriptValues::parse(&output)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaces_the_value_and_keeps_the_comments() {
        let text = "{\n    // Who draws.\n    \"camera.render.mode\": \"server\",\n    \"camera.effects.enabled\": true\n}\n";
        let set = set_top_level(text, MODE_KEY, "upload").unwrap();
        assert_eq!(set, "{\n    // Who draws.\n    \"camera.render.mode\": \"upload\",\n    \"camera.effects.enabled\": true\n}\n");
        assert_eq!(set_top_level(&set, MODE_KEY, "upload"), None);
    }

    #[test]
    fn adds_the_setting_when_it_is_missing() {
        let text = "{\n  // Features.\n  \"a\": 1\n}\n";
        let set = set_top_level(text, MODE_KEY, "server").unwrap();
        assert_eq!(set, "{\n  \"camera.render.mode\": \"server\",\n  // Features.\n  \"a\": 1\n}\n");
        assert!(client_config::parse("x.json", &set_top_level("{}", MODE_KEY, "server").unwrap()).is_ok());
    }

    #[test]
    fn reads_what_the_gamedata_has() {
        let found = parse_probe(
            "HAVE furniture_dir=/var/www/gamedata/furniture\nMISSING pet_dir=/var/www/gamedata/pets\nHAVE room_library=/var/www/gamedata/furniture/room.nitro\nMISSING effects_dir=/g/c_images/Habbo-Stories\n",
        );
        assert_eq!(found.stopped, None);
        assert_eq!(
            found.settings,
            vec![
                ("camera.render.assets.furniture_dir".to_string(), "/var/www/gamedata/furniture".to_string()),
                ("camera.render.assets.room_library".to_string(), "/var/www/gamedata/furniture/room.nitro".to_string()),
                ("camera.render.assets.effects_dir".to_string(), "/g/c_images/Habbo-Stories".to_string()),
            ]
        );
        assert_eq!(found.missing.len(), 1);
        assert!(found.can_draw());
        assert!(!parse_probe("MISSING furniture_dir=/x\n").can_draw());
        assert_eq!(parse_probe("STOP=polaris\n").stopped.as_deref(), Some("polaris"));
    }

    #[test]
    fn verdicts() {
        let state = |client: Option<&str>, emulator: Option<&str>, assets| CameraState { client: client.map(Into::into), emulator: emulator.map(Into::into), assets };
        assert_eq!(state(None, None, 0).verdict(), Verdict::Unknown);
        assert_eq!(state(Some("upload"), Some("upload"), 0).verdict(), Verdict::Draws(CameraMode::Upload));
        assert_eq!(state(Some("upload"), Some("auto"), 0).verdict(), Verdict::Draws(CameraMode::Upload));
        assert_eq!(state(Some("server"), Some("server"), 3).verdict(), Verdict::Draws(CameraMode::Server));
        assert_eq!(state(Some("server"), Some("auto"), 0).verdict(), Verdict::NoAssets);
        assert_eq!(state(Some("upload"), Some("server"), 3).verdict(), Verdict::Differ { client: CameraMode::Upload, emulator: "server".into() });
        assert_eq!(state(Some("server"), Some("upload"), 0).verdict(), Verdict::Differ { client: CameraMode::Server, emulator: "upload".into() });
        assert_eq!(state(Some("upload"), None, 0).verdict(), Verdict::Draws(CameraMode::Upload));
        assert_eq!(state(None, Some("server"), 1).verdict(), Verdict::EmulatorOnly("server".into()));
        let script = state_script();
        assert!(!script.contains("rm ") && !script.contains("UPDATE ") && !script.contains("INSERT "), "{script}");
    }

    #[test]
    fn the_probe_reads_only() {
        let script = probe_script();
        assert!(script.contains("'furniture_dir=/var/www/gamedata/furniture'"), "{script}");
        assert!(script.contains("'effects_dir=/var/www/gamedata/c_images/Habbo-Stories'"), "{script}");
        assert!(script.contains("'/var/www/Octane-Renderer/packages/assets/src/assets/room'"), "{script}");
        assert!(!script.contains("rm ") && !script.contains("install "));
    }
}
