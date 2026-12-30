//! Store curators: followed curators, top curators, curator detail pages,
//! follow/unfollow actions, and recommendations on game pages.

use super::{Load, Shared, Store, View, thousands};
use client::store_user::StoreUser;
use client::{Command, Event};
use egui::{Align, CornerRadius, CursorIcon, Frame, Label, Layout, Margin, Sense, Ui, vec2};
use extensions::Ctx;
use i18n::t;
use model::{AppId, SteamId};
use std::collections::{HashMap, HashSet};
use store::curators::{Curator, Pick, Picks, Verdict};
use ui::{Theme, icons, widgets as w};

const PAGE: u32 = 20;
const FOLLOWED: usize = 12;

#[derive(Default)]
pub(super) struct Curators {
    account: SteamId,
    user: Option<Result<StoreUser, String>>,
    user_requested: bool,
    top: Vec<Shared<(Vec<Curator>, u64)>>,
    info: HashMap<u32, Shared<Curator>>,
    picks: HashMap<u32, Vec<Shared<Picks>>>,
    busy: HashSet<u32>,
    show_all: bool,
}

impl Curators {
    pub(super) fn clear(&mut self) {
        self.top.clear();
        self.info.clear();
        self.picks.clear();
    }

    pub(super) fn user(&self) -> Option<&StoreUser> {
        self.user.as_ref().and_then(|r| r.as_ref().ok())
    }
}

fn snapshot<T: Clone>(slot: &Shared<T>) -> Option<Result<T, String>> {
    match &*slot.lock().unwrap_or_else(|e| e.into_inner()) {
        Load::Loading => None,
        Load::Ready(v) => Some(Ok(v.clone())),
        Load::Failed(e) => Some(Err(e.clone())),
    }
}

impl Store {
    pub(super) fn curators_event(&mut self, event: &Event, ctx: &mut Ctx) {
        match event {
            Event::StoreUser(res) => {
                self.curators.user = Some(res.clone());
                self.curators.user_requested = false;
            }
            Event::CuratorFollowed {
                clan,
                follow,
                result,
            } => {
                self.curators.busy.remove(clan);
                match result {
                    Ok(()) => {
                        if let Some(Ok(u)) = self.curators.user.as_mut() {
                            if *follow {
                                if !u.followed.contains(clan) {
                                    u.followed.push(*clan);
                                    u.followed.sort_unstable();
                                }
                            } else {
                                u.followed.retain(|c| c != clan);
                            }
                        }
                        ctx.send(Command::LoadStoreUser);
                        ctx.toast(if *follow {
                            t!("Following curator")
                        } else {
                            t!("Unfollowed curator")
                        });
                    }
                    Err(e) => ctx.toast(i18n::tr_dyn(e)),
                }
            }
            _ => {}
        }
    }

    pub(super) fn ensure_store_user(&mut self, ctx: &mut Ctx) {
        if ctx.state.steam_id == 0 {
            return;
        }
        if self.curators.account != ctx.state.steam_id {
            self.curators.account = ctx.state.steam_id;
            self.curators.user = None;
            self.curators.user_requested = false;
            self.curators.busy.clear();
        }
        if self.curators.user.is_none() && !self.curators.user_requested {
            self.curators.user_requested = true;
            ctx.send(Command::LoadStoreUser);
        }
    }

    fn curator_info(&mut self, id: u32) -> Option<Result<Curator, String>> {
        if !self.curators.info.contains_key(&id) {
            let api = self.api.clone();
            let slot = self.fetch(async move { api.curator(id).await });
            self.curators.info.insert(id, slot);
        }
        snapshot(self.curators.info.get(&id)?)
    }

    fn curator_top_page(&mut self, index: usize) -> Option<Result<(Vec<Curator>, u64), String>> {
        while self.curators.top.len() <= index {
            let start = (self.curators.top.len() as u32) * PAGE;
            let api = self.api.clone();
            let slot = self.fetch(async move { api.top_curators(start, PAGE).await });
            self.curators.top.push(slot);
        }
        snapshot(&self.curators.top[index])
    }

    fn curator_picks_page(&mut self, id: u32, index: usize) -> Option<Result<Picks, String>> {
        let len = self.curators.picks.get(&id).map_or(0, Vec::len);
        for next in len..=index {
            let start = (next as u32) * PAGE;
            let api = self.api.clone();
            let slot = self.fetch(async move { api.curator_picks(id, start, PAGE).await });
            self.curators.picks.entry(id).or_default().push(slot);
        }
        snapshot(&self.curators.picks.get(&id)?[index])
    }

    pub(super) fn curators_page(&mut self, ui: &mut Ui, t: &Theme, ctx: &mut Ctx) {
        self.ensure_store_user(ctx);
        ui.label(w::text_bold(t!("Steam Curators"), 26.0, t.text));
        ui.add_space(4.0);
        ui.label(w::text(
            t!("Follow curators to see their recommendations on game pages."),
            13.5,
            t.text_dim,
        ));
        ui.add_space(16.0);

        let followed: Vec<u32> = self
            .curators
            .user()
            .map(|u| u.followed.clone())
            .unwrap_or_default();
        if !self.curators.user_requested
            && let Some(Err(e)) = self
                .curators
                .user
                .as_ref()
                .map(|r| r.as_ref().map_err(Clone::clone))
        {
            let mut retry_user = false;
            ui.horizontal(|ui| {
                ui.label(w::text(e, 12.5, t.danger));
                if w::button(
                    ui,
                    t,
                    Some(icons::REFRESH),
                    t!("Retry"),
                    w::Kind::Ghost,
                    w::Size::Sm,
                )
                .clicked()
                {
                    retry_user = true;
                }
            });
            if retry_user {
                self.curators.user = None;
                self.ensure_store_user(ctx);
            }
            ui.add_space(8.0);
        }
        if !followed.is_empty() {
            ui.label(w::text_bold(
                format!("{}  ·  {}", t!("Following"), followed.len()),
                16.0,
                t.text,
            ));
            ui.add_space(8.0);
            let limit = if self.curators.show_all {
                followed.len()
            } else {
                FOLLOWED.min(followed.len())
            };
            let mut open = None;
            for &id in &followed[..limit] {
                if let Some(Ok(c)) = self.curator_info(id) {
                    if curator_row(ui, t, &c) {
                        open = Some(id);
                    }
                    ui.add_space(6.0);
                }
            }
            if followed.len() > FOLLOWED {
                let label = if self.curators.show_all {
                    t!("Show less")
                } else {
                    t!("Show all")
                };
                if w::button(ui, t, None, label, w::Kind::Ghost, w::Size::Sm).clicked() {
                    self.curators.show_all = !self.curators.show_all;
                }
            }
            if let Some(id) = open {
                self.open(View::Curator(id));
            }
            ui.add_space(18.0);
        }

        ui.label(w::text_bold(t!("Top Curators"), 16.0, t.text));
        ui.add_space(8.0);
        let loaded = self.curators.top.len().max(1);
        let mut total = 0u64;
        let mut open = None;
        let mut any_loading = false;
        let mut has_error = None;
        for idx in 0..loaded {
            match self.curator_top_page(idx) {
                None => any_loading = true,
                Some(Err(e)) => has_error = Some(e),
                Some(Ok((list, tot))) => {
                    total = tot;
                    for c in &list {
                        if curator_row(ui, t, c) {
                            open = Some(c.id);
                        }
                        ui.add_space(6.0);
                    }
                }
            }
        }
        if let Some(e) = has_error {
            ui.label(w::text(e, 13.0, t.danger));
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
                self.curators.top.clear();
            }
        } else if any_loading {
            w::loading(ui, t, t!("Loading…"));
        } else if (loaded as u64) * (PAGE as u64) < total
            && w::button(
                ui,
                t,
                None,
                t!("Load more"),
                w::Kind::Secondary,
                w::Size::Md,
            )
            .clicked()
        {
            let _ = self.curator_top_page(loaded);
        }
        if let Some(id) = open {
            self.open(View::Curator(id));
        }
    }

    pub(super) fn curator_page(&mut self, ui: &mut Ui, t: &Theme, ctx: &mut Ctx, id: u32) {
        self.ensure_store_user(ctx);
        if w::button(
            ui,
            t,
            Some(icons::CARET_LEFT),
            t!("Steam Curators"),
            w::Kind::Ghost,
            w::Size::Sm,
        )
        .clicked()
        {
            self.open(View::Curators);
        }
        ui.add_space(10.0);
        let c = match self.curator_info(id) {
            None => return w::loading(ui, t, t!("Loading…")),
            Some(Err(e)) => {
                ui.label(w::text(e, 13.5, t.danger));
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
                    self.curators.info.remove(&id);
                }
                return;
            }
            Some(Ok(c)) => c,
        };
        let is_following = self
            .curators
            .user()
            .is_some_and(|u| u.followed.contains(&id));
        let busy = self.curators.busy.contains(&id);
        w::card(t).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(72.0, 72.0), Sense::hover());
                w::image_or_skeleton(ui, t, r, &c.avatar, t.corner_small());
                ui.add_space(12.0);
                ui.vertical(|ui| {
                    ui.label(w::text_bold(&c.name, 22.0, t.text));
                    if !c.description.is_empty() {
                        ui.add(egui::Label::new(w::text(&c.description, 13.5, t.text_dim)).wrap());
                    }
                    ui.label(w::text(
                        format!(
                            "{}  ·  {}",
                            t!("{n} followers", n = thousands(c.followers)),
                            t!("{n} reviews", n = thousands(c.reviews))
                        ),
                        12.5,
                        t.text_faint,
                    ));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ctx.state.steam_id != 0 {
                        let label = if busy {
                            t!("Working…")
                        } else if is_following {
                            t!("Following")
                        } else {
                            t!("Follow")
                        };
                        let kind = if is_following {
                            w::Kind::Secondary
                        } else {
                            w::Kind::Primary
                        };
                        if ui
                            .add_enabled_ui(!busy, |ui| {
                                w::button(ui, t, None, label, kind, w::Size::Md).clicked()
                            })
                            .inner
                        {
                            self.curators.busy.insert(id);
                            ctx.send(Command::FollowCurator {
                                clan: id,
                                follow: !is_following,
                            });
                        }
                    }
                });
            });
        });
        ui.add_space(16.0);
        let loaded = self.curators.picks.get(&id).map_or(1, |v| v.len().max(1));
        let mut total = 0u64;
        let mut open_app = None;
        let mut any_loading = false;
        let mut has_error = None;
        for idx in 0..loaded {
            match self.curator_picks_page(id, idx) {
                None => any_loading = true,
                Some(Err(e)) => has_error = Some(e),
                Some(Ok(page)) => {
                    total = page.total;
                    for p in &page.items {
                        if pick_row(ui, t, p) {
                            open_app = Some(p.app_id);
                        }
                        ui.add_space(8.0);
                    }
                }
            }
        }
        if let Some(e) = has_error {
            ui.label(w::text(e, 13.0, t.danger));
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
                self.curators.picks.remove(&id);
            }
        } else if any_loading {
            w::loading(ui, t, t!("Loading…"));
        } else if (loaded as u64) * (PAGE as u64) < total
            && w::button(
                ui,
                t,
                None,
                t!("Load more"),
                w::Kind::Secondary,
                w::Size::Md,
            )
            .clicked()
        {
            let _ = self.curator_picks_page(id, loaded);
        }
        if let Some(app) = open_app {
            self.open(View::App(app));
        }
    }

    pub(super) fn app_curators(&mut self, ui: &mut Ui, t: &Theme, ctx: &mut Ctx, app: AppId) {
        self.ensure_store_user(ctx);
        let who: Vec<u32> = self
            .curators
            .user()
            .and_then(|u| u.recommends.get(&app))
            .cloned()
            .unwrap_or_default();
        if who.is_empty() {
            return;
        }
        w::card(t).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(w::text_semibold(
                t!("Recommended by curators you follow"),
                14.0,
                t.text,
            ));
            ui.add_space(6.0);
            let mut open = None;
            for cid in who {
                let name = match self.curator_info(cid) {
                    Some(Ok(c)) => c.name,
                    _ => format!("#{cid}"),
                };
                if ui
                    .link(w::text(name, 13.0, t.accent_text()))
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .clicked()
                {
                    open = Some(cid);
                }
            }
            if let Some(cid) = open {
                self.open(View::Curator(cid));
            }
        });
        ui.add_space(12.0);
    }
}

fn curator_row(ui: &mut Ui, t: &Theme, c: &Curator) -> bool {
    let mut clicked = false;
    let resp = Frame::new()
        .fill(t.surface)
        .stroke(egui::Stroke::new(1.0, t.border))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(52.0, 52.0), Sense::hover());
                w::image_or_skeleton(ui, t, r, &c.avatar, t.corner_small());
                ui.add_space(10.0);
                ui.vertical(|ui| {
                    ui.label(w::text_semibold(&c.name, 15.0, t.text));
                    if !c.description.is_empty() {
                        ui.add(Label::new(w::text(&c.description, 12.5, t.text_dim)).truncate());
                    }
                    ui.label(w::text(
                        format!(
                            "{}  ·  {}",
                            t!("{n} followers", n = thousands(c.followers)),
                            t!("{n} reviews", n = thousands(c.reviews))
                        ),
                        12.0,
                        t.text_faint,
                    ));
                });
            });
        });
    let hit = resp
        .response
        .interact(Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    if hit.clicked() {
        clicked = true;
    }
    clicked
}

fn pick_row(ui: &mut Ui, t: &Theme, p: &Pick) -> bool {
    let verdict_label = match p.verdict {
        Verdict::Recommended => (t!("Recommended"), t.play),
        Verdict::NotRecommended => (t!("Not recommended"), t.danger),
        Verdict::Informational => (t!("Informational"), t.text_dim),
    };
    let resp = Frame::new()
        .fill(t.surface)
        .stroke(egui::Stroke::new(1.0, t.border))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(138.0, 64.0), Sense::hover());
                w::image_or_skeleton(ui, t, r, &p.art, t.corner_small());
                ui.add_space(10.0);
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        ui.label(w::text_semibold(&p.name, 14.5, t.text));
                        ui.label(w::text(verdict_label.0, 12.0, verdict_label.1));
                    });
                    if !p.blurb.is_empty() {
                        ui.add(Label::new(w::text(&p.blurb, 13.0, t.text_dim)).wrap());
                    }
                    if !p.date.is_empty() || !p.price.is_empty() {
                        ui.label(w::text(
                            format!("{}  {}", p.date, p.price).trim().to_string(),
                            12.0,
                            t.text_faint,
                        ));
                    }
                });
            });
        });
    resp.response
        .interact(Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand)
        .clicked()
}
