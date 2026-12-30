use super::super::glass::tests::{small_glass, striped};
use super::*;

const CELL: [f32; 2] = [1.0, 1.0];

fn room(w: i32, h: i32) -> Room {
    Room { size: Size::new(w, h), home: [w as f32 / 2.0, h as f32 / 2.0], grid: CELL, scale: 1.0 }
}

#[test]
fn a_picture_fits_its_room_and_a_small_one_keeps_its_size() {
    assert_eq!(fitted([4000.0, 2000.0], room(1000, 800)), Size::new(1000, 500));
    assert_eq!(fitted([1000.0, 4000.0], room(1000, 800)), Size::new(200, 800));
    assert_eq!(fitted([300.0, 200.0], room(1000, 800)), Size::new(300, 200));
}

#[test]
fn a_picture_that_stands_still_is_sharp_again_after_its_room_has_grown() {
    let (glass, stripes) = small_glass();
    let level = Level { size: Size::new(8, 8), bytes: striped() };
    let loupe = Loupe::new([8.0, 8.0], room(2, 2), level, Laid::default());
    let (sender, seen) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        scope.spawn(|| loupe.show(glass, move || sender.send(()).unwrap()));
        let is_seen = seen.recv_timeout(Duration::from_secs(5));
        loupe.refit(room(8, 8));
        let since = Instant::now();
        while stripes() < 7 && since.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(5));
        }
        loupe.stop();
        assert_eq!((is_seen, stripes()), (Ok(()), 7));
    });
}
