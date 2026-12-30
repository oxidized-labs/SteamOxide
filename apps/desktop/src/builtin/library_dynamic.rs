//! Dynamic collections editor backed by Steam's `filterSpec` JSON format.

// Staged helper module for upcoming desktop UI integration (PR #33); exercised by unit tests.
#![allow(dead_code)]

use client::collections::{DynamicFilter, FEATURES, FilterGroup, GROUP_COUNT, PLAY_STATE, TAGS};
use egui::Ui;
use i18n::t;
use ui::{Theme, widgets as w};

fn play_options() -> [(u64, &'static str); 5] {
    [
        (2, t!("Ready to play")),
        (1, t!("Installed")),
        (3, t!("Played")),
        (4, t!("Never played")),
        (5, t!("Runs on this computer")),
    ]
}

fn feature_options() -> [(u64, &'static str); 10] {
    [
        (7, t!("Single-player")),
        (8, t!("Multi-player")),
        (9, t!("Co-op")),
        (27, t!("Shared/split screen")),
        (1, t!("Full controller support")),
        (2, t!("Partial controller support")),
        (6, t!("Steam Achievements")),
        (10, t!("Steam Cloud")),
        (5, t!("Steam Workshop")),
        (11, t!("Remote Play Together")),
    ]
}

fn genre_options() -> [(u64, &'static str); 10] {
    [
        (19, t!("Action")),
        (21, t!("Adventure")),
        (597, t!("Casual")),
        (492, t!("Indie")),
        (128, t!("Massively Multiplayer")),
        (699, t!("Racing")),
        (122, t!("RPG")),
        (599, t!("Simulation")),
        (701, t!("Sports")),
        (9, t!("Strategy")),
    ]
}

/// Mutable state for creating or editing a dynamic collection in the library.
#[derive(Clone, Debug)]
pub struct DynamicEditor {
    pub index: Option<usize>,
    pub name: String,
    pub filter: DynamicFilter,
}

impl DynamicEditor {
    pub fn new(index: Option<usize>, name: String, mut filter: DynamicFilter) -> Self {
        if filter.groups.len() < GROUP_COUNT {
            filter.groups.resize(GROUP_COUNT, FilterGroup::default());
        }
        Self {
            index,
            name,
            filter,
        }
    }

    pub fn toggle_option(&mut self, group: usize, option: u64) {
        if self.filter.groups.len() <= group {
            self.filter.groups.resize(group + 1, FilterGroup::default());
        }
        let opts = &mut self.filter.groups[group].options;
        if let Some(pos) = opts.iter().position(|o| *o == option) {
            opts.remove(pos);
        } else {
            opts.push(option);
        }
    }

    pub fn has_option(&self, group: usize, option: u64) -> bool {
        self.filter
            .groups
            .get(group)
            .is_some_and(|g| g.options.contains(&option))
    }
}

/// Draw dynamic filter toggle groups inside a collection editor dialog.
pub fn filter_picker(ui: &mut Ui, t: &Theme, ed: &mut DynamicEditor) {
    let play = play_options();
    let features = feature_options();
    let genres = genre_options();
    for (group, heading, options, union_default) in [
        (PLAY_STATE, t!("Play state"), &play[..], false),
        (FEATURES, t!("Features"), &features[..], false),
        (TAGS, t!("Genres"), &genres[..], true),
    ] {
        if ed.filter.groups.len() <= group {
            ed.filter.groups.resize(GROUP_COUNT, FilterGroup::default());
        }
        if ed.filter.groups[group].options.is_empty() {
            ed.filter.groups[group].accept_union = union_default;
        }
        ui.label(w::text_semibold(heading, 13.5, t.text));
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            for (opt, label) in options {
                let on = ed.has_option(group, *opt);
                if w::chip(ui, t, label, on).clicked() {
                    ed.toggle_option(group, *opt);
                }
            }
        });
        ui.add_space(8.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggle_option_adds_and_removes_ids() {
        let mut ed = DynamicEditor::new(None, "Fav".into(), DynamicFilter::default());
        ed.toggle_option(PLAY_STATE, 1);
        assert!(ed.has_option(PLAY_STATE, 1));
        ed.toggle_option(PLAY_STATE, 1);
        assert!(!ed.has_option(PLAY_STATE, 1));
    }
}
