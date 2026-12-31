//! Loads images (furni icons, catalogue images) in the background: reading and decoding happen on a few worker
//! threads, never in the frame, and the last asked comes first, so what is on screen now shows before what was
//! scrolled past. A frame asks with [`ImageLoader::get`] and draws a placeholder until the texture is there.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};

use eframe::egui;

/// Where an image comes from: the first of these files that exists, or bytes already in memory (fetched from the
/// server).
pub enum Source {
    Files(Vec<PathBuf>),
    Bytes(Arc<Vec<u8>>),
}

/// How far an image is.
#[derive(Clone, PartialEq)]
pub enum State {
    /// Not asked for yet.
    Unknown,
    Pending,
    Ready(egui::TextureHandle),
    /// No file of it exists, or it is not an image.
    Missing,
}

struct Job {
    key: String,
    source: Source,
}

struct Done {
    key: String,
    image: Option<egui::ColorImage>,
}

#[derive(Default)]
struct Queue {
    jobs: VecDeque<Job>,
    done: Vec<Done>,
    ctx: Option<egui::Context>,
}

/// The waiting jobs beyond which the oldest are dropped: they were asked for frames ago and are likely off screen
/// now; asked again, they come back.
const MAX_WAITING: usize = 256;
const WORKERS: usize = 4;

/// The images kept at most: past it, those not asked for the longest are dropped (down to [`KEEP_AFTER_TRIM`]), so
/// scrolling through thousands of catalogue images does not keep them all in memory. Asked again, they load again.
const MAX_KEPT: usize = 1500;
const KEEP_AFTER_TRIM: usize = 1200;

/// A loaded image (None: missing) and the frame it was last asked for.
struct Loaded {
    texture: Option<egui::TextureHandle>,
    used: std::cell::Cell<u64>,
}

pub struct ImageLoader {
    shared: Arc<(Mutex<Queue>, Condvar)>,
    loaded: HashMap<String, Loaded>,
    pending: HashSet<String>,
    /// The frame being drawn (set by [`ImageLoader::poll`]).
    frame: u64,
}

impl Default for ImageLoader {
    fn default() -> Self {
        Self::new()
    }
}

fn decode(bytes: &[u8]) -> Option<egui::ColorImage> {
    let image = image::load_from_memory(bytes).ok()?.to_rgba8();
    Some(egui::ColorImage::from_rgba_unmultiplied([image.width() as usize, image.height() as usize], image.as_raw()))
}

fn work(job: Job) -> Option<egui::ColorImage> {
    match job.source {
        Source::Files(paths) => paths.iter().find_map(|path| std::fs::read(path).ok()).and_then(|bytes| decode(&bytes)),
        Source::Bytes(bytes) => decode(&bytes),
    }
}

impl ImageLoader {
    pub fn new() -> Self {
        let shared: Arc<(Mutex<Queue>, Condvar)> = Arc::default();
        for i in 0..WORKERS {
            let shared = shared.clone();
            let _ = std::thread::Builder::new().name(format!("image-loader-{i}")).spawn(move || loop {
                let job = {
                    let (lock, signal) = &*shared;
                    let mut queue = lock.lock().unwrap();
                    loop {
                        // Newest first: what is on screen now.
                        if let Some(job) = queue.jobs.pop_back() {
                            break job;
                        }
                        queue = signal.wait(queue).unwrap();
                    }
                };
                let key = job.key.clone();
                let image = work(job);
                let (lock, _) = &*shared;
                let mut queue = lock.lock().unwrap();
                queue.done.push(Done { key, image });
                if let Some(ctx) = &queue.ctx {
                    ctx.request_repaint();
                }
            });
        }
        ImageLoader { shared, loaded: HashMap::new(), pending: HashSet::new(), frame: 0 }
    }

    /// Takes the images the workers finished into textures. Call once per frame, before drawing.
    pub fn poll(&mut self, ctx: &egui::Context) {
        self.frame = ctx.cumulative_pass_nr();
        let (done, dropped) = {
            let (lock, _) = &*self.shared;
            let mut queue = lock.lock().unwrap();
            if queue.ctx.is_none() {
                queue.ctx = Some(ctx.clone());
            }
            let mut dropped = Vec::new();
            while queue.jobs.len() > MAX_WAITING {
                if let Some(job) = queue.jobs.pop_front() {
                    dropped.push(job.key);
                }
            }
            (std::mem::take(&mut queue.done), dropped)
        };
        for key in dropped {
            self.pending.remove(&key);
        }
        for Done { key, image } in done {
            self.pending.remove(&key);
            // Pixel art: no smoothing when it is drawn larger.
            let texture = image.map(|image| ctx.load_texture(&key, image, egui::TextureOptions::NEAREST));
            self.loaded.insert(key, Loaded { texture, used: std::cell::Cell::new(self.frame) });
        }
        self.trim();
    }

    /// Drops the images not asked for the longest when more than [`MAX_KEPT`] are kept; never one asked in the last
    /// few frames (it is on screen).
    fn trim(&mut self) {
        if self.loaded.len() <= MAX_KEPT {
            return;
        }
        let recent = self.frame.saturating_sub(3);
        let mut by_age: Vec<(u64, String)> = self.loaded.iter().filter(|(_, l)| l.used.get() < recent).map(|(k, l)| (l.used.get(), k.clone())).collect();
        by_age.sort_unstable();
        let excess = self.loaded.len() - KEEP_AFTER_TRIM;
        for (_, key) in by_age.into_iter().take(excess) {
            self.loaded.remove(&key);
        }
    }

    pub fn state(&self, key: &str) -> State {
        if let Some(loaded) = self.loaded.get(key) {
            loaded.used.set(self.frame);
        }
        match self.loaded.get(key).map(|l| &l.texture) {
            Some(Some(texture)) => State::Ready(texture.clone()),
            Some(None) => State::Missing,
            None if self.pending.contains(key) => State::Pending,
            None => State::Unknown,
        }
    }

    /// The texture of `key` when it is loaded; otherwise asks for it (once) from `source` and returns None.
    pub fn get(&mut self, key: &str, source: impl FnOnce() -> Source) -> Option<egui::TextureHandle> {
        match self.state(key) {
            State::Ready(texture) => Some(texture),
            State::Pending | State::Missing => None,
            State::Unknown => {
                self.request(key, source());
                None
            }
        }
    }

    fn request(&mut self, key: &str, source: Source) {
        self.pending.insert(key.to_string());
        let (lock, signal) = &*self.shared;
        lock.lock().unwrap().jobs.push_back(Job { key: key.to_string(), source });
        signal.notify_one();
    }

    /// Forgets the images whose key starts with `prefix`, and those of them still waiting to be read.
    pub fn forget(&mut self, prefix: &str) {
        self.loaded.retain(|key, _| !key.starts_with(prefix));
        self.pending.retain(|key| !key.starts_with(prefix));
        self.shared.0.lock().unwrap().jobs.retain(|job| !job.key.starts_with(prefix));
    }

    /// Forgets every image (changed files are read again).
    pub fn clear(&mut self) {
        self.loaded.clear();
        self.pending.clear();
        self.shared.0.lock().unwrap().jobs.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_images_not_asked_for_longest_are_dropped_past_the_limit() {
        let mut loader = ImageLoader::new();
        for i in 0..MAX_KEPT + 10 {
            loader.loaded.insert(format!("old{i}"), Loaded { texture: None, used: std::cell::Cell::new(i as u64) });
        }
        loader.frame = 10_000;
        // Asked for now: kept whatever its age.
        loader.state("old0");
        loader.trim();
        assert_eq!(loader.loaded.len(), KEEP_AFTER_TRIM);
        assert!(loader.loaded.contains_key("old0"), "on screen");
        assert!(!loader.loaded.contains_key("old1"), "the oldest go first");
        assert!(loader.loaded.contains_key(&format!("old{}", MAX_KEPT + 9)), "the newest stay");
    }

    fn wait(loader: &mut ImageLoader, ctx: &egui::Context, key: &str) -> State {
        for _ in 0..200 {
            loader.poll(ctx);
            let state = loader.state(key);
            if state != State::Pending {
                return state;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        loader.state(key)
    }

    #[test]
    fn images_load_in_the_background() {
        let folder = std::env::temp_dir().join(format!("aio-image-loader-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("dot.png");
        image::RgbaImage::from_pixel(3, 2, image::Rgba([255, 0, 0, 255])).save(&file).unwrap();
        let ctx = egui::Context::default();
        let mut loader = ImageLoader::new();
        assert!(loader.get("dot", || Source::Files(vec![folder.join("missing.png"), file.clone()])).is_none(), "never in the frame");
        assert!(loader.state("dot") == State::Pending);
        match wait(&mut loader, &ctx, "dot") {
            State::Ready(texture) => assert_eq!(texture.size(), [3, 2]),
            _ => panic!("not loaded"),
        }
        assert!(loader.get("dot", || panic!("asked twice")).is_some());
        loader.get("none", || Source::Files(vec![folder.join("missing.png")]));
        assert!(wait(&mut loader, &ctx, "none") == State::Missing);
        loader.get("bytes", || Source::Bytes(Arc::new(b"not an image".to_vec())));
        assert!(wait(&mut loader, &ctx, "bytes") == State::Missing);
        let _ = std::fs::remove_dir_all(&folder);
    }
}
