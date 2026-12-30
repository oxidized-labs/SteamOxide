//! Starting a new discussion: title, BBCode body with preview, subforum, and Steam's answer.

use super::{HubView, Io, View, rich};
use client::community_actions::{NewTopicForm, new_topic_request};
use client::hub::Request;
use egui::text::{CCursor, CCursorRange};
use egui::{Align, Layout, Sense, Ui, vec2};
use i18n::t;
use ui::{Theme, icons, widgets as w};

/// A discussion being written.
#[derive(Debug, Default)]
pub(super) struct Compose {
    /// Forum topics key (without the page).
    pub key: String,
    subject: String,
    body: String,
    subforum: Option<String>,
    preview: bool,
    /// Answer count when the current request was sent.
    sent: Option<u32>,
    /// True once the title input has been focused on open.
    focused: bool,
    error: Option<String>,
}

impl Compose {
    pub fn new(key: String) -> Self {
        Self {
            key,
            ..Default::default()
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Format {
    Bold,
    Italic,
    Underline,
    Strike,
    Heading,
    Spoiler,
    Quote,
    Code,
    NoParse,
    Link,
    List,
    Rule,
}

impl Format {
    const ALL: [Format; 12] = [
        Format::Bold,
        Format::Italic,
        Format::Underline,
        Format::Strike,
        Format::Heading,
        Format::Spoiler,
        Format::Quote,
        Format::Code,
        Format::NoParse,
        Format::Link,
        Format::List,
        Format::Rule,
    ];

    fn tags(self) -> (&'static str, &'static str) {
        match self {
            Format::Bold => ("[b]", "[/b]"),
            Format::Italic => ("[i]", "[/i]"),
            Format::Underline => ("[u]", "[/u]"),
            Format::Strike => ("[strike]", "[/strike]"),
            Format::Heading => ("[h1]", "[/h1]"),
            Format::Spoiler => ("[spoiler]", "[/spoiler]"),
            Format::Quote => ("[quote]", "[/quote]"),
            Format::Code => ("[code]", "[/code]"),
            Format::NoParse => ("[noparse]", "[/noparse]"),
            Format::Link => ("[url=https://]", "[/url]"),
            Format::List => ("[list]\n[*]", "\n[/list]"),
            Format::Rule => ("[hr]", "[/hr]"),
        }
    }

    fn face(self) -> (&'static str, String) {
        match self {
            Format::Bold => ("B", t!("Bold").to_string()),
            Format::Italic => ("I", t!("Italic").to_string()),
            Format::Underline => ("U", t!("Underline").to_string()),
            Format::Strike => ("S", t!("Strikethrough").to_string()),
            Format::Heading => ("H1", t!("Heading").to_string()),
            Format::Spoiler => (icons::EYE_SLASH, t!("Spoiler").to_string()),
            Format::Quote => ("\"", t!("Quote").to_string()),
            Format::Code => ("</>", t!("Code").to_string()),
            Format::NoParse => ("[ ]", t!("Show tags as plain text").to_string()),
            Format::Link => (icons::LINK, t!("Link").to_string()),
            Format::List => (icons::LIST, t!("List").to_string()),
            Format::Rule => ("-", t!("Horizontal line").to_string()),
        }
    }
}

/// Wraps characters `from..to` of `text` in `format`'s tags and returns the inner selection.
fn apply_format(text: &mut String, from: usize, to: usize, format: Format) -> (usize, usize) {
    let count = text.chars().count();
    let (from, to) = (from.min(to).min(count), from.max(to).min(count));
    let byte = |text: &str, c: usize| text.char_indices().nth(c).map_or(text.len(), |(i, _)| i);
    let (open, close) = format.tags();
    let (a, b) = (byte(text, from), byte(text, to));
    text.insert_str(b, close);
    text.insert_str(a, open);
    let shift = open.chars().count();
    (from + shift, to + shift)
}

/// Renders the new-topic composer above the forum's topic list.
pub(super) fn show(hv: &mut HubView, ui: &mut Ui, t: &Theme, io: &mut Io, form: &NewTopicForm) {
    answered(hv, io);
    let Some(mut c) = hv.compose.take() else {
        return;
    };
    let mut close = false;
    let mut submit = false;
    let sending = c.sent.is_some();
    let body_id = egui::Id::unique("hub-new-topic-body");
    w::card(t).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 10.0;
        ui.horizontal(|ui| {
            ui.label(w::text_bold(t!("Start a new discussion"), 16.0, t.text));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                close = w::icon_button(ui, t, icons::X, t!("Close"), false, 0).clicked();
            });
        });
        let field_frame = egui::Frame::new()
            .fill(t.bg)
            .stroke(egui::Stroke::new(1.0, t.border))
            .corner_radius(t.corner_small())
            .inner_margin(egui::Margin::symmetric(10, 8));
        field_frame.show(ui, |ui| {
            let title = ui.add_enabled(
                !sending,
                egui::TextEdit::singleline(&mut c.subject)
                    .hint_text(w::text(t!("Title"), 14.0, t.text_faint))
                    .font(w::font(14.5))
                    .text_color(t.text)
                    .frame(egui::Frame::NONE)
                    .desired_width(f32::INFINITY),
            );
            if !std::mem::replace(&mut c.focused, true) {
                title.request_focus();
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
            let mut preview = c.preview;
            w::segmented(
                ui,
                t,
                &mut preview,
                &[(false, t!("Write")), (true, t!("Preview"))],
            );
            c.preview = preview;
            if !c.preview {
                ui.add_space(6.0);
                for f in Format::ALL {
                    let (face, tip) = f.face();
                    if format_button(ui, t, face, !sending)
                        .on_hover_text(tip)
                        .clicked()
                    {
                        let chars = c.body.chars().count();
                        let (a, b) = egui::TextEdit::load_state(ui.ctx(), body_id)
                            .and_then(|s| s.cursor.char_range())
                            .map_or((chars, chars), |r| {
                                (r.primary.index.into(), r.secondary.index.into())
                            });
                        let (from, to) = apply_format(&mut c.body, a, b, f);
                        let mut state =
                            egui::TextEdit::load_state(ui.ctx(), body_id).unwrap_or_default();
                        state.cursor.set_char_range(Some(CCursorRange::two(
                            CCursor::new(from),
                            CCursor::new(to),
                        )));
                        state.store(ui.ctx(), body_id);
                        ui.memory_mut(|m| m.request_focus(body_id));
                    }
                }
            }
        });
        if c.preview {
            field_frame.show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.set_min_height(150.0);
                if !c.subject.trim().is_empty() {
                    ui.add(egui::Label::new(w::text_bold(c.subject.trim(), 16.0, t.text)).wrap());
                }
                if c.body.trim().is_empty() {
                    ui.label(w::text(t!("Nothing to preview yet."), 13.0, t.text_dim));
                } else if let Some(click) = rich::show(ui, t, &rich::parse(c.body.trim()), 14.0) {
                    hv.follow(io, click);
                }
            });
        } else {
            field_frame.show(ui, |ui| {
                ui.add_enabled(
                    !sending,
                    egui::TextEdit::multiline(&mut c.body)
                        .id(body_id)
                        .hint_text(w::text(t!("Say something…"), 13.5, t.text_faint))
                        .font(w::font(13.5))
                        .text_color(t.text)
                        .frame(egui::Frame::NONE)
                        .desired_rows(8)
                        .desired_width(f32::INFINITY),
                );
            });
        }
        if let Some(e) = &c.error {
            ui.add(egui::Label::new(w::text(e, 13.0, t.danger)).wrap());
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if form.subforums.len() > 1 {
                ui.label(w::text(t!("Post in"), 13.0, t.text_dim));
                let current_val = c
                    .subforum
                    .clone()
                    .or_else(|| form.default_subforum().map(|s| s.value.clone()))
                    .unwrap_or_default();
                let current_name = form
                    .subforums
                    .iter()
                    .find(|s| s.value == current_val)
                    .map_or("", |s| s.name.as_str());
                egui::ComboBox::from_id_salt("hub-new-topic-subforum")
                    .selected_text(current_name)
                    .width(200.0)
                    .show_ui(ui, |ui| {
                        for s in &form.subforums {
                            if ui
                                .selectable_label(current_val == s.value, &s.name)
                                .clicked()
                            {
                                c.subforum = Some(s.value.clone());
                            }
                        }
                    });
            }
            ui.label(w::text(
                t!("Everyone can see what you post here."),
                12.0,
                t.text_faint,
            ));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let ready = !sending && !c.subject.trim().is_empty() && !c.body.trim().is_empty();
                let label = if sending {
                    t!("Posting…")
                } else {
                    t!("Post discussion")
                };
                submit = ui
                    .add_enabled_ui(ready, |ui| {
                        w::button(
                            ui,
                            t,
                            Some(icons::SEND),
                            label,
                            w::Kind::Primary,
                            w::Size::Md,
                        )
                        .clicked()
                    })
                    .inner;
                if !sending
                    && w::button(ui, t, None, t!("Cancel"), w::Kind::Ghost, w::Size::Md).clicked()
                {
                    close = true;
                }
            });
        });
    });
    ui.add_space(12.0);
    if submit {
        send(hv, io, &mut c, form);
    }
    if !close && !c.key.is_empty() {
        hv.compose = Some(c);
    }
}

fn format_button(ui: &mut Ui, t: &Theme, face: &str, enabled: bool) -> egui::Response {
    let h: f32 = 28.0;
    let width = ui
        .painter()
        .layout_no_wrap(face.to_string(), w::font_medium(12.0), t.text)
        .size()
        .x
        + 12.0;
    let (r, resp) = ui.allocate_exact_size(
        vec2(h.max(width), h),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let fill = if resp.hovered() && enabled {
        t.surface_hover
    } else {
        t.raised
    };
    ui.painter().rect_filled(r, t.corner_small(), fill);
    ui.painter().text(
        r.center(),
        egui::Align2::CENTER_CENTER,
        face,
        w::font_medium(12.0),
        if enabled { t.text } else { t.text_faint },
    );
    resp.on_hover_cursor(if enabled {
        egui::CursorIcon::PointingHand
    } else {
        egui::CursorIcon::Default
    })
}

fn send(_hv: &mut HubView, io: &mut Io, c: &mut Compose, form: &NewTopicForm) {
    let subforum = c
        .subforum
        .clone()
        .or_else(|| form.default_subforum().map(|s| s.value.clone()));
    if let Err(e) = new_topic_request(form, "", &c.subject, &c.body, subforum.as_deref()) {
        c.error = Some(i18n::tr_dyn(&e));
        return;
    }
    c.error = None;
    c.sent = Some(
        io.state
            .hub
            .topic_created
            .get(&c.key)
            .map_or(0, |(n, _)| *n),
    );
    io.send(client::Command::Hub(Request::NewTopic {
        key: c.key.clone(),
        form: form.clone(),
        subject: c.subject.trim().to_string(),
        text: c.body.trim().to_string(),
        subforum,
    }));
}

fn answered(hv: &mut HubView, io: &mut Io) {
    let Some(c) = hv.compose.as_mut() else {
        return;
    };
    let Some(sent) = c.sent else {
        return;
    };
    let Some((n, result)) = io.state.hub.topic_created.get(&c.key) else {
        return;
    };
    if *n <= sent {
        return;
    }
    c.sent = None;
    match result {
        Ok(url) => {
            let owner = format!("{}/", c.key.split('/').next().unwrap_or(&c.key));
            hv.asked.retain(|k, _| !k.starts_with(&owner));
            hv.compose = None;
            io.actions.push(extensions::Action::Toast(
                t!("Discussion posted").to_string(),
            ));
            if let Some(v @ View::Thread(_)) = super::route(url) {
                io.go(v);
            }
        }
        Err(e) => {
            c.error = Some(t!(
                "Couldn't post your discussion: {error}",
                error = i18n::tr_dyn(e)
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_the_selection() {
        let mut s = "say hello now".to_string();
        let (a, b) = apply_format(&mut s, 4, 9, Format::Bold);
        assert_eq!(s, "say [b]hello[/b] now");
        assert_eq!(s.chars().skip(a).take(b - a).collect::<String>(), "hello");
        let mut s = "hello world".to_string();
        let (a, b) = apply_format(&mut s, 11, 6, Format::Spoiler);
        assert_eq!(s, "hello [spoiler]world[/spoiler]");
        assert_eq!(s.chars().skip(a).take(b - a).collect::<String>(), "world");
        let mut s = "x".to_string();
        apply_format(&mut s, 50, 90, Format::Rule);
        assert_eq!(s, "x[hr][/hr]");
    }

    #[test]
    fn a_list_starts_with_an_item() {
        let mut s = "one".to_string();
        apply_format(&mut s, 0, 3, Format::List);
        assert_eq!(s, "[list]\n[*]one\n[/list]");
    }
}
