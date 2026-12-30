//! Dynamic collections editor backed by Steam's `filterSpec` JSON format.

use client::collections::{DynamicFilter, FEATURES, FilterGroup, GROUP_COUNT, PLAY_STATE, TAGS};
use egui::Ui;
use i18n::t;
use ui::{Theme, widgets as w};

pub const PLAY_OPTIONS: &[(u64, &str)] = &[
    (2, "Ready to play"),
    (1, "Installed"),
    (3, "Played"),
    (4, "Never played"),
    (5, "Runs on this computer"),
];

pub const FEATURE_OPTIONS: &[(u64, &str)] = &[
    (7, "Single-player"),
    (8, "Multi-player"),
    (9, "Co-op"),
    (27, "Shared/split screen"),
    (1, "Full controller support"),
    (2, "Partial controller support"),
    (6, "Steam Achievements"),
    (10, "Steam Cloud"),
    (5, "Steam Workshop"),
    (11, "Remote Play Together"),
];

pub const GENRE_OPTIONS: &[(u64, &str)] = &[
    (19, "Action"),
    (21, "Adventure"),
    (597, "Casual"),
    (492, "Indie"),
    (128, "Massively Multiplayer"),
    (699, "Racing"),
    (122, "RPG"),
    (599, "Simulation"),
    (701, "Sports"),
    (9, "Strategy"),
];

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
    for (group, heading, options, union_default) in [
        (PLAY_STATE, t!("Play state"), PLAY_OPTIONS, false),
        (FEATURES, t!("Features"), FEATURE_OPTIONS, false),
        (TAGS, t!("Genres"), GENRE_OPTIONS, true),
    ] {
        if ed.filter.groups.len() <= group {
            ed.filter
                .groups
                .resize(GROUP_COUNT, FilterGroup::default());
        }
        if ed.filter.groups[group].options.is_empty() {
            ed.filter.groups[group].accept_union = union_default;
        }
        ui.label(w::text_semibold(heading, 13.5, t.text));
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            for (opt, label) in options {
                let on = ed.has_option(group, *opt);
                if w::chip(ui, t, i18n::tr_dyn(label).as_str(), on).clicked() {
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
