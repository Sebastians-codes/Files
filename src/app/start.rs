//! What the window begins with: a folder it was asked for, else what the settings say; and the
//! tabs it has, kept for the next one.

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use qxtui::core::Ui;

use super::{Env, Files};
use crate::settings::{KeptTab, Settings, Start, Tabs};

/// How long disks may take to say whether the folders of last time are still there.
const ASKED: Duration = Duration::from_millis(200);

pub enum Begin {
    On(PathBuf),
    Tabs(Tabs),
}

impl From<PathBuf> for Begin {
    fn from(path: PathBuf) -> Begin {
        Begin::On(path)
    }
}

/// `word` as a path: `~` is the home folder, and one that is no whole path is below it.
pub fn below_home(word: &str, home: &Path) -> PathBuf {
    match word.strip_prefix('~') {
        Some("") => home.to_owned(),
        Some(under) if under.starts_with('/') => home.join(under.trim_start_matches('/')),
        _ => home.join(word),
    }
}

/// `here`: the folder the program was started in.
pub fn begin(env: &Env, here: Option<PathBuf>) -> Begin {
    let said = Settings::load(&env.settings).settings;
    let home = &env.desktop.home;
    let path = match said.start {
        Start::Here => here,
        Start::Home => None,
        Start::Folder => Some(below_home(&said.start_folder, home)),
        Start::Last => match still_there(Tabs::load(&env.settings)) {
            kept if !kept.tabs.is_empty() => return Begin::Tabs(kept),
            _ => here,
        },
    };
    Begin::On(path.unwrap_or_else(|| home.clone()))
}

/// Without the folders that are gone. A disk that doesn't answer is taken at its word: its tab
/// is read in its own time.
fn still_there(kept: Tabs) -> Tabs {
    let (say, hear) = mpsc::channel();
    let mut there: Vec<Option<KeptTab>> = Vec::new();
    for (at, tab) in kept.tabs.into_iter().enumerate() {
        there.push(Some(tab.clone()));
        let say = say.clone();
        std::thread::spawn(move || {
            let other = tab.other.filter(|other| other.is_dir());
            let left = match tab.path.is_dir() {
                true => Some(KeptTab { right: tab.right && other.is_some(), other, ..tab }),
                false => other.map(KeptTab::on),
            };
            say.send((at, left))
        });
    }
    drop(say);
    let limit = Instant::now() + ASKED;
    while let Ok((at, left)) = hear.recv_timeout(limit.saturating_duration_since(Instant::now())) {
        there[at] = left;
    }
    let before = there.iter().take(kept.current).flatten().count();
    let tabs: Vec<KeptTab> = there.into_iter().flatten().collect();
    Tabs { current: before.min(tabs.len().saturating_sub(1)), tabs }
}

impl Files {
    pub(super) fn begin(&mut self, ui: &mut Ui<Self>, begin: Begin) {
        let kept = match begin {
            Begin::Tabs(kept) => kept,
            Begin::On(path) => {
                let other = self.settings.split.then(|| path.clone());
                Tabs { tabs: vec![KeptTab { path, other, right: false }], current: 0 }
            }
        };
        for (at, tab) in kept.tabs.into_iter().enumerate() {
            let mut half = self.tab_on(ui, tab.path);
            half.right = tab.right;
            self.tabs.push(half);
            self.current = at;
            if let Some(other) = tab.other {
                self.add_half(ui, other);
            }
        }
        self.current = kept.current;
    }

    /// Writes the tabs down where the next window is to begin with them. One opened for a folder
    /// leaves them as they were.
    pub(super) fn keep_tabs(&mut self) {
        if self.settings.start != Start::Last || self.asked {
            return;
        }
        let path = |tab: &super::Tab| tab.folder.path().to_owned();
        let tabs = self.tabs.iter().map(|tab| KeptTab {
            path: path(tab),
            other: tab.other.as_deref().map(path),
            right: tab.right && tab.other.is_some(),
        });
        let now = Tabs { tabs: tabs.collect(), current: self.current };
        if self.kept_tabs != now {
            self.kept_tabs = now.clone();
            self.saver.tabs(now);
        }
    }
}
