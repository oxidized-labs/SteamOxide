//! Dedicated Store Search ("All Products") page styled with `ui::Theme` so it
//! follows every theme in `crates/themes` without relying on `client_look.rs`.

use super::{Load, Shared, Store, View, thousands};
use egui::{Align, CornerRadius, CursorIcon, Frame, Layout, Margin, Sense, Ui, vec2};
use extensions::Ctx;
use i18n::t;
use std::collections::{HashMap, HashSet};
use store::offers::OfferKind;
use store::search::{Filters, Found, PAGE, Product, Results, Search};
use ui::{Theme, icons, widgets as w};

const SORTS: [(&str, &str); 6] = [
    ("", "Relevance"),
    ("Released_DESC", "Release date"),
    ("Name_ASC", "Name"),
    ("Price_ASC", "Lowest price"),
    ("Price_DESC", "Highest price"),
    ("Reviews_DESC", "User Reviews"),
];

#[derive(Default)]
pub(super) struct Products {
    query: String,
    search: Search,
    term_input: String,
    filters: Option<Shared<Filters>>,
    pages: Vec<Shared<Results>>,
    cache: HashMap<String, Vec<Shared<Results>>>,
    expanded_groups: HashSet<String>,
    hide_ignored: bool,
    hide_owned: bool,
    hide_wishlisted: bool,
}

impl Products {
    pub(super) fn clear(&mut self) {
        self.filters = None;
        self.pages.clear();
        self.cache.clear();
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
    pub(super) fn open_products(&mut self, query: String) {
        let parsed = Search::from_query(&query);
        self.products.term_input = parsed.term.clone();
        self.products.search = parsed;
        self.products.query = query.clone();
        self.products.pages = self.products.cache.get(&query).cloned().unwrap_or_default();
        self.open(View::Products(query));
    }

    pub(super) fn start_products_term(&mut self, term: String) {
        let s = Search::term(&term);
        self.open_products(s.to_query());
    }

    fn apply_products_search(&mut self) {
        let q = self.products.search.to_query();
        self.open_products(q);
    }

    fn ensure_products_filters(&mut self) -> Option<Result<Filters, String>> {
        if self.products.filters.is_none() {
            let api = self.api.clone();
            self.products.filters = Some(self.fetch(async move { api.search_filters().await }));
        }
        snapshot(self.products.filters.as_ref()?)
    }

    fn ensure_products_page(&mut self, index: usize) -> Option<Result<Results, String>> {
        let key = self.products.query.clone();
        while self.products.pages.len() <= index {
            let start = (self.products.pages.len() as u32) * PAGE;
            let s = self.products.search.clone();
            let api = self.api.clone();
            let slot = self.fetch(async move { api.search_page(&s, start).await });
            self.products.pages.push(slot);
        }
        self.products.cache.insert(key, self.products.pages.clone());
        snapshot(&self.products.pages[index])
    }

    pub(super) fn products_page(&mut self, ui: &mut Ui, t: &Theme, ctx: &mut Ctx, query: &str) {
        if self.products.query != query {
            let parsed = Search::from_query(query);
            self.products.term_input = parsed.term.clone();
            self.products.search = parsed;
            self.products.query = query.to_string();
            self.products.pages = self.products.cache.get(query).cloned().unwrap_or_default();
        }
        let wishlisted: HashSet<u32> = ctx
            .state
            .wishlist
            .as_ref()
            .map(|w| w.iter().map(|(id, _)| *id).collect())
            .unwrap_or_default();

        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
            let resp = w::search(
                ui,
                t,
                &mut self.products.term_input,
                t!("Search the store"),
                320.0,
            );
            let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if w::button(
                ui,
                t,
                Some(icons::SEARCH),
                t!("Search"),
                w::Kind::Primary,
                w::Size::Md,
            )
            .clicked()
                || enter
            {
                self.products.search.term = self.products.term_input.trim().to_string();
                self.apply_products_search();
                return;
            }
            ui.label(w::text(t!("Sort by"), 13.0, t.text_dim));
            let sort_label = |code: &str| match code {
                "Released_DESC" => t!("Release date"),
                "Name_ASC" => t!("Name"),
                "Price_ASC" => t!("Lowest price"),
                "Price_DESC" => t!("Highest price"),
                "Reviews_DESC" => t!("User Reviews"),
                _ => t!("Relevance"),
            };
            let current_sort = sort_label(self.products.search.sort.as_str());
            let mut sort_changed = false;
            egui::ComboBox::from_id_salt("store-products-sort")
                .selected_text(current_sort)
                .width(160.0)
                .show_ui(ui, |ui| {
                    for (code, _) in SORTS {
                        if ui
                            .selectable_label(self.products.search.sort == code, sort_label(code))
                            .clicked()
                        {
                            self.products.search.sort = code.to_string();
                            sort_changed = true;
                        }
                    }
                });
            if sort_changed {
                self.apply_products_search();
            }
        });
        ui.add_space(12.0);

        let filters = self.ensure_products_filters();
        let loaded = self.products.pages.len().max(1);
        let mut results = Vec::new();
        let mut total = 0u64;
        let mut any_loading = false;
        let mut error = None;
        for idx in 0..loaded {
            match self.ensure_products_page(idx) {
                None => any_loading = true,
                Some(Err(e)) => error = Some(e),
                Some(Ok(r)) => {
                    total = r.total;
                    results.extend(r.items);
                }
            }
        }

        let mut left_out = 0usize;
        let visible: Vec<&Found> = results
            .iter()
            .filter(|p| {
                let hidden_content = p.descriptors.iter().any(|d| self.hidden.contains(d));
                let hide = hidden_content
                    || match p.product {
                        Product::App(id) => {
                            (self.products.hide_owned && self.owned.contains(&id))
                                || (self.products.hide_ignored
                                    && ctx.state.ignored_apps.contains(&id))
                                || (self.products.hide_wishlisted && wishlisted.contains(&id))
                        }
                        _ => false,
                    };
                if hide {
                    left_out += 1;
                }
                !hide
            })
            .collect();

        let side_w = 240.0;
        let mut toggle_pick: Option<(String, String)> = None;
        let mut new_max_price: Option<String> = None;
        let mut open_view: Option<View> = None;

        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 20.0;
            ui.vertical(|ui| {
                let main_w = (ui.available_width() - side_w - 20.0).max(320.0);
                ui.set_width(main_w);
                if total > 0 || !any_loading {
                    let mut note = t!("{n} results match your search.", n = thousands(total));
                    if left_out > 0 {
                        note = format!(
                            "{note} {}",
                            t!(
                                "{n} of the titles so far are hidden because of your preferences.",
                                n = thousands(left_out as u64)
                            )
                        );
                    }
                    ui.label(w::text(note, 13.0, t.text_dim));
                    ui.add_space(8.0);
                }
                if let Some(e) = error {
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
                        self.products.pages.clear();
                    }
                    return;
                }
                if visible.is_empty() && !any_loading {
                    w::empty(
                        ui,
                        t,
                        icons::SEARCH,
                        t!("No results"),
                        t!("Try another search or remove some filters."),
                    );
                } else {
                    for p in &visible {
                        if product_row(ui, t, p) {
                            open_view = match p.product {
                                Product::App(id) => Some(View::App(id)),
                                Product::Bundle(id) => Some(View::Offer(OfferKind::Bundle, id)),
                                Product::Package(id) => Some(View::Offer(OfferKind::Package, id)),
                            };
                        }
                        ui.add_space(6.0);
                    }
                }
                if any_loading {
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
                    let _ = self.ensure_products_page(loaded);
                }
            });

            ui.vertical(|ui| {
                ui.set_width(side_w);
                w::card(t).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(w::text_semibold(t!("Hide"), 14.0, t.text));
                    w::check(ui, t, &mut self.products.hide_owned, t!("Owned"));
                    w::check(ui, t, &mut self.products.hide_ignored, t!("Ignored"));
                    w::check(ui, t, &mut self.products.hide_wishlisted, t!("Wishlisted"));
                });
                match &filters {
                    Some(Err(e)) => {
                        ui.add_space(8.0);
                        w::card(t).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(w::text(e, 12.5, t.danger));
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
                                self.products.filters = None;
                            }
                        });
                    }
                    Some(Ok(filters)) => {
                        if !filters.prices.is_empty() {
                            ui.add_space(8.0);
                            w::card(t).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.label(w::text_semibold(t!("PRICE"), 13.5, t.text));
                                ui.add_space(4.0);
                                if w::radio(
                                    ui,
                                    t,
                                    self.products.search.max_price.is_empty(),
                                    t!("Any price"),
                                )
                                .clicked()
                                {
                                    new_max_price = Some(String::new());
                                }
                                for (val, label) in &filters.prices {
                                    if w::radio(
                                        ui,
                                        t,
                                        self.products.search.max_price == *val,
                                        label,
                                    )
                                    .clicked()
                                    {
                                        new_max_price = Some(val.clone());
                                    }
                                }
                            });
                        }
                        for g in &filters.groups {
                            ui.add_space(8.0);
                            let expanded = self.products.expanded_groups.contains(&g.id);
                            w::card(t).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.label(w::text_semibold(&g.title, 13.5, t.text));
                                ui.add_space(4.0);
                                for (i, ch) in g.choices.iter().enumerate() {
                                    let mut on = self.products.search.has(&ch.param, &ch.value);
                                    if !expanded && i >= 12 && !on {
                                        continue;
                                    }
                                    if w::check(ui, t, &mut on, &ch.label).changed() {
                                        toggle_pick = Some((ch.param.clone(), ch.value.clone()));
                                    }
                                }
                                if g.choices.len() > 12 {
                                    let label = if expanded {
                                        t!("Show less")
                                    } else {
                                        t!("Show all")
                                    };
                                    if w::button(ui, t, None, label, w::Kind::Ghost, w::Size::Sm)
                                        .clicked()
                                    {
                                        if expanded {
                                            self.products.expanded_groups.remove(&g.id);
                                        } else {
                                            self.products.expanded_groups.insert(g.id.clone());
                                        }
                                    }
                                }
                            });
                        }
                    }
                    None => {}
                }
            });
        });

        if let Some(max_price) = new_max_price {
            self.products.search.max_price = max_price;
            self.apply_products_search();
            return;
        }
        if let Some((param, value)) = toggle_pick {
            self.products.search.toggle(&param, &value);
            self.apply_products_search();
            return;
        }
        if let Some(v) = open_view {
            self.open(v);
        }
    }
}

fn product_row(ui: &mut Ui, t: &Theme, p: &Found) -> bool {
    let resp = Frame::new()
        .fill(t.surface)
        .stroke(egui::Stroke::new(1.0, t.border))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(120.0, 45.0), Sense::hover());
                w::image_or_skeleton(ui, t, r, &p.picture, t.corner_small());
                ui.add_space(10.0);
                ui.vertical(|ui| {
                    ui.label(w::text_semibold(&p.name, 14.0, t.text));
                    if !p.released.is_empty() {
                        ui.label(w::text(&p.released, 12.0, t.text_faint));
                    }
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if !p.price.is_empty() {
                        ui.label(w::text_semibold(&p.price, 13.5, t.text));
                    }
                    if p.discount > 0 {
                        w::pill(ui, &format!("-{}%", p.discount), t.text, t.play);
                    }
                });
            });
        });
    resp.response
        .interact(Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand)
        .clicked()
}
