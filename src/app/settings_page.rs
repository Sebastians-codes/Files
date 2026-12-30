//! The settings page, built from the table of options so that it names none of them, and what
//! a change means for the window that is open.

use qxtui::core::Ui;
use qxtui::widgets::{Prompt, PromptEvent, Setting, SettingsSection, SettingsView};

use super::{Files, Msg, Shows, format};
use crate::settings::{OPTIONS, Preview, Values};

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
            let (words, said): (Vec<_>, Vec<_>) = choices.into_iter().unzip();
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
        if (before.hidden, before.sort, before.descending, before.folders_first)
            != (now.hidden, now.sort, now.descending, now.folders_first)
        {
            self.hidden = now.hidden;
            for tab in &mut self.tabs {
                let look = &mut tab.listing.look;
                (look.hidden, look.sort) = (now.hidden, now.sort);
                (look.descending, look.folders_first) = (now.descending, now.folders_first);
                tab.folder.set_look(look.clone());
            }
        }
        if before.preview != now.preview {
            let side = now.preview != Preview::Off;
            self.set_shows(ui, Shows { side, ..self.shows });
        }
        let folder = &self.env.settings;
        if let Err(error) = std::fs::create_dir_all(folder).and_then(|()| now.save(folder)) {
            ui.toast(format!("The setting could not be saved: {error}"));
        }
    }
}
