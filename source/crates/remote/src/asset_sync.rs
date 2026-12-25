//! Copies the assets Assets → Habbo assets downloaded (`<assets>/gamedata`, laid out like the server's gamedata) to
//! /var/www/gamedata, in the layout Octane's configuration uses. Only new and changed files are sent, as one tar
//! stream per folder over the SSH session; nothing on the server is deleted. (AssetSync.cs)
//!
//! [`tar_stream`] is the tar writer of every upload (this module, emulator_assets, gamedata_files).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::script;
use crate::server::{shell_quote, Log, Progress, Result, Server};

/// A folder on this computer and where its files go in /var/www/gamedata.
/// `source` is relative to the source's base folder, with '/'; `target` relative to /var/www/gamedata. `only`: file
/// names to take (None takes every file matching `pattern`). `add_only`: only add missing files and leave existing
/// ones alone unless asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssetMapping {
    pub name: String,
    pub source: String,
    pub target: String,
    pub pattern: String,
    pub only: Option<Vec<String>>,
    pub add_only: bool,
    /// Files that get another name on the server (local name, server name): a hotel whose gamedata layout keeps
    /// FurnitureData.json as furnidata.json.
    pub renames: Vec<(String, String)>,
}

impl AssetMapping {
    fn new(name: &str, source: &str, target: &str, pattern: &str) -> Self {
        Self { name: name.into(), source: source.into(), target: target.into(), pattern: pattern.into(), only: None, add_only: false, renames: Vec::new() }
    }
}

/// The folders of the gamedata layout, the deepest standard place first (c_images/album1584 before c_images).
const LAYOUT_FOLDERS: [&str; 8] = ["badges", "furniture", "icons", "clothes", "pets", "effects", "sounds", "images"];
/// The config files of the gamedata layout.
const LAYOUT_FILES: [&str; 8] = ["furnidata", "productdata", "figuredata", "figuremap", "effectmap", "external_texts", "ui_texts", "avatar_actions"];

/// Where a folder of the local gamedata (laid out the standard way) goes on the server: the place the gamedata layout
/// gives it, inside gamedata or absolute. A folder the layout does not name stays where it is.
pub fn server_folder(layout: &aio_core::GamedataLayout, local: &str) -> String {
    for key in LAYOUT_FOLDERS {
        let standard = aio_core::GamedataLayout::standard(key);
        if local == standard {
            return layout.get(key).to_string();
        }
        if let Some(rest) = local.strip_prefix(&format!("{standard}/")) {
            return format!("{}/{rest}", layout.get(key));
        }
    }
    local.to_string()
}

fn split_path(value: &str) -> (String, String) {
    match value.rsplit_once('/') {
        Some((folder, name)) => (folder.to_string(), name.to_string()),
        None => (String::new(), value.to_string()),
    }
}

/// The local config folder's files sent where the layout puts each one: one mapping per server folder, renaming a
/// file whose name differs there. Files the layout does not name go next to FurnitureData.json. Only added when missing,
/// like the standard config mapping.
fn config_mappings(layout: &aio_core::GamedataLayout, local_names: &[String]) -> Vec<AssetMapping> {
    let (furnidata_folder, _) = split_path(layout.get("furnidata"));
    let mut by_folder: Vec<(String, Vec<String>, Vec<(String, String)>)> = Vec::new();
    let mut place = |folder: String, local: &str, server: &str| {
        let index = match by_folder.iter().position(|(f, _, _)| *f == folder) {
            Some(i) => i,
            None => {
                by_folder.push((folder, Vec::new(), Vec::new()));
                by_folder.len() - 1
            }
        };
        by_folder[index].1.push(local.to_string());
        if local != server {
            by_folder[index].2.push((local.to_string(), server.to_string()));
        }
    };
    for name in local_names {
        let entry = LAYOUT_FILES.iter().find(|key| split_path(&aio_core::GamedataLayout::standard(key)).1 == *name);
        match entry {
            Some(key) => {
                let (folder, server) = split_path(layout.get(key));
                place(folder, name, &server);
            }
            None => place(furnidata_folder.clone(), name, name),
        }
    }
    by_folder
        .into_iter()
        .map(|(folder, only, renames)| AssetMapping {
            only: Some(only),
            add_only: true,
            renames,
            ..AssetMapping::new(&folder, &format!("{}/config", crate::habbo_assets::GAMEDATA), &folder, "*")
        })
        .collect()
}

/// A mapping's server folder as a full path.
fn server_path(target: &str) -> String {
    aio_core::GamedataLayout::resolve(&crate::octane::gamedata(), target)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalFile {
    pub name: String,
    pub path: PathBuf,
    pub size: i64,
    /// Unix seconds.
    pub modified: i64,
}

/// Files one folder needs to upload. A file counts as changed when its size differs or the local copy is newer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssetPlan {
    pub mapping: AssetMapping,
    pub source_path: PathBuf,
    pub local_count: usize,
    pub local_bytes: i64,
    pub new: Vec<LocalFile>,
    pub changed: Vec<LocalFile>,
}

impl AssetPlan {
    pub fn upload(&self) -> impl Iterator<Item = &LocalFile> {
        self.new.iter().chain(self.changed.iter())
    }

    pub fn upload_bytes(&self) -> i64 {
        self.upload().map(|f| f.size).sum()
    }

    pub fn upload_count(&self) -> usize {
        self.new.len() + self.changed.len()
    }
}

/// A `Directory.EnumerateFiles` search pattern: `*` and `?`, case-insensitive on Windows like its file system.
pub(crate) fn matches_pattern(pattern: &str, name: &str) -> bool {
    fn fold(text: &str) -> Vec<char> {
        if cfg!(windows) { text.chars().flat_map(char::to_lowercase).collect() } else { text.chars().collect() }
    }
    fn go(p: &[char], n: &[char]) -> bool {
        match p.first() {
            None => n.is_empty(),
            Some('*') => (0..=n.len()).any(|i| go(&p[1..], &n[i..])),
            Some('?') => !n.is_empty() && go(&p[1..], &n[1..]),
            Some(c) => n.first() == Some(c) && go(&p[1..], &n[1..]),
        }
    }
    let pattern = if pattern == "*.*" { "*" } else { pattern };
    go(&fold(pattern), &fold(name))
}

/// Unix seconds of a file's last write (C#'s ToUnixTimeSeconds).
pub(crate) fn unix_seconds(time: std::time::SystemTime) -> i64 {
    match time.duration_since(std::time::UNIX_EPOCH) {
        Ok(d) => d.as_secs() as i64,
        Err(e) => -(e.duration().as_secs_f64().ceil() as i64),
    }
}

fn scan(folder: &Path, mapping: &AssetMapping) -> Vec<LocalFile> {
    let Ok(entries) = std::fs::read_dir(folder) else { return Vec::new() };
    let mut files = Vec::new();
    for entry in entries.flatten() {
        let Ok(metadata) = entry.metadata() else { continue };
        if !metadata.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if !matches_pattern(&mapping.pattern, &name) {
            continue;
        }
        if let Some(only) = &mapping.only {
            if !only.contains(&name) {
                continue;
            }
        }
        // Skip names that would not survive tar or a shell.
        if name.starts_with('.') || name.chars().any(|c| c.is_control() || c == '/' || c == '\\') {
            continue;
        }
        let modified = metadata.modified().map(unix_seconds).unwrap_or(0);
        // The name it gets on the server (the same, unless the gamedata layout renames it).
        let name = mapping.renames.iter().find(|(local, _)| *local == name).map(|(_, server)| server.clone()).unwrap_or(name);
        files.push(LocalFile { name, path: entry.path(), size: metadata.len() as i64, modified });
    }
    files
}

/// Where Deploy Assets copies from: a folder on this computer and its mappings to /var/www/gamedata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    /// The folder shown in the window.
    pub label: PathBuf,
    /// What the mappings' `source` paths are relative to.
    pub base: PathBuf,
    pub mappings: Vec<AssetMapping>,
}

/// Get Assets' folder (`<assets>/gamedata`, laid out like the server's gamedata) as one mapping per folder that holds
/// files, each to the same folder on the server. config/ is only added when missing: the emulator edits ExternalTexts.json
/// for custom badges and hotels edit the others.
pub fn gamedata_mappings(assets_folder: &Path) -> Vec<AssetMapping> {
    let root = assets_folder.join(crate::habbo_assets::GAMEDATA);
    let mut folders = Vec::new();
    let mut stack = vec![root.clone()];
    while let Some(folder) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else { continue };
        let mut has_files = false;
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => stack.push(entry.path()),
                Ok(kind) if kind.is_file() => has_files = true,
                _ => {}
            }
        }
        if has_files && folder != root {
            let relative: Vec<String> =
                folder.strip_prefix(&root).unwrap_or(&folder).components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
            folders.push(relative.join("/"));
        }
    }
    folders.sort();
    let layout = &aio_core::ServerLayout::current().gamedata_layout;
    let mut mappings = Vec::new();
    for folder in folders {
        // The standard layout keeps the folders as they are (one config mapping, as always).
        if folder == "config" && !layout.is_standard() {
            let mut names: Vec<String> = std::fs::read_dir(root.join("config"))
                .map(|entries| entries.flatten().filter(|e| e.path().is_file()).filter_map(|e| e.file_name().into_string().ok()).filter(|n| !n.starts_with('.')).collect())
                .unwrap_or_default();
            names.sort();
            mappings.extend(config_mappings(layout, &names));
            continue;
        }
        let target = server_folder(layout, &folder);
        mappings.push(AssetMapping { add_only: folder == "config", ..AssetMapping::new(&folder, &format!("{}/{folder}", crate::habbo_assets::GAMEDATA), &target, "*") });
    }
    mappings
}

/// What Deploy Assets copies from: the downloaded Habbo assets, when the folder holds files.
pub fn sources(assets_folder: &Path) -> Vec<Source> {
    let own = gamedata_mappings(assets_folder);
    if own.is_empty() {
        return Vec::new();
    }
    vec![Source { label: assets_folder.join(crate::habbo_assets::GAMEDATA), base: assets_folder.to_path_buf(), mappings: own }]
}

/// Compares every folder of every source with the server using a single listing command. A file an earlier source
/// already sends to the same place is not sent again by a later one.
pub async fn plan_sources(server: &dyn Server, sources: &[Source], overwrite_config: bool) -> Result<Vec<AssetPlan>> {
    let all: Vec<(&Path, &AssetMapping)> = sources.iter().flat_map(|s| s.mappings.iter().map(move |m| (s.base.as_path(), m))).collect();
    let gamedata = crate::octane::gamedata();
    let mut script: String = all
        .iter()
        .enumerate()
        .map(|(i, (_, m))| {
            format!(
                "echo '== {i}'; find {} -maxdepth 1 -type f -printf '%f\\t%s\\t%T@\\n' 2>/dev/null",
                shell_quote(&aio_core::GamedataLayout::resolve(&gamedata, &m.target))
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    script.push_str("\ntrue");
    let result = server.run_as_root(&script).await?;
    let remote = parse_listing(&result.output);

    let mut planned: std::collections::HashSet<(String, String)> = std::collections::HashSet::new();
    let mut plans = Vec::new();
    for (i, (base, mapping)) in all.into_iter().enumerate() {
        let mut source = base.to_path_buf();
        for part in mapping.source.split('/') {
            source.push(part);
        }
        let local = scan(&source, mapping);
        let empty = HashMap::new();
        let there = remote.get(&i).unwrap_or(&empty);
        let mut fresh = Vec::new();
        let mut changed = Vec::new();
        for file in &local {
            if planned.contains(&(mapping.target.clone(), file.name.clone())) {
                continue;
            }
            let chosen = match there.get(&file.name) {
                None => {
                    fresh.push(file.clone());
                    true
                }
                Some(&(size, modified)) => {
                    let differs = (!mapping.add_only || overwrite_config) && (size != file.size || file.modified as f64 > modified + 2.0);
                    if differs {
                        changed.push(file.clone());
                    }
                    differs
                }
            };
            if chosen {
                planned.insert((mapping.target.clone(), file.name.clone()));
            }
        }
        plans.push(AssetPlan {
            local_count: local.len(),
            local_bytes: local.iter().map(|f| f.size).sum(),
            mapping: mapping.clone(),
            source_path: source,
            new: fresh,
            changed,
        });
    }
    Ok(plans)
}

/// "== i" headers, then "name\tsize\tmtime" lines per folder.
fn parse_listing(output: &str) -> HashMap<usize, HashMap<String, (i64, f64)>> {
    let mut remote: HashMap<usize, HashMap<String, (i64, f64)>> = HashMap::new();
    let mut current: Option<usize> = None;
    for line in output.split('\n') {
        if let Some(index) = line.strip_prefix("== ") {
            current = index.trim().parse().ok();
            if let Some(i) = current {
                remote.insert(i, HashMap::new());
            }
            continue;
        }
        let f: Vec<&str> = line.split('\t').collect();
        let (Some(i), true) = (current, f.len() >= 3) else { continue };
        let size = f[1].parse::<i64>().unwrap_or(-1);
        let modified = f[2].trim().parse::<f64>().unwrap_or(0.0);
        remote.entry(i).or_default().insert(f[0].to_string(), (size, modified));
    }
    remote
}

/// A config file Habbo adds to with every release, which Deploy Assets otherwise keeps as the server has it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrowingConfig {
    /// Which effect is in which effect/ library.
    EffectMap,
    /// Which clothing part is in which clothes/ library.
    FigureMap,
    /// The wearable sets and their colours.
    FigureData,
    /// The furni: nothing is added here (Import Assets does that), but Habbo's "<class> name" and "<class> desc"
    /// placeholders are blanked, so the game shows nothing rather than the placeholder.
    FurnitureData,
}

impl GrowingConfig {
    pub const ALL: [GrowingConfig; 4] = [GrowingConfig::EffectMap, GrowingConfig::FigureMap, GrowingConfig::FigureData, GrowingConfig::FurnitureData];

    /// The file's name, as Get Assets saves it in config/.
    pub fn file_name(self) -> &'static str {
        match self {
            GrowingConfig::EffectMap => "EffectMap.json",
            GrowingConfig::FigureMap => "FigureMap.json",
            GrowingConfig::FigureData => "FigureData.json",
            GrowingConfig::FurnitureData => "FurnitureData.json",
        }
    }

    /// Whether this file only has its placeholders blanked (and needs no downloaded copy), rather than entries added.
    pub fn blanks_placeholders(self) -> bool {
        self == GrowingConfig::FurnitureData
    }

    fn layout_key(self) -> &'static str {
        match self {
            GrowingConfig::EffectMap => "effectmap",
            GrowingConfig::FigureMap => "figuremap",
            GrowingConfig::FigureData => "figuredata",
            GrowingConfig::FurnitureData => "furnidata",
        }
    }

    /// The file on the server, where the gamedata layout puts it.
    pub fn server_path(self) -> String {
        let layout = &aio_core::ServerLayout::current().gamedata_layout;
        aio_core::GamedataLayout::resolve(&crate::octane::gamedata(), layout.get(self.layout_key()))
    }

    /// The server's file with what `downloaded` has and it lacks added, and the names of what was added. None when the
    /// server's file is not this kind of file.
    pub fn merge(self, on_server: &str, downloaded: &str) -> Option<(String, Vec<String>)> {
        let mut server: serde_json::Value = serde_json::from_str(on_server.trim_start_matches('\u{feff}')).ok()?;
        if self == GrowingConfig::FurnitureData {
            server.get("roomitemtypes").or_else(|| server.get("wallitemtypes"))?;
            let blanked = blank_placeholders(&mut server);
            return Some((write_like(on_server, &server)?, blanked));
        }
        let downloaded: serde_json::Value = serde_json::from_str(downloaded.trim_start_matches('\u{feff}')).ok()?;
        let added = match self {
            GrowingConfig::EffectMap => add_missing(server.get_mut("effects")?, downloaded.get("effects")?, &id_text, |e| text_of(e, "lib"))?,
            GrowingConfig::FigureMap => {
                // Library ids are names ("hh_human_hats"); Habbo's own casing varies over the years.
                let lower = |l: &serde_json::Value| id_text(l).map(|id| id.to_lowercase());
                add_missing(server.get_mut("libraries")?, downloaded.get("libraries")?, &lower, |l| text_of(l, "id"))?
            }
            GrowingConfig::FurnitureData => return None,
            GrowingConfig::FigureData => {
                let mut added = Vec::new();
                // Palettes by id, and in a palette its colours by id.
                let (ours, theirs) = (server.get_mut("palettes")?, downloaded.get("palettes")?);
                added.extend(add_missing(ours, theirs, &id_text, |p| format!("palette {}", text_of(p, "id")))?);
                for palette in theirs.as_array()? {
                    let id = id_text(palette);
                    let Some(own) = ours.as_array_mut()?.iter_mut().find(|p| id.is_some() && id_text(p) == id) else { continue };
                    let (Some(own), Some(new)) = (own.get_mut("colors"), palette.get("colors")) else { continue };
                    added.extend(add_missing(own, new, &id_text, |c| format!("colour {}", text_of(c, "id"))).unwrap_or_default());
                }
                // Set types by type ("hr", "ch" ...), and in a set type its sets by id.
                let kind = |t: &serde_json::Value| t.get("type").and_then(|k| k.as_str()).map(str::to_string);
                let (ours, theirs) = (server.get_mut("setTypes")?, downloaded.get("setTypes")?);
                added.extend(add_missing(ours, theirs, &kind, |t| format!("{} (all its sets)", text_of(t, "type")))?);
                for set_type in theirs.as_array()? {
                    let Some(name) = kind(set_type) else { continue };
                    let Some(own) = ours.as_array_mut()?.iter_mut().find(|t| kind(t).as_deref() == Some(name.as_str())) else { continue };
                    let (Some(own), Some(new)) = (own.get_mut("sets"), set_type.get("sets")) else { continue };
                    added.extend(add_missing(own, new, &id_text, |s| format!("{name}-{}", text_of(s, "id"))).unwrap_or_default());
                }
                added
            }
        };
        Some((write_like(on_server, &server)?, added))
    }
}

/// `value` as JSON laid out like `original`: on one line when that was (a minified FurnitureData.json stays small for
/// the clients that download it), else indented.
fn write_like(original: &str, value: &serde_json::Value) -> Option<String> {
    let compact = original.trim().lines().count() <= 2;
    let text = if compact { serde_json::to_string(value) } else { serde_json::to_string_pretty(value) };
    Some(text.ok()? + "\n")
}

/// Blanks the furni names and descriptions that are only Habbo's placeholders "<class name> name" and "<class name>
/// desc" (most Wired boxes have no description of their own, unreleased furni no name): the game shows nothing instead
/// of the placeholder. Returns the class names of the furni changed (once each).
pub fn blank_placeholders(furnidata: &mut serde_json::Value) -> Vec<String> {
    let mut blanked = Vec::new();
    for section in ["roomitemtypes", "wallitemtypes"] {
        let Some(list) = furnidata.get_mut(section).and_then(|s| s.get_mut("furnitype")).and_then(|f| f.as_array_mut()) else { continue };
        for furni in list {
            let Some(class) = furni.get("classname").and_then(|c| c.as_str()).map(|c| c.trim().to_string()) else { continue };
            if class.is_empty() {
                continue;
            }
            let mut changed = false;
            for (field, suffix) in [("name", "name"), ("description", "desc")] {
                let Some(text) = furni.get_mut(field) else { continue };
                if text.as_str().is_some_and(|t| t.trim().eq_ignore_ascii_case(&format!("{class} {suffix}"))) {
                    *text = serde_json::Value::String(String::new());
                    changed = true;
                }
            }
            if changed {
                blanked.push(class);
            }
        }
    }
    blanked
}

/// An entry's id as text, whether the file has it as "246" or 246.
fn id_text(entry: &serde_json::Value) -> Option<String> {
    match entry.get("id")? {
        serde_json::Value::String(id) => Some(id.trim().to_string()),
        serde_json::Value::Number(id) => Some(id.to_string()),
        _ => None,
    }
}

fn text_of(entry: &serde_json::Value, key: &str) -> String {
    match entry.get(key) {
        Some(serde_json::Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
        None => "?".into(),
    }
}

/// Appends to the array `ours` every entry of `theirs` whose key it does not have; entries without a key are left
/// out. Returns their names. None when either is not an array.
fn add_missing(
    ours: &mut serde_json::Value,
    theirs: &serde_json::Value,
    key: &dyn Fn(&serde_json::Value) -> Option<String>,
    name: impl Fn(&serde_json::Value) -> String,
) -> Option<Vec<String>> {
    let theirs = theirs.as_array()?;
    let ours = ours.as_array_mut()?;
    let mut known: std::collections::HashSet<String> = ours.iter().filter_map(key).collect();
    let mut added = Vec::new();
    for entry in theirs {
        if let Some(k) = key(entry) {
            if known.insert(k) {
                added.push(name(entry));
                ours.push(entry.clone());
            }
        }
    }
    Some(added)
}

const WRITE_CONFIG: &str = r#"f={{File}}
cp -p "$f" "$f.bak-$(date +%Y%m%d-%H%M%S)"
cat > "$f.new"
chown --reference="$f" "$f.new" && chmod --reference="$f" "$f.new"
mv -f "$f.new" "$f"
echo "$(basename "$f"): the old one is kept as $(basename "$f").bak-<time>""#;

/// What was (or would be) added to one config file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigAdditions {
    pub file: GrowingConfig,
    pub names: Vec<String>,
}

/// Deploy Assets keeps the server's config files (the hotel edits them), so a newer Habbo's effects and clothes would
/// reach effect/ and clothes/ as .hab but never the EffectMap.json, FigureMap.json and FigureData.json the client reads:
/// they would not exist for it. This adds to those files what the downloaded ones have and the server's lack, and
/// changes nothing else in them. With `write` false it only says what it would add. Nothing happens for a file that
/// was not downloaded, that the server does not have (Deploy Assets uploads it whole then), or that is not that kind of
/// file there.
pub async fn add_new_entries(server: &dyn Server, assets_folder: &Path, write: bool, log: Log<'_>) -> Result<Vec<ConfigAdditions>> {
    let config = crate::habbo_assets::gamedata_folder(assets_folder).join("config");
    let mut all = Vec::new();
    for file in GrowingConfig::ALL {
        // Blanking placeholders needs only the server's file.
        let downloaded = match std::fs::read_to_string(config.join(file.file_name())) {
            Ok(text) => text,
            Err(_) if file.blanks_placeholders() => String::new(),
            Err(_) => continue,
        };
        let path = file.server_path();
        let quoted = shell_quote(&path);
        let read = server.run_as_root(&format!("[ -f {quoted} ] && cat {quoted}")).await?;
        if !read.succeeded() {
            continue;
        }
        let Some((merged, names)) = file.merge(&read.output, &downloaded) else {
            log(&format!("  {path} is not a {} this can add to: left as it is", file.file_name()));
            continue;
        };
        if names.is_empty() {
            continue;
        }
        if write {
            if file.blanks_placeholders() {
                log(&format!("> {path}: placeholder names or descriptions of {} furni blanked: {}", names.len(), short_list(&names, 12)));
            } else {
                log(&format!("> {path}: {} new from Habbo: {}", names.len(), short_list(&names, 12)));
            }
            let script = script::with_prelude(&WRITE_CONFIG.replace("{{File}}", &quoted));
            script::run(server, &script, log, &format!("Adding the new entries to {} failed", file.file_name()), Some(&merged)).await?;
        }
        all.push(ConfigAdditions { file, names });
    }
    Ok(all)
}

/// The first `max` names, and how many more there are.
pub fn short_list(names: &[String], max: usize) -> String {
    if names.len() <= max {
        names.join(", ")
    } else {
        format!("{} and {} more", names[..max].join(", "), names.len() - max)
    }
}

/// Free bytes on the file system holding /var/www/gamedata, or /var/www if that does not exist yet.
pub async fn free_space(server: &dyn Server) -> Result<i64> {
    let command = format!(
        "d={}; [ -d \"$d\" ] || d=/var/www; df -P -B1 \"$d\" | awk 'NR == 2 {{ print $4 }}'",
        crate::octane::gamedata()
    );
    let output = server.run_as_root(&command).await?.output;
    Ok(output.trim().parse().unwrap_or(i64::MAX))
}

const UPLOAD: &str = r#"set -e
install -d -m 2775 -o www-data -g www-data {{target}}
# Keep file dates for the next sync to compare. Owner and mode come from the server.
tar -x -f - -C {{target}} --no-same-owner --no-same-permissions
echo "OK $(find {{target}} -maxdepth 1 -type f | wc -l)""#;

/// Streams the plan's files as tar into the target folder. `progress` gets the bytes sent so far.
pub async fn upload(server: &dyn Server, plan: &AssetPlan, progress: Progress<'_>) -> Result<()> {
    let target = shell_quote(&server_path(&plan.mapping.target));
    let script = script::fill(UPLOAD, &[("target", &target)]);
    let items: Vec<tar_stream::TarItem> = plan.upload().map(|f| tar_stream::TarItem::file(&f.path, &f.name)).collect();
    let result = tar_stream::upload(server, &script, &items, progress).await?;
    if !result.succeeded() || !result.output.contains("OK ") {
        crate::fail!("Unpacking {} on the server failed: {}", plan.mapping.name, format!("{}{}", result.output, result.error).trim());
    }
    Ok(())
}

const FIX_PERMISSIONS: &str = r#"if [ -x {{PermissionsScript}} ]; then
  echo "> {{PermissionsScript}}"
  {{PermissionsScript}}
else
  echo "> chgrp -R www-data {{Gamedata}} (run the Octane step for the full permissions script)"
  chgrp -R www-data {{Gamedata}}
  chmod -R g+rwX,o+rX {{Gamedata}}
fi"#;

/// Runs the gamedata-permissions script from the Octane step, or a plain chgrp when it is missing.
pub async fn fix_permissions(server: &dyn Server, log: Log<'_>) -> Result<()> {
    let body = script::fill(
        FIX_PERMISSIONS,
        &[("PermissionsScript", crate::octane::PERMISSIONS_SCRIPT), ("Gamedata", &crate::octane::gamedata())],
    );
    script::run(server, &script::with_prelude(&body), log, "Setting the permissions failed", None).await
}

/// The tar stream of the uploads, written like .NET's `TarWriter` in PAX format writes it: before every entry an
/// extended header ("./PaxHeaders.<pid>/.", mode 644) with `path` and `mtime` (seconds with 7 decimals), then a
/// ustar header with uid/gid 0, no user or group names, the name cut to 100 bytes and no prefix, and at the end two
/// empty blocks. Files keep their modification time; their mode is 755 on Windows (Windows files have none) and the
/// file's own mode elsewhere. Folder entries get mode 755 and the current time.
pub(crate) mod tar_stream {
    use std::io;
    use std::path::{Path, PathBuf};
    use std::time::SystemTime;

    use tokio::io::{AsyncReadExt, AsyncWrite, AsyncWriteExt};

    use crate::server::{CommandResult, Progress, Result, Server};

    const BLOCK: usize = 512;
    /// The largest size the 11 octal digits of the size field hold.
    const MAX_SIZE: u64 = 0o77777777777;

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum TarItem {
        File { path: PathBuf, name: String },
        Directory { name: String },
    }

    impl TarItem {
        pub fn file(path: &Path, name: &str) -> Self {
            TarItem::File { path: path.to_path_buf(), name: name.to_string() }
        }

        /// `name` ends with '/', as the C# code passes it.
        pub fn directory(name: &str) -> Self {
            TarItem::Directory { name: name.to_string() }
        }
    }

    fn octal(field: &mut [u8], value: u64) {
        let digits = field.len() - 1;
        let text = format!("{value:0digits$o}");
        let bytes = text.as_bytes();
        let bytes = &bytes[bytes.len().saturating_sub(digits)..];
        field[..digits].copy_from_slice(bytes);
        field[digits] = 0;
    }

    /// One ustar header block.
    fn header(name: &[u8], mode: u32, uid: u64, gid: u64, size: u64, mtime: Option<i64>, kind: u8) -> [u8; BLOCK] {
        let mut header = tar::Header::new_ustar();
        {
            let h = header.as_ustar_mut().expect("ustar header");
            let n = name.len().min(h.name.len());
            h.name[..n].copy_from_slice(&name[..n]);
            octal(&mut h.mode, u64::from(mode));
            octal(&mut h.uid, uid);
            octal(&mut h.gid, gid);
            octal(&mut h.size, size);
            if let Some(mtime) = mtime {
                octal(&mut h.mtime, mtime.max(0) as u64);
            }
            h.typeflag = [kind];
            h.cksum = [b' '; 8];
        }
        let mut bytes = [0u8; BLOCK];
        bytes.copy_from_slice(header.as_bytes());
        let sum: u64 = bytes.iter().map(|&b| u64::from(b)).sum();
        // "%06o\0 ", as .NET writes the checksum.
        let text = format!("{sum:06o}");
        bytes[148..154].copy_from_slice(&text.as_bytes()[text.len() - 6..]);
        bytes[154] = 0;
        bytes[155] = b' ';
        bytes
    }

    /// "<length> key=value\n", the length counting itself.
    fn record(key: &str, value: &str) -> String {
        let rest = format!(" {key}={value}\n");
        let mut length = rest.len() + 1;
        while length.to_string().len() + rest.len() != length {
            length = length.to_string().len() + rest.len();
        }
        format!("{length}{rest}")
    }

    /// Seconds since 1970 with up to 7 decimals and no trailing zeros, as .NET writes the PAX mtime.
    pub(crate) fn pax_time(time: SystemTime) -> String {
        let (negative, duration) = match time.duration_since(SystemTime::UNIX_EPOCH) {
            Ok(d) => (false, d),
            Err(e) => (true, e.duration()),
        };
        let ticks = duration.subsec_nanos() / 100;
        let mut text = format!("{}{}", if negative { "-" } else { "" }, duration.as_secs());
        if ticks > 0 {
            let fraction = format!("{ticks:07}");
            text.push('.');
            text.push_str(fraction.trim_end_matches('0'));
        }
        text
    }

    fn whole_seconds(time: SystemTime) -> i64 {
        match time.duration_since(SystemTime::UNIX_EPOCH) {
            Ok(d) => d.as_secs() as i64,
            Err(e) => -(e.duration().as_secs_f64().ceil() as i64),
        }
    }

    async fn pad<W: AsyncWrite + Unpin>(out: &mut W, size: u64) -> io::Result<()> {
        let rest = (BLOCK - (size % BLOCK as u64) as usize) % BLOCK;
        if rest > 0 {
            out.write_all(&vec![0u8; rest]).await?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn write_headers<W: AsyncWrite + Unpin>(
        out: &mut W,
        name: &str,
        mode: u32,
        uid: u64,
        gid: u64,
        size: u64,
        mtime: SystemTime,
        kind: u8,
    ) -> io::Result<()> {
        let data = record("path", name) + &record("mtime", &pax_time(mtime));
        let pax_name = format!("./PaxHeaders.{}/.", std::process::id());
        out.write_all(&header(pax_name.as_bytes(), 0o644, 0, 0, data.len() as u64, None, b'x')).await?;
        out.write_all(data.as_bytes()).await?;
        pad(out, data.len() as u64).await?;
        out.write_all(&header(name.as_bytes(), mode, uid, gid, size, Some(whole_seconds(mtime)), kind)).await
    }

    #[cfg(unix)]
    fn owner_and_mode(metadata: &std::fs::Metadata) -> (u32, u64, u64) {
        use std::os::unix::fs::MetadataExt;
        (metadata.mode() & 0o7777, u64::from(metadata.uid()), u64::from(metadata.gid()))
    }

    // Windows files don't have a mode: .NET uses 755.
    #[cfg(not(unix))]
    fn owner_and_mode(_metadata: &std::fs::Metadata) -> (u32, u64, u64) {
        (0o755, 0, 0)
    }

    /// Writes the archive. `progress` gets the bytes of the files written so far.
    pub async fn write<W: AsyncWrite + Unpin>(out: &mut W, items: &[TarItem], progress: &(dyn Fn(u64) + Send + Sync)) -> io::Result<()> {
        let mut sent = 0u64;
        for item in items {
            match item {
                TarItem::Directory { name } => {
                    write_headers(out, name, 0o755, 0, 0, 0, SystemTime::now(), b'5').await?;
                }
                TarItem::File { path, name } => {
                    let file = tokio::fs::File::open(path).await?;
                    let metadata = file.metadata().await?;
                    let size = metadata.len();
                    if size > MAX_SIZE {
                        return Err(io::Error::other(format!("{} is too large for the upload", path.display())));
                    }
                    let (mode, uid, gid) = owner_and_mode(&metadata);
                    let mtime = metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                    write_headers(out, name, mode, uid, gid, size, mtime, b'0').await?;
                    let copied = tokio::io::copy(&mut file.take(size), out).await?;
                    if copied != size {
                        return Err(io::Error::new(io::ErrorKind::UnexpectedEof, format!("{} changed while it was uploaded", path.display())));
                    }
                    pad(out, size).await?;
                    sent += size;
                    progress(sent);
                }
            }
        }
        out.write_all(&[0u8; BLOCK * 2]).await?;
        out.flush().await
    }

    /// Runs `script` as root with the archive of `items` as its stdin, streamed while it is written.
    pub async fn upload(server: &dyn Server, script: &str, items: &[TarItem], progress: Progress<'_>) -> Result<CommandResult> {
        let (reader, mut writer) = tokio::io::duplex(256 * 1024);
        let writing = async move {
            let result = write(&mut writer, items, progress).await;
            let _ = writer.shutdown().await;
            drop(writer);
            result
        };
        let (written, result) = tokio::join!(writing, server.run_as_root_with_input(script, Box::new(reader)));
        let result = result?;
        match written {
            // The server stopped reading: its own output says why.
            Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(result),
            Err(e) => Err(e.into()),
            Ok(()) => Ok(result),
        }
    }

    /// Reads a whole archive into memory (tests).
    #[cfg(test)]
    pub async fn to_bytes(items: &[TarItem]) -> Vec<u8> {
        let mut bytes = Vec::new();
        write(&mut bytes, items, &|_| {}).await.unwrap();
        bytes
    }
}

#[cfg(test)]
mod tests {
    use super::tar_stream::{self, TarItem};
    use super::*;

    #[test]
    fn a_hotel_with_its_own_gamedata_layout_gets_the_files_where_it_keeps_them() {
        let standard = aio_core::GamedataLayout::default();
        for folder in ["furniture", "config", "c_images/album1584", "c_images/reception/x", "other"] {
            assert_eq!(server_folder(&standard, folder), folder, "the standard layout keeps every folder");
        }
        let own = aio_core::GamedataLayout {
            furniture: "bundled/furniture".into(),
            badges: "/srv/badges".into(),
            images: "images".into(),
            furnidata: "data/furnidata.json".into(),
            external_texts: "/srv/texts/ExternalTexts.json".into(),
            ..Default::default()
        };
        assert_eq!(server_folder(&own, "furniture"), "bundled/furniture");
        assert_eq!(server_folder(&own, "c_images/album1584"), "/srv/badges");
        assert_eq!(server_folder(&own, "c_images/reception/x"), "images/reception/x");
        assert_eq!(server_folder(&own, "pets"), "pets");
        let names: Vec<String> = ["ExternalTexts.json", "FigureData.json", "FurnitureData.json", "Other.json"].iter().map(|n| n.to_string()).collect();
        let mappings = config_mappings(&own, &names);
        let find = |target: &str| mappings.iter().find(|m| m.target == target).unwrap_or_else(|| panic!("{target}: {mappings:?}"));
        let data = find("data");
        assert_eq!(data.only.as_deref(), Some(&["FurnitureData.json".to_string(), "Other.json".to_string()][..]));
        assert_eq!(data.renames, vec![("FurnitureData.json".to_string(), "furnidata.json".to_string())]);
        assert!(data.add_only);
        assert_eq!(find("/srv/texts").only.as_deref(), Some(&["ExternalTexts.json".to_string()][..]));
        assert_eq!(find("config").only.as_deref(), Some(&["FigureData.json".to_string()][..]));
        assert_eq!(server_path("/srv/badges"), "/srv/badges");
        assert_eq!(server_path("bundled/furniture"), "/var/www/gamedata/bundled/furniture");
        // A renamed file is listed (and compared, and sent) under its server name.
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("FurnitureData.json"), "{}").unwrap();
        std::fs::write(dir.path().join("Other.json"), "{}").unwrap();
        let mut found: Vec<String> = scan(dir.path(), data).into_iter().map(|f| f.name).collect();
        found.sort();
        assert_eq!(found, vec!["Other.json", "furnidata.json"]);
    }
    use std::io::Read;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    fn set_mtime(path: &Path, time: SystemTime) {
        std::fs::File::options().write(true).open(path).unwrap().set_modified(time).unwrap();
    }

    struct Entry {
        name: String,
        kind: tar::EntryType,
        size: u64,
        mtime: u64,
        mode: u32,
        pax_mtime: Option<String>,
        raw_name: Vec<u8>,
        data: Vec<u8>,
    }

    fn entries(bytes: &[u8]) -> Vec<Entry> {
        let mut archive = tar::Archive::new(bytes);
        let mut list = Vec::new();
        for entry in archive.entries().unwrap() {
            let mut entry = entry.unwrap();
            let pax_mtime = entry.pax_extensions().unwrap().and_then(|p| {
                p.flatten().find(|e| e.key() == Ok("mtime")).map(|e| e.value().unwrap().to_string())
            });
            let header = entry.header().clone();
            let mut data = Vec::new();
            entry.read_to_end(&mut data).unwrap();
            list.push(Entry {
                name: entry.path().unwrap().to_string_lossy().replace('\\', "/").trim_end_matches('/').to_string(),
                kind: header.entry_type(),
                size: header.size().unwrap(),
                mtime: header.mtime().unwrap(),
                mode: header.mode().unwrap(),
                pax_mtime,
                raw_name: header.as_ustar().unwrap().name.iter().copied().take_while(|&b| b != 0).collect(),
                data,
            });
        }
        list
    }

    #[tokio::test]
    async fn tar_entries() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.txt");
        std::fs::write(&a, "hello").unwrap();
        let time = UNIX_EPOCH + Duration::new(1_704_164_645, 123_456_700);
        set_mtime(&a, time);
        let b = dir.path().join("b.bin");
        std::fs::write(&b, vec![7u8; 600]).unwrap();
        set_mtime(&b, UNIX_EPOCH + Duration::from_secs(1_700_000_000));
        let long = format!("{}/b.bin", "x".repeat(120));

        let items = vec![TarItem::file(&a, "sub/a.txt"), TarItem::directory("top/"), TarItem::file(&b, &long)];
        let bytes = tar_stream::to_bytes(&items).await;
        // Per entry an extended header block and its data block, the header, the data; two empty blocks at the end.
        assert_eq!(bytes.len(), (2 + 1 + 1) * 512 + (2 + 1) * 512 + (2 + 1 + 2) * 512 + 2 * 512);
        // .NET's extended header name and checksum layout.
        assert!(bytes[..100].starts_with(format!("./PaxHeaders.{}/.", std::process::id()).as_bytes()));
        assert_eq!(&bytes[100..108], b"0000644\0");
        assert_eq!(bytes[155], b' ');
        assert_eq!(bytes[154], 0);
        assert_eq!(&bytes[512..512 + 46], b"18 path=sub/a.txt\n28 mtime=1704164645.1234567\n");

        let list = entries(&bytes);
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].name, "sub/a.txt");
        assert_eq!(list[0].kind, tar::EntryType::Regular);
        assert_eq!(list[0].size, 5);
        assert_eq!(list[0].mtime, 1_704_164_645);
        assert_eq!(list[0].pax_mtime.as_deref(), Some("1704164645.1234567"));
        assert_eq!(list[0].data, b"hello");
        assert_eq!(list[1].name, "top");
        assert_eq!(list[1].kind, tar::EntryType::Directory);
        assert_eq!(list[1].mode, 0o755);
        assert_eq!(list[1].size, 0);
        assert_eq!(list[2].name, long);
        assert_eq!(list[2].raw_name.len(), 100);
        assert_eq!(list[2].size, 600);
        assert_eq!(list[2].mtime, 1_700_000_000);
        assert_eq!(list[2].pax_mtime.as_deref(), Some("1700000000"));
        if cfg!(windows) {
            assert_eq!(list[0].mode, 0o755);
            assert_eq!(list[2].mode, 0o755);
        }
    }

    #[test]
    fn get_assets_folder_maps_one_to_one() {
        let root = tempfile::tempdir().unwrap();
        let g = root.path().join("gamedata");
        for (folder, file) in [("furniture", "chair.hab"), ("config", "FurnitureData.json"), ("c_images/album1584", "ADM.gif"), ("c_images/reception/x", "bg.png")] {
            std::fs::create_dir_all(g.join(folder)).unwrap();
            std::fs::write(g.join(folder).join(file), b"1").unwrap();
        }
        std::fs::create_dir_all(g.join("empty")).unwrap();
        std::fs::create_dir_all(g.join(".hidden")).unwrap();
        std::fs::write(g.join(".hidden/a"), b"1").unwrap();
        let mappings = gamedata_mappings(root.path());
        let targets: Vec<(&str, &str, bool)> = mappings.iter().map(|m| (m.target.as_str(), m.source.as_str(), m.add_only)).collect();
        assert_eq!(
            targets,
            [
                ("c_images/album1584", "gamedata/c_images/album1584", false),
                ("c_images/reception/x", "gamedata/c_images/reception/x", false),
                ("config", "gamedata/config", true),
                ("furniture", "gamedata/furniture", false),
            ]
        );
        let sources = sources(root.path());
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].label, g);
        assert!(super::sources(&root.path().join("nothing")).is_empty());
    }

    #[test]
    fn pax_times() {
        assert_eq!(tar_stream::pax_time(UNIX_EPOCH + Duration::new(5, 100)), "5.0000001");
        assert_eq!(tar_stream::pax_time(UNIX_EPOCH + Duration::new(5, 500_000_000)), "5.5");
        assert_eq!(tar_stream::pax_time(UNIX_EPOCH + Duration::new(5, 99)), "5");
    }

    #[test]
    fn patterns() {
        assert!(matches_pattern("*.hab", "chair.hab"));
        assert!(!matches_pattern("*.hab", "chair.habx"));
        assert!(matches_pattern("badgepart_*.png", "badgepart_base_1.png"));
        assert!(!matches_pattern("badgepart_*.png", "x_badgepart_1.png"));
        assert!(matches_pattern("*", "README"));
        assert!(matches_pattern("a?c", "abc"));
    }

    #[test]
    fn listing() {
        let remote = parse_listing("== 0\na.hab\t10\t1704164645.5\nbad line\n== 3\nb\tx\ty\n== z\nc\t1\t2\n");
        assert_eq!(remote[&0]["a.hab"], (10, 1_704_164_645.5));
        assert_eq!(remote[&3]["b"], (-1, 0.0));
        assert_eq!(remote.len(), 2);
    }

    #[test]
    fn plans_count() {
        let plan = AssetPlan {
            mapping: AssetMapping::new("Furniture", "gamedata/furniture", "furniture", "*"),
            source_path: PathBuf::new(),
            local_count: 3,
            local_bytes: 30,
            new: vec![LocalFile { name: "a".into(), path: PathBuf::new(), size: 10, modified: 0 }],
            changed: vec![LocalFile { name: "b".into(), path: PathBuf::new(), size: 5, modified: 0 }],
        };
        assert_eq!(plan.upload_count(), 2);
        assert_eq!(plan.upload_bytes(), 15);
    }

    #[test]
    fn new_effects_are_added_and_the_hotels_own_stay() {
        let server = r#"{"effects":[{"id":"1","lib":"Dance1","type":"dance","revision":1},{"id":245,"lib":"DuckGod","type":"fx","revision":9},{"id":"900","lib":"MyCustomFx","type":"fx","revision":1}]}"#;
        let habbo = r#"{"effects":[{"id":"1","lib":"Dance1","type":"dance","revision":2},{"id":"245","lib":"DuckGod","type":"fx","revision":74993},{"id":"246","lib":"TestFX246","type":"fx","revision":75628},{"id":"247","lib":"EnchantedBroomstick","type":"fx","revision":75898},{"id":"248","lib":"Spin","type":"fx","revision":75981}]}"#;
        let (merged, added) = GrowingConfig::EffectMap.merge(server, habbo).unwrap();
        assert_eq!(added, ["TestFX246", "EnchantedBroomstick", "Spin"]);
        let merged: serde_json::Value = serde_json::from_str(&merged).unwrap();
        let effects = merged["effects"].as_array().unwrap();
        // The hotel's own entries first and unchanged (revision 1 stays, the custom 900 stays), then Habbo's new ones.
        let ids: Vec<String> = effects.iter().filter_map(id_text).collect();
        assert_eq!(ids, ["1", "245", "900", "246", "247", "248"]);
        assert_eq!(effects[0]["revision"], 1);
        // Run again: nothing more to add.
        let (_, again) = GrowingConfig::EffectMap.merge(&serde_json::to_string(&merged).unwrap(), habbo).unwrap();
        assert!(again.is_empty());
        // Not an effect map: left alone.
        assert!(GrowingConfig::EffectMap.merge("{\"x\":1}", habbo).is_none());
        assert!(GrowingConfig::EffectMap.merge("not json", habbo).is_none());
    }

    /// Habbo's "<class> desc" placeholders are blanked in the server's FurnitureData.json; real descriptions, the
    /// hotel's own texts and every other field stay, a one-line file stays on one line, and a second run finds nothing.
    #[test]
    fn placeholder_descriptions_are_blanked() {
        let on_server = r#"{"roomitemtypes":{"furnitype":[{"id":1,"classname":"wf_act_move_furni_towards","name":"WIRED Effect: Move Furni Towards","description":"wf_act_move_furni_towards desc","offerid":-1},{"id":2,"classname":"throne","name":"Throne","description":"Important for royals"},{"id":5,"classname":"hygge_c27_lamp","name":"hygge_c27_lamp name","description":"A lamp"},{"id":3,"classname":"my_desc","name":"Mine","description":"my_desc desc is mine"}]},"wallitemtypes":{"furnitype":[{"id":4,"classname":"poster*5","name":"Poster","description":"Poster*5 desc"}]}}"#;
        let (text, blanked) = GrowingConfig::FurnitureData.merge(on_server, "").unwrap();
        assert_eq!(blanked, ["wf_act_move_furni_towards", "hygge_c27_lamp", "poster*5"]);
        assert_eq!(text.trim().lines().count(), 1, "stays on one line");
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        let room = &value["roomitemtypes"]["furnitype"];
        assert_eq!(room[0]["description"], "");
        assert_eq!(room[0]["name"], "WIRED Effect: Move Furni Towards");
        assert_eq!(room[0]["offerid"], -1);
        assert_eq!(room[1]["description"], "Important for royals");
        assert_eq!((room[2]["name"].as_str(), room[2]["description"].as_str()), (Some(""), Some("A lamp")));
        assert_eq!(room[3]["description"], "my_desc desc is mine");
        assert_eq!(value["wallitemtypes"]["furnitype"][0]["description"], "");
        assert!(GrowingConfig::FurnitureData.merge(&text, "").unwrap().1.is_empty());
        // An indented file stays indented; a file that is not furnidata is left alone.
        let pretty = serde_json::to_string_pretty(&serde_json::from_str::<serde_json::Value>(on_server).unwrap()).unwrap();
        assert!(GrowingConfig::FurnitureData.merge(&pretty, "").unwrap().0.lines().count() > 10);
        assert!(GrowingConfig::FurnitureData.merge(r#"{"effects":[]}"#, "").is_none());
        assert!(GrowingConfig::FurnitureData.blanks_placeholders() && !GrowingConfig::EffectMap.blanks_placeholders());
    }

    #[test]
    fn new_clothes_are_added_and_the_hotels_own_stay() {
        // FigureMap.json: libraries by id, whatever their casing.
        let server = r#"{"libraries":[{"id":"hh_human_hats","revision":1,"parts":[]},{"id":"My_Custom_Hat","revision":1,"parts":[]}]}"#;
        let habbo = r#"{"libraries":[{"id":"HH_human_hats","revision":9,"parts":[]},{"id":"hat_U_newhat","revision":9,"parts":[{"id":5001,"type":"ha"}]}]}"#;
        let (merged, added) = GrowingConfig::FigureMap.merge(server, habbo).unwrap();
        assert_eq!(added, ["hat_U_newhat"]);
        let merged: serde_json::Value = serde_json::from_str(&merged).unwrap();
        assert_eq!(merged["libraries"].as_array().unwrap().len(), 3);
        assert_eq!(merged["libraries"][0]["revision"], 1, "the hotel's entry stays as it is");

        // FigureData.json: palettes and their colours, set types and their sets.
        let server = r#"{"palettes":[{"id":1,"colors":[{"id":1,"hexCode":"FFFFFF"}]}],
            "setTypes":[{"type":"hr","paletteId":1,"sets":[{"id":100,"sellable":false},{"id":99999,"sellable":true}]}]}"#;
        let habbo = r#"{"palettes":[{"id":1,"colors":[{"id":1,"hexCode":"000000"},{"id":2,"hexCode":"AAAAAA"}]},{"id":7,"colors":[]}],
            "setTypes":[{"type":"hr","paletteId":1,"sets":[{"id":100,"sellable":true},{"id":3331,"sellable":true}]},{"type":"fx","paletteId":1,"sets":[]}]}"#;
        let (merged, added) = GrowingConfig::FigureData.merge(server, habbo).unwrap();
        assert_eq!(added, ["palette 7", "colour 2", "fx (all its sets)", "hr-3331"]);
        let merged: serde_json::Value = serde_json::from_str(&merged).unwrap();
        assert_eq!(merged["palettes"][0]["colors"][0]["hexCode"], "FFFFFF", "the hotel's colour stays");
        let hair = merged["setTypes"][0]["sets"].as_array().unwrap();
        assert_eq!(hair.iter().filter_map(id_text).collect::<Vec<_>>(), ["100", "99999", "3331"]);
        assert_eq!(hair[0]["sellable"], false, "the hotel's own choice stays");
        // Again: nothing more.
        assert!(GrowingConfig::FigureData.merge(&serde_json::to_string(&merged).unwrap(), habbo).unwrap().1.is_empty());
        assert!(GrowingConfig::FigureData.merge(r#"{"palettes":[]}"#, habbo).is_none());
        assert_eq!(short_list(&["a".into(), "b".into(), "c".into()], 2), "a, b and 1 more");
    }
}
