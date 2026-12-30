//! SteamOxide logo and app icon rendered from a single full-color SVG (`assets/steamoxide.svg`).

/// SteamOxide full-color flat vector icon and brand mark.
pub const LOGO_SVG: &[u8] = include_bytes!("../assets/steamoxide.svg");

/// Image URI egui caches the logo under (`.svg`, so it stays sharp at every size).
pub const LOGO_URI: &str = "bytes://steamoxide-logo.svg";

/// RGBA pixels of the app icon at `size` x `size` in straight alpha.
pub fn icon_rgba(size: u32) -> Vec<u8> {
    use resvg::tiny_skia::{Pixmap, Transform};
    let Some(mut pixmap) = Pixmap::new(size, size) else {
        return vec![0; (size * size * 4) as usize];
    };

    if let Ok(tree) = resvg::usvg::Tree::from_data(LOGO_SVG, &resvg::usvg::Options::default()) {
        let src = tree.size();
        let max_dim = src.width().max(src.height());
        if max_dim > 0.0 {
            let scale = size as f32 / max_dim;
            let tx = (size as f32 - src.width() * scale) * 0.5;
            let ty = (size as f32 - src.height() * scale) * 0.5;
            resvg::render(
                &tree,
                Transform::from_scale(scale, scale).post_translate(tx, ty),
                &mut pixmap.as_mut(),
            );
        }
    }

    // Straight (not premultiplied) RGBA, as window and tray icons expect.
    pixmap
        .pixels()
        .iter()
        .flat_map(|p| {
            let c = p.demultiply();
            [c.red(), c.green(), c.blue(), c.alpha()]
        })
        .collect()
}

/// The app icon for a window.
pub fn window_icon(size: u32) -> egui::IconData {
    egui::IconData {
        rgba: icon_rgba(size),
        width: size,
        height: size,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_rgba_renders_cast_iron_and_rust_icon() {
        let size = 64u32;
        let rgba = icon_rgba(size);
        assert_eq!(rgba.len(), (size * size * 4) as usize);

        // Outer squircle margin stays transparent.
        assert_eq!(rgba[3], 0);

        let mut rust_pixels = 0usize;
        let mut steel_pixels = 0usize;
        let mut iron_pixels = 0usize;
        for px in rgba.as_chunks::<4>().0 {
            let [r, g, b, a] = [px[0], px[1], px[2], px[3]];
            if a < 250 {
                continue;
            }
            if r > g.saturating_add(30) && g > b.saturating_add(15) {
                rust_pixels += 1;
            } else if r > 200 && g > 200 && b > 200 {
                steel_pixels += 1;
            } else if r < 50 && g < 50 && b < 55 {
                iron_pixels += 1;
            }
        }

        assert!(
            rust_pixels > 200,
            "expected oxidized rust pixels, got {rust_pixels}"
        );
        assert!(
            steel_pixels > 40,
            "expected bare steel highlight pixels, got {steel_pixels}"
        );
        assert!(
            iron_pixels > 500,
            "expected cast-iron tile pixels, got {iron_pixels}"
        );
    }

    #[test]
    fn icon_rgba_zero_size_returns_empty() {
        assert!(icon_rgba(0).is_empty());
    }
}
