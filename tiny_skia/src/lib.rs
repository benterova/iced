#![allow(missing_docs)]
#![cfg_attr(docsrs, feature(doc_cfg))]
pub mod window;

mod clip;
mod engine;
mod layer;
mod primitive;
mod settings;
mod text;

#[cfg(feature = "image")]
mod raster;

#[cfg(feature = "svg")]
mod vector;

#[cfg(any(feature = "image", feature = "svg"))]
mod usage;

#[cfg(feature = "geometry")]
pub mod geometry;

use iced_debug as debug;
pub use iced_graphics as graphics;
pub use iced_graphics::core;

pub use layer::Layer;
pub use primitive::Primitive;
pub use settings::Settings;

#[cfg(feature = "geometry")]
pub use geometry::Geometry;

use crate::clip::ClipMask;
use crate::core::renderer;
use crate::core::{
    Background, Color, Font, Pixels, Point, Rectangle, Size, Transformation,
};
use crate::engine::Engine;
use crate::graphics::Viewport;
use crate::graphics::compositor;
use crate::graphics::text::{Editor, Paragraph, Raw};

/// A [`tiny-skia`] graphics renderer for [`iced`].
///
/// [`tiny-skia`]: https://github.com/RazrFalcon/tiny-skia
/// [`iced`]: https://github.com/iced-rs/iced
#[derive(Debug)]
pub struct Renderer {
    default_font: Font,
    default_text_size: Pixels,
    layers: layer::Stack,
    engine: Engine, // TODO: Shared engine
}

impl Renderer {
    pub fn new(default_font: Font, default_text_size: Pixels) -> Self {
        Self {
            default_font,
            default_text_size,
            layers: layer::Stack::new(),
            engine: Engine::new(),
        }
    }

    pub fn layers(&mut self) -> &[Layer] {
        self.layers.flush();
        self.layers.as_slice()
    }

    /// Draws the damaged areas.
    ///
    /// The clip mask must have the size of the pixels and be empty. It is empty again
    /// afterwards.
    pub fn draw(
        &mut self,
        pixels: &mut tiny_skia::PixmapMut<'_>,
        clip_mask: &mut tiny_skia::Mask,
        viewport: &Viewport,
        damage: &[Rectangle],
        background_color: Color,
    ) {
        let scale_factor = viewport.scale_factor() as f32;

        self.layers.flush();

        let mut clip_mask = ClipMask::new(clip_mask);

        for &damage_bounds in damage {
            let damage_bounds = damage_bounds * scale_factor;

            let start =
                covered_until(self.layers.as_slice(), scale_factor, |bounds| {
                    clip_mask.pixels(
                        damage_bounds.intersection(&bounds).unwrap_or_default(),
                    )
                });

            if start.is_none() {
                let path = tiny_skia::PathBuilder::from_rect(
                    tiny_skia::Rect::from_xywh(
                        damage_bounds.x,
                        damage_bounds.y,
                        damage_bounds.width,
                        damage_bounds.height,
                    )
                    .expect("Create damage rectangle"),
                );

                pixels.fill_path(
                    &path,
                    &tiny_skia::Paint {
                        shader: tiny_skia::Shader::SolidColor(
                            engine::into_color(background_color),
                        ),
                        anti_alias: false,
                        blend_mode: tiny_skia::BlendMode::Source,
                        ..Default::default()
                    },
                    tiny_skia::FillRule::default(),
                    tiny_skia::Transform::identity(),
                    None,
                );
            }

            let (first_layer, first_quad) = start.unwrap_or_default();

            for (i, layer) in self.layers.iter().enumerate().skip(first_layer) {
                let Some(layer_bounds) =
                    damage_bounds.intersection(&(layer.bounds * scale_factor))
                else {
                    continue;
                };

                let quads = if i == first_layer {
                    &layer.quads[first_quad..]
                } else {
                    &layer.quads
                };

                if !quads.is_empty() {
                    let render_span = debug::render(debug::Primitive::Quad);
                    for (quad, background) in quads {
                        self.engine.draw_quad(
                            quad,
                            background,
                            Transformation::scale(scale_factor),
                            pixels,
                            &mut clip_mask,
                            layer_bounds,
                        );
                    }
                    render_span.finish();
                }

                if !layer.primitives.is_empty() {
                    let render_span = debug::render(debug::Primitive::Triangle);

                    for group in &layer.primitives {
                        let Some(group_bounds) = (group.clip_bounds()
                            * scale_factor)
                            .intersection(&layer_bounds)
                        else {
                            continue;
                        };

                        for primitive in group.as_slice() {
                            self.engine.draw_primitive(
                                primitive,
                                Transformation::scale(scale_factor)
                                    * group.transformation(),
                                pixels,
                                &mut clip_mask,
                                group_bounds,
                            );
                        }
                    }

                    render_span.finish();
                }

                if !layer.images.is_empty() {
                    let render_span = debug::render(debug::Primitive::Image);

                    for image in &layer.images {
                        self.engine.draw_image(
                            image,
                            Transformation::scale(scale_factor),
                            pixels,
                            &mut clip_mask,
                            layer_bounds,
                        );
                    }

                    render_span.finish();
                }

                if !layer.text.is_empty() {
                    let render_span = debug::render(debug::Primitive::Image);

                    for group in &layer.text {
                        for text in group.as_slice() {
                            self.engine.draw_text(
                                text,
                                Transformation::scale(scale_factor)
                                    * group.transformation(),
                                pixels,
                                &mut clip_mask,
                                layer_bounds,
                            );
                        }
                    }

                    render_span.finish();
                }
            }
        }

        self.engine.trim();
    }
}

/// Returns the last layer and quad that hides everything below in the damaged area,
/// if there is one. Drawing can start there.
///
/// `visible` returns the damaged pixels inside of some bounds.
fn covered_until(
    layers: &[Layer],
    scale_factor: f32,
    visible: impl Fn(Rectangle) -> Rectangle<u32>,
) -> Option<(usize, usize)> {
    let damage = visible(Rectangle::INFINITE);
    let transformation = Transformation::scale(scale_factor);

    layers
        .iter()
        .enumerate()
        .rev()
        .filter(|(_, layer)| {
            !layer.quads.is_empty()
                && visible(layer.bounds * scale_factor) == damage
        })
        .find_map(|(i, layer)| {
            let quad = layer.quads.iter().rposition(|(quad, background)| {
                matches!(background, Background::Color(color) if color.a >= 1.0)
                    && engine::covers(quad, transformation, damage)
            })?;

            Some((i, quad))
        })
}

impl core::Renderer for Renderer {
    fn start_layer(&mut self, bounds: Rectangle) {
        self.layers.push_clip(bounds);
    }

    fn end_layer(&mut self) {
        self.layers.pop_clip();
    }

    fn start_transformation(&mut self, transformation: Transformation) {
        self.layers.push_transformation(transformation);
    }

    fn end_transformation(&mut self) {
        self.layers.pop_transformation();
    }

    fn fill_quad(
        &mut self,
        quad: renderer::Quad,
        background: impl Into<Background>,
    ) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_quad(quad, background.into(), transformation);
    }

    fn reset(&mut self, new_bounds: Rectangle) {
        self.layers.reset(new_bounds);
    }

    fn allocate_image(
        &mut self,
        _handle: &core::image::Handle,
        callback: impl FnOnce(Result<core::image::Allocation, core::image::Error>)
        + Send
        + 'static,
    ) {
        #[cfg(feature = "image")]
        #[allow(unsafe_code)]
        // TODO: Concurrency
        callback(self.engine.raster_pipeline.load(_handle));

        #[cfg(not(feature = "image"))]
        callback(Err(core::image::Error::Unsupported));
    }
}

impl core::text::Renderer for Renderer {
    type Font = Font;
    type Paragraph = Paragraph;
    type Editor = Editor;
    type Raw = Raw;

    const ICON_FONT: Font = Font::with_name("Iced-Icons");
    const CHECKMARK_ICON: char = '\u{f00c}';
    const ARROW_DOWN_ICON: char = '\u{e800}';
    const ICED_LOGO: char = '\u{e801}';
    const SCROLL_UP_ICON: char = '\u{e802}';
    const SCROLL_DOWN_ICON: char = '\u{e803}';
    const SCROLL_LEFT_ICON: char = '\u{e804}';
    const SCROLL_RIGHT_ICON: char = '\u{e805}';

    fn default_font(&self) -> Self::Font {
        self.default_font
    }

    fn default_size(&self) -> Pixels {
        self.default_text_size
    }

    fn fill_paragraph(
        &mut self,
        text: &Self::Paragraph,
        position: Point,
        color: Color,
        clip_bounds: Rectangle,
    ) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_paragraph(
            text,
            position,
            color,
            clip_bounds,
            transformation,
        );
    }

    fn fill_editor(
        &mut self,
        editor: &Self::Editor,
        position: Point,
        color: Color,
        clip_bounds: Rectangle,
    ) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_editor(editor, position, color, clip_bounds, transformation);
    }

    fn fill_text(
        &mut self,
        text: core::Text,
        position: Point,
        color: Color,
        clip_bounds: Rectangle,
    ) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_text(text, position, color, clip_bounds, transformation);
    }

    fn fill_raw(&mut self, raw: Self::Raw) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_raw(raw, transformation);
    }
}

impl graphics::text::Renderer for Renderer {
    fn fill_raw(&mut self, raw: graphics::text::Raw) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_text_raw(raw, transformation);
    }
}

#[cfg(feature = "geometry")]
impl graphics::geometry::Renderer for Renderer {
    type Geometry = Geometry;
    type Frame = geometry::Frame;

    fn new_frame(&self, bounds: Rectangle) -> Self::Frame {
        geometry::Frame::new(bounds)
    }

    fn draw_geometry(&mut self, geometry: Self::Geometry) {
        let (layer, transformation) = self.layers.current_mut();

        match geometry {
            Geometry::Live {
                primitives,
                images,
                text,
                clip_bounds,
            } => {
                layer.draw_primitive_group(
                    primitives,
                    clip_bounds,
                    transformation,
                );

                for image in images {
                    layer.draw_image(image, transformation);
                }

                layer.draw_text_group(text, clip_bounds, transformation);
            }
            Geometry::Cache(cache) => {
                layer.draw_primitive_cache(
                    cache.primitives,
                    cache.clip_bounds,
                    transformation,
                );

                for image in cache.images.iter() {
                    layer.draw_image(image.clone(), transformation);
                }

                layer.draw_text_cache(
                    cache.text,
                    cache.clip_bounds,
                    transformation,
                );
            }
        }
    }
}

impl graphics::mesh::Renderer for Renderer {
    fn draw_mesh(&mut self, _mesh: graphics::Mesh) {
        log::warn!("iced_tiny_skia does not support drawing meshes");
    }

    fn draw_mesh_cache(&mut self, _cache: iced_graphics::mesh::Cache) {
        log::warn!("iced_tiny_skia does not support drawing meshes");
    }
}

#[cfg(feature = "image")]
impl core::image::Renderer for Renderer {
    type Handle = core::image::Handle;

    fn load_image(
        &self,
        handle: &Self::Handle,
    ) -> Result<core::image::Allocation, core::image::Error> {
        self.engine.raster_pipeline.load(handle)
    }

    fn measure_image(
        &self,
        handle: &Self::Handle,
    ) -> Option<crate::core::Size<u32>> {
        self.engine.raster_pipeline.dimensions(handle)
    }

    fn draw_image(
        &mut self,
        image: core::Image,
        bounds: Rectangle,
        clip_bounds: Rectangle,
    ) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_raster(image, bounds, clip_bounds, transformation);
    }
}

#[cfg(feature = "svg")]
impl core::svg::Renderer for Renderer {
    fn measure_svg(
        &self,
        handle: &core::svg::Handle,
    ) -> crate::core::Size<u32> {
        self.engine.vector_pipeline.viewport_dimensions(handle)
    }

    fn draw_svg(
        &mut self,
        svg: core::Svg,
        bounds: Rectangle,
        clip_bounds: Rectangle,
    ) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_svg(svg, bounds, clip_bounds, transformation);
    }
}

impl compositor::Default for Renderer {
    type Compositor = window::Compositor;
}

impl renderer::Headless for Renderer {
    async fn new(
        default_font: Font,
        default_text_size: Pixels,
        backend: Option<&str>,
    ) -> Option<Self> {
        if backend.is_some_and(|backend| {
            !["tiny-skia", "tiny_skia"].contains(&backend)
        }) {
            return None;
        }

        Some(Self::new(default_font, default_text_size))
    }

    fn name(&self) -> String {
        "tiny-skia".to_owned()
    }

    fn screenshot(
        &mut self,
        size: Size<u32>,
        scale_factor: f32,
        background_color: Color,
    ) -> Vec<u8> {
        let viewport = Viewport::with_physical_size(size, scale_factor as f64);

        window::compositor::screenshot(self, &viewport, background_color)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::text::{
        Alignment, Ellipsize, LineHeight, Paragraph as _, Shaping, Text,
        Wrapping,
    };
    use crate::core::{Renderer as _, alignment};
    use crate::graphics::text::{self, cosmic_text};

    use std::borrow::Cow;
    use std::sync::Arc;

    const FONT: Font = Font::with_name("Fira Sans");

    fn load_font() {
        text::font_system()
            .write()
            .expect("Write font system")
            .load_font(Cow::Borrowed(include_bytes!(
                "../../graphics/fonts/FiraSans-Regular.ttf"
            )));
    }

    fn paragraph(content: &str, size: f32) -> Paragraph {
        Paragraph::with_text(Text {
            content,
            bounds: Size::INFINITE,
            size: Pixels(size),
            line_height: LineHeight::Relative(1.0),
            font: FONT,
            align_x: Alignment::Default,
            align_y: alignment::Vertical::Top,
            shaping: Shaping::Advanced,
            wrapping: Wrapping::None,
            ellipsize: Ellipsize::None,
        })
    }

    struct Screen {
        viewport: Viewport,
        pixels: tiny_skia::Pixmap,
        clip_mask: tiny_skia::Mask,
    }

    impl Screen {
        fn new(width: u32, height: u32, scale_factor: f64) -> Self {
            let mut pixels = tiny_skia::Pixmap::new(width, height).unwrap();
            pixels.fill(tiny_skia::Color::WHITE);

            Self {
                viewport: Viewport::with_physical_size(
                    Size::new(width, height),
                    scale_factor,
                ),
                pixels,
                clip_mask: tiny_skia::Mask::new(width, height).unwrap(),
            }
        }

        fn bounds(&self) -> Rectangle {
            Rectangle::with_size(self.viewport.logical_size())
        }

        fn draw(&mut self, renderer: &mut Renderer, damage: &[Rectangle]) {
            renderer.draw(
                &mut self.pixels.as_mut(),
                &mut self.clip_mask,
                &self.viewport,
                damage,
                Color::WHITE,
            );
        }

        /// Returns the first pixel that is not the same on the other screen.
        fn difference(&self, other: &Self) -> Option<(usize, usize)> {
            let width = self.pixels.width() as usize;

            self.pixels
                .pixels()
                .iter()
                .zip(other.pixels.pixels())
                .position(|(a, b)| a != b)
                .map(|i| (i % width, i / width))
        }

        /// Returns the area with letters, in pixels.
        fn ink(&self) -> Option<Rectangle> {
            let width = self.pixels.width() as usize;
            let white =
                tiny_skia::PremultipliedColorU8::from_rgba(255, 255, 255, 255)
                    .unwrap();

            self.pixels
                .pixels()
                .iter()
                .enumerate()
                .filter(|(_, pixel)| **pixel != white)
                .map(|(i, _)| {
                    Rectangle::new(
                        Point::new((i % width) as f32, (i / width) as f32),
                        Size::new(1.0, 1.0),
                    )
                })
                .reduce(|a, b| a.union(&b))
        }
    }

    #[test]
    fn scrolled_letters_leave_nothing_behind() {
        load_font();

        for scale_factor in [1.0, 1.25, 1.5, 2.0] {
            for size in [10.0, 14.0, 20.0, 32.0] {
                // These reach outside of their box on each side
                let texts = ["\u{018F}J \u{0191}", "\u{0191}g\u{00C5}\u{0187}"]
                    .map(|content| paragraph(content, size));

                let mut renderer = Renderer::new(FONT, Pixels(size));
                let mut screen = Screen::new(300, 300, scale_factor);
                let bounds = screen.bounds();

                let frame = |renderer: &mut Renderer, scroll: f32| {
                    renderer.reset(bounds);
                    for (i, text) in texts.iter().enumerate() {
                        core::text::Renderer::fill_paragraph(
                            renderer,
                            text,
                            Point::new(
                                20.3 + 0.35 * scroll,
                                90.0 * (i + 1) as f32 / scale_factor as f32
                                    - scroll,
                            ),
                            Color::BLACK,
                            bounds,
                        );
                    }
                    renderer.layers().to_vec()
                };

                let mut previous = frame(&mut renderer, 0.0);
                screen.draw(&mut renderer, &[bounds]);

                for step in 1..12 {
                    let current = frame(&mut renderer, step as f32 * 3.7);
                    let regions: Vec<_> = previous
                        .iter()
                        .zip(&current)
                        .flat_map(|(a, b)| Layer::damage(a, b))
                        .collect();

                    // Only the texts are drawn again, not everything
                    assert!(
                        regions.iter().map(Rectangle::area).sum::<f32>()
                            < bounds.area()
                    );

                    // Not grouped, so that every region has to be large enough
                    for region in regions
                        .iter()
                        .filter_map(|region| region.intersection(&bounds))
                    {
                        screen.draw(&mut renderer, &[region]);
                    }

                    let mut expected = Screen::new(300, 300, scale_factor);
                    expected.draw(&mut renderer, &[bounds]);

                    assert_eq!(
                        screen.difference(&expected),
                        None,
                        "size {size}, scale {scale_factor}, step {step}"
                    );

                    previous = current;
                }
            }
        }
    }

    #[test]
    fn a_change_next_to_a_text_does_not_cut_its_letters() {
        load_font();

        let text = paragraph("\u{0191}", 32.0);
        let mut renderer = Renderer::new(FONT, Pixels(32.0));
        let mut screen = Screen::new(100, 100, 1.0);
        let bounds = screen.bounds();

        renderer.reset(bounds);
        core::text::Renderer::fill_paragraph(
            &mut renderer,
            &text,
            Point::new(40.0, 30.0),
            Color::BLACK,
            bounds,
        );

        screen.draw(&mut renderer, &[bounds]);
        assert!(screen.ink().is_some_and(|ink| ink.x < 40.0));

        let mut expected = Screen::new(100, 100, 1.0);
        expected.draw(&mut renderer, &[bounds]);

        // Ends where the box of the text begins
        screen.draw(
            &mut renderer,
            &[Rectangle::new(Point::ORIGIN, Size::new(40.0, 100.0))],
        );
        assert_eq!(screen.difference(&expected), None);
    }

    #[test]
    fn raw_text_stays_inside_of_its_clip_bounds() {
        load_font();

        let mut buffer = cosmic_text::Buffer::new_empty(
            cosmic_text::Metrics::new(20.0, 20.0),
        );
        {
            let mut font_system =
                text::font_system().write().expect("Write font system");

            buffer.set_size(Some(200.0), Some(100.0));
            buffer.set_text(
                "HHHHHHHHHHHH\nHHHHHHHHHHHH\nHHHHHHHHHHHH",
                &text::to_attributes(FONT),
                cosmic_text::Shaping::Advanced,
                None,
            );
            buffer.shape_until_scroll(font_system.raw(), false);
        }
        let buffer = Arc::new(buffer);
        let label = paragraph("HHHH", 20.0);

        let mut renderer = Renderer::new(FONT, Pixels(20.0));
        let mut screen = Screen::new(300, 200, 1.0);
        let bounds = screen.bounds();

        // Moved, so that the transformation has to be applied too
        let clip_bounds =
            Rectangle::new(Point::new(30.0, 110.0), Size::new(80.0, 25.0));
        let offset = Transformation::translate(0.0, -100.0);
        let visible = clip_bounds * offset;

        let mut draw = |with_label: bool| {
            renderer.reset(bounds);

            if with_label {
                // Cannot be seen, but leaves its own clip mask behind
                core::text::Renderer::fill_paragraph(
                    &mut renderer,
                    &label,
                    Point::new(200.0, 110.0),
                    Color::WHITE,
                    Rectangle::new(
                        Point::new(200.0, 110.0),
                        Size::new(10.0, 10.0),
                    ),
                );
            }

            renderer.start_transformation(offset);
            graphics::text::Renderer::fill_raw(
                &mut renderer,
                Raw {
                    buffer: Arc::downgrade(&buffer),
                    position: Point::new(20.0, 100.0),
                    color: Color::BLACK,
                    clip_bounds,
                },
            );
            renderer.end_transformation();

            // In two parts, so that the text has to be clipped to them too
            for x in [0.0, 60.0] {
                screen.draw(
                    &mut renderer,
                    &[Rectangle::new(
                        Point::new(x, 0.0),
                        Size::new(if x == 0.0 { 60.0 } else { 240.0 }, 140.0),
                    )],
                );
            }

            screen.ink().expect("Some text is visible")
        };

        let alone = draw(false);
        assert!(alone.is_within(&visible), "{alone:?} is not in {visible:?}");
        assert!(alone.width > 70.0 && alone.height > 15.0, "{alone:?}");

        assert_eq!(draw(true), alone);
    }
}
