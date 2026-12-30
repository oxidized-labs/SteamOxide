//! Custom artwork slots and read-only Steam `config/grid` fallback.
//!
//! SteamOxide stores user-selected art under `<config>/custom-art/<app_id>/`.
//! When no SteamOxide override exists, images placed in Steam's own
//! `userdata/<account>/config/grid/` directory are used read-only.

// Staged helper module for upcoming desktop UI integration (PR #33); exercised by unit tests.
#![allow(dead_code)]

use model::AppId;
use std::path::{Path, PathBuf};

pub const ALL_KINDS: [&str; 5] = ["capsule", "hero", "logo", "header", "icon"];
const EXTS: [&str; 4] = ["png", "jpg", "jpeg", "webp"];

/// Find a Steam `config/grid/` artwork file for `app` and `kind`.
pub fn steam_grid_art(
    steam_root: &Path,
    account_id: u32,
    app: AppId,
    kind: &str,
) -> Option<PathBuf> {
    if steam_root.as_os_str().is_empty() || account_id == 0 {
        return None;
    }
    let dir = steam_root
        .join("userdata")
        .join(account_id.to_string())
        .join("config")
        .join("grid");
    steam_grid_art_in(&dir, app, kind)
}

fn steam_grid_art_in(dir: &Path, app: AppId, kind: &str) -> Option<PathBuf> {
    let suffix = match kind {
        "capsule" => "p",
        "hero" => "_hero",
        "logo" => "_logo",
        "header" => "",
        "icon" => "_icon",
        _ => return None,
    };
    EXTS.iter()
        .map(|ext| dir.join(format!("{app}{suffix}.{ext}")))
        .find(|p| p.is_file())
}

/// Convert a local artwork file path to a `file://` URI.
pub fn file_uri(path: &Path) -> String {
    let s = path.to_string_lossy().replace('\\', "/");
    if s.starts_with('/') {
        format!("file://{s}")
    } else {
        format!("file:///{s}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steam_grid_art_resolves_all_five_slots() {
        let dir = std::env::temp_dir().join(format!("steamoxide-grid-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let app: AppId = 730;
        let files = [
            ("capsule", format!("{app}p.png")),
            ("hero", format!("{app}_hero.jpg")),
            ("logo", format!("{app}_logo.png")),
            ("header", format!("{app}.webp")),
            ("icon", format!("{app}_icon.png")),
        ];
        for (_, name) in &files {
            std::fs::write(dir.join(name), b"x").unwrap();
        }
        for (kind, name) in &files {
            let found = steam_grid_art_in(&dir, app, kind).unwrap();
            assert_eq!(found.file_name().unwrap().to_string_lossy(), *name);
        }
        assert!(steam_grid_art_in(&dir, app, "unknown").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
