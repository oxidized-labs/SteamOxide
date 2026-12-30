//! Shows Big Picture's screensaver over an idle foreground game.
//!
//! When the game draws SteamOxide's in-game overlay, the screensaver renders
//! inside the game process so it works in exclusive fullscreen too. Otherwise
//! it opens an undecorated always-on-top window without stealing focus.

use super::idle::Watch;
use super::screensaver::{self, Screensaver};
use crate::app::SteamApp;
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct OverGame {
    watch: Option<Watch>,
    saver: Screensaver,
    on: Option<On>,
}

struct On {
    started: Instant,
    inside: bool,
    began: bool,
    muted: Vec<String>,
}

impl Drop for On {
    fn drop(&mut self) {
        sound::unmute(&self.muted);
    }
}

fn woke(idle: Duration, on: &On) -> bool {
    idle < on.started.elapsed()
}

impl OverGame {
    /// True while the screensaver is drawn inside the game overlay.
    pub fn inside(&self) -> bool {
        self.on.as_ref().is_some_and(|on| on.inside)
    }

    fn stop(&mut self) {
        (self.on, self.saver) = (None, Screensaver::default());
    }

    fn ended(&mut self) -> Option<bool> {
        let woke = woke(self.watch.as_ref()?.idle(), self.on.as_ref()?);
        if woke {
            self.stop();
        }
        Some(woke)
    }

    fn update(&mut self, app: &SteamApp) {
        let p = &app.prefs;
        let wanted = app.bigpicture.active
            && p.bigpicture_saver != screensaver::OFF
            && p.bigpicture_saver_games
            && app.overlay.game.is_some();
        if !wanted {
            *self = Self::default();
            return;
        }
        let idle = self.watch.get_or_insert_with(Watch::new).idle();
        if let Some(on) = self.on.as_ref() {
            let conn_lost = on.inside && app.overlay.ingame.is_none();
            if conn_lost
                || !app.overlay.game_front
                || app.overlay.open
                || self.ended() == Some(true)
            {
                self.stop();
            }
            return;
        }
        let wait = Duration::from_secs(u64::from(p.bigpicture_saver_minutes.max(1)) * 60);
        if !app.overlay.game_front || app.overlay.open || idle < wait {
            return;
        }
        let inside = app.overlay.ingame.is_some();
        let pid = app.overlay.ingame.as_ref().map(|s| s.conn.pid);
        let muted = if p.bigpicture_saver_mute {
            sound::mute(pid)
        } else {
            Vec::new()
        };
        self.on = Some(On {
            started: Instant::now(),
            inside,
            began: false,
            muted,
        });
    }

    fn draw(&mut self, app: &mut SteamApp, ui: &mut egui::Ui) {
        let Some(on) = self.on.as_mut() else {
            return;
        };
        let mut actions = Vec::new();
        if !on.began {
            on.began = true;
            self.saver
                .begin(app, ui, &mut actions, app.prefs.bigpicture_saver);
        }
        self.saver.paint(app, ui, &mut actions);
        app.overlay.pending.append(&mut actions);
    }
}

/// Update over-game screensaver lifecycle state (safe to run from `App::logic`).
pub fn update(app: &mut SteamApp, ctx: &egui::Context) {
    let was_standalone = app
        .bigpicture
        .over_game
        .on
        .as_ref()
        .is_some_and(|on| !on.inside);
    let was_inside = app.bigpicture.over_game.inside();
    let mut og = std::mem::take(&mut app.bigpicture.over_game);
    og.update(app);
    let now_standalone = og.on.as_ref().is_some_and(|on| !on.inside);
    let now_inside = og.inside();
    app.bigpicture.over_game = og;
    if was_standalone != now_standalone || now_standalone {
        ctx.request_repaint_of(egui::ViewportId::ROOT);
    }
    if was_inside != now_inside || now_inside {
        crate::ingame::wake(ctx, Duration::ZERO);
    }
}

/// Show the standalone screensaver viewport when active and not drawn inside the game.
pub fn show_window(app: &mut SteamApp, ctx: &egui::Context) {
    let show_window = app
        .bigpicture
        .over_game
        .on
        .as_ref()
        .is_some_and(|on| !on.inside);
    if show_window {
        let vp = egui::ViewportId::from_hash_of("steamoxide-over-game-saver");
        let builder = egui::ViewportBuilder::default()
            .with_title(i18n::t!("SteamOxide screensaver"))
            .with_decorations(false)
            .with_always_on_top()
            .with_fullscreen(true)
            .with_active(false);
        ctx.show_viewport_immediate(vp, builder, |ui, _| {
            let mut og = std::mem::take(&mut app.bigpicture.over_game);
            if og.ended() == Some(false) {
                egui::CentralPanel::default()
                    .frame(egui::Frame::new().fill(egui::Color32::BLACK))
                    .show(ui, |ui| og.draw(app, ui));
            }
            app.bigpicture.over_game = og;
        });
    }
}

/// Draw the screensaver inside the game's overlay frame.
pub fn in_game(app: &mut SteamApp, ui: &mut egui::Ui) {
    let mut og = std::mem::take(&mut app.bigpicture.over_game);
    if og.ended() == Some(false) {
        let layer = egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("over-game-saver"));
        let mut top = ui.new_child(
            egui::UiBuilder::new()
                .layer_id(layer)
                .max_rect(ui.max_rect()),
        );
        og.draw(app, &mut top);
    } else {
        ui.ctx().request_repaint();
    }
    app.bigpicture.over_game = og;
}

mod sound {
    #[cfg(target_os = "linux")]
    pub fn mute(pid: Option<u32>) -> Vec<String> {
        let Some(target_pid) = pid.filter(|&p| p != 0) else {
            return Vec::new();
        };
        let Ok(out) = std::process::Command::new("pactl")
            .args(["list", "sink-inputs"])
            .output()
        else {
            return Vec::new();
        };
        if !out.status.success() {
            return Vec::new();
        }
        let text = String::from_utf8_lossy(&out.stdout);
        let pid_str = target_pid.to_string();
        let mut muted = Vec::new();
        let mut cur_id: Option<String> = None;
        let mut is_muted = false;
        let mut pid_match = false;
        let flush =
            |id: &Option<String>, is_muted: bool, pid_match: bool, out: &mut Vec<String>| {
                if let Some(id) = id
                    && pid_match
                    && !is_muted
                {
                    let ok = std::process::Command::new("pactl")
                        .args(["set-sink-input-mute", id, "1"])
                        .status()
                        .is_ok_and(|s| s.success());
                    if ok {
                        out.push(id.clone());
                    }
                }
            };
        for line in text.lines() {
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("Sink Input #") {
                flush(&cur_id, is_muted, pid_match, &mut muted);
                cur_id = Some(rest.trim().to_string());
                is_muted = false;
                pid_match = false;
            } else if trimmed == "Mute: yes" {
                is_muted = true;
            } else if let Some(val) = trimmed.strip_prefix("application.process.id = ")
                && val.trim_matches('"') == pid_str
            {
                pid_match = true;
            }
        }
        flush(&cur_id, is_muted, pid_match, &mut muted);
        muted
    }

    #[cfg(target_os = "linux")]
    pub fn unmute(ids: &[String]) {
        for id in ids {
            let _ = std::process::Command::new("pactl")
                .args(["set-sink-input-mute", id, "0"])
                .status();
        }
    }

    #[cfg(not(target_os = "linux"))]
    pub fn mute(_pid: Option<u32>) -> Vec<String> {
        Vec::new()
    }

    #[cfg(not(target_os = "linux"))]
    pub fn unmute(_ids: &[String]) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_since_start_ends_screensaver() {
        let on = On {
            started: Instant::now() - Duration::from_secs(30),
            inside: true,
            began: false,
            muted: Vec::new(),
        };
        assert!(!woke(Duration::from_secs(330), &on));
        assert!(woke(Duration::from_secs(2), &on));
    }
}
