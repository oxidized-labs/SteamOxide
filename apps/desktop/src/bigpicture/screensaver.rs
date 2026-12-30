//! Big Picture's screensaver: after a few minutes without input, a bouncing
//! logo that changes color at every edge (or user pictures in turn), or a
//! slideshow of recent games and screenshots. Any button, key, or mouse move
//! ends it without triggering the underlying UI.

use super::{paint, screens};
use crate::app::SteamApp;
use egui::{
    Align2, Color32, ColorImage, CornerRadius, Event, Rect, TextureHandle, Ui, Vec2, pos2, vec2,
};
use extensions::Action;
use model::AppId;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use ui::widgets as w;

pub const OFF: u8 = 0;
pub const LOGO: u8 = 1;
pub const SLIDESHOW: u8 = 2;
/// Minutes without input to pick from.
pub const MINUTES: [u8; 6] = [1, 3, 5, 10, 15, 30];
/// Maximum number of user pictures that cycle in turn.
pub const PICTURES: usize = 30;

const SIDE: f32 = 230.0;
const STAY: f64 = 10.0;
const FADE: f64 = 1.2;
const GIVE_UP: f64 = 15.0;
const RETRY: f64 = 2.0;
const GAMES: usize = 20;
const SHOTS: usize = 40;
const MEASURED: usize = 12;
const PACED_FROM: f64 = 0.002;

#[derive(Clone, PartialEq, Debug)]
struct Slide {
    game: AppId,
    urls: Vec<String>,
    local_path: Option<PathBuf>,
}

/// Frame pacing while something bounces: redraws every display refresh under
/// vsync, and falls back to a 16 ms timer when frames arrive faster than 500 Hz.
#[derive(Default)]
struct Pace {
    starts: Vec<f64>,
    unpaced: Option<bool>,
}

impl Pace {
    fn next(&mut self, ctx: &egui::Context, now: f64) {
        if self.unpaced(now) {
            ctx.request_repaint_after(Duration::from_millis(16));
        } else {
            ctx.request_repaint();
        }
    }

    fn unpaced(&mut self, now: f64) -> bool {
        if let Some(unpaced) = self.unpaced {
            return unpaced;
        }
        self.starts.push(now);
        if self.starts.len() <= MEASURED {
            return false;
        }
        let mut gaps: Vec<f64> = self.starts.windows(2).map(|w| w[1] - w[0]).collect();
        gaps.sort_by(f64::total_cmp);
        self.starts.clear();
        *self.unpaced.insert(gaps[gaps.len() / 2] < PACED_FROM)
    }
}

#[derive(Default)]
pub struct Screensaver {
    since: Option<f64>,
    kind: u8,
    last_input: f64,
    last_move: f64,
    rested: bool,
    start_now: Option<u8>,
    reading: Arc<Mutex<Option<Vec<ColorImage>>>>,
    own: Option<(Vec<TextureHandle>, f64)>,
    logo_tex: Option<TextureHandle>,
    games: Vec<Slide>,
    shots: Arc<Mutex<Option<Vec<(AppId, PathBuf)>>>>,
    shot_tex: std::collections::HashMap<PathBuf, Option<TextureHandle>>,
    slides: Vec<Slide>,
    next: usize,
    shown: Option<Slide>,
    shown_at: f64,
    coming: Option<(Slide, f64, Option<f64>)>,
    retry_at: f64,
    pace: Pace,
}

impl Screensaver {
    /// True while the screensaver currently covers the screen.
    pub fn is_active(&self) -> bool {
        self.since.is_some()
    }

    /// Start the screensaver immediately without waiting for the idle timeout.
    pub fn show_now(&mut self, kind: u8) {
        self.start_now = Some(kind);
    }

    /// Run the screensaver if due. Returns true when it covers the screen.
    pub fn frame(
        &mut self,
        app: &mut SteamApp,
        ui: &mut Ui,
        actions: &mut Vec<Action>,
        pressed: bool,
        busy: bool,
    ) -> bool {
        let now = ui.input(|i| i.time);
        let front = ui.input(|i| i.viewport().focused) != Some(false);
        let Some(since) = self.since else {
            let start = std::mem::take(&mut self.start_now);
            if pressed
                || busy
                || !front
                || self.last_input == 0.0
                || touched(ui)
                || ui.input(|i| i.pointer.delta() != Vec2::ZERO)
            {
                self.last_input = now;
            }
            let wait = f64::from(app.prefs.bigpicture_saver_minutes.max(1)) * 60.0;
            let due = (now - self.last_input >= wait).then_some(app.prefs.bigpicture_saver);
            if let Some(kind) = start.or(due).filter(|k| *k != OFF) {
                self.begin(app, ui, actions, kind);
            }
            return false;
        };
        let moved = self.moved(now, since, ui.input(|i| i.pointer.delta().length() > 2.0));
        if pressed || busy || !front || moved || touched(ui) {
            ui.painter().rect_filled(ui.max_rect(), 0.0, Color32::BLACK);
            *self = Self {
                last_input: now,
                ..Default::default()
            };
            ui.ctx().request_repaint();
            return true;
        }
        self.paint(app, ui, actions);
        true
    }

    /// Initialize screensaver state in `ui`'s context before calling `paint`.
    pub(crate) fn begin(
        &mut self,
        app: &mut SteamApp,
        ui: &Ui,
        actions: &mut Vec<Action>,
        kind: u8,
    ) {
        if app.prefs.bigpicture_saver_own {
            let side = ui.max_rect().height() / 1080.0 * SIDE * ui.ctx().pixels_per_point();
            self.read_own(app.prefs.bigpicture_saver_pictures.clone(), side);
        }
        self.start(app, actions, kind, ui.input(|i| i.time));
    }

    /// Paint the active screensaver across `ui`.
    pub(crate) fn paint(&mut self, app: &mut SteamApp, ui: &mut Ui, actions: &mut Vec<Action>) {
        let now = ui.input(|i| i.time);
        let since = self.since.unwrap_or(now);
        let screen = ui.max_rect();
        ui.painter().rect_filled(screen, 0.0, Color32::BLACK);
        ui.ctx().set_cursor_icon(egui::CursorIcon::None);
        let fade = ((now - since) as f32).clamp(0.0, 1.0);
        if self.kind != SLIDESHOW || self.shown.is_none() {
            let read = self
                .reading
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take();
            if let Some(images) = read {
                let textures = images
                    .into_iter()
                    .map(|i| {
                        ui.ctx()
                            .load_texture("screensaver", i, egui::TextureOptions::LINEAR)
                    })
                    .collect();
                self.own = Some((textures, now));
            }
            match &self.own {
                _ if !app.prefs.bigpicture_saver_own => {
                    let tex = self.logo_tex.get_or_insert_with(|| {
                        let sz = 256u32;
                        let rgba = ui::brand::icon_rgba(sz);
                        let img = ColorImage::from_rgba_unmultiplied([sz as usize; 2], &rgba);
                        ui.ctx()
                            .load_texture("screensaver-logo", img, egui::TextureOptions::LINEAR)
                    });
                    logo(ui, screen, tex, now - since, fade);
                }
                Some((own, _)) if own.is_empty() => {
                    let tex = self.logo_tex.get_or_insert_with(|| {
                        let sz = 256u32;
                        let rgba = ui::brand::icon_rgba(sz);
                        let img = ColorImage::from_rgba_unmultiplied([sz as usize; 2], &rgba);
                        ui.ctx()
                            .load_texture("screensaver-logo", img, egui::TextureOptions::LINEAR)
                    });
                    logo(ui, screen, tex, now - since, fade);
                }
                Some((own, at)) => {
                    pictures(
                        ui,
                        screen,
                        own,
                        now - since,
                        ((now - at) as f32).clamp(0.0, 1.0),
                    );
                }
                None => {}
            }
            self.pace.next(ui.ctx(), now);
        }
        if self.kind == SLIDESHOW {
            self.slideshow(app, ui, actions, now);
        }
    }

    /// Ignores residual pointer drift right after starting until the mouse rests.
    fn moved(&mut self, now: f64, since: f64, moving: bool) -> bool {
        if !moving {
            self.rested |= now - self.last_move.max(since) > 0.5;
            return false;
        }
        self.last_move = now;
        self.rested || now - since > 3.0
    }

    fn read_own(&mut self, files: Vec<PathBuf>, side: f32) {
        self.reading = Arc::default();
        let slot = self.reading.clone();
        let max_side = (side * 1.5).clamp(64.0, 2048.0) as u32;
        std::thread::spawn(move || {
            let mut images = Vec::with_capacity(files.len().min(PICTURES));
            for file in files.iter().take(PICTURES) {
                if Arc::strong_count(&slot) == 1 {
                    return;
                }
                if let Some(img) = decode_within(file, max_side) {
                    images.push(trimmed(img));
                }
            }
            *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(images);
        });
    }

    fn start(&mut self, app: &mut SteamApp, actions: &mut Vec<Action>, kind: u8, now: f64) {
        (self.since, self.kind) = (Some(now), kind);
        if kind != SLIDESHOW {
            return;
        }
        let recent = screens::recent_games(app);
        let recent = screens::with_library(app, actions, |lib, _| {
            recent
                .into_iter()
                .filter(|g| !lib.is_hidden(g.0))
                .take(GAMES)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
        self.games = recent
            .into_iter()
            .map(|(game, ..)| Slide {
                game,
                urls: vec![model::art::hero(game), model::art::header(game)],
                local_path: None,
            })
            .collect();
        self.slides = self.games.clone();
        if crate::app::demo() {
            return;
        }
        self.shots = Arc::default();
        let slot = self.shots.clone();
        std::thread::spawn(move || {
            let list: Vec<(AppId, PathBuf)> = client::ingame::list_all_screenshots()
                .into_iter()
                .take(SHOTS)
                .map(|(app_id, s)| (app_id, s.path))
                .collect();
            *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(list);
        });
    }

    fn slideshow(&mut self, app: &mut SteamApp, ui: &mut Ui, actions: &mut Vec<Action>, now: f64) {
        let shots = self.shots.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(list) = shots {
            let shots = screens::with_library(app, actions, |lib, _| {
                list.into_iter()
                    .filter(|(game, _)| !lib.is_hidden(*game))
                    .map(|(game, path)| Slide {
                        game,
                        urls: Vec::new(),
                        local_path: Some(path),
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
            self.slides = mixed(&self.games, shots);
        }
        if self.coming.is_none()
            && now >= self.retry_at
            && (self.shown.is_none() || now - self.shown_at >= STAY)
        {
            match self.pick(app, actions) {
                Some(s) => self.coming = Some((s, now, None)),
                None => self.retry_at = now + RETRY,
            }
        }
        let screen = ui.max_rect();
        if let Some(s) = &self.shown {
            draw(ui, app, screen, s, 1.0, &mut self.shot_tex);
        }
        let mut wait = if self.shown.is_some() {
            (STAY - (now - self.shown_at))
                .max(self.retry_at - now)
                .clamp(0.05, STAY)
        } else {
            0.05
        };
        if let Some((slide, asked, ready)) = &mut self.coming {
            let e = ready.map_or(0.0, |at| (now - at) / FADE);
            if draw(ui, app, screen, slide, e as f32, &mut self.shot_tex) && ready.is_none() {
                *ready = Some(now);
            }
            wait = if ready.is_some() { 0.016 } else { 0.1 };
            if e >= 1.0 {
                (self.shown, self.shown_at, self.coming) = (Some(slide.clone()), now, None);
                wait = STAY;
            } else if ready.is_none()
                && (now - *asked > GIVE_UP
                    || (slide.local_path.is_none()
                        && slide
                            .urls
                            .iter()
                            .all(|u| w::image_state(ui, u) == w::ImageState::Missing))
                    || slide
                        .local_path
                        .as_ref()
                        .is_some_and(|p| matches!(self.shot_tex.get(p), Some(None))))
            {
                self.coming = None;
            }
        }
        ui.ctx().request_repaint_after(Duration::from_secs_f64(wait));
    }

    fn pick(&mut self, app: &mut SteamApp, actions: &mut Vec<Action>) -> Option<Slide> {
        let n = self.slides.len();
        if n == 0 {
            return None;
        }
        let allowed = screens::with_store(app, actions, |store, _| {
            self.slides
                .iter()
                .map(|s| store.shown(s.game).unwrap_or(true))
                .collect::<Vec<_>>()
        })?;
        let at = (0..n)
            .map(|i| (self.next + i) % n)
            .find(|i| allowed[*i] && self.shown.as_ref() != Some(&self.slides[*i]))?;
        self.next = at + 1;
        Some(self.slides[at].clone())
    }
}

fn file_uri(path: &Path) -> String {
    let s = path.to_string_lossy().replace('\\', "/");
    if s.starts_with('/') {
        format!("file://{s}")
    } else {
        format!("file:///{s}")
    }
}

fn decode_within(path: &Path, max_side: u32) -> Option<ColorImage> {
    let img = image::open(path).ok()?;
    let (w, h) = (img.width(), img.height());
    let img = if w.max(h) > max_side {
        img.resize(max_side, max_side, image::imageops::FilterType::Triangle)
    } else {
        img
    };
    let rgba = img.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    Some(ColorImage::from_rgba_unmultiplied(size, rgba.as_raw()))
}

fn touched(ui: &Ui) -> bool {
    ui.input(|i| {
        i.events.iter().any(|e| {
            matches!(
                e,
                Event::Key { pressed: true, .. }
                    | Event::PointerButton { pressed: true, .. }
                    | Event::MouseWheel { .. }
                    | Event::Touch { .. }
                    | Event::Text(_)
            )
        })
    })
}

fn mixed(games: &[Slide], shots: Vec<Slide>) -> Vec<Slide> {
    let mut out = Vec::with_capacity(games.len() + shots.len());
    let (mut games, mut shots) = (games.iter().cloned(), shots.into_iter());
    loop {
        let (g, s) = (games.next(), shots.next());
        if g.is_none() && s.is_none() {
            return out;
        }
        out.extend(g);
        out.extend(s);
    }
}

fn draw(
    ui: &mut Ui,
    app: &SteamApp,
    screen: Rect,
    slide: &Slide,
    opacity: f32,
    shot_tex: &mut std::collections::HashMap<PathBuf, Option<TextureHandle>>,
) -> bool {
    let c = paint::faded(ui, screen, super::focus::ease(opacity));
    let drawn = if let Some(path) = &slide.local_path {
        let entry = shot_tex.entry(path.clone()).or_insert_with(|| {
            let img = decode_within(path, 1920)?;
            Some(c.ctx().load_texture(
                format!("saver-shot-{}", path.display()),
                img,
                egui::TextureOptions::LINEAR,
            ))
        });
        if let Some(tex) = entry {
            let uv = cover_uv(tex.size_vec2(), screen.size());
            egui::Image::from_texture(&*tex)
                .uv(uv)
                .paint_at(&c, screen);
            true
        } else {
            false
        }
    } else {
        let urls: Vec<&str> = slide.urls.iter().map(String::as_str).collect();
        w::paint_cover_first(&c, screen, &urls, CornerRadius::ZERO)
    };
    if !drawn {
        return false;
    }
    if let Some(name) = app.state.app_name(slide.game) {
        let s = screen.height() / 1080.0;
        let bottom = Rect::from_min_max(pos2(screen.left(), screen.bottom() - 220.0 * s), screen.max);
        w::gradient(
            c.painter(),
            bottom,
            Color32::TRANSPARENT,
            Color32::from_black_alpha(190),
            false,
        );
        paint::line(
            c.painter(),
            pos2(screen.left() + 80.0 * s, screen.bottom() - 70.0 * s),
            Align2::LEFT_CENTER,
            name,
            w::font_semibold(34.0 * s),
            Color32::WHITE,
            screen.width() * 0.6,
        );
    }
    true
}

fn cover_uv(img: Vec2, dst: Vec2) -> Rect {
    if img.x <= 0.0 || img.y <= 0.0 || dst.x <= 0.0 || dst.y <= 0.0 {
        return Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    }
    let img_ar = img.x / img.y;
    let dst_ar = dst.x / dst.y;
    if img_ar > dst_ar {
        let w = (dst_ar / img_ar).clamp(0.0, 1.0);
        let x0 = (1.0 - w) * 0.5;
        Rect::from_min_max(pos2(x0, 0.0), pos2(x0 + w, 1.0))
    } else {
        let h = (img_ar / dst_ar).clamp(0.0, 1.0);
        let y0 = (1.0 - h) * 0.5;
        Rect::from_min_max(pos2(0.0, y0), pos2(1.0, y0 + h))
    }
}

fn bounce(distance: f64, room: f64) -> (f64, u64) {
    if room <= 0.0 {
        return (0.0, 0);
    }
    let (turns, at) = ((distance / room).floor(), distance.rem_euclid(room));
    (
        if (turns as u64).is_multiple_of(2) {
            at
        } else {
            room - at
        },
        turns as u64,
    )
}

fn bouncing(screen: Rect, size: Vec2, time: f64) -> (Rect, u64) {
    let s = f64::from(screen.height()) / 1080.0;
    let (x, turns_x) = bounce((200.0 + time * 170.0) * s, f64::from(screen.width() - size.x));
    let (y, turns_y) = bounce((330.0 + time * 130.0) * s, f64::from(screen.height() - size.y));
    (
        Rect::from_min_size(screen.min + vec2(x as f32, y as f32), size),
        turns_x + turns_y,
    )
}

fn trimmed(picture: ColorImage) -> ColorImage {
    let [w, h] = picture.size;
    let seen = |x: usize, y: usize| picture.pixels[y * w + x].a() > 8;
    let Some(top) = (0..h).find(|y| (0..w).any(|x| seen(x, *y))) else {
        return picture;
    };
    let bottom = (top..h)
        .rev()
        .find(|y| (0..w).any(|x| seen(x, *y)))
        .unwrap_or(top);
    let left = (0..w)
        .find(|x| (top..=bottom).any(|y| seen(*x, y)))
        .unwrap_or(0);
    let right = (left..w)
        .rev()
        .find(|x| (top..=bottom).any(|y| seen(*x, y)))
        .unwrap_or(left);
    if (left, top, right + 1, bottom + 1) == (0, 0, w, h) {
        return picture;
    }
    picture.region_by_pixels([left, top], [right + 1 - left, bottom + 1 - top])
}

fn fitted(picture: Vec2, side: f32) -> Vec2 {
    let ratio = if picture.x > 0.0 && picture.y > 0.0 {
        picture.x / picture.y
    } else {
        1.0
    };
    let size = vec2(side * ratio.sqrt(), side / ratio.sqrt());
    size * (side * 1.5 / size.max_elem()).min(1.0)
}

fn pictures(ui: &mut Ui, screen: Rect, own: &[TextureHandle], time: f64, fade: f32) {
    let side = screen.height() / 1080.0 * SIDE;
    let room = own
        .iter()
        .map(|t| fitted(t.size_vec2(), side))
        .fold(Vec2::ZERO, Vec2::max);
    let (rect, turns) = bouncing(screen, room, time);
    let picture = &own[(turns % own.len() as u64) as usize];
    let c = paint::faded(ui, screen, fade);
    egui::Image::from_texture(picture).paint_at(
        &c,
        Rect::from_center_size(rect.center(), fitted(picture.size_vec2(), side)),
    );
}

fn logo(ui: &mut Ui, screen: Rect, texture: &TextureHandle, time: f64, fade: f32) {
    let (rect, turns) = bouncing(screen, Vec2::splat(screen.height() / 1080.0 * SIDE), time);
    let hue = (0.75 + turns as f32 * 0.618_034).fract();
    let tint = Color32::from(egui::ecolor::Hsva::new(hue, 0.55, 1.0, 1.0));
    let c = paint::faded(ui, screen, fade);
    egui::Image::from_texture(texture)
        .tint(tint)
        .paint_at(&c, rect);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn move_before_rest_does_not_dismiss_screensaver() {
        let mut s = Screensaver::default();
        assert!(!s.moved(10.1, 10.0, true));
        assert!(!s.moved(10.4, 10.0, false));
        assert!(!s.moved(10.5, 10.0, true));
        assert!(!s.moved(11.2, 10.0, false));
        assert!(s.moved(11.3, 10.0, true));
        let mut s = Screensaver::default();
        assert!(!s.moved(12.9, 10.0, true));
        assert!(s.moved(13.1, 10.0, true));
    }

    #[test]
    fn pace_uses_vsync_unless_frames_are_unpaced() {
        let mut pace = Pace::default();
        assert!((0..100).all(|i| !pace.unpaced(f64::from(i) / 60.0)));
        let mut pace = Pace::default();
        let unpaced: Vec<bool> = (0..20).map(|i| pace.unpaced(f64::from(i) * 0.0004)).collect();
        assert!(
            unpaced[..MEASURED].iter().all(|u| !u) && unpaced[MEASURED..].iter().all(|u| *u)
        );
    }

    #[test]
    fn bounce_stays_in_bounds_and_turns_at_edges() {
        assert_eq!(bounce(30.0, 100.0), (30.0, 0));
        assert_eq!(bounce(130.0, 100.0), (70.0, 1));
        assert_eq!(bounce(230.0, 100.0), (30.0, 2));
        assert_eq!(bounce(30.0, 0.0), (0.0, 0));
        for i in 0..5_000 {
            let at = 1_000_000.0 + f64::from(i) * 2.7;
            let (a, b) = (bounce(at, 811.3).0, bounce(at + 2.7, 811.3).0);
            assert!((0.0..=811.3).contains(&a) && (a - b).abs() <= 2.7 + 1e-6);
        }
    }

    #[test]
    fn fitted_preserves_area_and_clamps_extreme_aspect() {
        assert_eq!(fitted(vec2(512.0, 512.0), 200.0), vec2(200.0, 200.0));
        let wide = fitted(vec2(400.0, 200.0), 200.0);
        assert!((wide.x / wide.y - 2.0).abs() < 1e-3 && (wide.x * wide.y - 40_000.0).abs() < 1.0);
        let banner = fitted(vec2(4000.0, 100.0), 200.0);
        assert!((banner.x - 300.0).abs() < 1e-3 && (banner.y - 7.5).abs() < 1e-3);
        assert_eq!(fitted(Vec2::ZERO, 200.0), vec2(200.0, 200.0));
    }

    #[test]
    fn trimmed_cuts_transparent_margins() {
        let mut picture = ColorImage::filled([8, 6], Color32::TRANSPARENT);
        assert_eq!(trimmed(picture.clone()).size, [8, 6]);
        picture.pixels[2 * 8 + 3] = Color32::WHITE;
        picture.pixels[4 * 8 + 5] = Color32::RED;
        let cut = trimmed(picture);
        assert_eq!(cut.size, [3, 3]);
        assert_eq!((cut.pixels[0], cut.pixels[8]), (Color32::WHITE, Color32::RED));
    }

    #[test]
    fn mixed_alternates_games_and_screenshots() {
        let slide = |game| Slide {
            game,
            urls: Vec::new(),
            local_path: None,
        };
        let order: Vec<AppId> = mixed(&[slide(1), slide(2), slide(3)], vec![slide(11)])
            .iter()
            .map(|s| s.game)
            .collect();
        assert_eq!(order, [1, 11, 2, 3]);
        assert!(mixed(&[], Vec::new()).is_empty());
    }
}
