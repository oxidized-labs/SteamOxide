//! Store bundle and package pages: included items, ownership status,
//! bundle discounts, and adding to the cart.

use super::{Load, Shared, Store, View};
use client::Command;
use egui::{Align, CornerRadius, CursorIcon, Frame, Layout, Margin, Sense, Ui, vec2};
use extensions::Ctx;
use i18n::t;
use model::AppId;
use std::collections::HashMap;
use store::offers::{Offer, OfferKind, OfferLink, OfferPart, YourPrice};
use ui::{Theme, icons, widgets as w};

#[derive(Default)]
pub(super) struct Offers {
    pages: HashMap<(OfferKind, u32), Shared<Offer>>,
    links: HashMap<AppId, Shared<Vec<OfferLink>>>,
}

impl Offers {
    pub(super) fn clear(&mut self) {
        self.pages.clear();
        self.links.clear();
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
    fn offer(&mut self, kind: OfferKind, id: u32) -> Option<Result<Offer, String>> {
        if !self.offers.pages.contains_key(&(kind, id)) {
            let api = self.api.clone();
            let slot = self.fetch(async move { api.offer(kind, id).await });
            self.offers.pages.insert((kind, id), slot);
        }
        snapshot(self.offers.pages.get(&(kind, id))?)
    }

    fn part_owned(&self, ctx: &Ctx, p: &OfferPart) -> bool {
        let user = self.curators.user();
        if p.package_id != 0 && user.is_some_and(|u| u.owned_packages.contains(&p.package_id)) {
            return true;
        }
        // Use account ownership rather than local installs, which can come from another account.
        !p.apps.is_empty()
            && p.apps.iter().all(|a| {
                ctx.state
                    .apps
                    .as_ref()
                    .is_some_and(|apps| apps.contains_key(a))
                    || user.is_some_and(|u| u.owned_apps.contains(a))
            })
    }

    fn offer_links(&mut self, app: AppId) -> Option<Result<Vec<OfferLink>, String>> {
        if !self.offers.links.contains_key(&app) {
            let api = self.api.clone();
            let slot = self.fetch(async move { api.offers_for_app(app).await });
            self.offers.links.insert(app, slot);
        }
        snapshot(self.offers.links.get(&app)?)
    }

    pub(super) fn app_offers(&mut self, ui: &mut Ui, t: &Theme, app: AppId) {
        let links = match self.offer_links(app) {
            Some(Ok(l)) if !l.is_empty() => l,
            _ => return,
        };
        w::card(t).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(w::text_semibold(t!("Bundles and editions"), 14.0, t.text));
            ui.add_space(6.0);
            let mut open = None;
            for link in &links {
                let kind_label = match link.kind {
                    OfferKind::Bundle => t!("Bundle"),
                    OfferKind::Package => t!("Package"),
                };
                if ui
                    .horizontal(|ui| {
                        let r = ui
                            .link(w::text(&link.name, 13.0, t.accent_text()))
                            .on_hover_cursor(CursorIcon::PointingHand);
                        ui.label(w::text(kind_label, 11.5, t.text_faint));
                        r.clicked()
                    })
                    .inner
                {
                    open = Some((link.kind, link.id));
                }
            }
            if let Some((kind, id)) = open {
                self.open(View::Offer(kind, id));
            }
        });
        ui.add_space(12.0);
    }

    pub(super) fn offer_page(
        &mut self,
        ui: &mut Ui,
        t: &Theme,
        ctx: &mut Ctx,
        kind: OfferKind,
        id: u32,
    ) {
        self.ensure_store_user(ctx);
        let offer = match self.offer(kind, id) {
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
                    self.offers.pages.remove(&(kind, id));
                }
                return;
            }
            Some(Ok(o)) => o,
        };
        let owned_flags: Vec<bool> = offer
            .parts
            .iter()
            .map(|p| self.part_owned(ctx, p))
            .collect();
        let owned_n = owned_flags.iter().filter(|b| **b).count();
        let your_price = offer.your_price(|p| self.part_owned(ctx, p));
        let kind_label = match kind {
            OfferKind::Bundle => t!("Bundle"),
            OfferKind::Package => t!("Package"),
        };

        w::card(t).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(230.0, 108.0), Sense::hover());
                w::image_or_skeleton(ui, t, r, &offer.art, t.corner_small());
                ui.add_space(14.0);
                ui.vertical(|ui| {
                    ui.label(w::text(kind_label, 12.0, t.text_faint));
                    ui.label(w::text_bold(&offer.name, 22.0, t.text));
                    if offer.bundle_pct > 0 {
                        ui.label(w::text(
                            t!("Bundle discount: -{n}%", n = offer.bundle_pct),
                            13.0,
                            t.play,
                        ));
                    }
                    if owned_n > 0 {
                        ui.label(w::text(
                            t!(
                                "You own {owned} of {total} items",
                                owned = owned_n,
                                total = offer.parts.len()
                            ),
                            13.0,
                            t.text_dim,
                        ));
                    }
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if matches!(your_price, YourPrice::OwnAll) {
                        w::pill(ui, t!("In library"), t.text, t.raised);
                    } else if offer.cents.is_some() || !offer.price.is_empty() {
                        let label = if ctx.state.steam_id != 0 {
                            t!("Add to cart")
                        } else {
                            t!("Open on Steam")
                        };
                        if w::button(
                            ui,
                            t,
                            Some(icons::CART),
                            label,
                            w::Kind::Primary,
                            w::Size::Md,
                        )
                        .clicked()
                        {
                            if ctx.state.steam_id == 0 {
                                let path = match kind {
                                    OfferKind::Bundle => format!("bundle/{id}"),
                                    OfferKind::Package => format!("sub/{id}"),
                                };
                                crate::links::open_http(&format!(
                                    "https://store.steampowered.com/{path}/"
                                ));
                            } else {
                                match kind {
                                    OfferKind::Bundle => {
                                        ctx.send(Command::AddBundleToCart {
                                            bundle_id: id,
                                            gift: false,
                                        });
                                    }
                                    OfferKind::Package => {
                                        ctx.send(Command::CartAdd {
                                            package_id: id,
                                            gift: false,
                                            gift_to: None,
                                        });
                                    }
                                }
                            }
                        }
                        let price_text = match &your_price {
                            YourPrice::Complete { text, .. } => text.as_str(),
                            YourPrice::InCart { .. } => t!("See price in cart"),
                            _ => offer.price.as_str(),
                        };
                        if !price_text.is_empty() {
                            ui.label(w::text_bold(price_text, 18.0, t.text));
                        }
                        if offer.discount_pct > 0 {
                            w::pill(ui, &format!("-{}%", offer.discount_pct), t.text, t.play);
                        }
                    }
                });
            });
        });

        ui.add_space(16.0);
        ui.label(w::text_bold(t!("Included items"), 16.0, t.text));
        ui.add_space(8.0);
        let mut open_app = None;
        for (p, owned) in offer.parts.iter().zip(owned_flags.iter().copied()) {
            let resp = Frame::new()
                .fill(t.surface)
                .stroke(egui::Stroke::new(1.0, t.border))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(vec2(120.0, 56.0), Sense::hover());
                        w::image_or_skeleton(ui, t, r, &p.art, t.corner_small());
                        ui.add_space(10.0);
                        ui.vertical(|ui| {
                            ui.label(w::text_semibold(&p.name, 14.0, t.text));
                            if owned {
                                ui.label(w::text(t!("In library"), 12.0, t.play));
                            }
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if !p.price.is_empty() {
                                ui.label(w::text(&p.price, 13.5, t.text_dim));
                            }
                        });
                    });
                });
            if let Some(&app) = p.apps.first()
                && resp
                    .response
                    .interact(Sense::click())
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .clicked()
            {
                open_app = Some(app);
            }
            ui.add_space(6.0);
        }
        if let Some(app) = open_app {
            self.open(View::App(app));
        }
    }
}
