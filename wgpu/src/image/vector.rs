use crate::core::svg;
use crate::core::{Color, Size};
use crate::graphics::text;
use crate::image::atlas::{Atlas, Picture};
use crate::image::usage;

use resvg::tiny_skia;
use resvg::usvg;
use rustc_hash::FxHashMap;
use std::fs;
use std::panic;

/// Entry in cache corresponding to an svg handle
pub enum Svg {
    /// Parsed svg
    Loaded(usvg::Tree),
    /// Parsed before, only the viewport is still known
    Measured(Size<u32>),
    /// Svg not found or failed to parse
    NotFound,
}

impl Svg {
    /// Viewport width and height
    pub fn viewport_dimensions(&self) -> Size<u32> {
        match self {
            Svg::Loaded(tree) => {
                let size = tree.size();

                Size::new(size.width() as u32, size.height() as u32)
            }
            Svg::Measured(size) => *size,
            Svg::NotFound => Size::new(1, 1),
        }
    }
}

/// The number of parsed svgs to keep. Only drawing one at a new size needs them.
const MAX_TREES: usize = 256;

/// The number of bytes to keep in the atlas, 200 icons of 50 by 50 pixels.
const MAX_RASTERIZED: usize = 2 * 1024 * 1024;

/// Caches svg vector and raster data
#[derive(Debug, Default)]
pub struct Cache {
    svgs: FxHashMap<u64, Used<Svg>>,
    rasterized: FxHashMap<(u64, u32, u32, ColorFilter), Used<Picture>>,
    frame: u64,
    should_trim: bool,
}

#[derive(Debug)]
struct Used<T> {
    value: T,
    last_used: u64,
}

type ColorFilter = Option<[u8; 4]>;

impl Cache {
    /// Returns the viewport width and height of an svg.
    ///
    /// Layout asks for every svg, also for those outside of the view.
    pub fn measure(&mut self, handle: &svg::Handle) -> Size<u32> {
        if let Some(svg) = self.svgs.get_mut(&handle.id()) {
            svg.last_used = self.frame;

            return svg.value.viewport_dimensions();
        }

        self.load(handle).viewport_dimensions()
    }

    /// Load svg
    fn load(&mut self, handle: &svg::Handle) -> &Svg {
        let is_loaded = self
            .svgs
            .get(&handle.id())
            .is_some_and(|svg| !matches!(svg.value, Svg::Measured(_)));

        if is_loaded {
            let svg = self.svgs.get_mut(&handle.id()).unwrap();
            svg.last_used = self.frame;

            return &svg.value;
        }

        let options = usvg::Options {
            fontdb: text::font_database(),
            ..usvg::Options::default()
        };

        let svg = match handle.data() {
            svg::Data::Path(path) => fs::read_to_string(path)
                .ok()
                .and_then(|contents| {
                    usvg::Tree::from_str(&contents, &options).ok()
                })
                .map(Svg::Loaded)
                .unwrap_or(Svg::NotFound),
            svg::Data::Bytes(bytes) => {
                match usvg::Tree::from_data(bytes, &options) {
                    Ok(tree) => Svg::Loaded(tree),
                    Err(_) => Svg::NotFound,
                }
            }
        };

        self.should_trim = true;

        let _ = self.svgs.insert(
            handle.id(),
            Used {
                value: svg,
                last_used: self.frame,
            },
        );
        &self.svgs.get(&handle.id()).unwrap().value
    }

    /// Load svg and upload raster data
    pub fn upload(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        belt: &mut wgpu::util::StagingBelt,
        handle: &svg::Handle,
        color: Option<Color>,
        size: Size,
        scale: f32,
        atlas: &mut Atlas,
    ) -> Option<&Picture> {
        let id = handle.id();

        let (width, height) = (
            (scale * size.width).ceil() as u32,
            (scale * size.height).ceil() as u32,
        );

        let color = color.map(Color::into_rgba8);
        let key = (id, width, height, color);

        // TODO: Optimize!
        // We currently rerasterize the SVG when its size changes. This is slow
        // as heck. A GPU rasterizer like `pathfinder` may perform better.
        // It would be cool to be able to smooth resize the `svg` example.
        if self.rasterized.contains_key(&key) {
            let picture = self.rasterized.get_mut(&key)?;
            picture.last_used = self.frame;

            return Some(&picture.value);
        }

        match self.load(handle) {
            Svg::Loaded(tree) => {
                if width == 0 || height == 0 {
                    return None;
                }

                // TODO: Optimize!
                // We currently rerasterize the SVG when its size changes. This is slow
                // as heck. A GPU rasterizer like `pathfinder` may perform better.
                // It would be cool to be able to smooth resize the `svg` example.
                let mut img = tiny_skia::Pixmap::new(width, height)?;

                let tree_size = tree.size().to_int_size();

                let target_size = if width > height {
                    tree_size.scale_to_width(width)
                } else {
                    tree_size.scale_to_height(height)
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
                let render =
                    panic::catch_unwind(panic::AssertUnwindSafe(|| {
                        resvg::render(tree, transform, &mut img.as_mut());
                    }));

                if let Err(error) = render {
                    log::warn!(
                        "SVG rendering for {handle:?} panicked: {error:?}"
                    );
                }

                let mut rgba = img.take();

                if let Some(color) = color {
                    rgba.chunks_exact_mut(4).for_each(|rgba| {
                        if rgba[3] > 0 {
                            rgba[0] = color[0];
                            rgba[1] = color[1];
                            rgba[2] = color[2];
                        }
                    });
                }

                let allocation = atlas.upload_picture(
                    device, encoder, belt, width, height, &rgba,
                )?;

                log::debug!("allocating {id} {width}x{height}");

                let _ = self.rasterized.insert(
                    key,
                    Used {
                        value: allocation,
                        last_used: self.frame,
                    },
                );
                self.should_trim = true;

                self.rasterized.get(&key).map(|picture| &picture.value)
            }
            Svg::Measured(_) | Svg::NotFound => None,
        }
    }

    /// Drops what was not used for a while, and the oldest if there is too much
    pub fn trim(&mut self, atlas: &mut Atlas) {
        let frame = self.frame;
        self.frame += 1;

        if !self.should_trim && !frame.is_multiple_of(usage::TRIM_INTERVAL) {
            return;
        }
        self.should_trim = false;

        self.svgs
            .retain(|_, svg| frame - svg.last_used <= usage::MAX_AGE);

        let trees = self
            .svgs
            .iter()
            .filter(|(_, svg)| matches!(svg.value, Svg::Loaded(_)))
            .map(|(id, svg)| usage::Item {
                key: *id,
                last_used: svg.last_used,
                size: 1,
            });

        for id in usage::expired(trees, frame, MAX_TREES) {
            if let Some(svg) = self.svgs.get_mut(&id) {
                svg.value = Svg::Measured(svg.value.viewport_dimensions());
            }
        }

        let rasterized =
            self.rasterized.iter().map(|(key, picture)| usage::Item {
                key: *key,
                last_used: picture.last_used,
                size: picture.value.size(),
            });

        for key in usage::expired(rasterized, frame, MAX_RASTERIZED) {
            if let Some(picture) = self.rasterized.remove(&key) {
                atlas.remove_picture(&picture.value);
            }
        }
    }
}

impl std::fmt::Debug for Svg {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Svg::Loaded(_) => write!(f, "Svg::Loaded"),
            Svg::Measured(_) => write!(f, "Svg::Measured"),
            Svg::NotFound => write!(f, "Svg::NotFound"),
        }
    }
}
