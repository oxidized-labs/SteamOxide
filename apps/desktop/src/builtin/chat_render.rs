//! Shared chat message rendering: selectable text with clickable URLs,
//! copy / link context actions, inline Steam/YouTube media previews,
//! click-to-load external images, and an in-app image lightbox.

use crate::links;
use crate::sized_images;
use egui::{
    Align, Align2, Color32, CornerRadius, Key, Layout, Margin, Rect, Sense, Stroke, Ui, vec2,
};
use i18n::t;
use model::{ChatMedia, ChatMediaKind};
use std::collections::HashSet;
use ui::{Theme, icons, widgets as w};

const IMAGE_PREVIEW_FPS: f32 = 24.0;

#[derive(Clone, Debug, PartialEq, Eq)]
struct ChatLightbox {
    url: String,
    label: Option<String>,
}

fn lightbox_id() -> egui::Id {
    egui::Id::unique("steamoxide_chat_image_lightbox")
}

fn revealed_id() -> egui::Id {
    egui::Id::unique("steamoxide_chat_revealed_images")
}

fn short_url_label(url: &str) -> String {
    let trimmed = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url);
    let mut chars = trimmed.chars();
    let head: String = chars.by_ref().take(36).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

/// Text placed on the clipboard when copying a chat message.
pub fn copy_text(text: &str, media: &[ChatMedia]) -> String {
    if !text.trim().is_empty() {
        text.to_string()
    } else {
        media
            .iter()
            .map(|m| m.url.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// Compact preview string for toast notifications or friend sidebar summaries.
pub fn toast_preview(text: &str, media: &[ChatMedia]) -> String {
    if !text.trim().is_empty() {
        return text.to_string();
    }
    match media.first() {
        Some(m) => match m.kind {
            ChatMediaKind::Image => t!("[Image]").to_string(),
            ChatMediaKind::Video => t!("[Video]").to_string(),
            ChatMediaKind::Link => m.label.clone().unwrap_or_else(|| m.url.clone()),
        },
        None => String::new(),
    }
}

/// Collect up to 4 unique validated `http(s)://` URLs referenced by a message.
pub fn collect_urls(text: &str, media: &[ChatMedia]) -> Vec<String> {
    let mut urls = Vec::new();
    for (_, u) in model::chat::find_http_urls(text) {
        if links::validate_http_url(&u).is_some() && !urls.contains(&u) {
            urls.push(u);
            if urls.len() >= 4 {
                return urls;
            }
        }
    }
    for m in media {
        if links::validate_http_url(&m.url).is_some() && !urls.contains(&m.url) {
            urls.push(m.url.clone());
            if urls.len() >= 4 {
                return urls;
            }
        }
    }
    urls
}

pub(crate) fn open_lightbox(ctx: &egui::Context, url: String, label: Option<String>) {
    ctx.data_mut(|d| d.insert_temp(lightbox_id(), Some(ChatLightbox { url, label })));
}

pub(crate) fn is_lightbox_open(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<Option<ChatLightbox>>(lightbox_id()))
        .flatten()
        .is_some()
}

fn media_context_menu(resp: egui::Response, url: &str) {
    let url_owned = url.to_string();
    resp.context_menu(move |ui| {
        if ui
            .button(format!("{}  {}", icons::LINK, t!("Copy link")))
            .clicked()
        {
            ui.ctx().copy_text(url_owned.clone());
            ui.close();
        }
        if ui
            .button(format!("{}  {}", icons::EXTERNAL, t!("Open in browser")))
            .clicked()
        {
            links::open_http(&url_owned);
            ui.close();
        }
    });
}

/// Render selectable chat message text with quote blocks, emoticons, code/spoiler
/// tags, and highlighted clickable `http(s)://` links.
pub fn render_message_text(
    ui: &mut Ui,
    t: &Theme,
    text: &str,
    _media: &[ChatMedia],
    text_color: Color32,
) -> egui::Response {
    if let Some((author, body, tail)) = model::chat::parse_leading_quote(text) {
        let quote_resp = egui::Frame::new()
            .fill(t.surface)
            .corner_radius(t.corner_small())
            .inner_margin(Margin::symmetric(10, 6))
            .stroke(Stroke::new(1.0, t.border))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let (bar, _) =
                        ui.allocate_exact_size(vec2(3.0, 14.0), Sense::hover());
                    ui.painter().rect_filled(bar, CornerRadius::same(1), t.accent);
                    if !author.is_empty() {
                        ui.label(w::text_semibold(&author, 12.0, t.accent_text()));
                    } else {
                        ui.label(w::text_semibold(t!("Quote"), 12.0, t.text_dim));
                    }
                });
                ui.add(
                    egui::Label::new(w::text(body, 13.0, t.text_dim))
                        .wrap()
                        .selectable(true),
                );
            })
            .response;
        if tail.trim().is_empty() {
            return quote_resp;
        }
        ui.add_space(4.0);
        return render_message_text(ui, t, tail, _media, text_color);
    }

    if let Some(inner) = text
        .strip_prefix("[code]")
        .and_then(|s| s.strip_suffix("[/code]"))
        .or_else(|| {
            text.strip_prefix("[pre]")
                .and_then(|s| s.strip_suffix("[/pre]"))
        })
    {
        return egui::Frame::new()
            .fill(t.raised)
            .corner_radius(t.corner_small())
            .inner_margin(Margin::symmetric(8, 5))
            .show(ui, |ui| {
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(inner)
                            .monospace()
                            .size(13.0)
                            .color(text_color),
                    )
                    .wrap()
                    .selectable(true),
                )
            })
            .inner;
    }

    if let Some(inner) = text
        .strip_prefix("[spoiler]")
        .and_then(|s| s.strip_suffix("[/spoiler]"))
    {
        let id = ui.scope_id().with(("spoiler-reveal", inner));
        let mut shown = ui.ctx().data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
        let resp = if shown {
            ui.add(
                egui::Label::new(w::text(inner, 14.0, text_color))
                    .wrap()
                    .sense(Sense::click()),
            )
        } else {
            ui.add(
                egui::Label::new(
                    egui::RichText::new(format!("██ {} ██", t!("Spoiler (click to reveal)")))
                        .size(13.0)
                        .background_color(t.surface_hover)
                        .color(t.text_dim),
                )
                .sense(Sense::click()),
            )
        };
        if resp
            .clone()
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            shown = !shown;
            ui.ctx().data_mut(|d| d.insert_temp(id, shown));
        }
        return resp;
    }

    // Standalone sticker token formatted by `model::chat::parse_message`.
    if let Some(name) = text
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .and_then(model::chat::sticker_name)
    {
        if !text.contains(' ') {
            return super::emoticons::sticker_block(ui, t, name, 128.0);
        }
    }

    // Inline `:emoticon:` tokens render with real Steam Economy images.
    if has_emoticon_token(text) {
        return render_text_with_emoticons(ui, t, text, text_color);
    }

    let url_hits: Vec<(std::ops::Range<usize>, String)> = model::chat::find_http_urls(text)
        .into_iter()
        .filter(|(_, u)| links::validate_http_url(u).is_some())
        .collect();

    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = ui.available_width().max(1.0);
    let mut link_spans: Vec<(std::ops::Range<usize>, String)> = Vec::new();
    let mut cursor = 0;

    let plain_fmt = egui::text::TextFormat {
        font_id: w::font(14.0),
        color: text_color,
        ..Default::default()
    };
    let link_fmt = egui::text::TextFormat {
        font_id: w::font(14.0),
        color: t.accent_text(),
        underline: Stroke::new(1.0, t.accent_text()),
        ..Default::default()
    };

    for (range, url) in url_hits {
        if range.start > cursor {
            job.append(&text[cursor..range.start], 0.0, plain_fmt.clone());
        }
        let start = job.text.len();
        job.append(&text[range.clone()], 0.0, link_fmt.clone());
        let end = job.text.len();
        link_spans.push((start..end, url));
        cursor = range.end;
    }
    if cursor < text.len() {
        job.append(&text[cursor..], 0.0, plain_fmt);
    }

    let resp = ui
        .scope(|ui| {
            ui.style_mut().interaction.selectable_labels = true;
            ui.add(egui::Label::new(job.clone()).wrap().selectable(true))
        })
        .inner;

    if !link_spans.is_empty() {
        if let Some(pos) = resp.hover_pos() {
            let mut hit_job = job;
            hit_job.wrap.max_width = ui.available_width().max(resp.rect.width()).max(1.0);
            let full_text = hit_job.text.clone();
            let galley = ui.painter().layout_job(hit_job);
            let c = galley.cursor_from_pos(pos - resp.rect.min);
            let hovered_url = full_text
                .char_indices()
                .nth(c.index.0)
                .and_then(|(byte, _)| {
                    link_spans
                        .iter()
                        .find(|(range, _)| range.contains(&byte))
                        .map(|(_, u)| u.clone())
                });
            if let Some(url) = hovered_url {
                let no_drag =
                    ui.input(
                        |i| match (i.pointer.press_origin(), i.pointer.interact_pos()) {
                            (Some(a), Some(b)) => a.distance(b) <= 4.0,
                            _ => true,
                        },
                    );
                let link_resp = resp
                    .clone()
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(&url);
                if no_drag
                    && link_resp.clicked()
                    && let Some(url) = links::validate_http_url(&url)
                {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(url.as_str()));
                }
                return link_resp;
            }
        }
    }
    resp
}

/// Add `Copy message`, `Copy link`, and `Open in browser` entries to a context menu.
pub fn context_menu_items(ui: &mut Ui, _t: &Theme, text: &str, media: &[ChatMedia]) {
    let copy_val = copy_text(text, media);
    if !copy_val.is_empty()
        && ui
            .button(format!("{}  {}", icons::COPY, t!("Copy message")))
            .clicked()
    {
        ui.ctx().copy_text(copy_val);
        ui.close();
    }
    let urls = collect_urls(text, media);
    let many = urls.len() > 1;
    for url in urls {
        let suffix = if many {
            format!(" ({})", short_url_label(&url))
        } else {
            String::new()
        };
        if ui
            .button(format!("{}  {}{}", icons::LINK, t!("Copy link"), suffix))
            .clicked()
        {
            ui.ctx().copy_text(url.clone());
            ui.close();
        }
        if ui
            .button(format!(
                "{}  {}{}",
                icons::EXTERNAL,
                t!("Open in browser"),
                suffix
            ))
            .clicked()
        {
            links::open_http(&url);
            ui.close();
        }
    }
}

/// Renders clickable reaction pills; returns the toggled reaction `(reaction_type, reaction, add)`.
pub fn render_reactions(
    ui: &mut Ui,
    t: &Theme,
    reactions: &[model::MessageReaction],
) -> Option<(i32, String, bool)> {
    if reactions.is_empty() {
        return None;
    }
    let mut toggled = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
        for rx in reactions {
            let (rect, resp) = ui.allocate_exact_size(vec2(52.0, 24.0), Sense::click());
            let bg = if rx.reacted {
                t.accent.gamma_multiply(0.28)
            } else if resp.hovered() {
                t.surface_hover
            } else {
                t.surface
            };
            let stroke = if rx.reacted { t.accent } else { t.border };
            ui.painter().rect_filled(rect, CornerRadius::same(12), bg);
            ui.painter().rect_stroke(
                rect,
                CornerRadius::same(12),
                Stroke::new(1.0, stroke),
                egui::StrokeKind::Inside,
            );
            let icon_rect = Rect::from_min_size(rect.min + vec2(6.0, 3.0), vec2(18.0, 18.0));
            if rx.reaction_type == 2 {
                super::emoticons::sticker_cell(ui, t, icon_rect, &rx.reaction);
            } else if model::chat::emoticon_name(&rx.reaction).is_some()
                && rx.reaction.is_ascii()
                && rx.reaction.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
            {
                super::emoticons::cell(ui, t, icon_rect, &rx.reaction);
            } else {
                ui.painter().text(
                    icon_rect.center(),
                    Align2::CENTER_CENTER,
                    &rx.reaction,
                    w::font(13.0),
                    t.text,
                );
            }
            ui.painter().text(
                egui::pos2(icon_rect.right() + 6.0, rect.center().y),
                Align2::LEFT_CENTER,
                rx.count.to_string(),
                w::font(12.0),
                if rx.reacted { t.accent_text() } else { t.text_dim },
            );
            if resp
                .on_hover_text(&rx.reaction)
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                toggled = Some((rx.reaction_type, rx.reaction.clone(), !rx.reacted));
            }
        }
    });
    toggled
}

/// Emoticon and sticker picker popup; returns text to append/send.
pub fn emoticon_picker(
    ui: &mut Ui,
    t: &Theme,
    emotes: &model::Emoticons,
) -> Option<(String, bool)> {
    let tab_id = egui::Id::unique("chat-emote-picker-tab");
    let query_id = egui::Id::unique("chat-emote-picker-query");
    let mut stickers = ui.ctx().data(|d| d.get_temp::<bool>(tab_id)).unwrap_or(false);
    let mut query = ui
        .ctx()
        .data(|d| d.get_temp::<String>(query_id))
        .unwrap_or_default();
    let mut picked = None;
    ui.set_min_width(280.0);
    ui.horizontal(|ui| {
        if ui.selectable_label(!stickers, t!("Emoticons")).clicked() {
            stickers = false;
            ui.ctx().data_mut(|d| d.insert_temp(tab_id, false));
        }
        if ui.selectable_label(stickers, t!("Stickers")).clicked() {
            stickers = true;
            ui.ctx().data_mut(|d| d.insert_temp(tab_id, true));
        }
    });
    if ui
        .add(
            egui::TextEdit::singleline(&mut query)
                .hint_text(t!("Filter…"))
                .desired_width(f32::INFINITY),
        )
        .changed()
    {
        ui.ctx().data_mut(|d| d.insert_temp(query_id, query.clone()));
    }
    let q = query.trim().to_ascii_lowercase();
    ui.separator();
    egui::ScrollArea::vertical()
        .max_height(220.0)
        .show(ui, |ui| {
            if stickers {
                let items: Vec<_> = emotes
                    .stickers
                    .iter()
                    .filter(|s| q.is_empty() || s.name.to_ascii_lowercase().contains(&q))
                    .take(120)
                    .collect();
                if items.is_empty() {
                    ui.label(w::text(t!("No stickers available."), 12.5, t.text_faint));
                } else {
                    ui.horizontal_wrapped(|ui| {
                        for s in items {
                            let (r, resp) = ui.allocate_exact_size(vec2(52.0, 52.0), Sense::click());
                            if resp.hovered() {
                                ui.painter().rect_filled(r, t.corner_small(), t.surface_hover);
                            }
                            super::emoticons::sticker_cell(ui, t, r.shrink(4.0), &s.name);
                            if resp
                                .on_hover_text(&s.name)
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                            {
                                picked = Some((model::chat::sticker(&s.name), true));
                            }
                        }
                    });
                }
            } else {
                let items: Vec<_> = emotes
                    .emoticons
                    .iter()
                    .filter(|e| q.is_empty() || e.name.to_ascii_lowercase().contains(&q))
                    .take(160)
                    .collect();
                if items.is_empty() {
                    ui.label(w::text(t!("No emoticons available."), 12.5, t.text_faint));
                } else {
                    ui.horizontal_wrapped(|ui| {
                        for e in items {
                            let (r, resp) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::click());
                            if resp.hovered() {
                                ui.painter().rect_filled(r, t.corner_small(), t.surface_hover);
                            }
                            super::emoticons::cell(ui, t, r.shrink(3.0), &e.name);
                            if resp
                                .on_hover_text(format!(":{}:", e.name))
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                            {
                                picked = Some((format!(":{}:", e.name), false));
                            }
                        }
                    });
                }
            }
        });
    picked
}

fn has_emoticon_token(text: &str) -> bool {
    let mut rest = text;
    while let Some(start) = rest.find(':') {
        let after = &rest[start + 1..];
        if let Some(end) = after.find(':') {
            let name = &after[..end];
            if !name.is_empty()
                && name.len() <= 40
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
            {
                return true;
            }
            rest = &after[end..];
        } else {
            break;
        }
    }
    false
}

fn render_text_with_emoticons(
    ui: &mut Ui,
    t: &Theme,
    text: &str,
    text_color: Color32,
) -> egui::Response {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(2.0, 2.0);
        let mut rest = text;
        while let Some(start) = rest.find(':') {
            if start > 0 {
                render_plain_segment(ui, t, &rest[..start], text_color);
            }
            let after = &rest[start + 1..];
            if let Some(end) = after.find(':') {
                let name = &after[..end];
                if !name.is_empty()
                    && name.len() <= 40
                    && name
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
                {
                    super::emoticons::inline(ui, t, name, 22.0, false);
                    rest = &after[end + 1..];
                    continue;
                }
            }
            ui.scope(|ui| {
                ui.style_mut().interaction.selectable_labels = true;
                ui.add(
                    egui::Label::new(w::text(":", 14.0, text_color))
                        .wrap()
                        .selectable(true),
                );
            });
            rest = after;
        }
        if !rest.is_empty() {
            render_plain_segment(ui, t, rest, text_color);
        }
    })
    .response
}

fn render_plain_segment(ui: &mut Ui, t: &Theme, segment: &str, text_color: Color32) {
    let url_hits: Vec<(std::ops::Range<usize>, String)> = model::chat::find_http_urls(segment)
        .into_iter()
        .filter(|(_, u)| links::validate_http_url(u).is_some())
        .collect();
    if url_hits.is_empty() {
        ui.scope(|ui| {
            ui.style_mut().interaction.selectable_labels = true;
            ui.add(
                egui::Label::new(w::text(segment, 14.0, text_color))
                    .wrap()
                    .selectable(true),
            );
        });
        return;
    }
    let mut cursor = 0;
    for (range, url) in url_hits {
        if range.start > cursor {
            let chunk = &segment[cursor..range.start];
            ui.scope(|ui| {
                ui.style_mut().interaction.selectable_labels = true;
                ui.add(
                    egui::Label::new(w::text(chunk, 14.0, text_color))
                        .wrap()
                        .selectable(true),
                );
            });
        }
        let link = ui
            .add(
                egui::Label::new(
                    egui::RichText::new(&segment[range.clone()])
                        .size(14.0)
                        .color(t.accent_text())
                        .underline(),
                )
                .sense(Sense::click()),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(&url);
        if link.clicked() {
            links::open_http(&url);
        }
        cursor = range.end;
    }
    if cursor < segment.len() {
        let tail = &segment[cursor..];
        ui.scope(|ui| {
            ui.style_mut().interaction.selectable_labels = true;
            ui.add(
                egui::Label::new(w::text(tail, 14.0, text_color))
                    .wrap()
                    .selectable(true),
            );
        });
    }
}

/// Render inline media previews (trusted images, click-to-load external images,
/// YouTube video cards, and masked `[url=...]` link chips) below message text.
pub fn render_media(ui: &mut Ui, t: &Theme, text: &str, media: &[ChatMedia]) {
    if media.is_empty() {
        return;
    }
    let revealed = ui
        .ctx()
        .data(|d| d.get_temp::<HashSet<String>>(revealed_id()))
        .unwrap_or_default();
    let ppp = ui.ctx().pixels_per_point();

    for m in media {
        if links::validate_http_url(&m.url).is_none() {
            continue;
        }
        match m.kind {
            ChatMediaKind::Image => {
                ui.add_space(4.0);
                if m.trusted || revealed.contains(&m.url) {
                    let width = ui.available_width().clamp(1.0, 320.0);
                    let sized = sized_images::inline_url(&m.url, width, 240.0, ppp);
                    let r = w::picture_fit_width(ui, t, &sized, width, 240.0, IMAGE_PREVIEW_FPS);
                    let clicked = r
                        .clone()
                        .on_hover_cursor(egui::CursorIcon::ZoomIn)
                        .on_hover_text(&m.url)
                        .clicked();
                    if clicked {
                        open_lightbox(ui.ctx(), m.url.clone(), m.label.clone());
                    }
                    media_context_menu(r, &m.url);
                } else {
                    let host = model::chat::url_host(&m.url).unwrap_or("external");
                    egui::Frame::new()
                        .fill(t.surface)
                        .stroke(Stroke::new(1.0, t.border))
                        .corner_radius(t.corner_small())
                        .inner_margin(Margin::symmetric(10, 8))
                        .show(ui, |ui| {
                            ui.set_max_width(320.0);
                            ui.horizontal(|ui| {
                                ui.label(w::text(icons::IMAGE, 16.0, t.text_dim));
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 2.0;
                                    ui.add(
                                        egui::Label::new(w::text_medium(host, 13.0, t.text))
                                            .truncate(),
                                    );
                                    ui.horizontal(|ui| {
                                        if w::button(
                                            ui,
                                            t,
                                            None,
                                            t!("Load image"),
                                            w::Kind::Secondary,
                                            w::Size::Sm,
                                        )
                                        .clicked()
                                        {
                                            ui.ctx().data_mut(|d| {
                                                let mut set = d
                                                    .get_temp::<HashSet<String>>(revealed_id())
                                                    .unwrap_or_default();
                                                set.insert(m.url.clone());
                                                d.insert_temp(revealed_id(), set);
                                            });
                                        }
                                        if w::button(
                                            ui,
                                            t,
                                            Some(icons::EXTERNAL),
                                            t!("Open in browser"),
                                            w::Kind::Ghost,
                                            w::Size::Sm,
                                        )
                                        .clicked()
                                        {
                                            links::open_http(&m.url);
                                        }
                                    });
                                });
                            });
                        });
                }
            }
            ChatMediaKind::Video => {
                if let Some(id) = model::chat::youtube_id_from_url(&m.url) {
                    if links::valid_youtube_id(&id).is_some() {
                        ui.add_space(4.0);
                        let thumb = format!("https://i.ytimg.com/vi/{id}/hqdefault.jpg");
                        let wdt = ui.available_width().min(320.0);
                        let hgt = (wdt * 9.0 / 16.0).round();
                        let (rect, resp) = ui.allocate_exact_size(vec2(wdt, hgt), Sense::click());
                        w::image_or_skeleton(ui, t, rect, &thumb, t.corner_small());
                        let hover = resp.hovered();
                        ui.painter().circle_filled(
                            rect.center(),
                            22.0,
                            if hover {
                                t.accent
                            } else {
                                Color32::from_black_alpha(180)
                            },
                        );
                        ui.painter().text(
                            rect.center(),
                            Align2::CENTER_CENTER,
                            icons::PLAY,
                            w::font(18.0),
                            Color32::WHITE,
                        );
                        if resp
                            .clone()
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .on_hover_text(&m.url)
                            .clicked()
                        {
                            links::open_youtube(&id);
                        }
                        media_context_menu(resp, &m.url);
                    }
                }
            }
            ChatMediaKind::Link => {
                if let Some(label) = m.label.as_deref().filter(|l| !l.trim().is_empty()) {
                    if !text.contains(&m.url) {
                        ui.add_space(3.0);
                        let chip = ui
                            .add(
                                egui::Button::new(w::text(
                                    format!("{}  {label}", icons::LINK),
                                    12.5,
                                    t.accent_text(),
                                ))
                                .fill(t.surface)
                                .stroke(Stroke::new(1.0, t.border))
                                .corner_radius(t.corner_small()),
                            )
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .on_hover_text(&m.url);
                        if chip.clicked() {
                            if let Some(url) = links::validate_http_url(&m.url) {
                                ui.ctx().open_url(egui::OpenUrl::new_tab(url.as_str()));
                            }
                        }
                        media_context_menu(chip, &m.url);
                    }
                }
            }
        }
    }
}

/// Render the active chat image lightbox, if one was opened in this viewport context.
pub fn show_lightbox(ctx: &egui::Context, t: &Theme) {
    let Some(lb) = ctx
        .data(|d| d.get_temp::<Option<ChatLightbox>>(lightbox_id()))
        .flatten()
    else {
        return;
    };
    if links::validate_http_url(&lb.url).is_none() || ctx.input(|i| i.key_pressed(Key::Escape)) {
        ctx.data_mut(|d| d.insert_temp(lightbox_id(), Option::<ChatLightbox>::None));
        return;
    }

    let screen = ctx.content_rect();
    let mut close = false;
    egui::Area::new(egui::Id::unique("steamoxide_chat_image_lightbox_area"))
        .order(egui::Order::Foreground)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            let bg = ui.allocate_rect(screen, Sense::click());
            ui.painter()
                .rect_filled(screen, CornerRadius::ZERO, Color32::from_black_alpha(210));
            if bg.clicked() {
                close = true;
            }

            let card_w = (screen.width() - 64.0).clamp(280.0, 1100.0);
            let card_h = (screen.height() - 64.0).clamp(220.0, 860.0);
            let card_rect = Rect::from_center_size(screen.center(), vec2(card_w, card_h));
            let card_resp = ui
                .scope_builder(egui::UiBuilder::new().max_rect(card_rect), |ui| {
                    egui::Frame::new()
                        .fill(t.chrome)
                        .stroke(Stroke::new(1.0, t.border))
                        .corner_radius(t.corner())
                        .inner_margin(Margin::same(14))
                        .show(ui, |ui| {
                            ui.set_width(card_w - 28.0);
                            ui.horizontal(|ui| {
                                if let Some(label) = &lb.label {
                                    ui.add(
                                        egui::Label::new(w::text_semibold(label, 14.0, t.text))
                                            .truncate(),
                                    );
                                } else {
                                    ui.add(
                                        egui::Label::new(w::text_medium(
                                            short_url_label(&lb.url),
                                            13.5,
                                            t.text_dim,
                                        ))
                                        .truncate(),
                                    );
                                }
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if w::button(
                                        ui,
                                        t,
                                        Some(icons::X),
                                        t!("Close"),
                                        w::Kind::Secondary,
                                        w::Size::Sm,
                                    )
                                    .clicked()
                                    {
                                        close = true;
                                    }
                                    if w::button(
                                        ui,
                                        t,
                                        Some(icons::COPY),
                                        t!("Copy link"),
                                        w::Kind::Secondary,
                                        w::Size::Sm,
                                    )
                                    .clicked()
                                    {
                                        ui.ctx().copy_text(lb.url.clone());
                                    }
                                    if w::button(
                                        ui,
                                        t,
                                        Some(icons::EXTERNAL),
                                        t!("Open in browser"),
                                        w::Kind::Primary,
                                        w::Size::Sm,
                                    )
                                    .clicked()
                                    {
                                        links::open_http(&lb.url);
                                    }
                                });
                            });
                            ui.add_space(10.0);
                            let avail = vec2(ui.available_width(), (card_h - 84.0).max(120.0));
                            let (img_rect, _) = ui.allocate_exact_size(avail, Sense::hover());
                            if !w::paint_contain_animated(
                                ui,
                                img_rect,
                                &lb.url,
                                Align2::CENTER_CENTER,
                                IMAGE_PREVIEW_FPS,
                            ) {
                                ui.put(
                                    Rect::from_center_size(img_rect.center(), vec2(32.0, 32.0)),
                                    egui::Spinner::new().size(28.0).color(t.accent),
                                );
                            }
                        });
                })
                .response;

            if card_resp.hovered() || card_resp.clicked() {
                close = false;
            }
        });

    if close {
        ctx.data_mut(|d| d.insert_temp(lightbox_id(), Option::<ChatLightbox>::None));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_and_preview_fall_back_to_media() {
        let img = ChatMedia {
            kind: ChatMediaKind::Image,
            url: "https://images.steamusercontent.com/ugc/1/shot.png".into(),
            label: None,
            trusted: true,
        };
        assert_eq!(copy_text("hello", std::slice::from_ref(&img)), "hello");
        assert_eq!(
            copy_text("", std::slice::from_ref(&img)),
            "https://images.steamusercontent.com/ugc/1/shot.png"
        );
        assert_eq!(toast_preview("", &[img]), "[Image]");
    }

    #[test]
    fn collect_urls_deduplicates_and_filters_schemes() {
        let text = "check https://store.steampowered.com/app/620 and javascript:alert(1)";
        let media = vec![
            ChatMedia {
                kind: ChatMediaKind::Link,
                url: "https://store.steampowered.com/app/620".into(),
                label: Some("Portal 2".into()),
                trusted: false,
            },
            ChatMedia {
                kind: ChatMediaKind::Image,
                url: "file:///etc/passwd".into(),
                label: None,
                trusted: false,
            },
            ChatMedia {
                kind: ChatMediaKind::Video,
                url: "https://youtu.be/dQw4w9WgXcQ".into(),
                label: None,
                trusted: true,
            },
        ];
        assert_eq!(
            collect_urls(text, &media),
            vec![
                "https://store.steampowered.com/app/620".to_string(),
                "https://youtu.be/dQw4w9WgXcQ".to_string(),
            ]
        );
    }

    #[test]
    fn chat_render_draws_selectable_links_and_lightbox() {
        let ctx = egui::Context::default();
        let t = Theme::default();
        let media = vec![ChatMedia {
            kind: ChatMediaKind::Link,
            url: "https://store.steampowered.com/app/620".into(),
            label: Some("Store page".into()),
            trusted: true,
        }];
        open_lightbox(
            &ctx,
            "https://images.steamusercontent.com/ugc/1/shot.png".into(),
            None,
        );
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(800.0, 600.0))),
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| {
            let r =
                render_message_text(ui, &t, "see https://example.com/a for info", &media, t.text);
            r.context_menu(|ui| {
                context_menu_items(ui, &t, "see https://example.com/a for info", &media)
            });
            render_media(ui, &t, "see https://example.com/a for info", &media);
            show_lightbox(ui.ctx(), &t);
        });
        out.textures_delta.clear();
    }
}
