use std::fs;
use std::process::Command;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use qxtui::core::Ui;
use qxtui::terminal::{HeadlessTerminal, Key};
use qxtui::widgets::Label;

use super::*;
use crate::preview::bar::Does;
use crate::preview::stage::Stage;
use crate::preview::{Thumbs, Types};

struct Window;

impl App for Window {
    type Msg = ();

    fn update(&mut self, _ui: &mut Ui<Self>, (): ()) {}
}

struct Rig {
    ui: Ui<Window>,
    viewer: Id<Viewer>,
}

impl Rig {
    /// The viewer on a file that ffmpeg makes, twice, so that there is a strip.
    fn new(test: &str, name: &str, mime: &'static str, source: &str) -> Self {
        let tests = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/test-folders");
        let folder = tests.join(test);
        _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        let (one, two) = (folder.join(name), folder.join(format!("2{name}")));
        let mut command = Command::new("ffmpeg");
        command.args(["-nostdin", "-v", "error", "-f", "lavfi", "-i", source]);
        assert!(command.arg(&one).status().unwrap().success());
        fs::copy(&one, &two).unwrap();
        let types: Types = Arc::new(move |_| mime.to_owned());
        let preview = Preview::new(types, Thumbs::new(&folder.join("cache")));
        let mut ui = Ui::new(100, 30);
        ui.root(Label::new(""));
        let viewer = ui.open(Viewer::new(preview, vec![one, two], 0));
        Self { ui, viewer }
    }

    fn wait_for(&mut self, what: &str, is_so: impl Fn(&Self) -> bool) {
        let begun = Instant::now();
        loop {
            self.ui.frame(&mut Window, &mut Vec::new());
            if is_so(self) {
                return;
            }
            assert!(begun.elapsed() < Duration::from_secs(20), "{what}");
            thread::sleep(Duration::from_millis(5));
        }
    }

    fn viewer(&self) -> &Viewer {
        self.ui.get(self.viewer).unwrap()
    }

    fn stage(&self) -> Option<&Stage> {
        self.ui.get(self.viewer().preview?)?.stage()
    }

    fn mouse(&mut self, kind: MouseKind, button: i32, at: Point) {
        let (px, py, shift, ctrl, alt) = (-1, -1, false, false, false);
        let event = MouseEvent { x: at.x, y: at.y, button, kind, px, py, shift, ctrl, alt };
        self.ui.dispatch_mouse(&mut Window, &event);
        self.ui.frame(&mut Window, &mut Vec::new());
    }

    fn click(&mut self, at: Point) {
        self.mouse(MouseKind::Press, 0, at);
        self.mouse(MouseKind::Release, 0, at);
    }

    /// Holds what is at `from`, and lets it go over the small pictures.
    fn drag_to_strip(&mut self, from: Point) {
        self.mouse(MouseKind::Press, 0, from);
        for at in [Point::new(from.x - 3, from.y), STRIP] {
            self.mouse(MouseKind::Motion, 0, at);
        }
        self.mouse(MouseKind::Release, 0, STRIP);
    }
}

const MIDDLE: Point = Point::new(50, 12);
/// Between the small pictures and the box's edge.
const STRIP: Point = Point::new(8, 27);

#[test]
fn two_clicks_on_a_picture_go_closer_and_it_follows_only_a_held_button() {
    let mut rig = Rig::new("viewer-picture", "a.png", "image/png", "testsrc2=s=2000x1200:d=0.04");
    rig.wait_for("the picture", |rig| rig.stage().is_some_and(|stage| stage.fit.is_some()));
    let percent = |rig: &Rig| rig.stage().unwrap().loupe.as_ref().unwrap().percent();
    let seen = |rig: &Rig| rig.stage().unwrap().loupe.as_ref().unwrap().middle();
    let fitted = percent(&rig);
    rig.click(MIDDLE);
    assert_eq!(percent(&rig), fitted);
    rig.click(MIDDLE);
    rig.wait_for("its own size", |rig| (percent(rig) - 100.0).abs() < 0.1);

    let before = seen(&rig);
    rig.drag_to_strip(MIDDLE);
    let after = seen(&rig);
    assert_ne!(after, before);
    rig.mouse(MouseKind::Motion, 3, Point::new(40, 10));
    rig.mouse(MouseKind::Motion, 3, Point::new(60, 16));
    assert_eq!((seen(&rig), rig.viewer().at), (after, 0));

    // that was no click: it takes two more
    rig.click(MIDDLE);
    assert!((percent(&rig) - 100.0).abs() < 0.1);
    rig.click(MIDDLE);
    rig.wait_for("all of it", |rig| (percent(rig) - fitted).abs() < 0.1);
}

#[test]
fn a_click_stops_a_video_and_two_give_it_the_window() {
    let source = "testsrc2=s=160x90:r=10:d=60";
    let mut rig = Rig::new("viewer-video", "a.mkv", "video/x-matroska", source);
    let standing = |rig: &Rig| rig.stage()?.run().map(|run| run.standing());
    let at = |rig: &Rig| standing(rig).map_or(0.0, |now| now.at);
    rig.wait_for("it plays", |rig| at(rig) > 0.1);
    rig.click(MIDDLE);
    assert!(standing(&rig).unwrap().paused && !rig.viewer().whole);
    let small = rig.stage().unwrap().placed().picture;
    assert_eq!(small.w, 20);
    rig.click(MIDDLE);
    assert!(!standing(&rig).unwrap().paused && rig.viewer().whole);
    rig.wait_for("all of the window", |rig| rig.stage().unwrap().placed().picture.w == 100);
    let cells = |rig: &Rig, does| {
        let placed = rig.stage().unwrap().placed();
        let own = rig.ui.rect(rig.viewer().preview.unwrap());
        let cells = placed.plan.cells(does, placed.bar).unwrap();
        Rect { x: own.x + cells.x, y: own.y + cells.y, ..cells }
    };
    let sign = cells(&rig, Does::Whole);
    rig.mouse(MouseKind::Motion, 3, Point::new(sign.x + 1, sign.y));
    rig.wait_for("what the sign is for", |rig| rig.stage().unwrap().tip.is_some());
    // the first time only back into the smaller view, where that sign is elsewhere
    let escape = KeyEvent::of(Key::Escape);
    rig.ui.dispatch_key(&mut Window, &escape);
    rig.wait_for("the smaller view", |rig| !rig.viewer().whole);
    rig.wait_for("the bar", |rig| rig.stage().unwrap().placed().picture == small);
    assert!(rig.stage().unwrap().tip.is_none());

    let line = cells(&rig, Does::Line);
    rig.drag_to_strip(Point::new(line.x + line.w / 2, line.y));
    assert!(!standing(&rig).unwrap().paused);
    let before = at(&rig);
    rig.mouse(MouseKind::Motion, 3, Point::new(line.right() - 1, line.y));
    assert!(at(&rig) - before < 5.0, "{before} {}", at(&rig));
    rig.ui.dispatch_key(&mut Window, &escape);
    rig.wait_for("the end", |rig| rig.ui.get(rig.viewer).is_none());
}

#[test]
fn the_pointer_is_a_hand_over_the_viewer_s_buttons() {
    let source = "testsrc2=s=160x90:r=10:d=60";
    let mut rig = Rig::new("viewer-hand", "a.mkv", "video/x-matroska", source);
    let terminal = HeadlessTerminal::new(qxtui::Size::new(100, 30)).unwrap();
    let handle = terminal.handle();
    rig.ui.connect(terminal).unwrap();
    rig.wait_for("the bar", |rig| {
        rig.stage().is_some_and(|stage| {
            stage.placed().plan.cells(Does::Whole, stage.placed().bar).is_some()
        })
    });
    let own = rig.ui.rect(rig.viewer().preview.unwrap());
    let placed = rig.stage().unwrap().placed();
    let sign = placed.plan.cells(Does::Whole, placed.bar).unwrap();
    let sign = Point::new(own.x + sign.x, own.y + sign.y);
    let close = Viewer::close_sign(rig.viewer().boxed(rig.ui.rect(rig.viewer)));
    let mut shape = String::new();
    let mut over = |rig: &mut Rig, at: Point| {
        handle.input(format!("\x1b[<35;{};{}M", at.x + 1, at.y + 1).as_bytes());
        // the bar fades in
        for _ in 0..5 {
            rig.ui.turn(&mut Window);
            rig.ui.drain();
            let out = String::from_utf8_lossy(&handle.take_output()).into_owned();
            if let Some((_, said)) = out.rsplit_once("\x1b]22;") {
                said.split('\x1b').next().unwrap().clone_into(&mut shape);
            }
            thread::sleep(Duration::from_millis(30));
        }
        shape.clone()
    };
    assert_eq!(over(&mut rig, sign), "pointer", "a button of the video's bar");
    assert_eq!(over(&mut rig, MIDDLE), "", "the video itself");
    assert_eq!(over(&mut rig, Point::new(close.x + 1, close.y)), "pointer", "the closing sign");
}
