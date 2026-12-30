//! Tracks time since the last keyboard, mouse, or controller input, including
//! while a game is in the foreground.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Keeps watching for input while dropped is false.
pub struct Watch {
    shared: Arc<Shared>,
}

struct Shared {
    stop: AtomicBool,
    start: Instant,
    last_pad_ms: AtomicU64,
    #[cfg(target_os = "linux")]
    kb_mouse_ms: AtomicU64,
}

impl Shared {
    fn touch_pad(&self) {
        self.last_pad_ms
            .store(self.start.elapsed().as_millis() as u64, Ordering::Relaxed);
    }

    fn pad_idle(&self) -> Duration {
        self.start
            .elapsed()
            .saturating_sub(Duration::from_millis(self.last_pad_ms.load(Ordering::Relaxed)))
    }
}

impl Default for Watch {
    fn default() -> Self {
        Self::new()
    }
}

impl Watch {
    pub fn new() -> Self {
        let shared = Arc::new(Shared {
            stop: AtomicBool::new(false),
            start: Instant::now(),
            last_pad_ms: AtomicU64::new(0),
            #[cfg(target_os = "linux")]
            kb_mouse_ms: AtomicU64::new(0),
        });
        let pad_shared = shared.clone();
        let _ = std::thread::Builder::new()
            .name("idle-pad-watch".into())
            .spawn(move || watch_pads(pad_shared));
        #[cfg(target_os = "linux")]
        {
            let dbus_shared = shared.clone();
            let _ = std::thread::Builder::new()
                .name("idle-dbus-watch".into())
                .spawn(move || linux::watch_dbus(dbus_shared));
        }
        Self { shared }
    }

    /// Time since the last input from keyboard, mouse, or controller.
    /// Returns zero when system idle time cannot be queried.
    pub fn idle(&self) -> Duration {
        #[cfg(target_os = "linux")]
        {
            let kb = Duration::from_millis(self.shared.kb_mouse_ms.load(Ordering::Relaxed));
            kb.min(self.shared.pad_idle())
        }
        #[cfg(windows)]
        {
            win::keyboard_mouse_idle().min(self.shared.pad_idle())
        }
        #[cfg(not(any(target_os = "linux", windows)))]
        {
            let _ = &self.shared;
            Duration::ZERO
        }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
    }
}

const STICK_DEADZONE: f32 = 0.15;
const TRIGGER_DEADZONE: f32 = 0.12;

fn pad_deflected(s: &client::LauncherPadSample) -> bool {
    s.buttons != 0
        || s.misc
        || s.lt > TRIGGER_DEADZONE
        || s.rt > TRIGGER_DEADZONE
        || [s.lx, s.ly, s.rx, s.ry]
            .into_iter()
            .any(|v| v.abs() > STICK_DEADZONE)
        || s.touchpads.iter().any(|tp| tp.down || tp.click)
}

fn pad_moved(was: &client::LauncherPadSample, now: &client::LauncherPadSample) -> bool {
    pad_deflected(now)
        || was.buttons != now.buttons
        || was.misc != now.misc
        || (was.lt - now.lt).abs() > TRIGGER_DEADZONE
        || (was.rt - now.rt).abs() > TRIGGER_DEADZONE
        || [
            (was.lx, now.lx),
            (was.ly, now.ly),
            (was.rx, now.rx),
            (was.ry, now.ry),
        ]
        .into_iter()
        .any(|(a, b)| (a - b).abs() > STICK_DEADZONE)
        || was.touchpads != now.touchpads
}

fn watch_pads(shared: Arc<Shared>) {
    let rx = client::subscribe_launcher_pads();
    let mut prev: std::collections::HashMap<u32, client::LauncherPadSample> =
        std::collections::HashMap::new();
    while !shared.stop.load(Ordering::Relaxed) {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(frame) => {
                for sample in frame.pads {
                    match prev.get(&sample.id) {
                        Some(old) if pad_moved(old, &sample) => {
                            shared.touch_pad();
                            prev.insert(sample.id, sample);
                        }
                        None => {
                            prev.insert(sample.id, sample);
                        }
                        Some(_) => {}
                    }
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::Shared;
    use std::sync::Arc;
    use std::sync::atomic::Ordering;
    use std::time::Duration;

    pub fn watch_dbus(shared: Arc<Shared>) {
        let Ok(rt) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        else {
            return;
        };
        rt.block_on(async move {
            let Ok(conn) = zbus::Connection::session().await else {
                return;
            };
            while !shared.stop.load(Ordering::Relaxed) {
                let ms = query_idle_ms(&conn).await.unwrap_or(0);
                shared.kb_mouse_ms.store(ms, Ordering::Relaxed);
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        });
    }

    async fn query_idle_ms(conn: &zbus::Connection) -> Option<u64> {
        if let Ok(reply) = conn
            .call_method(
                Some("org.gnome.Mutter.IdleMonitor"),
                "/org/gnome/Mutter/IdleMonitor/Core",
                Some("org.gnome.Mutter.IdleMonitor"),
                "GetIdletime",
                &(),
            )
            .await
        {
            if let Ok(ms) = reply.body().deserialize::<u64>() {
                return Some(ms);
            }
        }
        if let Ok(reply) = conn
            .call_method(
                Some("org.freedesktop.ScreenSaver"),
                "/org/freedesktop/ScreenSaver",
                Some("org.freedesktop.ScreenSaver"),
                "GetSessionIdleTime",
                &(),
            )
            .await
        {
            if let Ok(ms) = reply.body().deserialize::<u32>() {
                return Some(u64::from(ms));
            }
        }
        None
    }
}

#[cfg(windows)]
mod win {
    use std::time::Duration;

    pub fn keyboard_mouse_idle() -> Duration {
        use windows_sys::Win32::System::SystemInformation::GetTickCount;
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
        let mut info = LASTINPUTINFO {
            cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
            dwTime: 0,
        };
        // SAFETY: `info` is valid, properly sized with `cbSize`, and exclusively borrowed.
        let ok = unsafe { GetLastInputInfo(&mut info) };
        if ok == 0 {
            return Duration::ZERO;
        }
        // SAFETY: `GetTickCount` has no preconditions.
        let now = unsafe { GetTickCount() };
        Duration::from_millis(u64::from(now.wrapping_sub(info.dwTime)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pad(buttons: u16, lx: f32, lt: f32) -> client::LauncherPadSample {
        client::LauncherPadSample {
            id: 1,
            buttons,
            misc: false,
            lx,
            ly: 0.0,
            rx: 0.0,
            ry: 0.0,
            lt,
            rt: 0.0,
            touchpads: Default::default(),
        }
    }

    #[test]
    fn drifting_stick_does_not_count_as_input() {
        let base = pad(0, 0.0, 0.0);
        assert!(!pad_moved(&base, &pad(0, 0.05, 0.02)));
        assert!(pad_moved(&base, &pad(0, 0.4, 0.0)));
        assert!(pad_moved(&base, &pad(0, 0.0, 0.5)));
        assert!(pad_moved(&base, &pad(1, 0.0, 0.0)));
        // Gradual ramp from rest detects activity once beyond deadzone.
        assert!((0..=10).any(|step| pad_moved(&base, &pad(0, step as f32 * 0.1, 0.0))));
        // Held stick past deadzone continues to count as active.
        assert!(pad_moved(&pad(0, 0.9, 0.0), &pad(0, 0.9, 0.0)));
        // Touchpad contact counts as active.
        let mut tp = pad(0, 0.0, 0.0);
        tp.touchpads[0].down = true;
        assert!(pad_moved(&base, &tp));
    }
}
