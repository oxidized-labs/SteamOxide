//! Group chat settings dialog: general details, roles and permissions,
//! channels, invite links and pending invites, bans, and notifications.

use super::community::Sender;
use client::{Command, State};
use egui::{Align, Layout, ScrollArea, Ui, vec2};
use i18n::t;
use model::chat_admin::{AdminOp, GroupAdmin, Notify, RolePerms};
use model::{ChatGroup, GroupChatId, SteamId};
use ui::{Theme, icons, widgets as w};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    General,
    Notifications,
    InviteLinks,
    Channels,
    Roles,
    Bans,
}

#[derive(Default)]
pub struct GroupSettingsUi {
    pub open_group: Option<GroupChatId>,
    pub tab: Tab,
    pub name: String,
    pub tagline: String,
    pub new_channel: String,
    pub new_channel_voice: bool,
    pub rename_channel: Option<(u64, String)>,
    pub new_role: String,
    pub selected_role: Option<u64>,
    pub link_expiry: usize,
    pub link_room: u64,
    pub loading_group: Option<GroupChatId>,
    pub pending_perms: std::collections::HashMap<(GroupChatId, u64), RolePerms>,
}

impl GroupSettingsUi {
    pub fn reset_for(&mut self, g: &ChatGroup) {
        self.open_group = Some(g.id);
        self.tab = Tab::General;
        self.name = g.name.clone();
        self.tagline = g.tagline.clone();
        self.new_channel.clear();
        self.rename_channel = None;
        self.new_role.clear();
        self.selected_role = None;
        self.loading_group = None;
        self.pending_perms.retain(|(gid, _), _| *gid != g.id);
    }

    pub fn close(&mut self) {
        self.open_group = None;
        self.loading_group = None;
    }
}

fn notify_label(n: Notify) -> &'static str {
    match n {
        Notify::Inherit => t!("Default (inherit)"),
        Notify::None => t!("Nothing"),
        Notify::Mentions => t!("Direct @mentions only"),
        Notify::MentionAll => t!("@all, @online and @mentions"),
        Notify::All => t!("Every message"),
    }
}

/// Renders the group settings modal if one is open.
pub fn show(
    ctx: &egui::Context,
    t: &Theme,
    state: &State,
    client: &impl Sender,
    ui_state: &mut GroupSettingsUi,
) {
    let Some(group_id) = ui_state.open_group else {
        return;
    };
    let Some(g) = state.chat_groups.get(&group_id).cloned() else {
        ui_state.close();
        return;
    };
    let admin_entry = state.group_admin.get(&group_id);
    let admin = admin_entry.and_then(|r| r.as_ref().ok());
    let admin_err = admin_entry.and_then(|r| r.as_ref().err());
    if admin_entry.is_some() && ui_state.loading_group == Some(group_id) {
        ui_state.loading_group = None;
    }
    let me_perms = admin
        .map(|a| a.perms_of(state.steam_id))
        .unwrap_or_default();
    let is_owner = admin.is_some_and(|a| a.owner == state.steam_id);

    let mut open = true;
    egui::Window::new(t!("Group chat settings"))
        .id(egui::Id::unique(("group-settings-modal", group_id)))
        .open(&mut open)
        .collapsible(false)
        .resizable(true)
        .default_size(vec2(620.0, 480.0))
        .anchor(egui::Align2::CENTER_CENTER, vec2(0.0, 0.0))
        .show(ctx, |ui| {
            if let Some(err) = admin_err {
                ui.horizontal(|ui| {
                    ui.label(w::text(err, 12.5, t.danger));
                    if w::button(
                        ui,
                        t,
                        Some(icons::REFRESH),
                        t!("Retry"),
                        w::Kind::Secondary,
                        w::Size::Sm,
                    )
                    .clicked()
                    {
                        ui_state.loading_group = Some(group_id);
                        client.send(Command::LoadGroupAdmin { group_id });
                    }
                });
                ui.separator();
            }
            ui.horizontal(|ui| {
                for (tab, label) in [
                    (Tab::General, t!("General")),
                    (Tab::Notifications, t!("Notifications")),
                    (Tab::InviteLinks, t!("Invite links")),
                    (Tab::Channels, t!("Channels")),
                    (Tab::Roles, t!("Roles")),
                    (Tab::Bans, t!("Bans")),
                ] {
                    if ui.selectable_label(ui_state.tab == tab, label).clicked() {
                        ui_state.tab = tab;
                    }
                }
            });
            ui.separator();
            ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| match ui_state.tab {
                    Tab::General => {
                        general_tab(
                            ui,
                            t,
                            client,
                            ui_state,
                            &g,
                            me_perms.change_details,
                            is_owner,
                        );
                    }
                    Tab::Notifications => {
                        notifications_tab(ui, t, client, &g, admin);
                    }
                    Tab::InviteLinks => {
                        invites_tab(ui, t, state, client, ui_state, &g, admin, me_perms.invite);
                    }
                    Tab::Channels => {
                        channels_tab(ui, t, client, ui_state, &g, me_perms.channels);
                    }
                    Tab::Roles => {
                        roles_tab(
                            ui,
                            t,
                            state,
                            client,
                            ui_state,
                            &g,
                            admin,
                            me_perms.edit_roles,
                        );
                    }
                    Tab::Bans => {
                        bans_tab(ui, t, state, client, &g, admin, me_perms.ban);
                    }
                });
        });

    if !open {
        ui_state.close();
    }
}

fn general_tab(
    ui: &mut Ui,
    t: &Theme,
    client: &impl Sender,
    ui_state: &mut GroupSettingsUi,
    g: &ChatGroup,
    can_edit: bool,
    is_owner: bool,
) {
    let allow_save_adhoc = !g.is_saved();
    ui.add_enabled_ui(can_edit || allow_save_adhoc, |ui| {
        ui.label(w::caption_text(t, t!("GROUP NAME")));
        ui.add(egui::TextEdit::singleline(&mut ui_state.name).desired_width(f32::INFINITY));
        ui.add_space(8.0);
        if !allow_save_adhoc {
            ui.label(w::caption_text(t, t!("TAGLINE")));
            ui.add(egui::TextEdit::singleline(&mut ui_state.tagline).desired_width(f32::INFINITY));
            ui.add_space(10.0);
        }
        ui.horizontal(|ui| {
            if w::button(
                ui,
                t,
                Some(icons::CHECK),
                t!("Save"),
                w::Kind::Primary,
                w::Size::Sm,
            )
            .clicked()
            {
                let trimmed = ui_state.name.trim();
                if allow_save_adhoc {
                    if !trimmed.is_empty() {
                        client.send(Command::SaveChatGroup {
                            group_id: g.id,
                            name: trimmed.to_string(),
                        });
                    }
                } else {
                    if trimmed != g.name {
                        client.send(Command::GroupAdmin {
                            group_id: g.id,
                            op: AdminOp::Rename {
                                name: trimmed.to_string(),
                            },
                        });
                    }
                    if ui_state.tagline != g.tagline {
                        client.send(Command::GroupAdmin {
                            group_id: g.id,
                            op: AdminOp::SetTagline {
                                tagline: ui_state.tagline.clone(),
                            },
                        });
                    }
                }
            }
            if !allow_save_adhoc
                && w::button(
                    ui,
                    t,
                    Some(icons::IMAGE),
                    t!("Change avatar…"),
                    w::Kind::Secondary,
                    w::Size::Sm,
                )
                .clicked()
                && let Some(path) = rfd::FileDialog::new()
                    .add_filter(t!("Images"), &["png", "jpg", "jpeg", "gif"])
                    .pick_file()
            {
                client.send(Command::GroupAdmin {
                    group_id: g.id,
                    op: AdminOp::SetAvatar { path },
                });
            }
        });
    });
    if !can_edit && !allow_save_adhoc {
        ui.add_space(6.0);
        ui.label(w::text(
            t!("You don't have permission to edit group details."),
            12.5,
            t.text_dim,
        ));
    }
    if is_owner {
        ui.add_space(18.0);
        ui.separator();
        ui.add_space(6.0);
        if w::button(
            ui,
            t,
            Some(icons::TRASH),
            t!("Delete group chat"),
            w::Kind::Danger,
            w::Size::Sm,
        )
        .clicked()
        {
            client.send(Command::GroupAdmin {
                group_id: g.id,
                op: AdminOp::Delete,
            });
            ui_state.close();
        }
    }
}

fn notifications_tab(
    ui: &mut Ui,
    t: &Theme,
    client: &impl Sender,
    g: &ChatGroup,
    admin: Option<&GroupAdmin>,
) {
    let Some(a) = admin else {
        ui.label(w::text(t!("Loading…"), 13.0, t.text_dim));
        return;
    };
    ui.label(w::caption_text(t, t!("NOTIFY ME FOR")));
    ui.add_space(4.0);
    let mut level = a.notify;
    for n in [
        Notify::All,
        Notify::MentionAll,
        Notify::Mentions,
        Notify::None,
    ] {
        if ui.radio_value(&mut level, n, notify_label(n)).clicked() {
            client.send(Command::GroupAdmin {
                group_id: g.id,
                op: AdminOp::SetNotify(n),
            });
        }
    }
    ui.add_space(8.0);
    let mut dms = a.dms_allowed;
    if ui
        .checkbox(&mut dms, t!("Allow direct messages from members"))
        .changed()
    {
        client.send(Command::GroupAdmin {
            group_id: g.id,
            op: AdminOp::SetDmsAllowed(dms),
        });
    }
    if !g.rooms.is_empty() {
        ui.add_space(12.0);
        ui.label(w::caption_text(t, t!("PER-CHANNEL OVERRIDES")));
        ui.add_space(4.0);
        for ch in &g.rooms {
            let current = a.room_notify(ch.id);
            ui.horizontal(|ui| {
                ui.label(w::text(&ch.name, 13.0, t.text));
                egui::ComboBox::from_id_salt(("ch-notify", g.id, ch.id))
                    .selected_text(notify_label(current))
                    .show_ui(ui, |ui| {
                        for n in [
                            Notify::Inherit,
                            Notify::All,
                            Notify::MentionAll,
                            Notify::Mentions,
                            Notify::None,
                        ] {
                            if ui.selectable_label(current == n, notify_label(n)).clicked() {
                                client.send(Command::GroupAdmin {
                                    group_id: g.id,
                                    op: AdminOp::SetRoomNotify {
                                        room: ch.id,
                                        level: n,
                                    },
                                });
                            }
                        }
                    });
            });
        }
    }
}

fn invites_tab(
    ui: &mut Ui,
    t: &Theme,
    state: &State,
    client: &impl Sender,
    ui_state: &mut GroupSettingsUi,
    g: &ChatGroup,
    admin: Option<&GroupAdmin>,
    can_invite: bool,
) {
    let Some(a) = admin else {
        ui.label(w::text(t!("Loading…"), 13.0, t.text_dim));
        return;
    };
    if can_invite {
        const EXPIRIES: &[(Option<u32>, &str)] = &[
            (Some(3600), "1 hour"),
            (Some(86_400), "1 day"),
            (Some(604_800), "7 days"),
            (None, "Never"),
        ];
        ui_state.link_expiry = ui_state.link_expiry.min(EXPIRIES.len() - 1);
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt(("link-expiry", g.id))
                .selected_text(i18n::tr_dyn(EXPIRIES[ui_state.link_expiry].1))
                .show_ui(ui, |ui| {
                    for (idx, (_, label)) in EXPIRIES.iter().enumerate() {
                        if ui
                            .selectable_label(ui_state.link_expiry == idx, i18n::tr_dyn(label))
                            .clicked()
                        {
                            ui_state.link_expiry = idx;
                        }
                    }
                });
            if w::button(
                ui,
                t,
                Some(icons::LINK),
                t!("Create invite link"),
                w::Kind::Primary,
                w::Size::Sm,
            )
            .clicked()
            {
                client.send(Command::GroupAdmin {
                    group_id: g.id,
                    op: AdminOp::CreateInviteLink {
                        seconds: EXPIRIES[ui_state.link_expiry].0,
                        room: ui_state.link_room,
                    },
                });
            }
        });
        ui.add_space(8.0);
    }
    if a.links.is_empty() {
        ui.label(w::text(t!("No active invite links."), 13.0, t.text_faint));
    } else {
        for link in &a.links {
            ui.horizontal(|ui| {
                ui.label(w::text(link.url(), 13.0, t.text));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if can_invite
                        && w::icon_button(ui, t, icons::TRASH, t!("Delete"), false, 0).clicked()
                    {
                        client.send(Command::GroupAdmin {
                            group_id: g.id,
                            op: AdminOp::DeleteInviteLink {
                                code: link.code.clone(),
                            },
                        });
                    }
                    if w::icon_button(ui, t, icons::COPY, t!("Copy link"), false, 0).clicked() {
                        ui.ctx().copy_text(link.url());
                    }
                });
            });
        }
    }
    if !a.invited.is_empty() {
        ui.add_space(12.0);
        ui.label(w::caption_text(t, t!("PENDING INVITES")));
        for inv in &a.invited {
            let name = state.persona(inv.steam_id).display_name().to_string();
            ui.horizontal(|ui| {
                ui.label(w::text(name, 13.0, t.text));
                if can_invite
                    && w::button(ui, t, None, t!("Revoke"), w::Kind::Ghost, w::Size::Sm).clicked()
                {
                    client.send(Command::GroupAdmin {
                        group_id: g.id,
                        op: AdminOp::RevokeInvite {
                            steam_id: inv.steam_id,
                        },
                    });
                }
            });
        }
    }
}

fn channels_tab(
    ui: &mut Ui,
    t: &Theme,
    client: &impl Sender,
    ui_state: &mut GroupSettingsUi,
    g: &ChatGroup,
    can_manage: bool,
) {
    for ch in &g.rooms {
        ui.horizontal(|ui| {
            let icon = if ch.voice_allowed {
                icons::SPEAKER_HIGH
            } else {
                icons::CHAT
            };
            ui.label(w::text(format!("{icon}  {}", ch.name), 13.5, t.text));
            if can_manage {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if g.rooms.len() > 1
                        && w::icon_button(ui, t, icons::TRASH, t!("Delete"), false, 0).clicked()
                    {
                        client.send(Command::GroupAdmin {
                            group_id: g.id,
                            op: AdminOp::DeleteRoom { room: ch.id },
                        });
                    }
                    if w::icon_button(ui, t, icons::NOTE, t!("Rename"), false, 0).clicked() {
                        ui_state.rename_channel = Some((ch.id, ch.name.clone()));
                    }
                });
            }
        });
    }
    if let Some((room_id, mut new_name)) = ui_state.rename_channel.clone() {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut new_name).desired_width(220.0));
            if w::button(ui, t, None, t!("Save"), w::Kind::Primary, w::Size::Sm).clicked()
                && !new_name.trim().is_empty()
            {
                client.send(Command::GroupAdmin {
                    group_id: g.id,
                    op: AdminOp::RenameRoom {
                        room: room_id,
                        name: new_name.trim().to_string(),
                    },
                });
                ui_state.rename_channel = None;
            } else if w::button(ui, t, None, t!("Cancel"), w::Kind::Ghost, w::Size::Sm).clicked() {
                ui_state.rename_channel = None;
            } else {
                ui_state.rename_channel = Some((room_id, new_name));
            }
        });
    }
    if can_manage {
        ui.add_space(12.0);
        ui.separator();
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut ui_state.new_channel)
                    .hint_text(t!("New channel name")),
            );
            ui.checkbox(&mut ui_state.new_channel_voice, t!("Voice"));
            if w::button(
                ui,
                t,
                Some(icons::PLUS),
                t!("Create"),
                w::Kind::Primary,
                w::Size::Sm,
            )
            .clicked()
                && !ui_state.new_channel.trim().is_empty()
            {
                client.send(Command::GroupAdmin {
                    group_id: g.id,
                    op: AdminOp::CreateRoom {
                        name: ui_state.new_channel.trim().to_string(),
                        voice: ui_state.new_channel_voice,
                    },
                });
                ui_state.new_channel.clear();
            }
        });
    }
}

fn roles_tab(
    ui: &mut Ui,
    t: &Theme,
    _state: &State,
    client: &impl Sender,
    ui_state: &mut GroupSettingsUi,
    g: &ChatGroup,
    admin: Option<&GroupAdmin>,
    can_edit: bool,
) {
    let Some(a) = admin else {
        ui.label(w::text(t!("Loading…"), 13.0, t.text_dim));
        return;
    };
    let roles = a.sorted_roles();
    if ui_state.selected_role.is_none() {
        ui_state.selected_role = roles.first().map(|r| r.id);
    }
    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            ui.set_min_width(150.0);
            for r in &roles {
                let selected = ui_state.selected_role == Some(r.id);
                if ui.selectable_label(selected, &r.name).clicked() {
                    ui_state.selected_role = Some(r.id);
                }
            }
            if can_edit {
                ui.add_space(6.0);
                ui.add(
                    egui::TextEdit::singleline(&mut ui_state.new_role)
                        .hint_text(t!("New role"))
                        .desired_width(140.0),
                );
                if w::button(
                    ui,
                    t,
                    Some(icons::PLUS),
                    t!("Add role"),
                    w::Kind::Secondary,
                    w::Size::Sm,
                )
                .clicked()
                    && !ui_state.new_role.trim().is_empty()
                {
                    client.send(Command::GroupAdmin {
                        group_id: g.id,
                        op: AdminOp::CreateRole {
                            name: ui_state.new_role.trim().to_string(),
                        },
                    });
                    ui_state.new_role.clear();
                }
            }
        });
        ui.separator();
        ui.vertical(|ui| {
            let Some(role_id) = ui_state.selected_role else {
                return;
            };
            let Some(role) = a.role(role_id) else {
                return;
            };
            let key = (g.id, role_id);
            if ui_state.pending_perms.get(&key) == Some(&role.perms) {
                ui_state.pending_perms.remove(&key);
            }
            let mut perms = ui_state
                .pending_perms
                .get(&key)
                .copied()
                .unwrap_or(role.perms);
            let mut changed = false;
            ui.horizontal(|ui| {
                ui.label(w::text_bold(&role.name, 15.0, t.text));
                if can_edit
                    && role_id != a.default_role
                    && w::icon_button(ui, t, icons::TRASH, t!("Delete role"), false, 0).clicked()
                {
                    client.send(Command::GroupAdmin {
                        group_id: g.id,
                        op: AdminOp::DeleteRole { role: role_id },
                    });
                    ui_state.selected_role = None;
                }
            });
            ui.add_enabled_ui(can_edit, |ui| {
                let toggles: &mut [(&str, &mut bool)] = &mut [
                    (t!("Send messages"), &mut perms.chat),
                    (t!("Mention @all / @online"), &mut perms.mention_all),
                    (t!("View chat history"), &mut perms.view_history),
                    (t!("Invite members"), &mut perms.invite),
                    (t!("Kick members"), &mut perms.kick),
                    (t!("Ban members"), &mut perms.ban),
                    (t!("Manage channels"), &mut perms.channels),
                    (t!("Change group details"), &mut perms.change_details),
                    (t!("Edit roles"), &mut perms.edit_roles),
                    (t!("Assign roles"), &mut perms.assign_roles),
                    (t!("Set watching broadcast"), &mut perms.broadcasts),
                ];
                for (label, flag) in toggles {
                    if ui.checkbox(flag, *label).changed() {
                        changed = true;
                    }
                }
            });
            if changed {
                let updated: RolePerms = perms;
                ui_state.pending_perms.insert(key, updated);
                client.send(Command::GroupAdmin {
                    group_id: g.id,
                    op: AdminOp::SetRolePerms {
                        role: role_id,
                        perms: updated,
                    },
                });
            }
        });
    });
}

fn bans_tab(
    ui: &mut Ui,
    t: &Theme,
    state: &State,
    client: &impl Sender,
    g: &ChatGroup,
    admin: Option<&GroupAdmin>,
    can_ban: bool,
) {
    let Some(a) = admin else {
        ui.label(w::text(t!("Loading…"), 13.0, t.text_dim));
        return;
    };
    if a.bans.is_empty() {
        ui.label(w::text(t!("No banned users."), 13.0, t.text_faint));
        return;
    }
    for ban in &a.bans {
        let name = state.persona(ban.steam_id).display_name().to_string();
        ui.horizontal(|ui| {
            ui.label(w::text(name, 13.5, t.text));
            if !ban.reason.is_empty() {
                ui.label(w::text(&ban.reason, 12.5, t.text_dim));
            }
            if can_ban {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if w::button(ui, t, None, t!("Unban"), w::Kind::Secondary, w::Size::Sm)
                        .clicked()
                    {
                        client.send(Command::GroupAdmin {
                            group_id: g.id,
                            op: AdminOp::Ban {
                                steam_id: ban.steam_id,
                                ban: false,
                            },
                        });
                    }
                });
            }
        });
    }
}

/// Adds role assignment controls to a group member's context menu.
pub fn member_roles_menu(
    ui: &mut Ui,
    state: &State,
    client: &impl Sender,
    group_id: GroupChatId,
    who: SteamId,
) {
    if who == state.steam_id {
        return;
    }
    let Some(Ok(a)) = state.group_admin.get(&group_id) else {
        return;
    };
    if !a.perms_of(state.steam_id).assign_roles {
        return;
    }
    let assigned = a.roles_of(who);
    let custom_roles: Vec<_> = a
        .sorted_roles()
        .into_iter()
        .filter(|r| r.id != a.default_role)
        .collect();
    if custom_roles.is_empty() {
        return;
    }
    ui.menu_button(t!("Roles"), |ui| {
        for r in custom_roles {
            let mut has = assigned.contains(&r.id);
            if ui.checkbox(&mut has, &r.name).changed() {
                client.send(Command::GroupAdmin {
                    group_id,
                    op: if has {
                        AdminOp::AddRole {
                            steam_id: who,
                            role: r.id,
                        }
                    } else {
                        AdminOp::RemoveRole {
                            steam_id: who,
                            role: r.id,
                        }
                    },
                });
            }
        }
    });
}
