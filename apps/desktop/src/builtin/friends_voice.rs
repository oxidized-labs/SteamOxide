//! Voice chat UI in Friends & Chat, Community, and Settings: incoming calls,
//! the active call dock (who is talking, mute, deafen, per-person volume, hang
//! up), call buttons in conversations, and audio/push-to-talk settings.

use super::community::Sender;
use client::Command;
use egui::{
    Align, Align2, Color32, CornerRadius, Layout, Rect, Sense, Stroke, StrokeKind, Ui, vec2,
};
use extensions::Ctx;
use i18n::t;
use model::voice::{AudioDevice, Call, CallPhase, CallTarget, Participant, VoiceOp, VoiceSettings};
use model::{SteamId, art};
use ui::{Theme, icons, widgets as w};

fn send(client: &impl Sender, op: VoiceOp) {
    client.send(Command::Voice(op));
}

/// "Ferris" or "Lounge · Odyssey of Friends".
fn call_title(state: &client::State, target: CallTarget) -> String {
    match target {
        CallTarget::Friend(id) => state.persona(id).display_name(),
        CallTarget::Room { group, room } => {
            let Some(g) = state.chat_groups.get(&group) else {
                return t!("Voice channel").to_string();
            };
            let channel = g
                .rooms
                .iter()
                .find(|r| r.id == room)
                .map(|r| r.name.clone())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| t!("Voice channel").to_string());
            format!("{channel} · {}", state.group_display_name(g))
        }
    }
}

/// Height reserved for the voice dock under the friends list.
pub fn dock_height(state: &client::State) -> f32 {
    let rings = state.voice.incoming.len().min(3) as f32 * 104.0;
    let call = state.voice.call.as_ref().map_or(0.0, |c| {
        if c.mic_problem.is_some() || c.speaker_problem.is_some() {
            184.0
        } else {
            162.0
        }
    });
    if rings + call > 0.0 {
        rings + call + 20.0
    } else {
        0.0
    }
}

/// Incoming calls and the active call, drawn under the friends list.
pub fn voice_dock(
    ui: &mut Ui,
    t: &Theme,
    state: &client::State,
    client: &impl Sender,
    actions: &mut Vec<extensions::Action>,
    rect: Rect,
) {
    ui.painter().rect_filled(rect, 0.0, t.surface);
    ui.painter()
        .hline(rect.x_range(), rect.top(), Stroke::new(1.0, t.border));
    let inner = rect.shrink2(vec2(12.0, 10.0));
    let mut ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(inner)
            .layout(Layout::top_down(Align::Min)),
    );
    ui.set_clip_rect(rect.intersect(ui.clip_rect()));
    for from in state.voice.incoming.clone().into_iter().take(3) {
        incoming_row(&mut ui, t, state, client, from);
    }
    if let Some(call) = state.voice.call.clone() {
        call_panel(&mut ui, t, state, client, actions, &call);
    }
}

/// Call or hang up button in the header of a 1-on-1 friend chat.
pub fn call_button(
    ui: &mut Ui,
    t: &Theme,
    state: &client::State,
    client: &impl Sender,
    friend: SteamId,
) {
    let here = state
        .voice
        .call
        .as_ref()
        .is_some_and(|c| c.target == CallTarget::Friend(friend));
    let (icon, tip) = if here {
        (icons::PHONE_DISCONNECT, t!("Hang up"))
    } else {
        (icons::PHONE, t!("Start a voice call"))
    };
    if w::icon_button(ui, t, icon, tip, here, 0).clicked() {
        send(
            client,
            if here {
                VoiceOp::Leave
            } else {
                VoiceOp::CallFriend(friend)
            },
        );
    }
}

fn incoming_row(
    ui: &mut Ui,
    t: &Theme,
    state: &client::State,
    client: &impl Sender,
    from: SteamId,
) {
    let p = state.persona(from);
    let name = p.display_name();
    ui.horizontal(|ui| {
        w::avatar(
            ui,
            t,
            &art::avatar(p.avatar_hash.as_deref()),
            36.0,
            Some(crate::shell::status_color(t, &p)),
        );
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.add(egui::Label::new(w::text_semibold(&name, 13.5, t.text)).truncate());
            ui.add(egui::Label::new(w::text(t!("Calling you…"), 12.0, t.online)).truncate());
        });
    });
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        if w::button(
            ui,
            t,
            Some(icons::PHONE),
            t!("Answer"),
            w::Kind::Primary,
            w::Size::Sm,
        )
        .clicked()
        {
            send(client, VoiceOp::Accept(from));
        }
        if w::button(
            ui,
            t,
            Some(icons::PHONE_DISCONNECT),
            t!("Decline"),
            w::Kind::Danger,
            w::Size::Sm,
        )
        .clicked()
        {
            send(client, VoiceOp::Decline(from));
        }
    });
    ui.add_space(8.0);
}

fn phase_text(call: &Call) -> String {
    match call.phase {
        CallPhase::Connecting => t!("Connecting…").to_string(),
        CallPhase::Ringing => t!("Ringing…").to_string(),
        CallPhase::InCall if call.people.len() <= 1 => t!("Only you're here").to_string(),
        CallPhase::InCall => t!("{n} people in voice", n = call.people.len()),
    }
}

fn call_panel(
    ui: &mut Ui,
    t: &Theme,
    state: &client::State,
    client: &impl Sender,
    actions: &mut Vec<extensions::Action>,
    call: &Call,
) {
    let title = call_title(state, call.target);
    let live = call.phase == CallPhase::InCall;
    ui.horizontal(|ui| {
        let color = if live { t.online } else { t.away };
        ui.label(
            egui::RichText::new(icons::MICROPHONE)
                .font(w::font(16.0))
                .color(color),
        );
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.add(egui::Label::new(w::text_semibold(&title, 13.5, t.text)).truncate());
            let settings = &state.voice_settings;
            let line = if live && settings.push_to_talk && !call.muted {
                format!(
                    "{} · {}",
                    phase_text(call),
                    t!(
                        "Hold {key} to talk",
                        key = key_label(&settings.push_to_talk_key)
                    )
                )
            } else {
                phase_text(call)
            };
            ui.add(egui::Label::new(w::text(line, 12.0, color)).truncate());
        });
    });
    for problem in [
        (
            &call.mic_problem,
            t!("No microphone: others can't hear you"),
        ),
        (
            &call.speaker_problem,
            t!("No speakers: you can't hear others"),
        ),
    ] {
        if let (Some(why), text) = problem {
            ui.add(egui::Label::new(w::text(text, 11.5, t.danger)).truncate())
                .on_hover_text(why);
        }
    }
    ui.add_space(6.0);
    people_row(ui, t, state, client, call);
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        let (icon, tip) = if call.muted {
            (icons::MICROPHONE_SLASH, t!("Unmute"))
        } else {
            (icons::MICROPHONE, t!("Mute"))
        };
        if w::icon_button(ui, t, icon, tip, call.muted, 0).clicked() {
            send(client, VoiceOp::SetMuted(!call.muted));
        }
        let (icon, tip) = if call.deaf {
            (icons::SPEAKER_SLASH, t!("Turn sound back on"))
        } else {
            (icons::SPEAKER_HIGH, t!("Deafen"))
        };
        if w::icon_button(ui, t, icon, tip, call.deaf, 0).clicked() {
            send(client, VoiceOp::SetDeaf(!call.deaf));
        }
        if w::icon_button(ui, t, icons::GEAR, t!("Voice settings"), false, 0).clicked() {
            actions.push(extensions::Action::Navigate {
                page: "settings".into(),
                arg: Some("voice".into()),
            });
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let label = if matches!(call.target, CallTarget::Friend(_)) {
                t!("Hang up")
            } else {
                t!("Leave voice")
            };
            if w::button(
                ui,
                t,
                Some(icons::PHONE_DISCONNECT),
                label,
                w::Kind::Danger,
                w::Size::Sm,
            )
            .clicked()
            {
                send(client, VoiceOp::Leave);
            }
        });
    });
}

fn people_row(ui: &mut Ui, t: &Theme, state: &client::State, client: &impl Sender, call: &Call) {
    let size = 34.0;
    egui::ScrollArea::horizontal()
        .id_salt("voice-people")
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
        .max_height(size + 6.0)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                for p in &call.people {
                    person(ui, t, state, client, p, size, call);
                }
            });
        });
}

fn person(
    ui: &mut Ui,
    t: &Theme,
    state: &client::State,
    client: &impl Sender,
    who: &Participant,
    size: f32,
    call: &Call,
) {
    let me = who.steam_id == state.steam_id;
    let persona = state.persona(who.steam_id);
    let (slot, resp) = ui.allocate_exact_size(
        vec2(size + 4.0, size + 4.0),
        if me { Sense::hover() } else { Sense::click() },
    );
    let rect = slot.shrink(2.0);
    let radius = CornerRadius::same(t.radius);
    if !w::paint_cover(
        ui,
        rect,
        &art::avatar(persona.avatar_hash.as_deref()),
        radius,
    ) {
        ui.painter().rect_filled(rect, radius, t.surface_hover);
    }
    if who.talking {
        ui.painter().rect_stroke(
            rect.expand(1.0),
            radius,
            Stroke::new(2.0, t.online),
            StrokeKind::Outside,
        );
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(200));
    }
    let (muted, deaf) = if me {
        (call.muted, call.deaf)
    } else {
        (who.muted || who.no_mic, who.deaf)
    };
    if muted || deaf {
        let badge = Rect::from_center_size(rect.right_bottom() - vec2(3.0, 3.0), vec2(15.0, 15.0));
        ui.painter().circle_filled(badge.center(), 7.5, t.danger);
        ui.painter().text(
            badge.center(),
            Align2::CENTER_CENTER,
            if deaf {
                icons::SPEAKER_SLASH
            } else {
                icons::MICROPHONE_SLASH
            },
            w::font(10.0),
            Color32::WHITE,
        );
    }
    let name = if me {
        t!("You").to_string()
    } else {
        persona.display_name()
    };
    let status = match (who.talking, muted, deaf) {
        (_, _, true) => t!("Sound off").to_string(),
        (_, true, _) => t!("Muted").to_string(),
        (true, ..) => t!("Talking").to_string(),
        _ => String::new(),
    };
    let tip = if status.is_empty() {
        name.clone()
    } else {
        format!("{name} · {status}")
    };
    let resp = resp.on_hover_text(tip);
    if me {
        return;
    }
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    egui::Popup::from_toggle_button_response(&resp)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            ui.set_min_width(210.0);
            ui.label(w::text_semibold(&name, 13.5, t.text));
            ui.label(w::text(t!("Volume for this person"), 12.0, t.text_dim));
            let mut current = state.voice_settings.volume_of(who.steam_id);
            if volume_slider(ui, t, &mut current, 140.0) {
                send(client, VoiceOp::SetPersonVolume(who.steam_id, current));
            }
            ui.horizontal(|ui| {
                let silenced = current <= 0.0;
                if w::button(
                    ui,
                    t,
                    Some(if silenced {
                        icons::SPEAKER_HIGH
                    } else {
                        icons::SPEAKER_SLASH
                    }),
                    if silenced {
                        t!("Unmute for me")
                    } else {
                        t!("Mute for me")
                    },
                    w::Kind::Secondary,
                    w::Size::Sm,
                )
                .clicked()
                {
                    send(
                        client,
                        VoiceOp::SetPersonVolume(who.steam_id, if silenced { 1.0 } else { 0.0 }),
                    );
                }
                if (current - 1.0).abs() > 0.005
                    && w::button(ui, t, None, t!("Reset"), w::Kind::Ghost, w::Size::Sm).clicked()
                {
                    send(client, VoiceOp::SetPersonVolume(who.steam_id, 1.0));
                }
            });
        });
}

/// Human-readable label for a saved push-to-talk key name.
pub fn key_label(key: &str) -> String {
    match key {
        "Mouse4" => t!("Mouse button 4").to_string(),
        "Mouse5" => t!("Mouse button 5").to_string(),
        "MouseMiddle" => t!("Middle mouse button").to_string(),
        "LeftCtrl" => t!("Left Ctrl").to_string(),
        "RightCtrl" => t!("Right Ctrl").to_string(),
        "LeftShift" => t!("Left Shift").to_string(),
        "RightShift" => t!("Right Shift").to_string(),
        "LeftAlt" => t!("Left Alt").to_string(),
        "RightAlt" => t!("Right Alt").to_string(),
        "Space" => t!("Space").to_string(),
        "CapsLock" => t!("Caps Lock").to_string(),
        "Backquote" => "`".to_string(),
        k => k.to_string(),
    }
}

/// Saved push-to-talk name for a key reported by egui.
pub fn key_name(key: egui::Key) -> Option<String> {
    let name = match key {
        egui::Key::Space => "Space".to_string(),
        egui::Key::Tab => "Tab".to_string(),
        egui::Key::Backtick => "Backquote".to_string(),
        k => k.name().to_uppercase(),
    };
    client::voice::ptt::known(&name).then_some(name)
}

fn pressed_key(ui: &Ui) -> Option<String> {
    ui.input(|i| {
        for e in &i.events {
            match e {
                egui::Event::Key {
                    key,
                    pressed: true,
                    repeat: false,
                    ..
                } => {
                    if let Some(name) = key_name(*key) {
                        return Some(name);
                    }
                }
                egui::Event::PointerButton {
                    button: egui::PointerButton::Extra1,
                    pressed: true,
                    ..
                } => return Some("Mouse4".to_string()),
                egui::Event::PointerButton {
                    button: egui::PointerButton::Extra2,
                    pressed: true,
                    ..
                } => return Some("Mouse5".to_string()),
                egui::Event::PointerButton {
                    button: egui::PointerButton::Middle,
                    pressed: true,
                    ..
                } => return Some("MouseMiddle".to_string()),
                _ => {}
            }
        }
        if i.modifiers.ctrl {
            Some("LeftCtrl".to_string())
        } else if i.modifiers.shift {
            Some("LeftShift".to_string())
        } else if i.modifiers.alt {
            Some("LeftAlt".to_string())
        } else {
            None
        }
    })
}

fn device_options(list: &[AudioDevice], chosen: &Option<String>) -> Vec<(Option<String>, String)> {
    let mut options = vec![(None, t!("System default").to_string())];
    options.extend(list.iter().map(|d| (Some(d.id.clone()), d.name.clone())));
    if let Some(id) = chosen
        && !list.iter().any(|d| &d.id == id)
    {
        options.push((Some(id.clone()), t!("Not connected").to_string()));
    }
    options
}

fn device_combo(
    ui: &mut Ui,
    t: &Theme,
    salt: &str,
    value: &mut Option<String>,
    options: &[(Option<String>, String)],
    width: f32,
) -> bool {
    let selected = options
        .iter()
        .find(|(id, _)| id == value)
        .map(|(_, name)| name.as_str())
        .unwrap_or_else(|| t!("System default"));
    let mut changed = false;
    egui::ComboBox::from_id_salt(salt)
        .selected_text(w::text(selected, 13.0, t.text))
        .width(width)
        .show_ui(ui, |ui| {
            for (id, name) in options {
                if ui.selectable_label(value == id, name).clicked() && value != id {
                    *value = id.clone();
                    changed = true;
                }
            }
        });
    changed
}

fn volume_slider(ui: &mut Ui, t: &Theme, value: &mut f32, width: f32) -> bool {
    let mut percent = (*value * 100.0).round();
    ui.horizontal(|ui| {
        let changed =
            w::slider_ex(ui, t, &mut percent, 0.0..=400.0, width, Some(5.0), false).changed();
        ui.label(w::text_medium(format!("{percent:.0}%"), 13.0, t.text_dim));
        if changed {
            *value = percent / 100.0;
        }
        changed
    })
    .inner
}

fn voice_row(ui: &mut Ui, t: &Theme, title: &str, desc: &str, control: impl FnOnce(&mut Ui)) {
    super::settings::boxed_row(ui, t, |ui| {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.label(w::text_semibold(title, 13.5, t.text));
                if !desc.is_empty() {
                    ui.label(w::text(desc, 12.0, t.text_dim));
                }
            });
            ui.with_layout(Layout::right_to_left(Align::Center), control);
        });
    });
}

/// True while the user is picking a push-to-talk key or mouse button.
pub(crate) fn is_capturing_ptt(ctx: &egui::Context) -> bool {
    ctx.data(|d| {
        d.get_temp::<bool>(egui::Id::unique("voice-ptt-capture"))
            .unwrap_or(false)
    })
}

/// Settings > Friends & Chat: microphone, speakers, volumes, and push-to-talk.
pub fn settings(ui: &mut Ui, t: &Theme, ctx: &mut Ctx) {
    let asked = egui::Id::unique("voice-devices-asked");
    if !ui.data(|d| d.get_temp::<bool>(asked).unwrap_or(false)) {
        ui.data_mut(|d| d.insert_temp(asked, true));
        ctx.send(Command::Voice(VoiceOp::ListDevices));
    }
    let capturing = egui::Id::unique("voice-ptt-capture");
    let mut s: VoiceSettings = ctx.state.voice_settings.clone();
    let (inputs, outputs) = ctx.state.voice_devices.clone().unwrap_or_default();
    let mut changed = false;
    let width = 260.0;
    let input_options = device_options(&inputs, &s.input);
    let output_options = device_options(&outputs, &s.output);

    ui.add_space(16.0);
    ui.label(w::text_semibold(t!("Voice chat"), 15.0, t.text));
    ui.add_space(6.0);
    super::settings::boxed_group(ui, t, |ui| {
        let mut refresh = false;
        voice_row(ui, t, t!("Microphone"), "", |ui| {
            if w::icon_button(
                ui,
                t,
                icons::REFRESH,
                t!("Look for devices again"),
                false,
                0,
            )
            .clicked()
            {
                refresh = true;
            }
            changed |= device_combo(
                ui,
                t,
                "voice-mic-select",
                &mut s.input,
                &input_options,
                width,
            );
        });
        if refresh {
            ctx.send(Command::Voice(VoiceOp::ListDevices));
        }
        voice_row(ui, t, t!("Speakers or headphones"), "", |ui| {
            changed |= device_combo(
                ui,
                t,
                "voice-out-select",
                &mut s.output,
                &output_options,
                width,
            );
        });
        voice_row(ui, t, t!("Microphone volume"), "", |ui| {
            changed |= volume_slider(ui, t, &mut s.input_volume, 150.0);
        });
        voice_row(
            ui,
            t,
            t!("Voice volume"),
            t!("How loud other people are, all together"),
            |ui| {
                changed |= volume_slider(ui, t, &mut s.output_volume, 150.0);
            },
        );
        let ptt_before = s.push_to_talk;
        super::settings::switch(
            ui,
            t,
            t!("Push to talk"),
            t!("Others hear you only while you hold the key, even when another app is in front"),
            &mut s.push_to_talk,
        );
        changed |= s.push_to_talk != ptt_before;
        if s.push_to_talk {
            let waiting = ui.data(|d| d.get_temp::<bool>(capturing).unwrap_or(false));
            voice_row(ui, t, t!("Push-to-talk key"), "", |ui| {
                let label = if waiting {
                    t!("Press a key or mouse button…").to_string()
                } else {
                    key_label(&s.push_to_talk_key)
                };
                if w::button(ui, t, None, &label, w::Kind::Secondary, w::Size::Sm).clicked() {
                    ui.data_mut(|d| d.insert_temp(capturing, !waiting));
                }
            });
            if waiting {
                ui.ctx().request_repaint();
                if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    ui.data_mut(|d| d.insert_temp(capturing, false));
                } else if let Some(key) = pressed_key(ui) {
                    s.push_to_talk_key = key;
                    changed = true;
                    ui.data_mut(|d| d.insert_temp(capturing, false));
                }
            }
        }
    });
    if changed {
        ctx.send(Command::Voice(VoiceOp::SetSettings(s)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_map_to_saved_names() {
        assert_eq!(key_name(egui::Key::A).as_deref(), Some("A"));
        assert_eq!(key_name(egui::Key::Num7).as_deref(), Some("7"));
        assert_eq!(key_name(egui::Key::F13).as_deref(), Some("F13"));
        assert_eq!(key_name(egui::Key::Space).as_deref(), Some("Space"));
        assert_eq!(key_name(egui::Key::Backtick).as_deref(), Some("Backquote"));
        assert_eq!(key_name(egui::Key::Escape), None);
    }

    #[test]
    fn a_missing_device_stays_listed() {
        let list = [AudioDevice {
            id: "a".into(),
            name: "Mic".into(),
        }];
        assert_eq!(device_options(&list, &None).len(), 2);
        let o = device_options(&list, &Some("gone".into()));
        assert_eq!(o.len(), 3);
        assert_eq!(o[2].0.as_deref(), Some("gone"));
    }

    #[test]
    fn dock_is_only_there_when_needed() {
        let mut state = client::State::default();
        assert_eq!(dock_height(&state), 0.0);
        state.voice.incoming = vec![1];
        assert!(dock_height(&state) > 0.0);
    }
}
