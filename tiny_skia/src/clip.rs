//! Cut drawing off at a rectangle.
use crate::core::{Rectangle, Size};

/// The clip mask of a surface, which only ever holds one rectangle.
///
/// It remembers that rectangle, so that only the pixels which change are written
/// and not the whole surface.
#[derive(Debug)]
pub struct ClipMask<'a> {
    mask: &'a mut tiny_skia::Mask,
    current: Rectangle<u32>,
}

impl<'a> ClipMask<'a> {
    /// Uses the given mask, which must be empty. It is empty again afterwards.
    pub fn new(mask: &'a mut tiny_skia::Mask) -> Self {
        Self {
            mask,
            current: Rectangle::default(),
        }
    }

    /// Returns the mask that lets only the given area through.
    pub fn set(&mut self, bounds: Rectangle) -> &tiny_skia::Mask {
        self.replace(self.pixels(bounds));
        self.mask
    }

    /// Prepares to draw something that touches the given area.
    ///
    /// Returns `None` if nothing of it can be seen, and otherwise the mask, if there
    /// is something to cut off.
    pub fn cut(
        &mut self,
        area: Rectangle,
        clip_bounds: Rectangle,
    ) -> Option<Option<&tiny_skia::Mask>> {
        let clip = self.pixels(clip_bounds);
        let touched = touched_pixels(
            area,
            Size::new(self.mask.width(), self.mask.height()),
        );

        if !intersects(&touched, &clip) {
            return None;
        }

        Some(if contains(&clip, &touched) {
            None
        } else {
            self.replace(clip);
            Some(self.mask)
        })
    }

    /// Returns the pixels of the surface that belong to the given area: those with
    /// their center inside.
    pub fn pixels(&self, bounds: Rectangle) -> Rectangle<u32> {
        pixels(bounds, Size::new(self.mask.width(), self.mask.height()))
    }

    fn replace(&mut self, new: Rectangle<u32>) {
        if new != self.current {
            self.fill(self.current, 0);
            self.fill(new, 255);
            self.current = new;
        }
    }

    fn fill(&mut self, area: Rectangle<u32>, value: u8) {
        if area.width == 0 {
            return;
        }

        let stride = self.mask.width() as usize;
        let start = area.x as usize;
        let end = start + area.width as usize;

        for row in self
            .mask
            .data_mut()
            .chunks_exact_mut(stride)
            .skip(area.y as usize)
            .take(area.height as usize)
        {
            row[start..end].fill(value);
        }
    }
}

impl Drop for ClipMask<'_> {
    fn drop(&mut self) {
        self.replace(Rectangle::default());
    }
}

/// Rounds like `tiny-skia` does when it fills a path without antialiasing.
fn pixels(bounds: Rectangle, surface: Size<u32>) -> Rectangle<u32> {
    let round = |edge: f32, limit: u32| {
        let edge = ((edge * 64.0) as i32).saturating_add(32) >> 6;

        edge.clamp(0, limit as i32) as u32
    };

    let x = round(bounds.x, surface.width);
    let y = round(bounds.y, surface.height);
    let right = round(bounds.x + bounds.width, surface.width);
    let bottom = round(bounds.y + bounds.height, surface.height);

    if right <= x || bottom <= y {
        return Rectangle::default();
    }

    Rectangle {
        x,
        y,
        width: right - x,
        height: bottom - y,
    }
}

/// Returns all pixels that the given area touches, also if only a little.
fn touched_pixels(area: Rectangle, surface: Size<u32>) -> Rectangle<u32> {
    if area.width <= 0.0 || area.height <= 0.0 {
        return Rectangle::default();
    }

    let x = (area.x.floor() as u32).min(surface.width);
    let y = (area.y.floor() as u32).min(surface.height);
    let right = ((area.x + area.width).ceil() as u32).min(surface.width);
    let bottom = ((area.y + area.height).ceil() as u32).min(surface.height);

    if right <= x || bottom <= y {
        return Rectangle::default();
    }

    Rectangle {
        x,
        y,
        width: right - x,
        height: bottom - y,
    }
}

fn intersects(a: &Rectangle<u32>, b: &Rectangle<u32>) -> bool {
    a.x < b.x + b.width
        && b.x < a.x + a.width
        && a.y < b.y + b.height
        && b.y < a.y + a.height
}

fn contains(outer: &Rectangle<u32>, inner: &Rectangle<u32>) -> bool {
    inner.x >= outer.x
        && inner.y >= outer.y
        && inner.x + inner.width <= outer.x + outer.width
        && inner.y + inner.height <= outer.y + outer.height
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::Point;

    /// Simple pseudo-random numbers from 0 to 1, the same in every run.
    fn numbers() -> impl FnMut() -> f32 {
        let mut state = 0x2545_F491_u32;

        move || {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            (state >> 8) as f32 / (1 << 24) as f32
        }
    }

    fn rasterized(bounds: Rectangle, width: u32, height: u32) -> Vec<u8> {
        let mut mask = tiny_skia::Mask::new(width, height).unwrap();

        mask.fill_path(
            &tiny_skia::PathBuilder::from_rect(
                tiny_skia::Rect::from_xywh(
                    bounds.x,
                    bounds.y,
                    bounds.width,
                    bounds.height,
                )
                .unwrap(),
            ),
            tiny_skia::FillRule::EvenOdd,
            false,
            tiny_skia::Transform::identity(),
        );

        mask.data().to_vec()
    }

    #[test]
    fn it_is_the_same_as_a_filled_path() {
        let (width, height) = (37, 23);
        let mut random = numbers();
        let mut mask = tiny_skia::Mask::new(width, height).unwrap();
        let mut clip_mask = ClipMask::new(&mut mask);

        for i in 0..20_000 {
            // Whole pixels, the fractions of common scale factors and anything
            let steps = [1.0, 2.0, 4.0, 64.0, 1024.0, 1.0e6][i % 6];
            let mut number = |from: f32, to: f32| {
                ((from + random() * (to - from)) * steps).round() / steps
            };

            let bounds = Rectangle {
                x: number(-10.0, 40.0),
                y: number(-10.0, 30.0),
                width: number(0.0, 50.0).max(0.01),
                height: number(0.0, 40.0).max(0.01),
            };

            assert!(
                clip_mask.set(bounds).data()
                    == rasterized(bounds, width, height),
                "{bounds:?}"
            );
        }
    }

    #[test]
    fn it_leaves_the_mask_empty() {
        let mut mask = tiny_skia::Mask::new(20, 10).unwrap();

        {
            let mut clip_mask = ClipMask::new(&mut mask);
            let _ = clip_mask.set(Rectangle::with_size(Size::new(8.0, 9.0)));
            let _ = clip_mask.set(Rectangle::with_size(Size::INFINITE));
        }

        assert!(mask.data().iter().all(|value| *value == 0));
    }
    #[test]
    fn only_what_reaches_over_the_edge_is_cut_off() {
        let mut mask = tiny_skia::Mask::new(100, 100).unwrap();
        let mut clip_mask = ClipMask::new(&mut mask);
        // The pixels 10 to 49
        let clip_bounds =
            Rectangle::new(Point::new(10.2, 10.2), Size::new(40.0, 40.0));

        let mut is_cut = |x: f32, right: f32| {
            clip_mask
                .cut(
                    Rectangle::new(
                        Point::new(x, 20.0),
                        Size::new(right - x, 5.0),
                    ),
                    clip_bounds,
                )
                .map(|mask| mask.is_some())
        };

        assert_eq!(is_cut(10.0, 50.0), Some(false));
        assert_eq!(is_cut(9.9, 50.0), Some(true));
        assert_eq!(is_cut(10.0, 50.1), Some(true));
        // It touches the first pixel, although it ends before the clip bounds
        assert_eq!(is_cut(5.0, 10.1), Some(true));
        assert_eq!(is_cut(5.0, 10.0), None);
        assert_eq!(is_cut(50.0, 60.0), None);
        assert_eq!(is_cut(20.0, 20.0), None);
    }
}
