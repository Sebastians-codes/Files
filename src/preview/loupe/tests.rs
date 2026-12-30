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
