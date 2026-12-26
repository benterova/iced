use crate::core::svg::{Data, Handle};
use crate::core::{Color, Rectangle, Size};
use crate::graphics::text;
use crate::usage;

use resvg::usvg;
use rustc_hash::FxHashMap;
use tiny_skia::Transform;

use std::cell::RefCell;
use std::collections::hash_map;
use std::fs;
use std::panic;

/// The memory for drawn icons. What a frame uses may take more.
const RASTER_BUDGET: usize = 2 * 1024 * 1024;

/// The number of parsed files that are kept.
const MAX_TREES: usize = 256;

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

    pub fn viewport_dimensions(&self, handle: &Handle) -> Size<u32> {
        self.cache
            .borrow_mut()
            .viewport_dimensions(handle)
            .unwrap_or(Size::new(0, 0))
    }

    pub fn draw(
        &mut self,
        handle: &Handle,
        color: Option<Color>,
        bounds: Rectangle,
        opacity: f32,
        pixels: &mut tiny_skia::PixmapMut<'_>,
        transform: Transform,
        clip_mask: Option<&tiny_skia::Mask>,
    ) {
        if let Some(image) = self.cache.borrow_mut().draw(
            handle,
            color,
            // XX Do not apply transform scaling for rotation to the size
            Size::new((bounds.width) as u32, (bounds.height) as u32),
        ) {
            // XX Do not apply transform scaling for rotation to the position
            pixels.draw_pixmap(
                (bounds.x) as i32,
                (bounds.y) as i32,
                image,
                &tiny_skia::PixmapPaint {
                    opacity,
                    quality: tiny_skia::FilterQuality::Bicubic,
                    ..tiny_skia::PixmapPaint::default()
                },
                transform,
                clip_mask,
            );
        }
    }

    pub fn trim_cache(&mut self) {
        self.cache.borrow_mut().trim();
    }
}

#[derive(Default)]
struct Cache {
    trees: FxHashMap<u64, Used<Option<usvg::Tree>>>,
    rasters: FxHashMap<RasterKey, Used<tiny_skia::Pixmap>>,
    /// The number of frames drawn so far.
    frame: u64,
}

struct Used<T> {
    value: T,
    /// The frame that used it last.
    last_used: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct RasterKey {
    id: u64,
    color: Option<[u8; 4]>,
    size: Size<u32>,
}

impl Cache {
    fn load(&mut self, handle: &Handle) -> Option<&usvg::Tree> {
        let id = handle.id();

        if let hash_map::Entry::Vacant(entry) = self.trees.entry(id) {
            // Reuse the font database already loaded by the `cosmic-text` font
            // system.
            let options = usvg::Options {
                fontdb: text::font_database(),
                ..usvg::Options::default()
            };

            let svg = match handle.data() {
                Data::Path(path) => {
                    fs::read_to_string(path).ok().and_then(|contents| {
                        usvg::Tree::from_str(&contents, &options).ok()
                    })
                }
                Data::Bytes(bytes) => {
                    usvg::Tree::from_data(bytes, &options).ok()
                }
            };

            let _ = entry.insert(Used {
                value: svg,
                last_used: self.frame,
            });
        }

        let tree = self.trees.get_mut(&id)?;
        tree.last_used = self.frame;
        tree.value.as_ref()
    }

    fn viewport_dimensions(&mut self, handle: &Handle) -> Option<Size<u32>> {
        let tree = self.load(handle)?;
        let size = tree.size();

        Some(Size::new(size.width() as u32, size.height() as u32))
    }

    fn draw(
        &mut self,
        handle: &Handle,
        color: Option<Color>,
        size: Size<u32>,
    ) -> Option<tiny_skia::PixmapRef<'_>> {
        if size.width == 0 || size.height == 0 {
            return None;
        }

        let key = RasterKey {
            id: handle.id(),
            color: color.map(Color::into_rgba8),
            size,
        };

        #[allow(clippy::map_entry)]
        if !self.rasters.contains_key(&key) {
            let tree = self.load(handle)?;

            let mut image = tiny_skia::Pixmap::new(size.width, size.height)?;

            let tree_size = tree.size().to_int_size();

            let target_size = if size.width > size.height {
                tree_size.scale_to_width(size.width)
            } else {
                tree_size.scale_to_height(size.height)
            };

            let transform = if let Some(target_size) = target_size {
                let tree_size = tree_size.to_size();
                let target_size = target_size.to_size();

                tiny_skia::Transform::from_scale(
                    target_size.width() / tree_size.width(),
                    target_size.height() / tree_size.height(),
                )
            } else {
                tiny_skia::Transform::default()
            };

            // SVG rendering can panic on malformed or complex vectors.
            // We catch panics to prevent crashes and continue gracefully.
            let render_result =
                panic::catch_unwind(panic::AssertUnwindSafe(|| {
                    resvg::render(tree, transform, &mut image.as_mut());
                }));

            if render_result.is_err() {
                log::warn!(
                    "SVG rendering panicked for handle ID: {}",
                    handle.id()
                );
                return None;
            }

            if let Some([r, g, b, _]) = key.color {
                // Apply color filter
                for pixel in
                    bytemuck::cast_slice_mut::<u8, u32>(image.data_mut())
                {
                    *pixel = bytemuck::cast(
                        tiny_skia::ColorU8::from_rgba(
                            b,
                            g,
                            r,
                            (*pixel >> 24) as u8,
                        )
                        .premultiply(),
                    );
                }
            } else {
                // Swap R and B channels for `softbuffer` presentation
                for pixel in
                    bytemuck::cast_slice_mut::<u8, u32>(image.data_mut())
                {
                    *pixel = *pixel & 0xFF00_FF00
                        | ((0x0000_00FF & *pixel) << 16)
                        | ((0x00FF_0000 & *pixel) >> 16);
                }
            }

            let _ = self.rasters.insert(
                key,
                Used {
                    value: image,
                    last_used: self.frame,
                },
            );
        }

        let raster = self.rasters.get_mut(&key)?;
        raster.last_used = self.frame;
        Some(raster.value.as_ref())
    }

    /// Ends a frame and drops what was not used for long or does not fit anymore.
    fn trim(&mut self) {
        // A file that could not be read may be there next time
        self.trees.retain(|_, tree| {
            tree.value.is_some() || tree.last_used == self.frame
        });

        let trees = self.trees.iter().map(|(&key, tree)| usage::Item {
            key,
            last_used: tree.last_used,
            size: 1,
        });

        for key in usage::expired(trees, self.frame, MAX_TREES) {
            let _ = self.trees.remove(&key);
        }

        let rasters = self.rasters.iter().map(|(&key, raster)| usage::Item {
            key,
            last_used: raster.last_used,
            size: raster.value.data().len(),
        });

        for key in usage::expired(rasters, self.frame, RASTER_BUDGET) {
            let _ = self.rasters.remove(&key);
        }

        self.frame += 1;
    }
}

impl std::fmt::Debug for Cache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Cache")
            .field("trees", &self.trees.len())
            .field("rasters", &self.rasters.len())
            .field("frame", &self.frame)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn icon(i: usize) -> Handle {
        Handle::from_memory(
            format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16">
                    <rect width="{i}" height="9"/>
                </svg>"#
            )
            .into_bytes(),
        )
    }

    #[test]
    fn an_icon_outside_of_the_damage_stays() {
        let mut cache = Cache::default();
        let size = Size::new(24, 24);

        assert!(cache.draw(&icon(1), None, size).is_some());

        for _ in 0..usage::MAX_AGE {
            cache.trim();
        }
        assert_eq!((cache.rasters.len(), cache.trees.len()), (1, 1));

        cache.trim();
        cache.trim();
        assert_eq!((cache.rasters.len(), cache.trees.len()), (0, 0));
    }

    #[test]
    fn icons_stay_within_their_budget() {
        let mut cache = Cache::default();
        // A quarter of the budget each
        let size = Size::new(512, 256);

        for i in 1..=6 {
            let _ = cache.draw(&icon(i), None, size);
        }

        // Not while they are used
        cache.trim();
        assert_eq!(cache.rasters.len(), 6);

        let _ = cache.draw(&icon(1), None, size);
        cache.trim();
        assert_eq!(cache.rasters.len(), 4);
        assert!(cache.rasters.keys().any(|key| key.id == icon(1).id()));
    }

    #[test]
    fn a_missing_file_is_looked_for_again() {
        let mut cache = Cache::default();
        let handle = Handle::from_path("/does/not/exist.svg");

        assert!(cache.viewport_dimensions(&handle).is_none());
        cache.trim();
        assert_eq!(cache.trees.len(), 1);
        cache.trim();
        assert_eq!(cache.trees.len(), 0);
    }
}
