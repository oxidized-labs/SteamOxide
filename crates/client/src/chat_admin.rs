//! Group chat administration via Steam's `ChatRoom.*` service calls, plus
//! emoticon list and 1:1 reaction decoding.

use crate::market::Web;
use crate::{Event, Sink};
use model::chat_admin::{
    AdminEvent, AdminOp, GroupAdmin, INDIVIDUAL, InviteLink, Listed, Member, Notify, Role,
    RolePerms,
};
use model::{ChatGroup, ChatRoomChannel, Emoticons, MessageReaction, OwnedEmote, SteamId};
use net::Connection;
use proto::*;
use std::sync::Arc;

const COMMUNITY: &str = "https://steamcommunity.com";

fn person(account: u32) -> SteamId {
    if account == 0 {
        0
    } else {
        INDIVIDUAL + account as u64
    }
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Converts our role permission flags into Steam's protobuf struct.
pub fn actions(role: u64, p: &RolePerms) -> CChatRoleActions {
    CChatRoleActions {
        role_id: Some(role),
        can_create_rename_delete_channel: Some(p.channels),
        can_kick: Some(p.kick),
        can_ban: Some(p.ban),
        can_invite: Some(p.invite),
        can_change_tagline_avatar_name: Some(p.change_details),
        can_chat: Some(p.chat),
        can_view_history: Some(p.view_history),
        can_change_group_roles: Some(p.edit_roles),
        can_change_user_roles: Some(p.assign_roles),
        can_mention_all: Some(p.mention_all),
        can_set_watching_broadcast: Some(p.broadcasts),
    }
}

/// Converts Steam's protobuf role actions into our permission flags.
pub fn perms(a: &CChatRoleActions) -> RolePerms {
    RolePerms {
        chat: a.can_chat(),
        mention_all: a.can_mention_all(),
        broadcasts: a.can_set_watching_broadcast(),
        kick: a.can_kick(),
        ban: a.can_ban(),
        invite: a.can_invite(),
        edit_roles: a.can_change_group_roles(),
        assign_roles: a.can_change_user_roles(),
        change_details: a.can_change_tagline_avatar_name(),
        channels: a.can_create_rename_delete_channel(),
        view_history: a.can_view_history(),
    }
}

/// Decodes Steam's emoticon list sorted by use count then name.
pub fn emoticons_from_proto(list: &CMsgClientEmoticonList) -> Emoticons {
    let mut e = Emoticons {
        emoticons: list
            .emoticons
            .iter()
            .filter_map(|x| {
                Some(OwnedEmote {
                    name: model::chat::emoticon_name(x.name())?.to_string(),
                    app_id: x.appid(),
                    last_used: x.time_last_used(),
                    use_count: x.use_count(),
                })
            })
            .collect(),
        stickers: list
            .stickers
            .iter()
            .map(|x| OwnedEmote {
                name: x.name().to_string(),
                app_id: x.appid(),
                last_used: x.time_last_used(),
                use_count: x.use_count(),
            })
            .collect(),
        effects: list
            .effects
            .iter()
            .map(|x| OwnedEmote {
                name: x.name().to_string(),
                app_id: x.appid(),
                ..Default::default()
            })
            .collect(),
    };
    for l in [&mut e.emoticons, &mut e.stickers] {
        l.retain(|x| !x.name.is_empty());
        l.sort_by(|a, b| {
            b.use_count
                .cmp(&a.use_count)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
    }
    e.effects.retain(|x| !x.name.is_empty());
    e
}

/// Converts 1:1 friend message reactions from Steam history protobufs.
pub fn friend_reactions_from_proto(
    list: &[c_friend_messages_get_recent_messages_response::friend_message::MessageReaction],
    me: SteamId,
) -> Vec<MessageReaction> {
    let mine = model::steam_id_to_account(me);
    list.iter()
        .filter(|r| !r.reaction().is_empty() && !r.reactors.is_empty())
        .map(|r| MessageReaction {
            reaction_type: r.reaction_type() as i32,
            reaction: r.reaction().to_string(),
            count: r.reactors.len() as u32,
            reacted: r.reactors.contains(&mine),
        })
        .collect()
}

/// Parses group roles, member assignments, and user notification preferences.
pub fn parse(
    group: u64,
    st: &CChatRoomGroupState,
    user: Option<&CUserChatRoomGroupState>,
) -> GroupAdmin {
    let h = st.header_state.clone().unwrap_or_default();
    let roles = h
        .roles
        .iter()
        .map(|r| Role {
            id: r.role_id(),
            name: r.name().to_string(),
            ordinal: r.ordinal(),
            perms: h
                .role_actions
                .iter()
                .find(|a| a.role_id() == r.role_id())
                .map(perms)
                .unwrap_or_default(),
        })
        .collect();
    let default_role = h.default_role_id();
    let members = st
        .members
        .iter()
        .filter(|m| {
            matches!(
                m.state(),
                EChatRoomJoinState::KEChatRoomJoinStateDefault
                    | EChatRoomJoinState::KEChatRoomJoinStateJoined
            )
        })
        .map(|m| Member {
            steam_id: person(m.accountid()),
            roles: m
                .role_ids
                .iter()
                .copied()
                .filter(|r| *r != default_role)
                .collect(),
        })
        .collect();
    let (notify, room_notify, dms_allowed) = match user {
        Some(u) => (
            Notify::from_level(u.desktop_notification_level() as i32),
            u.user_chat_room_state
                .iter()
                .map(|r| {
                    (
                        r.chat_id(),
                        Notify::from_level(r.desktop_notification_level() as i32),
                    )
                })
                .filter(|(_, n)| *n != Notify::Inherit)
                .collect(),
            u.direct_messages_allowed(),
        ),
        None => (Notify::Inherit, vec![], false),
    };
    GroupAdmin {
        group,
        owner: person(h.accountid_owner()),
        default_role,
        roles,
        members,
        // Steam defaults unset group notification level to every message.
        notify: if notify == Notify::Inherit {
            Notify::All
        } else {
            notify
        },
        room_notify,
        dms_allowed,
        ..Default::default()
    }
}

/// Builds a SteamOxide `ChatGroup` from a fresh group state response.
pub fn group_from_state(id: u64, st: &CChatRoomGroupState, me: SteamId) -> ChatGroup {
    let mut g = ChatGroup {
        id,
        ..Default::default()
    };
    crate::chat_groups::apply_group_state(&mut g, st, None, me);
    g
}

/// Builds a notification or direct-message preference request for `op`.
pub fn prefs_request(
    group: u64,
    op: &AdminOp,
) -> Option<CChatRoomSetUserChatGroupPreferencesRequest> {
    use c_chat_room_set_user_chat_group_preferences_request::{
        ChatGroupPreferences, ChatRoomPreferences,
    };
    let mut req = CChatRoomSetUserChatGroupPreferencesRequest {
        chat_group_id: Some(group),
        ..Default::default()
    };
    match op {
        AdminOp::SetNotify(n) => {
            req.chat_group_preferences = Some(ChatGroupPreferences {
                desktop_notification_level: Some(n.level()),
                ..Default::default()
            });
        }
        AdminOp::SetDmsAllowed(on) => {
            req.chat_group_preferences = Some(ChatGroupPreferences {
                direct_messages_allowed: Some(*on),
                ..Default::default()
            });
        }
        AdminOp::SetRoomNotify { room, level } => {
            req.chat_room_preferences = vec![ChatRoomPreferences {
                chat_id: Some(*room),
                desktop_notification_level: Some(level.level()),
                ..Default::default()
            }];
        }
        _ => return None,
    }
    Some(req)
}

/// Builds an invite-link request (`seconds = None` maps to Steam's `0` = never).
pub fn link_request(
    group: u64,
    seconds: Option<u32>,
    room: u64,
) -> CChatRoomCreateInviteLinkRequest {
    CChatRoomCreateInviteLinkRequest {
        chat_group_id: Some(group),
        seconds_valid: Some(seconds.unwrap_or(0)),
        chat_id: (room != 0).then_some(room),
    }
}

/// Loads roles, members' roles, notification prefs, invite links, invites, and bans.
pub async fn load(conn: &Connection, group: u64) -> Result<GroupAdmin, String> {
    let st: CChatRoomGetChatRoomGroupStateResponse = conn
        .call(
            "ChatRoom.GetChatRoomGroupState#1",
            &CChatRoomGetChatRoomGroupStateRequest {
                chat_group_id: Some(group),
            },
        )
        .await
        .map_err(err)?;
    let mine: Option<CChatRoomGetMyChatRoomGroupsResponse> = conn
        .call(
            "ChatRoom.GetMyChatRoomGroups#1",
            &CChatRoomGetMyChatRoomGroupsRequest {},
        )
        .await
        .ok();
    let user = mine.as_ref().and_then(|m| {
        m.chat_room_groups.iter().find_map(|p| {
            p.user_chat_group_state
                .as_ref()
                .filter(|u| u.chat_group_id() == group)
        })
    });
    let mut a = parse(group, &st.state.unwrap_or_default(), user);
    if let Ok(r) = conn
        .call::<_, CChatRoomGetInviteLinksForGroupResponse>(
            "ChatRoom.GetInviteLinksForGroup#1",
            &CChatRoomGetInviteLinksForGroupRequest {
                chat_group_id: Some(group),
            },
        )
        .await
    {
        a.links = r
            .invite_links
            .iter()
            .map(|l| InviteLink {
                code: l.invite_code().to_string(),
                creator: l.steamid_creator(),
                expires: l.time_expires(),
                room: l.chat_id(),
            })
            .collect();
    }
    if let Ok(r) = conn
        .call::<_, CChatRoomGetInviteListResponse>(
            "ChatRoom.GetInviteList#1",
            &CChatRoomGetInviteListRequest {
                chat_group_id: Some(group),
            },
        )
        .await
    {
        a.invited = r
            .invites
            .iter()
            .map(|i| Listed {
                steam_id: person(i.accountid()),
                by: person(i.accountid_actor()),
                time: i.time_invited(),
                reason: String::new(),
            })
            .collect();
    }
    if let Ok(r) = conn
        .call::<_, CChatRoomGetBanListResponse>(
            "ChatRoom.GetBanList#1",
            &CChatRoomGetBanListRequest {
                chat_group_id: Some(group),
            },
        )
        .await
    {
        a.bans = r
            .bans
            .iter()
            .map(|b| Listed {
                steam_id: person(b.accountid()),
                by: person(b.accountid_actor()),
                time: b.time_banned(),
                reason: b.ban_reason().to_string(),
            })
            .collect();
    }
    Ok(a)
}

macro_rules! call {
    ($conn:expr, $method:literal, $resp:ty, $req:expr) => {
        $conn
            .call::<_, $resp>(concat!("ChatRoom.", $method, "#1"), &$req)
            .await
            .map(|_| ())
            .map_err(err)
    };
}

fn now() -> i32 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i32)
        .unwrap_or(0)
}

/// Runs one group chat administration operation and emits `Event::GroupAdmin`.
pub async fn run(
    conn: Connection,
    web: Option<Result<Arc<Web>, String>>,
    me: SteamId,
    active: crate::chat_groups::ActiveGroups,
    group: u64,
    op: AdminOp,
    sink: Sink,
) {
    let g = Some(group);
    let result: Result<(), String> = match &op {
        AdminOp::Load => {
            sink(Event::GroupAdmin(AdminEvent::Loaded {
                group,
                result: load(&conn, group).await,
            }));
            return;
        }
        AdminOp::SetNotify(_) | AdminOp::SetRoomNotify { .. } | AdminOp::SetDmsAllowed(_) => {
            match prefs_request(group, &op) {
                Some(req) => call!(
                    conn,
                    "SetUserChatGroupPreferences",
                    CChatRoomSetUserChatGroupPreferencesResponse,
                    req
                ),
                None => Ok(()),
            }
        }
        AdminOp::CreateInviteLink { seconds, room } => match conn
            .call::<_, CChatRoomCreateInviteLinkResponse>(
                "ChatRoom.CreateInviteLink#1",
                &link_request(group, *seconds, *room),
            )
            .await
        {
            Ok(r) => {
                let expires = if r.seconds_valid() == 0 {
                    0
                } else {
                    now() as u32 + r.seconds_valid()
                };
                sink(Event::GroupAdmin(AdminEvent::LinkCreated {
                    group,
                    link: InviteLink {
                        code: r.invite_code().to_string(),
                        creator: me,
                        expires,
                        room: *room,
                    },
                }));
                Ok(())
            }
            Err(e) => Err(err(e)),
        },
        AdminOp::DeleteInviteLink { code } => call!(
            conn,
            "DeleteInviteLink",
            CChatRoomDeleteInviteLinkResponse,
            CChatRoomDeleteInviteLinkRequest {
                chat_group_id: g,
                invite_code: Some(code.clone()),
            }
        ),
        AdminOp::InviteFriend { steam_id, room } => call!(
            conn,
            "InviteFriendToChatRoomGroup",
            CChatRoomInviteFriendToChatRoomGroupResponse,
            CChatRoomInviteFriendToChatRoomGroupRequest {
                chat_group_id: g,
                steamid: Some(*steam_id),
                chat_id: (*room != 0).then_some(*room),
                skip_friendsui_check: Some(true),
            }
        ),
        AdminOp::RevokeInvite { steam_id } => call!(
            conn,
            "RevokeInviteToGroup",
            CChatRoomRevokeInviteResponse,
            CChatRoomRevokeInviteRequest {
                chat_group_id: g,
                steamid: Some(*steam_id),
            }
        ),
        AdminOp::Rename { name } => call!(
            conn,
            "RenameChatRoomGroup",
            CChatRoomRenameChatRoomGroupResponse,
            CChatRoomRenameChatRoomGroupRequest {
                chat_group_id: g,
                name: Some(name.clone()),
            }
        ),
        AdminOp::SetTagline { tagline } => call!(
            conn,
            "SetChatRoomGroupTagline",
            CChatRoomSetChatRoomGroupTaglineResponse,
            CChatRoomSetChatRoomGroupTaglineRequest {
                chat_group_id: g,
                tagline: Some(tagline.clone()),
            }
        ),
        AdminOp::SetAvatar { path } => match web {
            Some(Ok(w)) => match std::fs::read(path) {
                Ok(bytes) => match upload_avatar(
                    &w,
                    &bytes,
                    &path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "icon.png".into()),
                )
                .await
                {
                    Ok(sha) => call!(
                        conn,
                        "SetChatRoomGroupAvatar",
                        CChatRoomSetChatRoomGroupAvatarResponse,
                        CChatRoomSetChatRoomGroupAvatarRequest {
                            chat_group_id: g,
                            avatar_sha: Some(sha),
                        }
                    ),
                    Err(e) => Err(e),
                },
                Err(e) => Err(err(e)),
            },
            Some(Err(e)) => Err(e),
            None => Err("Not signed in on the web".into()),
        },
        AdminOp::CreateRoom { name, voice } => call!(
            conn,
            "CreateChatRoom",
            CChatRoomCreateChatRoomResponse,
            CChatRoomCreateChatRoomRequest {
                chat_group_id: g,
                name: Some(name.clone()),
                allow_voice: Some(*voice),
            }
        ),
        AdminOp::DeleteRoom { room } => call!(
            conn,
            "DeleteChatRoom",
            CChatRoomDeleteChatRoomResponse,
            CChatRoomDeleteChatRoomRequest {
                chat_group_id: g,
                chat_id: Some(*room),
            }
        ),
        AdminOp::RenameRoom { room, name } => call!(
            conn,
            "RenameChatRoom",
            CChatRoomRenameChatRoomResponse,
            CChatRoomRenameChatRoomRequest {
                chat_group_id: g,
                chat_id: Some(*room),
                name: Some(name.clone()),
            }
        ),
        AdminOp::MoveRoom { room, after } => call!(
            conn,
            "ReorderChatRoom",
            CChatRoomReorderChatRoomResponse,
            CChatRoomReorderChatRoomRequest {
                chat_group_id: g,
                chat_id: Some(*room),
                move_after_chat_id: Some(*after),
            }
        ),
        AdminOp::CreateRole { name } => call!(
            conn,
            "CreateRole",
            CChatRoomCreateRoleResponse,
            CChatRoomCreateRoleRequest {
                chat_group_id: g,
                name: Some(name.clone()),
            }
        ),
        AdminOp::RenameRole { role, name } => call!(
            conn,
            "RenameRole",
            CChatRoomRenameRoleResponse,
            CChatRoomRenameRoleRequest {
                chat_group_id: g,
                role_id: Some(*role),
                name: Some(name.clone()),
            }
        ),
        AdminOp::DeleteRole { role } => call!(
            conn,
            "DeleteRole",
            CChatRoomDeleteRoleResponse,
            CChatRoomDeleteRoleRequest {
                chat_group_id: g,
                role_id: Some(*role),
            }
        ),
        AdminOp::SetRolePerms { role, perms } => call!(
            conn,
            "ReplaceRoleActions",
            CChatRoomReplaceRoleActionsResponse,
            CChatRoomReplaceRoleActionsRequest {
                chat_group_id: g,
                role_id: Some(*role),
                actions: Some(actions(*role, perms)),
            }
        ),
        AdminOp::AddRole { steam_id, role } => call!(
            conn,
            "AddRoleToUser",
            CChatRoomAddRoleToUserResponse,
            CChatRoomAddRoleToUserRequest {
                chat_group_id: g,
                role_id: Some(*role),
                steamid: Some(*steam_id),
            }
        ),
        AdminOp::RemoveRole { steam_id, role } => call!(
            conn,
            "DeleteRoleFromUser",
            CChatRoomDeleteRoleFromUserResponse,
            CChatRoomDeleteRoleFromUserRequest {
                chat_group_id: g,
                role_id: Some(*role),
                steamid: Some(*steam_id),
            }
        ),
        AdminOp::MakeAdmin { steam_id, name } => make_admin(&conn, group, *steam_id, name).await,
        AdminOp::Kick { steam_id } => call!(
            conn,
            "KickUserFromGroup",
            CChatRoomKickUserResponse,
            CChatRoomKickUserRequest {
                chat_group_id: g,
                steamid: Some(*steam_id),
                expiration: Some(now()),
            }
        ),
        AdminOp::Ban { steam_id, ban } => call!(
            conn,
            "SetUserBanState",
            CChatRoomSetUserBanStateResponse,
            CChatRoomSetUserBanStateRequest {
                chat_group_id: g,
                steamid: Some(*steam_id),
                ban_state: Some(*ban),
            }
        ),
        AdminOp::Leave => call!(
            conn,
            "LeaveChatRoomGroup",
            CChatRoomLeaveChatRoomGroupResponse,
            CChatRoomLeaveChatRoomGroupRequest { chat_group_id: g }
        ),
        AdminOp::Delete => delete(&conn, me, group).await,
        AdminOp::CreateGroup { name, invite } => match create(&conn, me, name, invite).await {
            Ok(created) => {
                sink(Event::GroupAdmin(AdminEvent::GroupCreated {
                    group: created,
                    members: vec![me],
                }));
                Ok(())
            }
            Err(e) => Err(e),
        },
    };
    let ok = result.is_ok();
    if let Err(e) = &result {
        sink(Event::Error(e.clone()));
    }
    sink(Event::GroupAdmin(AdminEvent::Done {
        group,
        op: op.clone(),
        result,
    }));
    if !ok {
        return;
    }
    if op.reloads() {
        sink(Event::GroupAdmin(AdminEvent::Loaded {
            group,
            result: load(&conn, group).await,
        }));
    }
    if matches!(
        op,
        AdminOp::Rename { .. }
            | AdminOp::SetTagline { .. }
            | AdminOp::SetAvatar { .. }
            | AdminOp::CreateRoom { .. }
            | AdminOp::DeleteRoom { .. }
            | AdminOp::RenameRoom { .. }
            | AdminOp::MoveRoom { .. }
            | AdminOp::Leave
            | AdminOp::Delete
            | AdminOp::Kick { .. }
            | AdminOp::Ban { .. }
    ) {
        crate::chat_groups::load_my_groups(conn, me, active, sink);
    }
}

async fn make_admin(conn: &Connection, group: u64, who: SteamId, name: &str) -> Result<(), String> {
    let a = load(conn, group).await?;
    let role = match a
        .roles
        .iter()
        .find(|r| r.id != a.default_role && r.perms.is_all())
    {
        Some(r) => r.id,
        None => {
            let r: CChatRoomCreateRoleResponse = conn
                .call(
                    "ChatRoom.CreateRole#1",
                    &CChatRoomCreateRoleRequest {
                        chat_group_id: Some(group),
                        name: Some(name.to_string()),
                    },
                )
                .await
                .map_err(err)?;
            let id = r
                .actions
                .as_ref()
                .map(|a| a.role_id())
                .filter(|id| *id != 0)
                .ok_or("Steam didn't make the role")?;
            call!(
                conn,
                "ReplaceRoleActions",
                CChatRoomReplaceRoleActionsResponse,
                CChatRoomReplaceRoleActionsRequest {
                    chat_group_id: Some(group),
                    role_id: Some(id),
                    actions: Some(actions(id, &RolePerms::ALL)),
                }
            )?;
            id
        }
    };
    call!(
        conn,
        "AddRoleToUser",
        CChatRoomAddRoleToUserResponse,
        CChatRoomAddRoleToUserRequest {
            chat_group_id: Some(group),
            role_id: Some(role),
            steamid: Some(who),
        }
    )
}

/// Steam has no delete-group call: drop invite links, kick everyone else, then leave.
async fn delete(conn: &Connection, me: SteamId, group: u64) -> Result<(), String> {
    let a = load(conn, group).await?;
    if a.owner != me {
        return Err("Only the owner can delete a group chat".into());
    }
    for l in &a.links {
        let _ = call!(
            conn,
            "DeleteInviteLink",
            CChatRoomDeleteInviteLinkResponse,
            CChatRoomDeleteInviteLinkRequest {
                chat_group_id: Some(group),
                invite_code: Some(l.code.clone()),
            }
        );
    }
    for i in &a.invited {
        let _ = call!(
            conn,
            "RevokeInviteToGroup",
            CChatRoomRevokeInviteResponse,
            CChatRoomRevokeInviteRequest {
                chat_group_id: Some(group),
                steamid: Some(i.steam_id),
            }
        );
    }
    for m in a.members.iter().filter(|m| m.steam_id != me) {
        call!(
            conn,
            "KickUserFromGroup",
            CChatRoomKickUserResponse,
            CChatRoomKickUserRequest {
                chat_group_id: Some(group),
                steamid: Some(m.steam_id),
                expiration: Some(now()),
            }
        )?;
    }
    call!(
        conn,
        "LeaveChatRoomGroup",
        CChatRoomLeaveChatRoomGroupResponse,
        CChatRoomLeaveChatRoomGroupRequest {
            chat_group_id: Some(group),
        }
    )
}

async fn create(
    conn: &Connection,
    me: SteamId,
    name: &str,
    invite: &[SteamId],
) -> Result<ChatGroup, String> {
    let req = CChatRoomCreateChatRoomGroupRequest {
        name: Some(name.to_string()),
        steamid_invitees: invite.to_vec(),
        ..Default::default()
    };
    let r: CChatRoomCreateChatRoomGroupResponse = conn
        .call("ChatRoom.CreateChatRoomGroup#1", &req)
        .await
        .map_err(err)?;
    let id = r.chat_group_id();
    if !name.trim().is_empty() {
        let _ = call!(
            conn,
            "SaveChatRoomGroup",
            CChatRoomSaveChatRoomGroupResponse,
            CChatRoomSaveChatRoomGroupRequest {
                chat_group_id: Some(id),
                name: Some(name.to_string()),
            }
        );
    }
    let mut g = group_from_state(id, &r.state.unwrap_or_default(), me);
    if g.name.is_empty() {
        g.name = name.to_string();
    }
    Ok(g)
}

async fn upload_avatar(web: &Web, bytes: &[u8], name: &str) -> Result<Vec<u8>, String> {
    use sha1::{Digest, Sha1};
    let sha = Sha1::digest(bytes).to_vec();
    let (w, h) = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(err)?
        .into_dimensions()
        .map_err(|_| "That file isn't a picture".to_string())?;
    let kind = match image::guess_format(bytes) {
        Ok(image::ImageFormat::Png) => "image/png",
        Ok(image::ImageFormat::Gif) => "image/gif",
        _ => "image/jpeg",
    };
    let fields = |extra: &[(&'static str, String)]| -> Vec<(&'static str, String)> {
        let mut f = vec![
            ("sessionid", web.session_id.clone()),
            ("l", "english".to_string()),
            ("file_size", bytes.len().to_string()),
            ("file_name", name.to_string()),
            ("file_sha", hex(&sha)),
            ("file_image_width", w.to_string()),
            ("file_image_height", h.to_string()),
            ("file_type", kind.to_string()),
        ];
        f.extend(extra.iter().map(|(k, v)| (*k, v.clone())));
        f
    };
    let begin: serde_json::Value = web
        .http
        .post(format!("{COMMUNITY}/chat/beginfileupload/"))
        .header("Referer", format!("{COMMUNITY}/chat/"))
        .form(&fields(&[]))
        .send()
        .await
        .map_err(err)?
        .json()
        .await
        .map_err(err)?;
    if begin["success"].as_i64() != Some(1) {
        return Err(format!(
            "Steam didn't take the picture ({})",
            begin["success"]
        ));
    }
    let r = &begin["result"];
    if r["use_https"].as_bool() != Some(true) && r["use_https"].as_i64() != Some(1) {
        return Err("Steam Chat returned an insecure avatar storage URL.".into());
    }
    let scheme = "https";
    let mut put = web
        .http
        .put(format!(
            "{scheme}://{}{}",
            r["url_host"].as_str().unwrap_or_default(),
            r["url_path"].as_str().unwrap_or_default()
        ))
        .body(bytes.to_vec());
    for hd in r["request_headers"].as_array().into_iter().flatten() {
        let (k, v) = (
            hd["name"].as_str().unwrap_or_default(),
            hd["value"].as_str().unwrap_or_default(),
        );
        if !k.eq_ignore_ascii_case("content-length") && !k.eq_ignore_ascii_case("host") {
            put = put.header(k, v);
        }
    }
    let up = put.send().await.map_err(err)?;
    if !up.status().is_success() {
        return Err(format!("Upload failed ({})", up.status()));
    }
    let s = |v: &serde_json::Value| {
        v.as_str()
            .map(str::to_string)
            .unwrap_or_else(|| v.to_string())
    };
    let mut extra = vec![
        ("success", "1".to_string()),
        ("ugcid", s(&r["ugcid"])),
        ("timestamp", s(&r["timestamp"])),
        ("spoiler", "0".to_string()),
    ];
    if let Some(hmac) = r
        .get("hmac")
        .and_then(|v| v.as_str())
        .filter(|v| !v.is_empty())
    {
        extra.push(("hmac", hmac.to_string()));
    }
    let commit: serde_json::Value = web
        .http
        .post(format!("{COMMUNITY}/chat/commitfileupload/"))
        .header("Referer", format!("{COMMUNITY}/chat/"))
        .form(&fields(&extra))
        .send()
        .await
        .map_err(err)?
        .json()
        .await
        .map_err(err)?;
    if commit["success"].as_i64() != Some(1) {
        return Err(format!(
            "Steam didn't keep the picture ({})",
            commit["success"]
        ));
    }
    Ok(sha)
}

/// Applies a group administration event to `State`.
pub fn apply(state: &mut crate::State, e: &AdminEvent) {
    match e {
        AdminEvent::Loaded { group, result } => {
            if result.is_ok() || !matches!(state.group_admin.get(group), Some(Ok(_))) {
                state.group_admin.insert(*group, result.clone());
            }
        }
        AdminEvent::LinkCreated { group, link } => {
            if let Some(Ok(a)) = state.group_admin.get_mut(group) {
                let mut link = link.clone();
                if link.creator == 0 {
                    link.creator = state.steam_id;
                }
                a.links.push(link);
            }
        }
        AdminEvent::GroupCreated { group, .. } => {
            state.chat_groups.insert(group.id, group.clone());
        }
        AdminEvent::Done { group, op, result } => {
            if result.is_err() {
                return;
            }
            if matches!(op, AdminOp::Leave | AdminOp::Delete) {
                state.chat_groups.remove(group);
                state.group_admin.remove(group);
                return;
            }
            if let Some(Ok(a)) = state.group_admin.get_mut(group) {
                a.apply(op);
            }
            if let Some(g) = state.chat_groups.get_mut(group) {
                match op {
                    AdminOp::Rename { name } => g.name = name.clone(),
                    AdminOp::SetTagline { tagline } => g.tagline = tagline.clone(),
                    AdminOp::CreateRoom { name, voice } => {
                        if state.link != crate::Link::Online {
                            let next_id = g.rooms.iter().map(|c| c.id).max().unwrap_or(0) + 1;
                            let sort = g.rooms.iter().map(|c| c.sort_order).max().unwrap_or(0) + 1;
                            g.rooms.push(ChatRoomChannel {
                                id: next_id,
                                name: name.clone(),
                                voice_allowed: *voice,
                                sort_order: sort,
                                ..Default::default()
                            });
                        }
                    }
                    AdminOp::RenameRoom { room, name } => {
                        if let Some(c) = g.rooms.iter_mut().find(|c| c.id == *room) {
                            c.name = name.clone();
                        }
                    }
                    AdminOp::DeleteRoom { room } => {
                        g.rooms.retain(|c| c.id != *room);
                    }
                    _ => {}
                }
            }
        }
    }
}

/// Applies a group administration operation locally in demo/offline mode.
pub fn offline(group: u64, op: AdminOp, me: SteamId, sink: &Sink) {
    match &op {
        AdminOp::Load => {}
        AdminOp::CreateInviteLink { seconds, room } => {
            let expires = seconds.map(|s| now() as u32 + s).unwrap_or(0);
            sink(Event::GroupAdmin(AdminEvent::LinkCreated {
                group,
                link: InviteLink {
                    code: format!("demo{:x}", now() as u32),
                    creator: me,
                    expires,
                    room: *room,
                },
            }));
        }
        _ => {}
    }
    sink(Event::GroupAdmin(AdminEvent::Done {
        group,
        op,
        result: Ok(()),
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn role_perms_round_trip_through_proto() {
        let p = RolePerms {
            chat: true,
            kick: true,
            invite: true,
            channels: true,
            ..Default::default()
        };
        assert_eq!(perms(&actions(42, &p)), p);
    }

    #[test]
    fn prefs_and_link_requests_map_fields() {
        let req = prefs_request(7, &AdminOp::SetNotify(Notify::Mentions)).unwrap();
        assert_eq!(req.chat_group_id(), 7);
        assert_eq!(
            req.chat_group_preferences
                .unwrap()
                .desktop_notification_level() as i32,
            Notify::Mentions.level()
        );
        assert!(prefs_request(7, &AdminOp::Leave).is_none());

        let l = link_request(7, None, 0);
        assert_eq!(l.seconds_valid(), 0);
        assert_eq!(l.chat_id, None);
        let l2 = link_request(7, Some(3600), 9);
        assert_eq!((l2.seconds_valid(), l2.chat_id), (3600, Some(9)));
    }
}
