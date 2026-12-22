//! The sizes and directions that the layout, the camera and the lines share.

/// A rectangle, in content or screen pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    #[must_use]
    pub fn middle(&self) -> (f32, f32) {
        (self.x + self.w / 2., self.y + self.h / 2.)
    }

    #[must_use]
    pub fn meets(&self, o: &Self) -> bool {
        self.x < o.x + o.w && o.x < self.x + self.w && self.y < o.y + o.h && o.y < self.y + self.h
    }
}

/// Which way work runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    /// Left to right, the main task at the right.
    Across,
    /// Top to bottom, the main task at the bottom.
    Down,
}

impl Flow {
    /// Side by side, two cards and their line need this much.
    const NARROW: f32 = 700.;

    #[must_use]
    pub fn of(width: f32) -> Self {
        if width > Self::NARROW {
            Self::Across
        } else {
            Self::Down
        }
    }
}

/// The line with its title at the top of a frame.
pub const HEAD: f32 = 42.;
