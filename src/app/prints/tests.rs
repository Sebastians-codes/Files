use super::*;
use qxtui::Rect;

fn thing(kind: Kind, ending: &str) -> Thing {
    Thing {
        path: PathBuf::from("/a"),
        kind,
        ink: Color::rgb(200, 180, 150),
        ending: ending.to_owned(),
        known: None,
        photos: Vec::new().into(),
    }
}

fn order(things: Vec<Thing>, cell: Size) -> Order {
    let label = ["a name".to_owned(), "1 item".to_owned()];
    Order { things, label, cell, colours: Colours::of(&Theme::default()) }
}

fn alpha(picture: &DragPicture, x: i32, y: i32) -> u8 {
    picture.rgba[(y * picture.size.w + x) as usize * 4 + 3]
}

#[test]
fn each_answer_has_a_picture_cut_to_what_it_shows_and_held_beside_it() {
    let (cancel, letters) = (Cancel::default(), Letters::default());
    let photo = Image { w: 4, h: 3, rgba: [250, 120, 40, 255].repeat(12) };
    let things = vec![thing(Kind::Picture, "JPG"), thing(Kind::Folder, "")];
    let pictures =
        order(things, Size::new(12, 24)).pictures(&[Some(photo), None], &letters, &cancel);
    let (moves, copies) = (Some(DropEffect::Move), Some(DropEffect::Copy));
    let answers: Vec<_> = pictures.iter().map(|p| (p.answer, p.makes_way)).collect();
    let none = Some(DropEffect::None);
    let want = [
        (None, false),
        (moves, false),
        (copies, false),
        (none, false),
        (moves, true),
        (copies, true),
    ];
    assert_eq!(answers, want);

    for picture in &pictures {
        let (Size { w, h }, hold) = (picture.size, picture.hold);
        assert_eq!(picture.rgba.len(), (w * h * 4) as usize);
        let row = |y| (0..w).any(|x| alpha(picture, x, y) > 0);
        let column = |x| (0..h).any(|y| alpha(picture, x, y) > 0);
        assert!(row(0) && row(h - 1) && column(0) && column(w - 1), "{:?}", picture.answer);
        // the place it is let go at can be seen
        let clear = !Rect::new(0, 0, w, h).contains(hold.x, hold.y);
        assert!(clear || alpha(picture, hold.x, hold.y) < 128, "{:?}", picture.answer);
    }
    let brightest =
        |p: &DragPicture| p.rgba.as_chunks::<4>().0.iter().filter(|p| p[3] > 250).count();
    // paler where it can't go, but for what says so
    assert!(brightest(&pictures[3]) * 2 < brightest(&pictures[0]));
    // smaller and higher over a target with more to say
    let below = |p: &DragPicture| p.hold.y - p.size.h;
    assert!(pictures[4].size.h < pictures[1].size.h);
    assert!(below(&pictures[4]) > below(&pictures[1]));
}

#[test]
fn the_pictures_grow_with_the_cells() {
    let (cancel, letters) = (Cancel::default(), Letters::default());
    let first = |cell| {
        let made = order(vec![thing(Kind::Text, "MD")], cell).pictures(&[None], &letters, &cancel);
        (made[0].size, made[0].hold)
    };
    let ((one, held), (two, twice)) = (first(Size::new(10, 20)), first(Size::new(20, 40)));
    for (one, two) in [(one.w, two.w), (one.h, two.h), (held.x, twice.x), (held.y, twice.y)] {
        assert!((one * 2 - two).abs() <= 8, "{one} and {two}");
    }
}
