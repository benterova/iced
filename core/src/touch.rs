//! Build touch events.
use crate::{Point, Rectangle, Size};

/// A touch interaction.
#[derive(Debug, Clone, Copy, PartialEq)]
#[allow(missing_docs)]
pub enum Event {
    /// A touch interaction was started.
    FingerPressed { id: Finger, position: Point },

    /// An on-going touch interaction was moved.
    FingerMoved { id: Finger, position: Point },

    /// A touch interaction was ended.
    FingerLifted { id: Finger, position: Point },

    /// A touch interaction was canceled.
    FingerLost { id: Finger, position: Point },
}

/// A unique identifier representing a finger on a touch interaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Finger(pub u64);

/// Follows the finger that is down on a widget.
///
/// A widget should act when a finger is lifted, because the finger may be about to
/// scroll. It must also have been put down there: the finger that closes a menu is
/// lifted above whatever was behind it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Press(Option<Finger>);

impl Press {
    /// The smallest side of the area in which a finger hits a widget.
    pub const TARGET: f32 = 44.0;

    /// The bounds of a widget, grown to an area that a finger can hit.
    pub fn reach(bounds: Rectangle) -> Rectangle {
        let width = bounds.width.max(Self::TARGET);
        let height = bounds.height.max(Self::TARGET);

        Rectangle::new(
            Point::new(
                bounds.x - (width - bounds.width) / 2.0,
                bounds.y - (height - bounds.height) / 2.0,
            ),
            Size::new(width, height),
        )
    }

    /// Follows an event; `is_over` tells whether the finger is on the widget.
    pub fn follow(&mut self, event: &Event, is_over: bool) -> Tap {
        match event {
            Event::FingerPressed { id, .. } if is_over && self.0.is_none() => {
                self.0 = Some(*id);
                Tap::Pressed
            }
            Event::FingerLifted { id, .. } if self.0 == Some(*id) => {
                self.0 = None;

                if is_over { Tap::Tapped } else { Tap::None }
            }
            Event::FingerLost { id, .. } if self.0 == Some(*id) => {
                self.0 = None;
                Tap::None
            }
            _ => Tap::None,
        }
    }

    /// Whether a finger is down on the widget.
    pub fn is_pressed(&self) -> bool {
        self.0.is_some()
    }
}

/// What an event meant to a [`Press`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tap {
    /// Nothing.
    None,
    /// The finger was put down on the widget.
    Pressed,
    /// The finger was put down on the widget and lifted there.
    Tapped,
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: Finger = Finger(3);
    const POSITION: Point = Point::ORIGIN;

    fn event(new: fn(Finger, Point) -> Event) -> Event {
        new(ID, POSITION)
    }

    fn down(id: Finger, position: Point) -> Event {
        Event::FingerPressed { id, position }
    }

    fn up(id: Finger, position: Point) -> Event {
        Event::FingerLifted { id, position }
    }

    fn lost(id: Finger, position: Point) -> Event {
        Event::FingerLost { id, position }
    }

    #[test]
    fn a_tap_needs_both_ends_on_the_widget() {
        let mut press = Press::default();
        assert_eq!(press.follow(&event(down), true), Tap::Pressed);
        assert_eq!(press.follow(&event(up), true), Tap::Tapped);

        // The finger came down on a popup above the widget.
        assert_eq!(press.follow(&event(up), true), Tap::None);

        let _ = press.follow(&event(down), true);
        assert_eq!(press.follow(&event(up), false), Tap::None);
        assert!(!press.is_pressed());
    }

    #[test]
    fn a_lost_finger_does_not_tap() {
        let mut press = Press::default();
        let _ = press.follow(&event(down), true);
        assert_eq!(press.follow(&event(lost), true), Tap::None);
        assert_eq!(press.follow(&event(up), true), Tap::None);
    }

    #[test]
    fn reach_grows_around_the_center() {
        let bounds =
            Rectangle::new(Point::new(100.0, 50.0), Size::new(48.0, 24.0));
        assert_eq!(
            Press::reach(bounds),
            Rectangle::new(Point::new(100.0, 40.0), Size::new(48.0, 44.0))
        );
    }
}
