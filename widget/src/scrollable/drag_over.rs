//! Scrolling while something is dragged over the content and held near an edge.
use crate::core::time::{Duration, Instant};
use crate::core::{Point, Rectangle, Vector};

/// How close to an edge the content starts to scroll.
const ZONE: f32 = 72.0;
/// The drag may begin near an edge, or only pass it.
const DELAY: Duration = Duration::from_millis(250);
/// Pixels per second where the zone begins, and at the edge.
const SLOWEST: f32 = 60.0;
const FASTEST: f32 = 900.0;

/// Something that is dragged over the content.
#[derive(Debug, Clone, Copy)]
pub struct DragOver {
    /// The destination that the last offer was meant for.
    pub destination: Option<u128>,
    /// Where it is, in the coordinates of the bounds of the scrollable.
    pub position: Point,
    entered: Option<Instant>,
    last_frame: Option<Instant>,
}

impl DragOver {
    pub fn new(destination: Option<u128>, position: Point) -> Self {
        Self {
            destination,
            position,
            entered: None,
            last_frame: None,
        }
    }

    /// Follows the drag. Returns `true` when it is near an edge the content can
    /// scroll to, which means that [`frame`](Self::frame) has to be called.
    pub fn moved(
        &mut self,
        destination: Option<u128>,
        position: Point,
        bounds: Rectangle,
        offset: Vector,
        max: Vector,
    ) -> bool {
        self.destination = destination;
        self.position = position;

        let is_near = velocity(position, bounds, offset, max) != Vector::ZERO;
        if !is_near {
            self.entered = None;
            self.last_frame = None;
        }
        is_near
    }

    /// Returns the next offset, and `None` when the content rests.
    pub fn frame(
        &mut self,
        now: Instant,
        bounds: Rectangle,
        offset: Vector,
        max: Vector,
    ) -> Option<Vector> {
        let velocity = velocity(self.position, bounds, offset, max);
        if velocity == Vector::ZERO {
            self.entered = None;
            self.last_frame = None;
            return None;
        }

        let entered = *self.entered.get_or_insert(now);
        let last = self.last_frame.replace(now).unwrap_or(now);
        if now.duration_since(entered) < DELAY {
            return Some(offset);
        }

        // A long gap means that no frames were drawn.
        let dt = now.duration_since(last).as_secs_f32().min(0.05);

        Some(Vector::new(
            (offset.x + velocity.x * dt).clamp(0.0, max.x),
            (offset.y + velocity.y * dt).clamp(0.0, max.y),
        ))
    }
}

fn velocity(
    position: Point,
    bounds: Rectangle,
    offset: Vector,
    max: Vector,
) -> Vector {
    if !bounds.expand(ZONE).contains(position) {
        return Vector::ZERO;
    }

    let axis = |position: f32, start: f32, length: f32, offset: f32, max| {
        let zone = ZONE.min(length / 4.0);
        let speed = |distance: f32| {
            let depth = ((zone - distance) / zone).min(1.0);
            SLOWEST + (FASTEST - SLOWEST) * depth * depth
        };
        let (before, after) = (position - start, start + length - position);

        if before < zone && offset > 0.0 {
            -speed(before)
        } else if after < zone && offset < max {
            speed(after)
        } else {
            0.0
        }
    };

    Vector::new(
        axis(position.x, bounds.x, bounds.width, offset.x, max.x),
        axis(position.y, bounds.y, bounds.height, offset.y, max.y),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::Size;

    const BOUNDS: Rectangle = Rectangle {
        x: 0.0,
        y: 100.0,
        width: 400.0,
        height: 600.0,
    };
    const MAX: Vector = Vector::new(0.0, 500.0);

    fn run(y: f32, offset: f32, ms: u64) -> Option<f32> {
        let start = Instant::now();
        let position = Point::new(200.0, y);
        let mut offset = Vector::new(0.0, offset);
        let mut drag = DragOver::new(None, position);
        if !drag.moved(None, position, BOUNDS, offset, MAX) {
            return None;
        }
        for at in (0..=ms).step_by(16) {
            let now = start + Duration::from_millis(at);
            let Some(next) = drag.frame(now, BOUNDS, offset, MAX) else {
                break;
            };
            offset = next;
        }
        Some(offset.y)
    }

    #[test]
    fn only_the_edges_scroll() {
        assert_eq!(BOUNDS.size(), Size::new(400.0, 600.0));
        assert_eq!(run(400.0, 100.0, 1000), None);
        assert!(run(690.0, 100.0, 1000).unwrap() > 300.0);
        assert!(run(110.0, 400.0, 1000).unwrap() < 200.0);
    }

    #[test]
    fn it_waits_and_stops_at_the_end() {
        assert_eq!(run(690.0, 100.0, 200), Some(100.0));
        assert_eq!(run(690.0, 0.0, 5000), Some(500.0));
        assert_eq!(run(690.0, 500.0, 1000), None);
        assert_eq!(run(110.0, 0.0, 1000), None);
    }

    #[test]
    fn closer_to_the_edge_is_faster() {
        let slow = run(640.0, 0.0, 600).unwrap();
        let fast = run(695.0, 0.0, 600).unwrap();
        assert!(slow > 0.0 && fast > 2.0 * slow, "{slow} {fast}");
    }
}
