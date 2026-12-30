//! GPU texture cache that evicts textures no longer drawn.
//!
//! egui's default texture loader keeps every texture until exit. This loader
//! sits in front of it, tracks active frame time, frees textures unused for
//! [`KEEP`] seconds, and trims the oldest unused textures above [`BUDGET`]
//! without touching anything drawn in the last [`ON_SCREEN`] second.

use egui::load::{
    BytesLoader, ImagePoll, Loaders, SizedTexture, TextureLoadResult, TextureLoader, TexturePoll,
};
use egui::{Context, SizeHint, TextureHandle, TextureOptions, Vec2};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// Active-use seconds a texture stays after it was last drawn.
const KEEP: f64 = 30.0;
/// Maximum GPU texture bytes before oldest unused entries are evicted.
const BUDGET: usize = 96 * 1024 * 1024;
/// Textures drawn within this many active seconds are protected from eviction.
const ON_SCREEN: f64 = 1.0;

struct Entry {
    handle: TextureHandle,
    size: Vec2,
    bytes: usize,
    used: f64,
}

#[derive(Default)]
struct State {
    cache: HashMap<(String, TextureOptions), Entry>,
    /// Active frame clock, capped per frame so idle windows keep their textures.
    clock: f64,
    last_tick: Option<Instant>,
    last_sweep: f64,
}

#[derive(Default)]
pub struct TextureCache {
    state: Mutex<State>,
}

impl TextureCache {
    const DATA_ID: &str = "steamoxide-texture-cache";

    pub fn install(ctx: &Context) {
        let cache = Arc::new(Self::default());
        ctx.data_mut(|d| d.insert_temp(egui::Id::unique(Self::DATA_ID), cache.clone()));
        ctx.add_texture_loader(cache);
    }

    fn sweep(&self, now: f64, loaders: Option<&Loaders>) -> usize {
        let freed: Vec<String> = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.last_sweep = now;
            let mut freed = Vec::new();
            st.cache.retain(|(uri, _), e| {
                let keep = now - e.used <= KEEP;
                if !keep {
                    freed.push(uri.clone());
                }
                keep
            });
            let mut total: usize = st.cache.values().map(|e| e.bytes).sum();
            if total > BUDGET {
                let mut old: Vec<(f64, (String, TextureOptions), usize)> = st
                    .cache
                    .iter()
                    .filter(|(_, e)| now - e.used > ON_SCREEN)
                    .map(|(k, e)| (e.used, k.clone(), e.bytes))
                    .collect();
                old.sort_by(|a, b| a.0.total_cmp(&b.0));
                for (_, key, bytes) in old {
                    if total <= BUDGET {
                        break;
                    }
                    st.cache.remove(&key);
                    total = total.saturating_sub(bytes);
                    freed.push(key.0);
                }
            }
            if freed.is_empty() {
                return 0;
            }
            let live: HashSet<&str> = st.cache.keys().map(|(u, _)| base(u)).collect();
            let mut out: Vec<String> = freed
                .iter()
                .filter(|u| !live.contains(base(u)))
                .map(|u| base(u).to_string())
                .collect();
            out.extend(freed.iter().cloned());
            out.sort();
            out.dedup();
            out
        };
        let n = freed.len();
        if let Some(loaders) = loaders {
            let image = loaders.image.lock();
            let bytes = loaders.bytes.lock();
            for uri in &freed {
                for l in image.iter() {
                    l.forget(uri);
                }
                for l in bytes.iter() {
                    l.forget(uri);
                }
            }
        }
        n
    }

    fn total_bytes(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .cache
            .values()
            .map(|e| e.bytes)
            .sum()
    }
}

/// Strip blur suffixes, `#sir-fit=...` sizing, and `#<frame>` animation indices.
fn base(uri: &str) -> &str {
    let uri = uri
        .strip_suffix(ui::widgets::BLUR_BOTTOM_SUFFIX)
        .or_else(|| uri.strip_suffix(ui::widgets::BLUR_SUFFIX))
        .unwrap_or(uri);
    if let Some((url, ..)) = ui::widgets::parse_sized(uri) {
        return url;
    }
    match uri.rsplit_once('#') {
        Some((url, frame)) if !frame.is_empty() && frame.bytes().all(|b| b.is_ascii_digit()) => url,
        _ => uri,
    }
}

/// Advance the active clock and periodically evict unused GPU textures.
pub fn tick(ctx: &Context) {
    let Some(cache) =
        ctx.data(|d| d.get_temp::<Arc<TextureCache>>(egui::Id::unique(TextureCache::DATA_ID)))
    else {
        return;
    };
    let now = {
        let mut st = cache.state.lock().unwrap_or_else(|e| e.into_inner());
        let t = Instant::now();
        let dt = st
            .last_tick
            .map(|l| t.duration_since(l).as_secs_f64())
            .unwrap_or(0.0);
        st.last_tick = Some(t);
        st.clock += dt.min(0.25);
        if st.clock - st.last_sweep < 2.0 {
            return;
        }
        st.clock
    };
    let loaders = ctx.loaders();
    cache.sweep(now, Some(&loaders));
}

impl TextureLoader for TextureCache {
    fn id(&self) -> &str {
        egui::generate_loader_id!(TextureCache)
    }

    fn load(
        &self,
        ctx: &Context,
        uri: &str,
        options: TextureOptions,
        size_hint: SizeHint,
    ) -> TextureLoadResult {
        // Leave multi-size SVG icons to egui's default texture loader.
        let path = uri.split(['?', '#']).next().unwrap_or(uri);
        if path.to_ascii_lowercase().ends_with(".svg") {
            return Err(egui::load::LoadError::NotSupported);
        }
        let key = (uri.to_string(), options);
        {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let clock = st.clock;
            if let Some(e) = st.cache.get_mut(&key) {
                e.used = clock;
                return Ok(TexturePoll::Ready {
                    texture: SizedTexture::new(e.handle.id(), e.size),
                });
            }
        }
        match ctx.try_load_image(uri, size_hint)? {
            ImagePoll::Pending { size } => Ok(TexturePoll::Pending { size }),
            ImagePoll::Ready { image } => {
                let size = image.source_size;
                let bytes = image.pixels.len() * 4;
                let handle = ctx.load_texture(uri, image, options);
                if ctx.options(|o| o.reduce_texture_memory) {
                    let loaders = ctx.loaders();
                    loaders.include.forget(uri);
                    for loader in loaders.bytes.lock().iter().rev() {
                        loader.forget(uri);
                    }
                    for loader in loaders.image.lock().iter().rev() {
                        loader.forget(uri);
                    }
                }
                let texture = SizedTexture::new(handle.id(), size);
                let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                let used = st.clock;
                st.cache.insert(
                    key,
                    Entry {
                        handle,
                        size,
                        bytes,
                        used,
                    },
                );
                Ok(TexturePoll::Ready { texture })
            }
        }
    }

    fn forget(&self, uri: &str) {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .cache
            .retain(|(u, _), _| u != uri);
    }

    fn forget_all(&self) {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .cache
            .clear();
    }

    fn byte_size(&self) -> usize {
        self.total_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(cache: &TextureCache, ctx: &Context, uri: &str, side: usize, used: f64) {
        let image = egui::ColorImage::filled([side, side], egui::Color32::RED);
        let handle = ctx.load_texture(uri, image, TextureOptions::default());
        cache.state.lock().unwrap().cache.insert(
            (uri.to_string(), TextureOptions::default()),
            Entry {
                handle,
                size: Vec2::splat(side as f32),
                bytes: side * side * 4,
                used,
            },
        );
    }

    fn kept(cache: &TextureCache) -> Vec<String> {
        let mut v: Vec<String> = cache
            .state
            .lock()
            .unwrap()
            .cache
            .keys()
            .map(|k| k.0.clone())
            .collect();
        v.sort();
        v
    }

    #[test]
    fn frees_pictures_not_drawn_for_a_while() {
        let ctx = Context::default();
        let cache = TextureCache::default();
        put(&cache, &ctx, "https://x/old.jpg", 8, 0.0);
        put(&cache, &ctx, "https://x/new.jpg", 8, 50.0);
        let textures = ctx.tex_manager().read().num_allocated();
        assert_eq!(cache.sweep(60.0, None), 1);
        assert_eq!(kept(&cache), ["https://x/new.jpg"]);
        assert_eq!(ctx.tex_manager().read().num_allocated(), textures - 1);
    }

    #[test]
    fn over_budget_evicts_oldest_not_on_screen() {
        let ctx = Context::default();
        let cache = TextureCache::default();
        // 2048^2 * 4 = 16 MiB each; 8 of them = 128 MiB, over the 96 MiB budget.
        for i in 0..8 {
            put(
                &cache,
                &ctx,
                &format!("https://x/{i:02}.jpg"),
                2048,
                20.0 + i as f64,
            );
        }
        cache.sweep(32.0, None);
        assert!(cache.total_bytes() <= BUDGET);
        let left = kept(&cache);
        assert_eq!(left.len(), 6);
        assert!(!left.contains(&"https://x/00.jpg".to_string()));
        assert!(!left.contains(&"https://x/01.jpg".to_string()));

        // Recently drawn textures stay even when over budget.
        let cache = TextureCache::default();
        for i in 0..8 {
            put(&cache, &ctx, &format!("https://x/{i:02}.jpg"), 2048, 32.0);
        }
        assert_eq!(cache.sweep(32.5, None), 0);
    }

    #[derive(Default)]
    struct Recorder(Mutex<Vec<String>>);

    impl egui::load::ImageLoader for Recorder {
        fn id(&self) -> &str {
            "Recorder"
        }
        fn load(&self, _: &Context, _: &str, _: SizeHint) -> egui::load::ImageLoadResult {
            Err(egui::load::LoadError::NotSupported)
        }
        fn forget(&self, uri: &str) {
            self.0.lock().unwrap().push(uri.to_string());
        }
        fn forget_all(&self) {}
        fn byte_size(&self) -> usize {
            0
        }
    }

    #[test]
    fn an_animation_no_longer_drawn_is_forgotten_whole() {
        let ctx = Context::default();
        let recorder = Arc::new(Recorder::default());
        ctx.add_image_loader(recorder.clone());
        let cache = TextureCache::default();
        put(&cache, &ctx, "https://x/a.gif#0", 4, 0.0);
        put(&cache, &ctx, "https://x/a.gif#1", 4, 0.0);
        put(&cache, &ctx, "https://x/b.gif#0", 4, 0.0);
        put(&cache, &ctx, "https://x/b.gif#1", 4, 59.0);
        cache.sweep(60.0, Some(&ctx.loaders()));
        let forgot = recorder.0.lock().unwrap().clone();
        assert!(forgot.contains(&"https://x/a.gif".to_string()));
        assert!(!forgot.contains(&"https://x/b.gif".to_string()));
        assert_eq!(kept(&cache), ["https://x/b.gif#1"]);
    }

    #[test]
    fn base_strips_frames_sizes_and_blur_suffixes() {
        assert_eq!(base("https://x/a.gif#12"), "https://x/a.gif");
        assert_eq!(base("https://x/a.gif"), "https://x/a.gif");
        assert_eq!(base("https://x/page#top"), "https://x/page#top");
        let sized = ui::widgets::sized_url("https://x/a.jpg", Vec2::new(180.0, 270.0), true);
        assert_eq!(base(&sized), "https://x/a.jpg");
        let blur = format!("{sized}{}", ui::widgets::BLUR_SUFFIX);
        let blur_bottom = format!("{sized}{}", ui::widgets::BLUR_BOTTOM_SUFFIX);
        assert_eq!(base(&blur), "https://x/a.jpg");
        assert_eq!(base(&blur_bottom), "https://x/a.jpg");
    }

    #[test]
    fn separate_contexts_have_isolated_caches() {
        let a = Context::default();
        let b = Context::default();
        TextureCache::install(&a);
        TextureCache::install(&b);
        let ca = a
            .data(|d| d.get_temp::<Arc<TextureCache>>(egui::Id::unique(TextureCache::DATA_ID)))
            .unwrap();
        let cb = b
            .data(|d| d.get_temp::<Arc<TextureCache>>(egui::Id::unique(TextureCache::DATA_ID)))
            .unwrap();
        assert!(!Arc::ptr_eq(&ca, &cb));
        put(&ca, &a, "https://x/only-a.jpg", 4, 1.0);
        assert_eq!(kept(&ca), ["https://x/only-a.jpg"]);
        assert!(kept(&cb).is_empty());
    }
}
