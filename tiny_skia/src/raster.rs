use crate::core::image as raster;
use crate::core::{Rectangle, Size};
use crate::graphics;
use crate::usage;

use rustc_hash::FxHashMap;
use std::cell::RefCell;
use std::collections::hash_map;

/// The memory for decoded and resampled pictures. What a frame uses may take more.
const BUDGET: usize = 4 * 1024 * 1024;

#[derive(Debug)]
pub struct Pipeline {
    cache: RefCell<Cache>,
}

impl Pipeline {
    pub fn new() -> Self {
        Self {
            cache: RefCell::new(Cache::default()),
        }
    }

    pub fn load(
        &self,
        handle: &raster::Handle,
    ) -> Result<raster::Allocation, raster::Error> {
        let mut cache = self.cache.borrow_mut();
        let image = cache.allocate(handle)?;

        #[allow(unsafe_code)]
        Ok(unsafe {
            raster::allocate(handle, Size::new(image.width(), image.height()))
        })
    }

    pub fn dimensions(&self, handle: &raster::Handle) -> Option<Size<u32>> {
        self.cache.borrow_mut().measure(handle)
    }

    pub fn draw(
        &mut self,
        handle: &raster::Handle,
        filter_method: raster::FilterMethod,
        bounds: Rectangle,
        opacity: f32,
        pixels: &mut tiny_skia::PixmapMut<'_>,
        transform: tiny_skia::Transform,
        clip_mask: Option<&tiny_skia::Mask>,
        border_radius: [f32; 4],
    ) {
        let mut cache = self.cache.borrow_mut();

        let Some(size) = cache.measure(handle) else {
            return;
        };

        let target = graphics::image::downsample_target(size, bounds.size());

        let Ok(mut image) = (match target {
            Some(target) => cache.allocate_resampled(handle, target),
            None => cache.allocate(handle),
        }) else {
            return;
        };

        let width_scale = bounds.width / image.width() as f32;
        let height_scale = bounds.height / image.height() as f32;
        let quality = match filter_method {
            raster::FilterMethod::Linear => tiny_skia::FilterQuality::Bilinear,
            raster::FilterMethod::Nearest => tiny_skia::FilterQuality::Nearest,
        };
        let mut scratch;

        // Round the borders if a border radius is defined
        if border_radius.iter().any(|&corner| corner != 0.0) {
            scratch = image.to_owned();
            round(&mut scratch.as_mut(), {
                let [a, b, c, d] = border_radius;
                let scale_by = width_scale.min(height_scale);
                let max_radius = image.width().min(image.height()) / 2;
                [
                    ((a / scale_by) as u32).max(1).min(max_radius),
                    ((b / scale_by) as u32).max(1).min(max_radius),
                    ((c / scale_by) as u32).max(1).min(max_radius),
                    ((d / scale_by) as u32).max(1).min(max_radius),
                ]
            });
            image = scratch.as_ref();
        }

        let transform = transform.pre_scale(width_scale, height_scale);

        let quality = match filter_method {
            raster::FilterMethod::Linear => tiny_skia::FilterQuality::Bilinear,
            raster::FilterMethod::Nearest => tiny_skia::FilterQuality::Nearest,
        };

        pixels.draw_pixmap(
            (bounds.x / width_scale) as i32,
            (bounds.y / height_scale) as i32,
            image,
            &tiny_skia::PixmapPaint {
                quality,
                opacity,
                ..Default::default()
            },
            transform,
            clip_mask,
        );
    }

    pub fn trim_cache(&mut self) {
        self.cache.borrow_mut().trim();
    }
}

#[derive(Debug, Default)]
struct Cache {
    entries: FxHashMap<raster::Id, Entry>,
    /// Pictures that could not be decoded, with the frame that wanted them last.
    failed: FxHashMap<raster::Id, u64>,
    resampled: FxHashMap<ResampledKey, Entry>,
    /// The sizes of pictures, which are needed for longer than their pixels when
    /// only a resampled copy is drawn.
    sizes: FxHashMap<raster::Id, Measured>,
    /// The number of frames drawn so far.
    frame: u64,
}

type ResampledKey = (raster::Id, u32, u32);

#[derive(Debug, Clone, Copy)]
struct Measured {
    size: Size<u32>,
    last_used: u64,
}

impl Cache {
    /// Returns the size of a picture, and decodes it only if that is not known.
    pub fn measure(&mut self, handle: &raster::Handle) -> Option<Size<u32>> {
        if let Some(measured) = self.sizes.get_mut(&handle.id()) {
            measured.last_used = self.frame;

            return Some(measured.size);
        }

        let image = self.allocate(handle).ok()?;

        Some(Size::new(image.width(), image.height()))
    }

    pub fn allocate(
        &mut self,
        handle: &raster::Handle,
    ) -> Result<tiny_skia::PixmapRef<'_>, raster::Error> {
        let id = handle.id();

        if let Some(last_used) = self.failed.get_mut(&id) {
            *last_used = self.frame;

            return Err(raster::Error::Empty);
        }

        if let hash_map::Entry::Vacant(entry) = self.entries.entry(id) {
            let image = match graphics::image::load(handle) {
                Ok(image) => image,
                Err(error) => {
                    let _ = self.failed.insert(id, self.frame);

                    return Err(error);
                }
            };

            if image.width() == 0 || image.height() == 0 {
                return Err(raster::Error::Empty);
            }

            let mut buffer =
                vec![0u32; image.width() as usize * image.height() as usize];

            for (i, pixel) in image.pixels().enumerate() {
                let [r, g, b, a] = pixel.0;

                buffer[i] = bytemuck::cast(
                    tiny_skia::ColorU8::from_rgba(b, g, r, a).premultiply(),
                );
            }

            let _ = entry.insert(Entry {
                width: image.width(),
                height: image.height(),
                pixels: buffer,
                last_used: self.frame,
            });
        }

        let entry = self.entries.get_mut(&id).ok_or(raster::Error::Empty)?;
        entry.last_used = self.frame;

        let _ = self.sizes.insert(
            id,
            Measured {
                size: Size::new(entry.width, entry.height),
                last_used: self.frame,
            },
        );

        Ok(entry.as_ref())
    }

    /// Like [`Self::allocate`], resampled to `target`.
    pub fn allocate_resampled(
        &mut self,
        handle: &raster::Handle,
        target: Size<u32>,
    ) -> Result<tiny_skia::PixmapRef<'_>, raster::Error> {
        let key = (handle.id(), target.width, target.height);

        if !self.resampled.contains_key(&key) {
            let native = self.allocate(handle)?;

            // Stored pixels are already premultiplied, so resample them as is.
            let pixels = graphics::image::downsample_premultiplied(
                native.data(),
                Size::new(native.width(), native.height()),
                target,
            );

            let _ = self.resampled.insert(
                key,
                Entry {
                    width: target.width,
                    height: target.height,
                    pixels: pixels
                        .chunks_exact(4)
                        .map(|p| u32::from_ne_bytes([p[0], p[1], p[2], p[3]]))
                        .collect(),
                    last_used: self.frame,
                },
            );
        }

        let entry = self.resampled.get_mut(&key).ok_or(raster::Error::Empty)?;
        entry.last_used = self.frame;

        Ok(entry.as_ref())
    }

    /// Ends a frame and drops what was not used for long or does not fit anymore.
    fn trim(&mut self) {
        #[derive(Clone, Copy)]
        enum Key {
            Original(raster::Id),
            Resampled(ResampledKey),
        }

        let originals = self
            .entries
            .iter()
            .map(|(&id, entry)| entry.usage(Key::Original(id)));
        let resampled = self
            .resampled
            .iter()
            .map(|(&key, entry)| entry.usage(Key::Resampled(key)));

        for key in
            usage::expired(originals.chain(resampled), self.frame, BUDGET)
        {
            match key {
                Key::Original(id) => {
                    let _ = self.entries.remove(&id);
                }
                Key::Resampled(key) => {
                    let _ = self.resampled.remove(&key);
                }
            }
        }

        // A file that could not be read may be there next time
        self.failed.retain(|_, last_used| *last_used == self.frame);
        self.sizes.retain(|_, measured| {
            self.frame - measured.last_used <= usage::MAX_AGE
        });

        self.frame += 1;
    }
}

#[derive(Debug)]
struct Entry {
    width: u32,
    height: u32,
    pixels: Vec<u32>,
    /// The frame that used it last.
    last_used: u64,
}

impl Entry {
    fn as_ref(&self) -> tiny_skia::PixmapRef<'_> {
        tiny_skia::PixmapRef::from_bytes(
            bytemuck::cast_slice(&self.pixels),
            self.width,
            self.height,
        )
        .expect("Build pixmap from image bytes")
    }

    fn usage<K>(&self, key: K) -> usage::Item<K> {
        usage::Item {
            key,
            last_used: self.last_used,
            size: self.pixels.len() * 4,
        }
    }
}

// https://users.rust-lang.org/t/how-to-trim-image-to-circle-image-without-jaggy/70374/2
fn round(img: &mut tiny_skia::PixmapMut<'_>, radius: [u32; 4]) {
    let (width, height) = (img.width(), img.height());
    assert!(radius[0] + radius[1] <= width);
    assert!(radius[3] + radius[2] <= width);
    assert!(radius[0] + radius[3] <= height);
    assert!(radius[1] + radius[2] <= height);

    // top left
    border_radius(img, radius[0], |x, y| (x - 1, y - 1));
    // top right
    border_radius(img, radius[1], |x, y| (width - x, y - 1));
    // bottom right
    border_radius(img, radius[2], |x, y| (width - x, height - y));
    // bottom left
    border_radius(img, radius[3], |x, y| (x - 1, height - y));
}

fn border_radius(
    img: &mut tiny_skia::PixmapMut<'_>,
    r: u32,
    coordinates: impl Fn(u32, u32) -> (u32, u32),
) {
    if r == 0 {
        return;
    }
    let r0 = r;

    // 16x antialiasing: 16x16 grid creates 256 possible shades, great for u8!
    let r = 16 * r;

    let mut x = 0;
    let mut y = r - 1;
    let mut p: i32 = 2 - r as i32;

    // ...

    let mut alpha: u16 = 0;
    let mut skip_draw = true;

    fn pixel_id(width: u32, (x, y): (u32, u32)) -> usize {
        ((width as usize * y as usize) + x as usize) * 4
    }

    let clear_pixel = |img: &mut tiny_skia::PixmapMut<'_>,
                       (x, y): (u32, u32)| {
        let pixel = pixel_id(img.width(), (x, y));
        img.data_mut()[pixel..pixel + 4].copy_from_slice(&[0; 4]);
    };

    let draw = |img: &mut tiny_skia::PixmapMut<'_>, alpha, x, y| {
        debug_assert!((1..=256).contains(&alpha));
        let pixel = pixel_id(img.width(), coordinates(r0 - x, r0 - y));
        let pixel_alpha = &mut img.data_mut()[pixel + 3];
        *pixel_alpha = ((alpha * *pixel_alpha as u16 + 128) / 256) as u8;
    };

    'l: loop {
        // (comments for bottom_right case:)
        // remove contents below current position
        {
            let i = x / 16;
            for j in y / 16 + 1..r0 {
                clear_pixel(img, coordinates(r0 - i, r0 - j));
            }
        }
        // remove contents right of current position mirrored
        {
            let j = x / 16;
            for i in y / 16 + 1..r0 {
                clear_pixel(img, coordinates(r0 - i, r0 - j));
            }
        }

        // draw when moving to next pixel in x-direction
        if !skip_draw {
            draw(img, alpha, x / 16 - 1, y / 16);
            draw(img, alpha, y / 16, x / 16 - 1);
            alpha = 0;
        }

        for _ in 0..16 {
            skip_draw = false;

            if x >= y {
                break 'l;
            }

            alpha += y as u16 % 16 + 1;
            if p < 0 {
                x += 1;
                p += (2 * x + 2) as i32;
            } else {
                // draw when moving to next pixel in y-direction
                if y % 16 == 0 {
                    draw(img, alpha, x / 16, y / 16);
                    draw(img, alpha, y / 16, x / 16);
                    skip_draw = true;
                    alpha = (x + 1) as u16 % 16 * 16;
                }

                x += 1;
                p -= (2 * (y - x) + 2) as i32;
                y -= 1;
            }
        }
    }

    // one corner pixel left
    if x / 16 == y / 16 {
        // column under current position possibly not yet accounted
        if x == y {
            alpha += y as u16 % 16 + 1;
        }
        let s = y as u16 % 16 + 1;
        let alpha = 2 * alpha - s * s;
        draw(img, alpha, x / 16, y / 16);
    }

    // remove remaining square of content in the corner
    let range = y / 16 + 1..r0;
    for i in range.clone() {
        for j in range.clone() {
            clear_pixel(img, coordinates(r0 - i, r0 - j));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(width: u32, height: u32) -> raster::Handle {
        raster::Handle::from_rgba(
            width,
            height,
            vec![200; width as usize * height as usize * 4],
        )
    }

    #[test]
    fn a_picture_outside_of_the_damage_stays() {
        let mut cache = Cache::default();
        let handle = picture(64, 64);

        assert!(cache.allocate(&handle).is_ok());

        for _ in 0..usage::MAX_AGE {
            cache.trim();
        }
        assert_eq!(cache.entries.len(), 1);

        cache.trim();
        cache.trim();
        assert!(cache.entries.is_empty());
        assert!(cache.sizes.is_empty());
    }

    #[test]
    fn the_original_of_a_small_copy_goes_first() {
        let mut cache = Cache::default();
        // Larger than the budget
        let size = Size::new(1200, 1000);
        let target = Size::new(100, 100);
        let handle = picture(size.width, size.height);

        for _ in 0..2 {
            assert_eq!(cache.measure(&handle), Some(size));
            assert!(cache.allocate_resampled(&handle, target).is_ok());
            cache.trim();
        }

        // It is not decoded again to draw the copy
        assert_eq!(cache.measure(&handle), Some(size));
        assert!(cache.allocate_resampled(&handle, target).is_ok());
        assert_eq!((cache.entries.len(), cache.resampled.len()), (0, 1));

        // But for a copy of another size
        assert!(cache.allocate_resampled(&handle, Size::new(80, 80)).is_ok());
        assert_eq!((cache.entries.len(), cache.resampled.len()), (1, 2));
    }

    #[test]
    fn a_missing_file_is_looked_for_again() {
        let mut cache = Cache::default();
        let handle = raster::Handle::from_path("/does/not/exist.png");

        // But not while it is drawn in every frame
        for _ in 0..3 {
            assert_eq!(cache.measure(&handle), None);
            cache.trim();
            assert_eq!(cache.failed.len(), 1);
        }

        cache.trim();
        assert!(cache.failed.is_empty());
    }

    #[test]
    fn pictures_made_for_one_frame_stay_within_the_budget() {
        let mut cache = Cache::default();

        for _ in 0..20 {
            // A quarter of the budget, with a new id each time
            assert!(cache.allocate(&picture(512, 512)).is_ok());
            cache.trim();
        }

        assert_eq!(cache.entries.len(), 4);
    }
}
