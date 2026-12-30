//! Films the window frame by frame while folders and files are gone through, and counts what
//! blinks: a cell that goes empty, or back to what it was, before it is what it stays.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use qxtui::Size;
use qxtui::anim::Clock;
use qxtui::render::cell::Cell;
use qxtui::terminal::{HeadlessHandle, HeadlessTerminal};

use super::*;

const SCREEN: Size = Size::new(150, 40);
/// The time from one frame to the next. It only goes by with the frames, so that a slow machine
/// runs out of no limit.
const BEAT: Duration = Duration::from_millis(4);
/// The frames without a change after which nothing more comes.
const REST: usize = 20;

struct Film {
    ui: Ui<Files>,
    app: Files,
    terminal: HeadlessHandle,
    home: PathBuf,
}

/// The cells that blinked in one piece of film.
#[derive(Debug, Default, PartialEq, Eq)]
struct Blinks {
    /// Empty for a while, with something before and after.
    emptied: usize,
    /// Back to what they were, with something else between.
    back: usize,
    /// Changed more than once in whatever way.
    twice: usize,
}

const NONE: Blinks = Blinks { emptied: 0, back: 0, twice: 0 };

fn blinks(frames: &[Vec<Cell>]) -> Blinks {
    let mut all = Blinks::default();
    for at in 0..frames[0].len() {
        let mut looks: Vec<&Cell> = frames.iter().map(|frame| &frame[at]).collect();
        looks.dedup();
        let filled = |cells: &[&Cell]| cells.iter().any(|cell| !cell.is_blank());
        let mut places = 0..looks.len();
        all.emptied += usize::from(
            places
                .clone()
                .any(|n| looks[n].is_blank() && filled(&looks[..n]) && filled(&looks[n + 1..])),
        );
        all.back += usize::from(places.any(|n| looks[n + 1..].contains(&looks[n])));
        all.twice += usize::from(looks.len() > 2);
    }
    all
}

impl Film {
    /// A home with a folder of photos, one of folders with photos in them, and an empty one.
    fn new(test: &str) -> Self {
        let at = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/test-folders").join(test);
        _ = std::fs::remove_dir_all(&at);
        let home = at.join("home");
        for folder in ["a photos", "b trips/one", "b trips/two", "c empty"] {
            std::fs::create_dir_all(home.join(folder)).unwrap();
        }
        // a folder shows only what is known to be a picture
        std::fs::create_dir_all(at.join("data/mime")).unwrap();
        std::fs::write(at.join("data/mime/globs2"), "50:image/png:*.png\n").unwrap();
        let mut ffmpeg = Command::new("ffmpeg");
        ffmpeg.args(["-nostdin", "-v", "error", "-f", "lavfi", "-i", "testsrc2=s=400x300:r=1"]);
        ffmpeg.args(["-frames:v", "8"]).arg(home.join("a photos/%d.png"));
        assert!(ffmpeg.status().unwrap().success());
        for (from, to) in [(1, "b trips/one/x.png"), (2, "b trips/two/y.png"), (3, "z.png")] {
            std::fs::copy(home.join(format!("a photos/{from}.png")), home.join(to)).unwrap();
        }
        let env = Env {
            desktop: desktop::Dirs {
                home: home.clone(),
                config_home: at.join("config"),
                data_home: at.join("data"),
                ..desktop::Dirs::default()
            },
            ops: ops::Dirs { data: at.join("data"), mounts: Vec::new() },
            cache: at.join("cache"),
            settings: at.join("config/files"),
        };
        let mut ui = Ui::new(SCREEN.w, SCREEN.h);
        let app = build(&mut ui, env, home.clone());
        let screen = HeadlessTerminal::new(SCREEN).unwrap();
        let terminal = screen.handle();
        // one that shows pictures as blocks of colour, wherever the test runs
        terminal.input(b"\x1bP>|foot(1.2)\x1b\\");
        ui.connect(screen).unwrap();
        ui.set_clock(Clock::Virtual(Duration::ZERO));
        Self { ui, app, terminal, home }
    }

    /// What is seen from now until `done`, and until nothing changes any more after that.
    fn watch(&mut self, what: &str, done: impl Fn(&Self) -> bool) -> Vec<Vec<Cell>> {
        let mut frames = vec![self.ui.screen().cells().to_vec()];
        let (begun, mut still) = (Instant::now(), 0);
        while still < REST {
            assert!(begun.elapsed() < Duration::from_secs(20), "no {what}:\n{}", self.words());
            self.ui.clock_mut().advance(BEAT);
            self.ui.turn(&mut self.app);
            self.terminal.take_output();
            let now = self.ui.screen().cells();
            let same = now == frames[frames.len() - 1];
            if !same {
                frames.push(now.to_vec());
            }
            still = if same && done(self) { still + 1 } else { 0 };
            std::thread::sleep(Duration::from_millis(1));
        }
        frames
    }

    /// Presses a key and films what comes of it, `words` at the end.
    fn press(&mut self, key: KeyEvent, words: &str) -> Blinks {
        self.ui.dispatch_key(&mut self.app, &key);
        let frames = self.watch(words, |film| film.words().contains(words));
        assert!(frames.len() > 1, "{key:?} did nothing");
        blinks(&frames)
    }

    fn words(&self) -> String {
        (0..SCREEN.h).map(|y| self.ui.screen().row_text(y).trim_end().to_owned() + "\n").collect()
    }

    /// Waits until this many small pictures are made and these folders show theirs.
    fn made(&mut self, count: usize, folders: &[&str]) {
        self.watch("small pictures", |film| {
            let cache = film.home.with_file_name("cache/thumbnails/normal");
            let made = std::fs::read_dir(cache).map_or(0, |all| all.flatten().count());
            let risen = |name: &&str| {
                film.app.peeks.held.get(&film.home.join(name)).is_some_and(|held| {
                    held.made.is_some() && held.rise == 1.0 && !held.photos.is_empty()
                })
            };
            made >= count && folders.iter().all(risen)
        });
    }
}

fn of(key: Key) -> KeyEvent {
    KeyEvent::of(key)
}

#[test]
fn a_folder_seen_before_comes_in_one_frame() {
    let mut film = Film::new("blinks-folders");
    film.app.set_shows(&mut film.ui, Shows::default());
    let view = settings::OPTIONS.iter().position(|option| option.name == "view").unwrap();
    film.app.update(&mut film.ui, Msg::Set(view, "grid".to_owned()));
    // z.png and those "a photos" shows, then all in there, then those of the two in "b trips"
    film.made(4, &["a photos"]);
    film.press(of(Key::Enter), "8 items");
    film.made(9, &[]);
    film.press(of(Key::Backspace), "4 items");
    film.press(of(Key::Right), "4 items");
    film.press(of(Key::Enter), "2 items");
    film.made(11, &["b trips/one", "b trips/two"]);
    film.press(of(Key::Backspace), "4 items");

    let mut all = Vec::new();
    for (key, words) in [
        (of(Key::Enter), "2 items"),
        (of(Key::Backspace), "4 items"),
        (of(Key::Left), "4 items"),
        (of(Key::Enter), "8 items"),
        (of(Key::Backspace), "4 items"),
        (of(Key::Enter), "8 items"),
        (KeyEvent { ctrl: true, ..KeyEvent::of_char('1') }, "Modified"),
        (KeyEvent { ctrl: true, ..KeyEvent::of_char('2') }, "8 items"),
    ] {
        all.push((key, words, film.press(key, words)));
    }
    all.retain(|(.., blinks)| *blinks != NONE);
    assert!(all.is_empty(), "{all:#?}");
}

#[test]
fn a_preview_stays_until_the_next_one_is_there() {
    let mut film = Film::new("blinks-preview");
    film.app.set_shows(&mut film.ui, Shows { side: true, big: false });
    film.watch("folder", |film| film.words().contains("4 items"));
    // the size is known once the whole picture is there
    film.press(of(Key::Enter), "1.png  400");
    let blocks = |film: &Film| film.ui.screen().cells().iter().any(|cell| cell.ch() == '▀');
    film.watch("picture", blocks);

    let mut all = Vec::new();
    for name in ["2.png  400", "3.png  400", "4.png  400"] {
        all.push((name, film.press(of(Key::Down), name)));
    }
    // two at once: the one between is left out
    film.ui.dispatch_key(&mut film.app, &of(Key::Down));
    all.push(("6.png", film.press(of(Key::Down), "6.png  400")));
    let (from, to) = (film.home.join("z.png"), film.home.join("a photos/6.png"));
    std::fs::copy(from, to).unwrap();
    all.push(("written", blinks(&film.watch("picture", blocks))));
    // the whole picture takes the place of the small one, and what is known of it comes then
    all.retain(|(_, blinks)| (blinks.emptied, blinks.back) != (0, 0));
    assert!(all.is_empty(), "{all:#?}");
}
