//! The frames of a picture that changes its size and may stand still.
//!
//! Memory of a new size comes some time after it was asked for. A frame put until then is scaled
//! into the memory of the old size and shown in that shape: the next one rights it, but of what
//! stands still there is no next one, unless it is put again.

use std::time::{Duration, Instant};

use qxtui::Size;
use qxtui::terminal::pictures::{Frames, Wait};

/// How often something at rest looks after what it left on the screen.
pub const REST: Duration = Duration::from_millis(500);
/// How often it looks for memory of a new size, and for how long: a slow terminal keeps to a
/// smaller one.
const SOON: Duration = Duration::from_millis(15);
const SETTLED: Duration = Duration::from_millis(1000);

pub struct Glass {
    frames: Frames,
    /// The size asked for, and since when.
    size: Option<(Size, Instant)>,
    /// Of the memory the last frame went into.
    into: Option<Size>,
}

impl Glass {
    pub fn new(frames: Frames) -> Self {
        Self { frames, size: None, into: None }
    }

    /// Takes frames of this size from now on.
    pub fn resize(&mut self, size: Size) {
        if self.size.is_none_or(|(old, _)| old != size) {
            self.size = Some((size, Instant::now()));
            self.frames.resize(size);
        }
    }

    /// Whether it takes frames of `size` now.
    pub fn takes(&self, size: Size) -> bool {
        self.size.is_some_and(|(its, _)| its == size)
    }

    /// See [`Frames::put`].
    pub fn put(&mut self, pixels: &[u8], stride: usize) -> bool {
        // asked before: memory that changes meanwhile is noticed later, and at worst for nothing
        let into = self.frames.size();
        let is_put = self.frames.put(pixels, stride);
        if is_put {
            self.into = Some(into);
        }
        is_put
    }

    /// Whether the frame on the screen has to be put again: it went into memory of another size
    /// than there is by now.
    pub fn is_outgrown(&self) -> bool {
        self.into.is_some_and(|into| into != self.frames.size())
    }

    /// See [`Frames::wait`].
    pub fn wait(&mut self, limit: Duration) -> Wait {
        self.frames.wait(limit)
    }

    /// When something at rest looks after its frame next, with [`Glass::wait`] and
    /// [`Glass::is_outgrown`].
    pub fn rest(&self) -> Duration {
        let coming = |&(size, since): &(Size, Instant)| {
            size != self.frames.size() && since.elapsed() < SETTLED
        };
        if self.size.as_ref().is_some_and(coming) { SOON } else { REST }
    }
}

#[cfg(test)]
pub mod tests {
    use qxtui::render::CellBuffer;
    use qxtui::terminal::pictures::{Format, Pictures};
    use qxtui::{Color, Rect};

    use super::*;

    /// A screen of 8x4 cells for a picture that begins with 2x2 pixels, and what tells how many
    /// changes from dark to bright there are along its second row.
    pub fn small_glass() -> (Glass, impl Fn() -> usize) {
        let pictures = Pictures::default();
        pictures.give_up_waiting();
        let (id, frames) = pictures.video(Size::new(2, 2), Format::Rgba);
        let stripes = move || {
            let (mut buffer, all) = (CellBuffer::new(8, 4), Rect::new(0, 0, 8, 4));
            pictures.paint(&mut buffer, all, id, all, Color::rgb(0, 0, 0));
            let bright: Vec<bool> =
                (0..8).map(|x| buffer.get(x, 1).unwrap().bg.g() > 128).collect();
            bright.windows(2).filter(|two| two[0] != two[1]).count()
        };
        (Glass::new(frames), stripes)
    }

    /// Pixels of 8x8 whose columns are dark and bright in turn.
    pub fn striped() -> Vec<u8> {
        (0..64).flat_map(|n| [[0, 0, 0, 255], [255; 4]][n % 2]).collect()
    }

    #[test]
    fn a_frame_put_too_early_for_its_size_is_to_be_put_again() {
        let (mut glass, stripes) = small_glass();
        glass.resize(Size::new(2, 2));
        assert!(glass.put(&[255; 16], 8) && !glass.is_outgrown());
        assert_eq!(glass.rest(), REST);

        glass.resize(Size::new(8, 8));
        assert!(glass.put(&striped(), 32));
        assert_eq!((glass.is_outgrown(), glass.rest()), (false, SOON), "nothing to be done yet");
        assert!(stripes() < 7);
        let since = Instant::now();
        while !glass.is_outgrown() {
            assert!(since.elapsed() < Duration::from_secs(5));
            std::thread::sleep(glass.rest());
            glass.wait(Duration::ZERO);
        }
        assert!(glass.put(&striped(), 32));
        assert_eq!((glass.is_outgrown(), glass.rest(), stripes()), (false, REST, 7));
    }
}
