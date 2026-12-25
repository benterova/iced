//! Build touch events.
use crate::time::{Duration, Instant};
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

/// A finger that is down on something it can pick up.
///
/// The same finger may be about to scroll. So it picks something up only when it
/// rested for a moment, or when it moves on a handle, which is there for dragging.
///
/// A widget starts one when a finger is put down, asks for a redraw at the
/// [`deadline`](Self::deadline), and gives every event to [`follow`](Self::follow).
/// Once the finger holds something, capturing [`Event::FingerMoved`] keeps a
/// scrollable from taking it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hold {
    finger: Finger,
    start: Point,
    since: Instant,
    is_handle: bool,
}

impl Hold {
    /// How long a finger rests before it picks something up. This is less than what
    /// counts as a long press.
    pub const DELAY: Duration = Duration::from_millis(300);
    /// How far a resting finger may wander. Beyond that a scrollable takes it.
    pub const SLOP: f32 = 8.0;
    /// The same on a handle.
    pub const HANDLE_SLOP: f32 = 4.0;

    /// A finger was put down.
    pub fn new(
        finger: Finger,
        position: Point,
        is_handle: bool,
        now: Instant,
    ) -> Self {
        Self {
            finger,
            start: position,
            since: now,
            is_handle,
        }
    }

    /// Where the finger was put down.
    pub fn start(&self) -> Point {
        self.start
    }

    /// When the finger has rested long enough.
    pub fn deadline(&self) -> Instant {
        self.since + Self::DELAY
    }

    /// Tells what the finger does by `now`. The `event` is one of touch, if any.
    pub fn follow(&self, event: Option<&Event>, now: Instant) -> Held {
        match event {
            Some(Event::FingerMoved { id, position }) if *id == self.finger => {
                let distance = self.start.distance(*position);

                if self.is_handle && distance > Self::HANDLE_SLOP {
                    return Held::PickedUp;
                }
                if distance > Self::SLOP {
                    return Held::LetGo;
                }
            }
            Some(
                Event::FingerLifted { id, .. } | Event::FingerLost { id, .. },
            ) if *id == self.finger => return Held::LetGo,
            // Two fingers do something else.
            Some(Event::FingerPressed { .. }) => return Held::LetGo,
            _ => {}
        }

        if now >= self.deadline() {
            Held::PickedUp
        } else {
            Held::Waiting
        }
    }
}

/// What a [`Hold`] came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Held {
    /// The finger rests, but not long enough.
    Waiting,
    /// The finger picks up what it is on.
    PickedUp,
    /// The finger is gone, or does something else.
    LetGo,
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

    fn moved(x: f32) -> Event {
        Event::FingerMoved {
            id: ID,
            position: Point::new(x, 0.0),
        }
    }

    #[test]
    fn a_resting_finger_picks_up() {
        let now = Instant::now();
        let hold = Hold::new(ID, POSITION, false, now);
        let ms = |ms| now + Duration::from_millis(ms);
        assert_eq!(hold.follow(None, ms(100)), Held::Waiting);
        assert_eq!(hold.follow(Some(&moved(7.0)), ms(200)), Held::Waiting);
        assert_eq!(hold.follow(None, hold.deadline()), Held::PickedUp);
    }

    #[test]
    fn a_moving_finger_scrolls_unless_it_is_on_a_handle() {
        let now = Instant::now();
        let row = Hold::new(ID, POSITION, false, now);
        assert_eq!(row.follow(Some(&moved(9.0)), now), Held::LetGo);
        let handle = Hold::new(ID, POSITION, true, now);
        assert_eq!(handle.follow(Some(&moved(3.0)), now), Held::Waiting);
        assert_eq!(handle.follow(Some(&moved(5.0)), now), Held::PickedUp);
    }

    #[test]
    fn a_finger_that_is_gone_lets_go() {
        let now = Instant::now();
        let hold = Hold::new(ID, POSITION, true, now);
        assert_eq!(hold.follow(Some(&event(up)), now), Held::LetGo);
        assert_eq!(hold.follow(Some(&event(lost)), now), Held::LetGo);
        let second = down(Finger(4), POSITION);
        assert_eq!(hold.follow(Some(&second), now), Held::LetGo);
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
