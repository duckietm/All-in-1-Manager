//! Defaults from the Settings page that the login fills in. Stored in configuration/settings.json (the same file and
//! names as the C# installer wrote) so the settings backup includes them.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config_dir;
use crate::layout::ServerLayout;

pub const HOTEL_LOOK: &str = "hotel";
pub const PROFESSIONAL_LOOK: &str = "professional";
pub const DEFAULT_BRANCH: &str = "main";

/// Repositories that moved on GitHub, the old name and the new one. A branch saved under the old name is read under
/// the new one, and a clone of the old one counts as a clone of the new one (its origin is set to the new address on
/// the next update).
pub const MOVED_REPOSITORIES: [(&str, &str); 2] =
    [("duckietm/Octane", "Octane-Emulator/Octane-UI"), ("duckietm/Octane-Renderer", "Octane-Emulator/Octane-Renderer")];

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct InstallerSettings {
    /// "host" or "host:port", as typed in the login: the server the login fills in. One of `servers`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_server: Option<String>,
    /// The servers (IP addresses and DNS names, with :port when needed) the login offers in its list.
    pub servers: Vec<String>,
    /// Private key path relative to the configuration folder.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_key: Option<String>,
    /// The one Nitro retro of the first version (before profiles); read once into `retros`, never written again.
    #[serde(default, skip_serializing)]
    pub retro: Option<RetroUrls>,
    /// Habbo assets: also the .swf of furniture, clothes, effects and pets (into the asset tools). New in the Rust port.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub assets_with_swf: bool,
    /// The Nitro retro profiles: a name and its renderer-config.json URLs. New in the Rust port.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub retros: Vec<RetroProfile>,
    /// The name of the profile last worked with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retro_selected: Option<String>,
    /// Nitro retro: a download also rips the hotel's catalogue (through G-Earth). New in the Rust port.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub retro_catalog_rip: bool,
    /// Octane CMS: CLIENT_PRELOAD=0 (the client's files and gamedata are not fetched ahead on the CMS' pages). Off
    /// is stored, on is the default.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub client_preload_off: bool,
    /// Polaris' websocket encryption (crypto.ws.enabled with a signed hello, crypto.ws.signing.enabled) off. Off is
    /// stored, on is the default; it only applies on an https hotel with an Octane that has the setting.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ws_encryption_off: bool,
    /// The hotel's name, filled in for %hotel_name% in the default catalogue's texts. New in the Rust port.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hotel_name: Option<String>,
    /// Where Get Assets downloads to (its gamedata/ mirrors the server's); None means [`default_assets_folder`].
    /// New in the Rust port.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub assets_path: Option<String>,
    /// The branch chosen per repository ("duckietm/Octane" to "dev"); a repository that is not in here uses main.
    pub branches: BTreeMap<String, String>,
    /// Paths on the server and the emulator's account; None means the defaults. The Default profile: what a server
    /// without a profile of its own uses.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layout: Option<ServerLayout>,
    /// Path profiles of their own for servers laid out differently ("Test server" with /home/hotel/...). New in the
    /// Rust port.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub layout_profiles: Vec<LayoutProfile>,
    /// The profile each server uses, by the server as the login list writes it ("host" or "host:port"); a server not
    /// in here uses the Default profile (`layout`).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub server_layouts: BTreeMap<String, String>,
    /// "hotel" (the default) or "professional". Read once at startup.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub look: Option<String>,
    /// The window language (new in the Rust port; the C# installer ignores it).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// "light" or "dark"; none follows the system. New in the Rust port.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub theme: Option<String>,
    /// The sections folded in the window (the sidebar's groups, the Tools page's sections). New in the Rust port.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub collapsed: Vec<String>,
    /// The hotel's bundled/furniture folder on this computer (.nitro / .hab, as in Nitro-Files), which the Catalogue
    /// manager's "Merge a rip" reads the furni interactions from. New in the Rust port.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub merge_furniture: Option<String>,
}

/// A named set of server paths (Settings → Server layout), for servers laid out differently from the Default one.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct LayoutProfile {
    pub name: String,
    pub layout: ServerLayout,
}

/// The name the Default profile goes by in settings.json and on the page (it is `layout`, without a name).
pub const DEFAULT_LAYOUT_PROFILE: &str = "Default";

/// A branch to choose from, with the line the lists show behind its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BranchChoice {
    pub branch: &'static str,
    pub caption: &'static str,
}

impl std::fmt::Display for BranchChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}   ({})", self.branch, self.caption)
    }
}

/// What the Settings page and the clone steps offer. One repository writes it as "dev" and another as "Dev"; the
/// clone step matches the name case-insensitively against the branches the remote has.
pub const BRANCH_CHOICES: [BranchChoice; 2] = [
    BranchChoice { branch: DEFAULT_BRANCH, caption: "stable, the version the hotel runs on" },
    BranchChoice { branch: "dev", caption: "the newest changes, not always stable" },
];

/// The entry for a branch name, or main.
pub fn choice_for(branch: &str) -> BranchChoice {
    BRANCH_CHOICES.iter().copied().find(|b| b.branch == branch).unwrap_or(BRANCH_CHOICES[0])
}

fn file() -> PathBuf {
    config_dir::directory().join("settings.json")
}

/// A Nitro retro's renderer-config.json values for Get Assets' custom downloads. A folder may also be given as the
/// full pattern (".../furniture/%libname%.nitro").
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetroUrls {
    /// furnidata.url: the retro's FurnitureData.json.
    #[serde(default)]
    pub furnidata: String,
    /// furni.asset.url: the furniture folder.
    #[serde(default)]
    pub furniture: String,
    /// furni.asset.icon.url: the furniture icons folder.
    #[serde(default)]
    pub furniture_icons: String,
    /// avatar.asset.url: the clothes folder.
    #[serde(default)]
    pub clothes: String,
    /// avatar.figuredata.url: FigureData.json.
    #[serde(default)]
    pub figuredata: String,
    /// avatar.figuremap.url: FigureMap.json.
    #[serde(default)]
    pub figuremap: String,
    /// The bundle format the retro serves: "hab", "nitro" or "swf"; empty tries all three (Auto).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub format: String,
    /// The Referer sent with every request ("https://leet.city/"), for a CDN that only answers its own hotel.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub referer: String,
    /// Extra request headers, one "Name: value" per line (a User-Agent here replaces the built-in one).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub headers: String,
    /// Download through the system's curl instead of the built-in client (for a CDN behind Cloudflare's bot check).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub use_curl: bool,
    /// Downloads at the same time; 0 is the default (16).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub parallel: u8,
    /// The retro's renderer-config.json (or the site / folder that has it): where the catalogue rip finds the
    /// catalogue images (c_images/catalogue). Optional; not used by the downloads.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub client_config: String,
}

fn is_zero(n: &u8) -> bool {
    *n == 0
}

impl RetroUrls {
    pub fn is_empty(&self) -> bool {
        [&self.furnidata, &self.furniture, &self.furniture_icons, &self.clothes, &self.figuredata, &self.figuremap].iter().all(|v| v.trim().is_empty())
    }

    /// The Referer and the extra headers as (name, value) pairs, in the order given; empty lines and lines starting
    /// with '#' are skipped. A line without "Name: value" is an error that names it.
    pub fn request_headers(&self) -> Result<Vec<(String, String)>, String> {
        let mut headers = Vec::new();
        if !self.referer.trim().is_empty() {
            headers.push(("Referer".to_string(), self.referer.trim().to_string()));
        }
        for line in self.headers.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
            match line.split_once(':') {
                Some((name, value)) if !name.trim().is_empty() && !name.trim().contains(' ') => {
                    headers.push((name.trim().to_string(), value.trim().to_string()));
                }
                _ => return Err(format!("Header \"{line}\" is not \"Name: value\".")),
            }
        }
        Ok(headers)
    }
}

/// A named Nitro retro: its downloads go to Habbo_Assets/custom/<folder name>.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetroProfile {
    pub name: String,
    #[serde(flatten)]
    pub urls: RetroUrls,
}

impl RetroProfile {
    /// The name as a folder name: characters Windows refuses become '_', no leading or trailing dots and spaces.
    pub fn folder_name(&self) -> String {
        let cleaned: String =
            self.name.trim().chars().map(|c| if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') { '_' } else { c }).collect();
        let cleaned = cleaned.trim_matches(|c: char| c == '.' || c == ' ').to_string();
        if cleaned.is_empty() { "retro".into() } else { cleaned }
    }
}

impl RetroUrls {
    /// The host of the FurnitureData.json URL ("dinohotel.nl"), a name for a profile made from it.
    pub fn host(&self) -> Option<String> {
        let url = [&self.furnidata, &self.furniture, &self.clothes, &self.figuremap].into_iter().find(|u| !u.trim().is_empty())?;
        let rest = url.trim().split("://").nth(1).unwrap_or(url.trim());
        let host = rest.split(['/', '?', ':']).next().unwrap_or("").trim_start_matches("www.");
        (!host.is_empty()).then(|| host.to_string())
    }
}

/// Get Assets' folder when Settings name none: Habbo_Assets next to the configuration folder.
pub fn default_assets_folder() -> PathBuf {
    let configuration = config_dir::directory();
    configuration.parent().map(|p| p.join("Habbo_Assets")).unwrap_or_else(|| configuration.join("Habbo_Assets"))
}

/// The settings file last read: its path, time and size, and what it held.
type SettingsStamp = (Option<std::time::SystemTime>, u64);
static SETTINGS_CACHE: std::sync::Mutex<Option<(PathBuf, SettingsStamp, InstallerSettings)>> = std::sync::Mutex::new(None);

impl InstallerSettings {
    pub fn load() -> Self {
        Self::load_from(&file())
    }

    /// Read again only when the file changed (its time or size): pages ask for the settings while they draw, and
    /// a read plus a JSON parse per frame is a disk read per frame.
    pub fn load_from(path: &Path) -> Self {
        let stamp = std::fs::metadata(path).ok().map(|m| (m.modified().ok(), m.len()));
        let mut cache = SETTINGS_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let (Some(stamp), Some((cached_path, cached_stamp, settings))) = (stamp, cache.as_ref()) {
            if cached_path == path && *cached_stamp == stamp {
                return settings.clone();
            }
        }
        let mut settings: Self = std::fs::read_to_string(path).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default();
        // The Octane UI folder saved with its old standard name: the next login moves it on the server.
        for layout in settings.layout.iter_mut().chain(settings.layout_profiles.iter_mut().map(|p| &mut p.layout)) {
            if layout.octane.trim_end_matches('/') == crate::layout::OLD_OCTANE_FOLDER {
                layout.octane = crate::layout::OCTANE_FOLDER.into();
            }
        }
        // A branch saved under a repository's old name, from before it moved: the next save writes the new name.
        for (old, new) in MOVED_REPOSITORIES {
            if let Some(branch) = settings.branches.remove(old) {
                settings.branches.entry(new.to_string()).or_insert(branch);
            }
        }
        *cache = stamp.map(|stamp| (path.to_path_buf(), stamp, settings.clone()));
        settings
    }

    pub fn save(&self) -> std::io::Result<()> {
        self.save_to(&file())
    }

    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        let written = std::fs::write(path, serde_json::to_string_pretty(self).unwrap_or_default());
        // The next load reads the file again (a save within the same clock tick keeps its time).
        *SETTINGS_CACHE.lock().unwrap_or_else(|e| e.into_inner()) = None;
        written
    }

    /// The layout of a profile: `None` (or "Default", or a profile that is gone) is the Default profile.
    pub fn layout_of(&self, profile: Option<&str>) -> ServerLayout {
        profile
            .and_then(|name| self.layout_profiles.iter().find(|p| p.name == name))
            .map(|p| p.layout.clone())
            .unwrap_or_else(|| self.layout.clone().unwrap_or_default())
    }

    /// The profile a server of the login list uses (None: the Default one), ignoring case. A profile that was
    /// deleted counts as none.
    pub fn layout_profile_of(&self, server: &str) -> Option<String> {
        let server = server.trim();
        self.server_layouts
            .iter()
            .find(|(s, _)| s.eq_ignore_ascii_case(server))
            .map(|(_, profile)| profile.clone())
            .filter(|name| self.layout_profiles.iter().any(|p| &p.name == name))
    }

    /// Lets `server` use `profile` (None or the Default name: the Default profile).
    pub fn set_layout_profile(&mut self, server: &str, profile: Option<&str>) {
        let server = server.trim();
        self.server_layouts.retain(|s, _| !s.eq_ignore_ascii_case(server));
        if let Some(name) = profile.filter(|n| *n != DEFAULT_LAYOUT_PROFILE && !n.is_empty()) {
            self.server_layouts.insert(server.to_string(), name.to_string());
        }
    }

    /// Renames a profile, and the servers that use it follow. False when the new name is taken or not usable.
    pub fn rename_layout_profile(&mut self, from: &str, to: &str) -> bool {
        let to = to.trim();
        if to.is_empty() || to.eq_ignore_ascii_case(DEFAULT_LAYOUT_PROFILE) || self.layout_profiles.iter().any(|p| p.name.eq_ignore_ascii_case(to) && p.name != from) {
            return false;
        }
        let Some(profile) = self.layout_profiles.iter_mut().find(|p| p.name == from) else { return false };
        profile.name = to.to_string();
        for name in self.server_layouts.values_mut().filter(|n| n.as_str() == from) {
            *name = to.to_string();
        }
        true
    }

    /// Deletes a profile; the servers that used it use the Default profile again.
    pub fn delete_layout_profile(&mut self, name: &str) {
        self.layout_profiles.retain(|p| p.name != name);
        self.server_layouts.retain(|_, profile| profile != name);
    }

    /// The saved servers, the default first. Settings from before the list only have `default_server`, which then
    /// is the list. Duplicates (ignoring case) are dropped.
    pub fn server_list(&self) -> Vec<String> {
        let mut list: Vec<String> = Vec::new();
        if let Some(server) = self.default_server.as_deref().filter(|s| !s.is_empty()) {
            list.push(server.to_string());
        }
        for server in self.servers.iter().map(|s| s.trim()).filter(|s| !s.is_empty()) {
            list.push(server.to_string());
        }
        let mut seen: Vec<String> = Vec::new();
        list.retain(|s| {
            let lower = s.to_lowercase();
            if seen.contains(&lower) {
                false
            } else {
                seen.push(lower);
                true
            }
        });
        list
    }

    /// The retro profiles; the single retro of the first version becomes a profile named after its host.
    pub fn retro_profiles(&self) -> Vec<RetroProfile> {
        let mut profiles = self.retros.clone();
        if profiles.is_empty() {
            if let Some(urls) = self.retro.clone().filter(|u| !u.is_empty()) {
                profiles.push(RetroProfile { name: urls.host().unwrap_or_else(|| "retro".into()), urls });
            }
        }
        profiles
    }

    /// Get Assets' folder: the one chosen in Settings, or [`default_assets_folder`].
    pub fn assets_folder(&self) -> PathBuf {
        self.assets_path.as_deref().map(str::trim).filter(|p| !p.is_empty()).map(PathBuf::from).unwrap_or_else(default_assets_folder)
    }

    /// The default key as a full path, when it still exists.
    pub fn default_key_path(&self) -> Option<PathBuf> {
        let key = self.default_key.as_deref().filter(|k| !k.is_empty())?;
        let path = config_dir::directory().join(key);
        path.is_file().then_some(path)
    }

    /// The branch chosen for a repository written as "owner/name", or main.
    pub fn branch_for(&self, repository: &str) -> String {
        self.branches.get(repository).filter(|b| !b.is_empty()).cloned().unwrap_or_else(|| DEFAULT_BRANCH.to_string())
    }

    /// Remembers the branch; main is the default, so it is not written.
    pub fn set_branch(&mut self, repository: &str, branch: &str) {
        if branch == DEFAULT_BRANCH {
            self.branches.remove(repository);
        } else {
            self.branches.insert(repository.to_string(), branch.to_string());
        }
    }

    pub fn is_professional_look(&self) -> bool {
        self.look.as_deref() == Some(PROFESSIONAL_LOOK)
    }
}

/// A key path relative to the configuration folder, with forward slashes.
pub fn relative_key(full_path: &Path) -> String {
    let dir = config_dir::directory();
    full_path.strip_prefix(&dir).unwrap_or(full_path).to_string_lossy().replace('\\', "/")
}

#[cfg(test)]
mod tests {

    #[test]
    fn layout_profiles_per_server() {
        let mut settings = InstallerSettings { layout: Some(ServerLayout { octane: "/srv/Octane".into(), ..ServerLayout::default() }), ..InstallerSettings::default() };
        settings.layout_profiles.push(LayoutProfile { name: "Test".into(), layout: ServerLayout { octane: "/home/hotel/Octane".into(), ..ServerLayout::default() } });
        settings.set_layout_profile("test.example.com:2222", Some("Test"));
        assert_eq!(settings.layout_profile_of("TEST.example.com:2222").as_deref(), Some("Test"));
        assert_eq!(settings.layout_of(settings.layout_profile_of("test.example.com:2222").as_deref()).octane, "/home/hotel/Octane");
        // Another server, and a profile name that is gone, use the Default profile.
        assert_eq!(settings.layout_of(settings.layout_profile_of("hotel.example.com").as_deref()).octane, "/srv/Octane");
        assert_eq!(settings.layout_of(Some("Gone")).octane, "/srv/Octane");
        assert!(!settings.rename_layout_profile("Test", "default"), "Default is taken");
        assert!(settings.rename_layout_profile("Test", "Staging"));
        assert_eq!(settings.layout_profile_of("test.example.com:2222").as_deref(), Some("Staging"));
        let saved = serde_json::to_string(&settings).unwrap();
        assert!(saved.contains("\"LayoutProfiles\":") && saved.contains("\"ServerLayouts\":{\"test.example.com:2222\":\"Staging\"}"), "{saved}");
        settings.delete_layout_profile("Staging");
        assert!(settings.server_layouts.is_empty() && settings.layout_profile_of("test.example.com:2222").is_none());
        settings.set_layout_profile("a", Some(DEFAULT_LAYOUT_PROFILE));
        assert!(settings.server_layouts.is_empty());
        // Settings from before profiles still read.
        let old: InstallerSettings = serde_json::from_str(r#"{"Servers":["a"],"Branches":{},"Layout":{"Octane":"/x/Octane"}}"#).unwrap();
        assert_eq!(old.layout_of(old.layout_profile_of("a").as_deref()).octane, "/x/Octane");
    }

    #[test]
    fn the_first_retro_becomes_a_profile() {
        let old = r#"{"Servers":[],"Branches":{},"Retro":{"furnidata":"https://www.dinohotel.nl/gamedata/config/FurnitureData.json"}}"#;
        let settings: InstallerSettings = serde_json::from_str(old).unwrap();
        let profiles = settings.retro_profiles();
        assert_eq!(profiles.len(), 1);
        assert_eq!(profiles[0].name, "dinohotel.nl");
        let saved = serde_json::to_string(&InstallerSettings { retros: profiles, ..settings }).unwrap();
        assert!(!saved.contains("\"Retro\":") && saved.contains("\"Retros\":"), "{saved}");
        let profile = RetroProfile { name: " My: Hotel. ".into(), urls: RetroUrls::default() };
        assert_eq!(profile.folder_name(), "My_ Hotel");
        assert_eq!(RetroProfile::default().folder_name(), "retro");
    }

    #[test]
    fn retro_catalogue_rip_settings_are_kept_only_when_set() {
        let empty = serde_json::to_string(&InstallerSettings::default()).unwrap();
        assert!(!empty.contains("RetroCatalogRip"), "{empty}");
        assert!(!serde_json::to_string(&RetroUrls::default()).unwrap().contains("client_config"));
        let settings = InstallerSettings {
            retro_catalog_rip: true,
            retros: vec![RetroProfile { name: "x".into(), urls: RetroUrls { client_config: "https://x/client/renderer-config.json".into(), ..RetroUrls::default() } }],
            ..InstallerSettings::default()
        };
        let read: InstallerSettings = serde_json::from_str(&serde_json::to_string(&settings).unwrap()).unwrap();
        assert!(read.retro_catalog_rip);
        assert_eq!(read.retros[0].urls.client_config, "https://x/client/renderer-config.json");
    }

    #[test]
    fn referer_and_custom_headers() {
        let urls = RetroUrls {
            referer: " https://leet.city/ ".into(),
            headers: "User-Agent: Mozilla/5.0 (Windows NT 10.0)\n\n# a comment\nX-Token:abc:def\n".into(),
            ..RetroUrls::default()
        };
        assert_eq!(
            urls.request_headers().unwrap(),
            vec![
                ("Referer".into(), "https://leet.city/".into()),
                ("User-Agent".into(), "Mozilla/5.0 (Windows NT 10.0)".into()),
                ("X-Token".into(), "abc:def".into()),
            ]
        );
        assert!(RetroUrls { headers: "no colon here".into(), ..RetroUrls::default() }.request_headers().is_err());
        assert!(RetroUrls::default().request_headers().unwrap().is_empty());
        // Empty ones are not written to the settings file.
        let empty = serde_json::to_string(&RetroUrls::default()).unwrap();
        assert!(!empty.contains("referer") && !empty.contains("use_curl") && !empty.contains("parallel"), "{empty}");
    }

    use super::*;

    #[test]
    fn a_change_to_the_file_is_read_and_a_save_is_seen_at_once() {
        let path = std::env::temp_dir().join(format!("aio-settings-cache-{}.json", std::process::id()));
        std::fs::write(&path, r#"{"Branches": {"Octane-Emulator/Octane-UI": "dev"}}"#).unwrap();
        assert_eq!(InstallerSettings::load_from(&path).branch_for("Octane-Emulator/Octane-UI"), "dev");
        assert_eq!(InstallerSettings::load_from(&path).branch_for("Octane-Emulator/Octane-UI"), "dev", "from the cache");
        // Changed by someone else (another size): read again.
        std::fs::write(&path, r#"{"Branches": {"Octane-Emulator/Octane-UI": "main", "x/y": "dev"}}"#).unwrap();
        assert_eq!(InstallerSettings::load_from(&path).branch_for("Octane-Emulator/Octane-UI"), "main");
        // Saved here, in the same moment: the next load has it.
        let mut settings = InstallerSettings::load_from(&path);
        settings.set_branch("Octane-Emulator/Octane-UI", "dev");
        settings.save_to(&path).unwrap();
        assert_eq!(InstallerSettings::load_from(&path).branch_for("Octane-Emulator/Octane-UI"), "dev");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_branch_saved_under_a_moved_repository_is_read_under_its_new_name() {
        let path = std::env::temp_dir().join(format!("aio-settings-moved-{}.json", std::process::id()));
        std::fs::write(&path, r#"{"Branches": {"duckietm/Octane": "dev", "duckietm/Octane-Renderer": "dev", "duckietm/Octane-CMS": "dev"}}"#).unwrap();
        let settings = InstallerSettings::load_from(&path);
        let _ = std::fs::remove_file(&path);
        assert_eq!(settings.branch_for("Octane-Emulator/Octane-UI"), "dev");
        assert_eq!(settings.branch_for("Octane-Emulator/Octane-Renderer"), "dev");
        assert_eq!(settings.branch_for("duckietm/Octane-CMS"), "dev", "not moved");
        assert!(!settings.branches.contains_key("duckietm/Octane"));
    }

    #[test]
    fn the_old_octane_folder_reads_as_the_new_one() {
        let path = std::env::temp_dir().join(format!("aio-settings-octane-{}.json", std::process::id()));
        std::fs::write(
            &path,
            r#"{"Layout": {"Octane": "/var/www/Octane"}, "LayoutProfiles": [{"Name": "a", "Layout": {"Octane": "/var/www/Octane/"}}, {"Name": "b", "Layout": {"Octane": "/srv/client"}}]}"#,
        )
        .unwrap();
        let settings = InstallerSettings::load_from(&path);
        let _ = std::fs::remove_file(&path);
        assert_eq!(settings.layout_of(None).octane, "/var/www/Octane-UI");
        assert_eq!(settings.layout_of(Some("a")).octane, "/var/www/Octane-UI");
        assert_eq!(settings.layout_of(Some("b")).octane, "/srv/client", "chosen by hand");
    }

    #[test]
    fn reads_the_csharp_file() {
        let json = r#"{
  "DefaultServer": "hotel.example.com",
  "Servers": ["hotel.example.com", "10.0.0.2:2222", "HOTEL.example.com"],
  "DefaultKey": "keys/hotel.example.com/id_ed25519",
  "Branches": { "duckietm/Octane": "dev" },
  "Layout": { "EmulatorRepository": "/srv/emu", "AtomCmsInstalled": "Installed" },
  "Look": "professional"
}"#;
        let settings: InstallerSettings = serde_json::from_str(json).unwrap();
        assert_eq!(settings.server_list(), vec!["hotel.example.com", "10.0.0.2:2222"]);
        assert_eq!(settings.branch_for("duckietm/Octane"), "dev");
        assert_eq!(settings.branch_for("duckietm/Polaris-Emulator"), "main");
        assert!(settings.is_professional_look());
        let layout = settings.layout.clone().unwrap();
        assert_eq!(layout.emulator_repository, "/srv/emu");
        assert_eq!(layout.gamedata, "/var/www/gamedata");
    }

    #[test]
    fn writes_pascal_case_without_nulls() {
        let mut settings = InstallerSettings::default();
        settings.set_branch("duckietm/Octane", "dev");
        settings.set_branch("duckietm/Octane-Renderer", "main");
        let json = serde_json::to_string(&settings).unwrap();
        assert_eq!(json, r#"{"Servers":[],"Branches":{"duckietm/Octane":"dev"}}"#);
        assert_eq!(choice_for("dev").to_string(), "dev   (the newest changes, not always stable)");
        assert_eq!(choice_for("x").branch, "main");
    }
}
