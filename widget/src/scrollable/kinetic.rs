//! Scrolling with a finger: dragging, momentum and the pull past the edges.
//!
//! This only tracks numbers. The [`Scrollable`](super::Scrollable) feeds it touch
//! events and frames, and applies what it returns to its offsets.
use crate::core::time::{Duration, Instant};
use crate::core::touch::Finger;
use crate::core::{Point, Size, Vector};

/// How far a finger may wander before it scrolls instead of tapping.
pub const TOUCH_SLOP: f32 = 8.0;

/// Time constant of the friction that slows a fling down, in seconds.
const FRICTION: f32 = 0.38;
/// Frequency of the critically damped spring that brings a pulled edge back.
const SPRING: f32 = 15.0;
/// Speeds in pixels per second.
const MIN_FLING: f32 = 60.0;
const MAX_FLING: f32 = 6000.0;
const REST: f32 = 12.0;
/// Only the last moments of a drag decide how fast it was released.
const VELOCITY_WINDOW: Duration = Duration::from_millis(90);
/// A finger that rested this long before it was lifted does not fling.
const REST_BEFORE_LIFT: Duration = Duration::from_millis(60);

#[derive(Debug, Clone, Default)]
pub struct Kinetic {
    touch: Option<Touch>,
    velocity: Vector,
    pull: Vector,
    last_frame: Option<Instant>,
}

#[derive(Debug, Clone)]
struct Touch {
    finger: Finger,
    start: Point,
    last: Point,
    is_dragging: bool,
    /// The content is at its end that way: a parent may take the finger first.
    has_yielded: bool,
    /// The finger stopped a moving list, and must not press anything.
    has_caught: bool,
    samples: Vec<(Instant, Point)>,
}

/// The offset and the largest offset of each axis. An axis that cannot scroll has
/// a largest offset of zero.
#[derive(Debug, Clone, Copy)]
pub struct Range {
    pub offset: Vector,
    pub max: Vector,
}

/// What the scrollable has to do with a finger that moved.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Moved {
    /// The finger does not scroll, or not yet.
    Ignored,
    /// The finger starts to scroll: whatever it pressed must be let go.
    Started,
    /// The content moves to this offset.
    Scrolled(Vector),
}

impl Kinetic {
    /// A finger was put down. Returns `true` when it stopped a fling, in which case
    /// it must not press anything.
    pub fn press(
        &mut self,
        finger: Finger,
        position: Point,
        now: Instant,
    ) -> bool {
        if self.touch.is_some() {
            return false;
        }

        let caught = length(self.velocity) > MIN_FLING
            || self.pull.x.abs() > 1.0
            || self.pull.y.abs() > 1.0;

        self.velocity = Vector::ZERO;
        self.last_frame = None;
        self.touch = Some(Touch {
            finger,
            start: position,
            last: position,
            is_dragging: false,
            has_yielded: false,
            has_caught: caught,
            samples: vec![(now, position)],
        });

        caught
    }

    pub fn moved(
        &mut self,
        finger: Finger,
        position: Point,
        now: Instant,
        range: Range,
    ) -> Moved {
        let Some(touch) = self.touch.as_mut().filter(|t| t.finger == finger)
        else {
            return Moved::Ignored;
        };

        touch
            .samples
            .retain(|(at, _)| now.duration_since(*at) <= VELOCITY_WINDOW);
        touch.samples.push((now, position));

        if !touch.is_dragging {
            let travel = position - touch.start;
            let (x, y) = (travel.x.abs(), travel.y.abs());
            // The main axis decides, so that a strip in a page does not hold the page.
            let (distance, travel, offset, max) = if x >= y {
                (x, travel.x, range.offset.x, range.max.x)
            } else {
                (y, travel.y, range.offset.y, range.max.y)
            };

            let slop = if touch.has_caught { 2.0 } else { TOUCH_SLOP };

            if max <= 0.0 || distance <= slop {
                return Moved::Ignored;
            }
            let is_at_end = (travel > 0.0 && offset <= 0.0)
                || (travel < 0.0 && offset >= max);

            if is_at_end && !touch.has_yielded {
                touch.has_yielded = true;
                return Moved::Ignored;
            }
            touch.is_dragging = true;
            touch.last = position;
            return Moved::Started;
        }

        let delta = touch.last - position;
        touch.last = position;

        Moved::Scrolled(self.advance(delta, range))
    }

    /// The finger was lifted. Returns `true` if it was scrolling.
    pub fn release(&mut self, finger: Finger, now: Instant) -> bool {
        let Some(touch) = self.touch.take_if(|t| t.finger == finger) else {
            return false;
        };

        if touch.is_dragging {
            self.velocity = touch.velocity(now);
        }
        if touch.is_dragging || touch.has_caught {
            // A pull that was caught has to go back as well.
            self.last_frame = Some(now);
        }
        touch.is_dragging
    }

    /// Gives the finger up, without a fling: something else took the gesture.
    pub fn cancel(&mut self) {
        if self
            .touch
            .take()
            .is_some_and(|touch| touch.is_dragging || touch.has_caught)
        {
            self.last_frame = Some(Instant::now());
        }
    }

    /// Stops all motion, for example because the program scrolled somewhere.
    pub fn stop(&mut self) {
        self.velocity = Vector::ZERO;
        self.pull = Vector::ZERO;
        self.last_frame = None;
    }

    /// Advances the animation to `now` and returns the new offset, or `None` when
    /// nothing moves.
    pub fn frame(&mut self, now: Instant, range: Range) -> Option<Vector> {
        if self.is_dragging() {
            return None;
        }
        let last = self.last_frame?;
        // A long gap means that no frames were drawn, not that time should be made up for.
        let dt = now.duration_since(last).as_secs_f32().min(0.05);
        self.last_frame = Some(now);

        let (x, vx, px) = axis_frame(
            range.offset.x,
            range.max.x,
            self.velocity.x,
            self.pull.x,
            dt,
        );
        let (y, vy, py) = axis_frame(
            range.offset.y,
            range.max.y,
            self.velocity.y,
            self.pull.y,
            dt,
        );
        self.velocity = Vector::new(vx, vy);
        self.pull = Vector::new(px, py);

        if self.velocity == Vector::ZERO && self.pull == Vector::ZERO {
            self.last_frame = None;
        }
        Some(Vector::new(x, y))
    }

    /// Whether [`frame`](Self::frame) wants to be called for the next frame.
    pub fn is_animating(&self) -> bool {
        self.last_frame.is_some() && !self.is_dragging()
    }

    /// Whether this finger stopped a moving list and has not scrolled since.
    pub fn is_caught_by(&self, finger: Finger) -> bool {
        self.touch.as_ref().is_some_and(|touch| {
            touch.has_caught && !touch.is_dragging && touch.finger == finger
        })
    }

    pub fn is_dragging(&self) -> bool {
        self.touch.as_ref().is_some_and(|touch| touch.is_dragging)
    }

    pub fn is_dragged_by(&self, finger: Finger) -> bool {
        self.touch
            .as_ref()
            .is_some_and(|touch| touch.is_dragging && touch.finger == finger)
    }

    /// How far the content is displaced past its edges, in the direction of the
    /// offset. The further it is pulled, the less it gives.
    pub fn overscroll(&self, viewport: Size) -> Vector {
        Vector::new(
            rubber_band(self.pull.x, viewport.width),
            rubber_band(self.pull.y, viewport.height),
        )
    }

    fn advance(&mut self, delta: Vector, range: Range) -> Vector {
        let axis = |offset: f32, max: f32, pull: &mut f32, delta: f32| {
            if max <= 0.0 {
                *pull = 0.0;
                return offset;
            }
            let position = offset + *pull + delta;
            let offset = position.clamp(0.0, max);
            *pull = position - offset;
            offset
        };

        Vector::new(
            axis(range.offset.x, range.max.x, &mut self.pull.x, delta.x),
            axis(range.offset.y, range.max.y, &mut self.pull.y, delta.y),
        )
    }
}

impl Touch {
    /// The speed of the offset, which runs against the finger.
    fn velocity(&self, now: Instant) -> Vector {
        let (Some((first_at, first)), Some((last_at, last))) =
            (self.samples.first(), self.samples.last())
        else {
            return Vector::ZERO;
        };
        if now.duration_since(*last_at) > REST_BEFORE_LIFT {
            return Vector::ZERO;
        }

        // Several events may arrive at once after a slow frame.
        let time = last_at.duration_since(*first_at).as_secs_f32().max(0.012);
        let velocity = (*first - *last) * (1.0 / time);
        let speed = length(velocity);

        if speed < MIN_FLING {
            Vector::ZERO
        } else {
            velocity * (speed.min(MAX_FLING) / speed)
        }
    }
}

/// Moves one axis by `dt` seconds. Returns its offset, velocity and pull.
fn axis_frame(
    offset: f32,
    max: f32,
    velocity: f32,
    pull: f32,
    dt: f32,
) -> (f32, f32, f32) {
    if max <= 0.0 {
        return (offset, 0.0, 0.0);
    }

    if pull != 0.0 {
        let slope = velocity + SPRING * pull;
        let decay = (-SPRING * dt).exp();
        let next = (pull + slope * dt) * decay;
        let velocity = (velocity - SPRING * slope * dt) * decay;

        return if next.signum() != pull.signum()
            || (next.abs() < 0.5 && velocity.abs() < REST)
        {
            (offset, 0.0, 0.0)
        } else {
            (offset, velocity, next)
        };
    }

    if velocity == 0.0 {
        return (offset, 0.0, 0.0);
    }

    let decay = (-dt / FRICTION).exp();
    let position = offset + velocity * FRICTION * (1.0 - decay);
    let next = position.clamp(0.0, max);
    let velocity = velocity * decay;

    if position != next {
        (next, velocity, position - next)
    } else if velocity.abs() < REST {
        (next, 0.0, 0.0)
    } else {
        (next, velocity, 0.0)
    }
}

fn rubber_band(pull: f32, viewport: f32) -> f32 {
    if pull == 0.0 || viewport <= 0.0 {
        return 0.0;
    }
    pull.signum() * viewport * (1.0 - 1.0 / (pull.abs() * 0.5 / viewport + 1.0))
}

fn length(vector: Vector) -> f32 {
    vector.x.hypot(vector.y)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FINGER: Finger = Finger(1);

    fn at(start: Instant, ms: u64) -> Instant {
        start + Duration::from_millis(ms)
    }

    fn vertical(offset: f32, max: f32) -> Range {
        Range {
            offset: Vector::new(0.0, offset),
            max: Vector::new(0.0, max),
        }
    }

    /// Runs frames until everything rests. Returns the final offset and the largest pull.
    fn settle(
        kinetic: &mut Kinetic,
        start: Instant,
        mut offset: f32,
        max: f32,
    ) -> (f32, f32) {
        let mut pulled = 0.0f32;
        for i in 1..2000 {
            if !kinetic.is_animating() {
                return (offset, pulled);
            }
            if let Some(next) =
                kinetic.frame(at(start, i * 16), vertical(offset, max))
            {
                offset = next.y;
            }
            pulled = pulled.max(kinetic.pull.y.abs());
        }
        panic!("the animation never ends");
    }

    fn flick(kinetic: &mut Kinetic, start: Instant, step: f32) -> f32 {
        let mut offset = 100.0;
        let _ = kinetic.press(FINGER, Point::new(50.0, 500.0), start);
        for i in 1..=6 {
            let y = 500.0 + step * i as f32;
            if let Moved::Scrolled(next) = kinetic.moved(
                FINGER,
                Point::new(50.0, y),
                at(start, i * 10),
                vertical(offset, 2000.0),
            ) {
                offset = next.y;
            }
        }
        assert!(kinetic.release(FINGER, at(start, 62)));
        offset
    }

    #[test]
    fn a_tap_does_not_scroll() {
        let start = Instant::now();
        let mut kinetic = Kinetic::default();
        assert!(!kinetic.press(FINGER, Point::new(10.0, 10.0), start));
        assert_eq!(
            kinetic.moved(
                FINGER,
                Point::new(12.0, 15.0),
                at(start, 30),
                vertical(0.0, 500.0)
            ),
            Moved::Ignored
        );
        assert!(!kinetic.release(FINGER, at(start, 60)));
        assert!(!kinetic.is_animating());
    }

    #[test]
    fn a_sideways_drag_is_left_to_others() {
        let start = Instant::now();
        let mut kinetic = Kinetic::default();
        let _ = kinetic.press(FINGER, Point::new(10.0, 10.0), start);
        assert_eq!(
            kinetic.moved(
                FINGER,
                Point::new(60.0, 20.0),
                at(start, 30),
                vertical(0.0, 500.0)
            ),
            Moved::Ignored
        );
    }

    #[test]
    fn a_list_at_its_end_lets_its_parent_go_first() {
        let start = Instant::now();
        let mut kinetic = Kinetic::default();
        let _ = kinetic.press(FINGER, Point::new(10.0, 10.0), start);
        let mut moved = |y, ms| {
            kinetic.moved(
                FINGER,
                Point::new(10.0, y),
                at(start, ms),
                vertical(0.0, 500.0),
            )
        };
        assert_eq!(moved(30.0, 10), Moved::Ignored);
        // Nobody took it: pull at the edge.
        assert_eq!(moved(40.0, 20), Moved::Started);
        assert_eq!(moved(60.0, 30), Moved::Scrolled(Vector::ZERO));
        assert_eq!(kinetic.pull, Vector::new(0.0, -20.0));
    }

    #[test]
    fn a_list_that_fits_does_not_move() {
        let start = Instant::now();
        let mut kinetic = Kinetic::default();
        let _ = kinetic.press(FINGER, Point::new(10.0, 10.0), start);
        assert_eq!(
            kinetic.moved(
                FINGER,
                Point::new(10.0, 90.0),
                at(start, 30),
                vertical(0.0, 0.0)
            ),
            Moved::Ignored
        );
    }

    #[test]
    fn a_flick_keeps_going_and_comes_to_rest() {
        let start = Instant::now();
        let mut kinetic = Kinetic::default();
        let released = flick(&mut kinetic, start, -10.0);
        let (offset, pulled) =
            settle(&mut kinetic, at(start, 62), released, 2000.0);
        assert!(offset > released + 200.0, "{released} -> {offset}");
        assert_eq!(pulled, 0.0);
    }

    #[test]
    fn a_fling_into_the_edge_springs_back() {
        let start = Instant::now();
        let mut kinetic = Kinetic::default();
        let released = flick(&mut kinetic, start, 30.0);
        let (offset, pulled) =
            settle(&mut kinetic, at(start, 62), released, 2000.0);
        assert_eq!(offset, 0.0);
        assert!(pulled > 5.0);
        assert_eq!(kinetic.overscroll(Size::new(400.0, 400.0)), Vector::ZERO);
    }

    #[test]
    fn resting_before_the_lift_does_not_fling() {
        let start = Instant::now();
        let mut kinetic = Kinetic::default();
        let _ = kinetic.press(FINGER, Point::new(0.0, 500.0), start);
        for i in 1..5 {
            let _ = kinetic.moved(
                FINGER,
                Point::new(0.0, 500.0 - 20.0 * i as f32),
                at(start, i * 10),
                vertical(0.0, 900.0),
            );
        }
        assert!(kinetic.release(FINGER, at(start, 300)));
        assert_eq!(kinetic.velocity, Vector::ZERO);
    }

    #[test]
    fn a_touch_during_a_fling_catches_it() {
        let start = Instant::now();
        let mut kinetic = Kinetic::default();
        let _ = flick(&mut kinetic, start, -10.0);
        assert!(kinetic.press(FINGER, Point::new(5.0, 5.0), at(start, 70)));
        assert!(!kinetic.is_animating());
        assert!(kinetic.is_caught_by(FINGER));

        // It goes sideways: that is for a parent.
        assert_eq!(
            kinetic.moved(
                FINGER,
                Point::new(60.0, 5.0),
                at(start, 80),
                vertical(100.0, 500.0)
            ),
            Moved::Ignored
        );
        // The list is followed at once, without a slop.
        assert_eq!(
            kinetic.moved(
                FINGER,
                Point::new(5.0, 9.0),
                at(start, 90),
                vertical(100.0, 500.0)
            ),
            Moved::Started
        );
        assert!(kinetic.is_dragging());
    }

    #[test]
    fn a_second_finger_does_not_take_over() {
        let start = Instant::now();
        let mut kinetic = Kinetic::default();
        let _ = kinetic.press(FINGER, Point::new(5.0, 5.0), start);
        assert!(!kinetic.press(Finger(2), Point::new(50.0, 5.0), start));
        assert_eq!(
            kinetic.moved(
                Finger(2),
                Point::new(50.0, 90.0),
                at(start, 20),
                vertical(0.0, 500.0)
            ),
            Moved::Ignored
        );
    }

    #[test]
    fn pulling_gets_harder() {
        let near = rubber_band(50.0, 600.0);
        let far = rubber_band(500.0, 600.0);
        assert!(near > 20.0 && near < 50.0);
        assert!(far < 10.0 * near && far < 300.0);
        assert_eq!(rubber_band(-50.0, 600.0), -near);
    }
}
