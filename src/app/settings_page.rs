//! The settings page, built from the table of options so that it names none of them, and what
//! a change means for the window that is open.

use qxtui::core::Ui;
use qxtui::widgets::{Prompt, PromptEvent, Setting, SettingsSection, SettingsView};

use super::{Files, Msg, Shows, format, place_preview};
use crate::settings::{OPTIONS, Preview, Values};

/// Options that do nothing yet: each comes back with what it does.
const NOT_YET: &[&str] = &[
    "cursor-details",
    "git",
    "grid-for-pictures",
    "endings",
    "drag",
    "follow-links",
    "keys",
    "start",
    "start-folder",
];

/// Choices of the others that do nothing yet.
const NOT_YET_CHOICES: &[(&str, &str)] =
    // a cell has no half rows to take from the normal height
    &[
        ("rows", "tight"),
        ("view", "compact"),
        ("view", "gallery"),
        ("view", "columns"),
        ("view", "tree"),
    ];

fn value(app: &Files, at: usize) -> String {
    (OPTIONS[at].get)(&app.settings)
}

fn row(app: &Files, at: usize) -> Setting<Files> {
    let option = &OPTIONS[at];
    match (option.values)() {
        Values::Switch => Setting::toggle(
            option.title,
            move |app| value(app, at) == "on",
            move |on| Msg::Set(at, if on { "on" } else { "off" }.to_owned()),
        ),
        Values::Choice(choices) => {
            let (words, said): (Vec<_>, Vec<_>) = choices
                .into_iter()
                .filter(|(word, _)| !NOT_YET_CHOICES.contains(&(option.name, *word)))
                .unzip();
            let get = words.clone();
            Setting::choice(
                option.title,
                said,
                move |app| get.iter().position(|word| *word == value(app, at)).unwrap_or(0),
                move |chosen| Msg::Set(at, words[chosen].to_owned()),
            )
        }
        Values::Number => Setting::number(
            option.title,
            0..=1_000_000,
            move |app| value(app, at).parse().unwrap_or(0),
            move |number| Msg::Set(at, number.to_string()),
        )
        .step(10),
        Values::Text => Setting::action(option.title, "Change…", move || Msg::EditSetting(at))
            .description(value(app, at)),
    }
}

impl Files {
    pub fn open_settings(&mut self, ui: &mut Ui<Self>) {
        let mut sections: Vec<(&str, Vec<Setting<Files>>)> = Vec::new();
        for (at, option) in OPTIONS.iter().enumerate() {
            if option.group.is_empty() || NOT_YET.contains(&option.name) {
                continue;
            }
            let item = row(self, at);
            match sections.last_mut() {
                Some((group, items)) if *group == option.group => items.push(item),
                _ => sections.push((option.group, vec![item])),
            }
        }
        let sections =
            sections.into_iter().map(|(title, items)| SettingsSection::new(title, items));
        ui.open(SettingsView::new("Settings", sections.collect()));
    }

    pub fn edit_setting(&mut self, ui: &mut Ui<Self>, at: usize) {
        let prompt = ui.open(Prompt::new(OPTIONS[at].title, "").text(&value(self, at)));
        ui.on(prompt, move |event| match event {
            PromptEvent::Submitted(word) => Some(Msg::Set(at, word.clone())),
            _ => None,
        });
    }

    /// Takes a new value, does what it says and writes it down.
    pub fn set(&mut self, ui: &mut Ui<Self>, at: usize, word: &str) {
        let before = self.settings.clone();
        if !(OPTIONS[at].set)(&mut self.settings, word) || self.settings == before {
            return;
        }
        let now = self.settings.clone();
        format::set_style(now.sizes, now.dates);
        self.hidden = now.hidden;
        if (before.thumbnails, before.thumbnail_limit) != (now.thumbnails, now.thumbnail_limit) {
            self.pictures.forget();
            self.peeks.forget();
        }
        self.look_again();
        if before.preview != now.preview {
            let side = now.preview != Preview::Off;
            if side {
                self.beside = now.preview;
                place_preview(ui, self.panes, &now, now.preview);
            }
            self.set_shows(ui, Shows { side, ..self.shows });
        }
        if before.split != now.split {
            self.show_two(ui, now.split);
        }
        self.save();
    }
}
