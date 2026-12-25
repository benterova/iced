//! Turns touches that no widget answered into the mouse events it may understand.
//!
//! Widgets handle fingers themselves. Two things are missing when they do not:
//!
//! - A finger that rests is a right click. Few widgets time a press, but many answer
//!   the right mouse button. When something answers, the finger is taken away from
//!   the widget it pressed, so lifting it does not activate anything.
//! - A tap that no widget captured, and that published no message, is a left click.
use crate::core::time::{Duration, Instant};
use crate::core::touch::{self, Finger};
use crate::core::{Event, Point, event::Status, mouse};

/// How long a finger rests before it counts as a right click.
const LONG_PRESS: Duration = Duration::from_millis(450);
/// How far a resting finger may wander.
const SLOP: f32 = 10.0;

#[derive(Debug, Default)]
pub struct Gestures {
    touch: Option<Touch>,
    /// This finger is ignored until it touches again.
    dropped: Option<Finger>,
    fingers: usize,
}

#[derive(Debug)]
struct Touch {
    finger: Finger,
    start: Point,
    position: Point,
    since: Instant,
    is_answered: bool,
    is_tested: bool,
}

impl Gestures {
    /// Removes the events of a finger whose long press was answered, and of one that
    /// is put down while something else has a grab.
    pub fn filter(&mut self, events: &mut Vec<Event>, is_grabbed: bool) {
        if is_grabbed
            && let Some(id) = events.iter().find_map(|event| match event {
                Event::Touch(touch::Event::FingerPressed { id, .. }) => {
                    Some(*id)
                }
                _ => None,
            })
        {
            events.retain(|event| !matches!(event, Event::Touch(_)));
            self.dropped = Some(id);
            self.touch = None;
            self.fingers = 0;
            return;
        }

        let Some(dropped) = self.dropped else {
            return;
        };

        let mut is_dropping = true;
        events.retain(|event| match event {
            Event::Touch(touch::Event::FingerPressed { .. }) => {
                is_dropping = false;
                true
            }
            Event::Touch(
                touch::Event::FingerMoved { id, .. }
                | touch::Event::FingerLifted { id, .. }
                | touch::Event::FingerLost { id, .. },
            ) => !is_dropping || *id != dropped,
            _ => true,
        });

        if !is_dropping {
            self.dropped = None;
            self.fingers = 0;
        }
    }

    /// Follows the events that the widgets have seen. Returns the position of a tap
    /// that none of them answered.
    pub fn follow(
        &mut self,
        events: &[Event],
        statuses: &[Status],
        has_published: bool,
        now: Instant,
    ) -> Option<Point> {
        let mut tap = None;

        for (event, status) in events.iter().zip(statuses) {
            let Event::Touch(event) = event else {
                // A mouse is in use as well: stay out of its way.
                if matches!(event, Event::Mouse(mouse::Event::ButtonPressed(_)))
                {
                    self.touch = None;
                }
                continue;
            };
            let is_captured = *status == Status::Captured;

            match event {
                touch::Event::FingerPressed { id, position } => {
                    self.fingers += 1;
                    self.touch = (self.fingers == 1).then(|| Touch {
                        finger: *id,
                        start: *position,
                        position: *position,
                        since: now,
                        is_answered: is_captured || has_published,
                        is_tested: false,
                    });
                }
                touch::Event::FingerMoved { id, position } => {
                    if let Some(touch) = &mut self.touch
                        && touch.finger == *id
                    {
                        touch.position = *position;

                        if touch.start.distance(*position) > SLOP {
                            self.touch = None;
                        }
                    }
                }
                touch::Event::FingerLifted { id, .. } => {
                    self.fingers = self.fingers.saturating_sub(1);

                    if let Some(touch) =
                        self.touch.take_if(|touch| touch.finger == *id)
                        && !touch.is_answered
                        && !is_captured
                        && !has_published
                        && now.duration_since(touch.since) < LONG_PRESS
                    {
                        tap = Some(touch.position);
                    }
                }
                touch::Event::FingerLost { id, .. } => {
                    // winit also reports a finger as lost after it was lifted.
                    if self.touch.take_if(|touch| touch.finger == *id).is_some()
                    {
                        self.fingers = self.fingers.saturating_sub(1);
                    }
                }
            }
        }

        tap
    }

    /// When [`long_press`](Self::long_press) has to be asked.
    pub fn deadline(&self) -> Option<Instant> {
        self.touch
            .as_ref()
            .filter(|touch| !touch.is_tested)
            .map(|touch| touch.since + LONG_PRESS)
    }

    /// Returns the position of a finger that rested long enough. Only once per touch.
    pub fn long_press(&mut self, now: Instant) -> Option<Point> {
        if self.deadline()? > now {
            return None;
        }
        let touch = self.touch.as_mut()?;
        touch.is_tested = true;

        Some(touch.position)
    }

    /// The finger drags something now, and is no longer reported: it is neither a tap
    /// nor a long press.
    pub fn forget(&mut self) {
        self.touch = None;
    }

    /// A widget answered the long press. Returns the event that makes the widgets let
    /// go of the finger.
    pub fn take_finger(&mut self) -> Option<Event> {
        let touch = self.touch.take()?;
        self.dropped = Some(touch.finger);
        self.fingers = 0;

        Some(Event::Touch(touch::Event::FingerLost {
            id: touch.finger,
            position: touch.position,
        }))
    }
}

/// The mouse events of a click.
pub fn click(position: Point, button: mouse::Button) -> [Event; 3] {
    [
        Event::Mouse(mouse::Event::CursorMoved { position }),
        Event::Mouse(mouse::Event::ButtonPressed(button)),
        Event::Mouse(mouse::Event::ButtonReleased(button)),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: Finger = Finger(7);

    fn down(x: f32, y: f32) -> Event {
        Event::Touch(touch::Event::FingerPressed {
            id: ID,
            position: Point::new(x, y),
        })
    }

    fn moved(x: f32, y: f32) -> Event {
        Event::Touch(touch::Event::FingerMoved {
            id: ID,
            position: Point::new(x, y),
        })
    }

    fn up(x: f32, y: f32) -> Event {
        Event::Touch(touch::Event::FingerLifted {
            id: ID,
            position: Point::new(x, y),
        })
    }

    fn lost() -> Event {
        Event::Touch(touch::Event::FingerLost {
            id: ID,
            position: Point::ORIGIN,
        })
    }

    fn ms(start: Instant, ms: u64) -> Instant {
        start + Duration::from_millis(ms)
    }

    #[test]
    fn an_unanswered_tap_becomes_a_click_once() {
        let start = Instant::now();
        let mut gestures = Gestures::default();
        let ignored = [Status::Ignored];

        assert_eq!(
            gestures.follow(&[down(5.0, 6.0)], &ignored, false, start),
            None
        );
        assert_eq!(
            gestures.follow(&[up(5.0, 6.0)], &ignored, false, ms(start, 80)),
            Some(Point::new(5.0, 6.0))
        );
        assert_eq!(
            gestures.follow(&[lost()], &ignored, false, ms(start, 80)),
            None
        );
        assert_eq!(gestures.deadline(), None);
    }

    #[test]
    fn an_answered_tap_is_left_alone() {
        let start = Instant::now();
        for (press, lift, published) in [
            (Status::Captured, Status::Ignored, false),
            (Status::Ignored, Status::Captured, false),
            (Status::Ignored, Status::Ignored, true),
        ] {
            let mut gestures = Gestures::default();
            let _ = gestures.follow(&[down(0.0, 0.0)], &[press], false, start);
            assert_eq!(
                gestures.follow(
                    &[up(0.0, 0.0)],
                    &[lift],
                    published,
                    ms(start, 50)
                ),
                None
            );
        }
    }

    #[test]
    fn a_drag_is_neither_tap_nor_long_press() {
        let start = Instant::now();
        let mut gestures = Gestures::default();
        let _ = gestures.follow(
            &[down(0.0, 0.0), moved(0.0, 30.0)],
            &[Status::Ignored; 2],
            false,
            start,
        );
        assert_eq!(gestures.long_press(ms(start, 900)), None);
        assert_eq!(
            gestures.follow(
                &[up(0.0, 30.0)],
                &[Status::Ignored],
                false,
                ms(start, 900)
            ),
            None
        );
    }

    #[test]
    fn a_finger_that_drags_something_does_not_press_long() {
        let start = Instant::now();
        let mut gestures = Gestures::default();
        let _ = gestures.follow(
            &[down(3.0, 3.0)],
            &[Status::Captured],
            false,
            start,
        );
        gestures.forget();
        assert_eq!(gestures.deadline(), None);
        assert_eq!(gestures.long_press(ms(start, 900)), None);

        // The next touch counts again.
        let _ = gestures.follow(
            &[up(3.0, 3.0), down(3.0, 3.0)],
            &[Status::Ignored; 2],
            false,
            ms(start, 1000),
        );
        assert!(gestures.deadline().is_some());
    }

    #[test]
    fn a_resting_finger_is_reported_once_and_then_dropped() {
        let start = Instant::now();
        let mut gestures = Gestures::default();
        let _ = gestures.follow(
            &[down(3.0, 3.0)],
            &[Status::Captured],
            false,
            start,
        );
        assert_eq!(gestures.long_press(ms(start, 100)), None);
        assert_eq!(
            gestures.long_press(ms(start, 500)),
            Some(Point::new(3.0, 3.0))
        );
        assert_eq!(gestures.long_press(ms(start, 600)), None);
        assert!(gestures.take_finger().is_some());

        let mut events = vec![moved(9.0, 9.0), up(9.0, 9.0), lost()];
        gestures.filter(&mut events, false);
        assert!(events.is_empty());

        let mut events = vec![lost(), down(1.0, 1.0), up(1.0, 1.0)];
        gestures.filter(&mut events, false);
        assert_eq!(events.len(), 2);
        assert_eq!(
            gestures.follow(
                &events,
                &[Status::Ignored; 2],
                false,
                ms(start, 700)
            ),
            Some(Point::new(1.0, 1.0))
        );
    }

    #[test]
    fn a_finger_beside_a_menu_reaches_nothing() {
        let mut gestures = Gestures::default();
        let mut events = vec![down(0.0, 0.0)];
        gestures.filter(&mut events, true);
        assert!(events.is_empty());

        // The menu is closed by now, but it is still the same finger.
        let mut events = vec![moved(1.0, 0.0), up(1.0, 0.0), lost()];
        gestures.filter(&mut events, false);
        assert!(events.is_empty());

        let mut events = vec![down(0.0, 0.0)];
        gestures.filter(&mut events, false);
        assert_eq!(events.len(), 1);
    }

    #[test]
    fn two_fingers_are_not_a_tap() {
        let start = Instant::now();
        let mut gestures = Gestures::default();
        let second = Event::Touch(touch::Event::FingerPressed {
            id: Finger(8),
            position: Point::new(90.0, 0.0),
        });
        let _ = gestures.follow(
            &[down(0.0, 0.0), second],
            &[Status::Ignored; 2],
            false,
            start,
        );
        assert_eq!(gestures.deadline(), None);
        assert_eq!(
            gestures.follow(
                &[up(0.0, 0.0)],
                &[Status::Ignored],
                false,
                ms(start, 50)
            ),
            None
        );
    }
}
