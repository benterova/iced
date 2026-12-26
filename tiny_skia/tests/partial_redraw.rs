//! Draw parts of a frame again and compare them with a frame drawn as a whole.
use iced_tiny_skia::Renderer;
use iced_tiny_skia::core::gradient::{self, Gradient};
use iced_tiny_skia::core::renderer::Quad;
use iced_tiny_skia::core::text::{
    Alignment, Ellipsize, LineHeight, Paragraph as _, Shaping, Text, Wrapping,
};
use iced_tiny_skia::core::{
    self, Background, Border, Color, Font, Pixels, Point, Radians, Rectangle,
    Shadow, Size, Transformation, Vector, alignment,
};
use iced_tiny_skia::graphics::Viewport;
use iced_tiny_skia::graphics::text::{self, Paragraph};

use std::borrow::Cow;

pub const WIDTH: u32 = 420;
pub const HEIGHT: u32 = 330;
pub const SCALES: [f64; 3] = [1.0, 1.25, 1.5];
pub const BACKGROUND: Color = Color::from_rgb(0.9, 0.85, 0.7);

const FONT: Font = Font::with_name("Fira Sans");

/// The number of scenes to draw.
pub const SCENES: usize = 6;

/// What a renderer needs to draw the scenes.
pub trait Draw:
    core::text::Renderer<Font = Font, Paragraph = Paragraph>
    + core::image::Renderer<Handle = core::image::Handle>
    + core::svg::Renderer
{
}

impl<T> Draw for T where
    T: core::text::Renderer<Font = Font, Paragraph = Paragraph>
        + core::image::Renderer<Handle = core::image::Handle>
        + core::svg::Renderer
{
}

/// Things that are drawn in every scene, prepared once.
pub struct Assets {
    text: Paragraph,
    icon: core::svg::Handle,
    image: core::image::Handle,
    large_image: core::image::Handle,
}

impl Assets {
    pub fn new() -> Self {
        text::font_system()
            .write()
            .expect("Write font system")
            .load_font(Cow::Borrowed(include_bytes!(
                "../../graphics/fonts/FiraSans-Regular.ttf"
            )));

        let picture = |size: u32| {
            let pixels: Vec<u8> = (0..size * size)
                .flat_map(|i| {
                    let (x, y) = (i % size, i / size);

                    [
                        (x * 255 / size) as u8,
                        (y * 255 / size) as u8,
                        if (x / 4 + y / 4) % 2 == 0 { 200 } else { 30 },
                        (55 + x * 200 / size) as u8,
                    ]
                })
                .collect();

            core::image::Handle::from_rgba(size, size, pixels)
        };

        Self {
            text: Paragraph::with_text(Text {
                content: "Joggling \u{0191}\u{00C5} quick",
                bounds: Size::INFINITE,
                size: Pixels(17.0),
                line_height: LineHeight::Relative(1.0),
                font: FONT,
                align_x: Alignment::Default,
                align_y: alignment::Vertical::Top,
                shaping: Shaping::Advanced,
                wrapping: Wrapping::None,
                ellipsize: Ellipsize::None,
            }),
            icon: core::svg::Handle::from_memory(
                &br#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16">
                    <circle cx="8" cy="8" r="7.3"/>
                    <path d="M1 15 L15 2" stroke="red" stroke-width="1.3"/>
                </svg>"#[..],
            ),
            image: picture(40),
            large_image: picture(160),
        }
    }
}

fn rectangle(x: f32, y: f32, width: f32, height: f32) -> Rectangle {
    Rectangle::new(Point::new(x, y), Size::new(width, height))
}

/// Quads of all kinds on top of each other, with text and pictures between them.
fn draw_items(renderer: &mut impl Draw, assets: &Assets, bounds: Rectangle) {
    let quad = |x, y, width, height, radius: [f32; 4], border| Quad {
        bounds: rectangle(x, y, width, height),
        border: Border {
            color: Color::from_rgba(0.1, 0.3, 0.8, 0.8),
            width: border,
            radius: radius.into(),
        },
        ..Quad::default()
    };

    let gradient = Gradient::Linear(
        gradient::Linear::new(Radians(1.1))
            .add_stop(0.0, Color::from_rgb(0.9, 0.2, 0.1))
            .add_stop(0.6, Color::from_rgba(0.1, 0.8, 0.3, 0.6))
            .add_stop(1.0, Color::from_rgb(0.1, 0.1, 0.7)),
    );

    renderer.fill_quad(
        quad(8.0, 6.0, 130.0, 70.0, [0.0; 4], 0.0),
        Color::from_rgb(0.2, 0.6, 0.4),
    );
    renderer.fill_quad(
        quad(20.3, 14.7, 90.2, 80.6, [12.0; 4], 0.0),
        Color::from_rgb(0.8, 0.4, 0.4),
    );
    renderer.fill_quad(
        quad(60.0, 30.0, 110.0, 60.0, [4.0, 20.0, 0.0, 30.0], 0.0),
        Color::from_rgba(0.2, 0.2, 0.7, 0.45),
    );
    renderer.fill_quad(
        quad(150.0, 10.0, 100.0, 80.0, [16.0; 4], 1.0),
        Color::from_rgb(0.95, 0.95, 0.95),
    );
    renderer.fill_quad(
        quad(170.4, 40.2, 60.0, 70.0, [0.0; 4], 3.0),
        Color::from_rgba(0.9, 0.7, 0.1, 0.7),
    );
    // Its border is wider than twice the radius
    renderer.fill_quad(
        quad(12.0, 110.0, 50.0, 40.0, [1.5; 4], 4.0),
        Color::from_rgb(0.3, 0.8, 0.8),
    );
    // A circle, a line and only a border
    renderer.fill_quad(
        quad(75.0, 100.0, 40.0, 40.0, [20.0; 4], 0.0),
        Color::from_rgb(0.5, 0.1, 0.5),
    );
    renderer.fill_quad(
        quad(5.0, 98.4, 260.0, 1.0, [0.0; 4], 0.0),
        Color::from_rgba(0.0, 0.0, 0.0, 0.5),
    );
    renderer.fill_quad(
        quad(120.0, 95.0, 45.0, 50.0, [9.0; 4], 2.0),
        Color::TRANSPARENT,
    );
    renderer.fill_quad(
        quad(172.0, 100.0, 90.0, 45.0, [10.0; 4], 1.5),
        Background::Gradient(gradient),
    );
    renderer.fill_quad(
        Quad {
            shadow: Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, 0.6),
                offset: Vector::new(3.0, 4.0),
                blur_radius: 8.0,
            },
            ..quad(30.0, 160.0, 80.0, 36.0, [8.0; 4], 0.5)
        },
        Color::from_rgb(1.0, 1.0, 1.0),
    );

    for (x, y, radius) in [(125.0, 155.0, 0.0), (190.3, 150.6, 9.0)] {
        for (image, size) in
            [(&assets.image, 40.0), (&assets.large_image, 50.5)]
        {
            let area = rectangle(x + size - 40.0, y, size, size);

            renderer.draw_image(
                core::Image {
                    border_radius: radius.into(),
                    ..core::Image::new(image.clone())
                },
                area,
                area,
            );
        }
    }

    for (i, color) in [None, Some(Color::from_rgba(0.1, 0.1, 0.1, 0.9))]
        .into_iter()
        .enumerate()
    {
        let area = rectangle(36.4 + 40.0 * i as f32, 24.7, 24.0, 24.0);
        let svg = core::Svg::new(assets.icon.clone());

        renderer.draw_svg(
            core::Svg {
                color,
                rotation: Radians(0.4 * i as f32).into(),
                ..svg
            },
            area,
            area,
        );
    }

    renderer.fill_paragraph(
        &assets.text,
        Point::new(14.3, 50.6),
        Color::BLACK,
        bounds,
    );
    // Cut off in the middle of its letters
    renderer.fill_paragraph(
        &assets.text,
        Point::new(150.0, 70.0),
        Color::from_rgba(0.0, 0.2, 0.0, 0.8),
        rectangle(161.0, 74.5, 60.3, 8.2),
    );
    renderer.fill_text(
        core::Text {
            content: "Cached text".to_owned(),
            bounds: Size::new(200.0, 30.0),
            size: Pixels(15.0),
            line_height: LineHeight::default(),
            font: FONT,
            align_x: Alignment::Default,
            align_y: alignment::Vertical::Top,
            shaping: Shaping::Basic,
            wrapping: Wrapping::None,
            ellipsize: Ellipsize::None,
        },
        Point::new(34.0, 168.0),
        Color::from_rgb(0.6, 0.0, 0.0),
        bounds,
    );
}

pub fn draw_scene(
    renderer: &mut impl Draw,
    assets: &Assets,
    bounds: Rectangle,
    scene: usize,
) {
    renderer.reset(bounds);

    let sheet = |renderer: &mut _, color, radius: f32, border: f32| {
        fill(
            renderer,
            Quad {
                bounds: rectangle(6.0, -20.0, bounds.width - 13.4, 230.0),
                border: Border {
                    color: Color::from_rgb(0.4, 0.0, 0.0),
                    width: border,
                    radius: radius.into(),
                },
                ..Quad::default()
            },
            color,
        );
    };

    match scene {
        0 => draw_items(renderer, assets, bounds),
        // Like the pull-down: a dimmed background and an opaque sheet on it
        1 => {
            fill(
                renderer,
                Quad {
                    bounds,
                    ..Quad::default()
                },
                Color::from_rgba(0.0, 0.0, 0.0, 0.45),
            );
            renderer.with_layer(bounds, |renderer| {
                sheet(renderer, Color::from_rgb(0.15, 0.15, 0.2), 16.0, 0.0);
            });
            renderer.with_layer(
                rectangle(10.0, 12.6, bounds.width - 40.0, 170.0),
                |renderer| draw_items(renderer, assets, bounds),
            );
        }
        // An opaque quad above everything else, with a border
        2 => {
            draw_items(renderer, assets, bounds);
            renderer.with_layer(bounds, |renderer| {
                sheet(renderer, Color::from_rgb(0.3, 0.5, 0.2), 24.0, 1.0);
            });
        }
        // Almost opaque, so that what is below still counts
        3 => {
            draw_items(renderer, assets, bounds);
            renderer.with_layer(bounds, |renderer| {
                sheet(
                    renderer,
                    Color::from_rgba(0.3, 0.5, 0.2, 0.99),
                    10.0,
                    0.0,
                );
            });
        }
        // An opaque quad that its layer cuts off, and layers in each other
        4 => {
            draw_items(renderer, assets, bounds);
            renderer.with_layer(
                rectangle(40.7, 20.2, 150.0, 110.3),
                |renderer| {
                    sheet(renderer, Color::from_rgb(0.9, 0.9, 1.0), 0.0, 0.0);
                    renderer.with_layer(
                        rectangle(60.0, 45.5, 400.0, 50.1),
                        |renderer| draw_items(renderer, assets, bounds),
                    );
                },
            );
        }
        // Scrolled by a part of a pixel
        _ => {
            sheet(renderer, Color::WHITE, 0.0, 0.0);
            renderer.with_layer(
                rectangle(10.0, 10.0, 240.0, 150.0),
                |renderer| {
                    renderer.with_transformation(
                        Transformation::translate(0.0, -33.4),
                        |renderer| draw_items(renderer, assets, bounds),
                    );
                },
            );
        }
    }
}

fn fill(renderer: &mut impl Draw, quad: Quad, color: Color) {
    renderer.fill_quad(quad, color);
}

/// Areas to draw again: small and large, on whole pixels and between them.
pub fn damaged_areas(bounds: Rectangle) -> Vec<Rectangle> {
    // Simple pseudo-random numbers from 0 to 1, the same in every run
    let mut state = 0x2545_F491_u32;
    let mut random = move || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        (state >> 8) as f32 / (1 << 24) as f32
    };

    let mut areas = vec![
        bounds,
        rectangle(0.0, 0.0, bounds.width, 40.0),
        rectangle(30.0, 30.0, 60.0, 60.0),
        rectangle(8.0, 6.0, 130.0, 70.0),
        rectangle(150.0, 10.0, 100.0, 80.0),
    ];

    for i in 0..27 {
        let steps = [1.0, 4.0, 1000.0][i % 3];
        let largest = [12.0, 60.0, 250.0][i / 3 % 3];
        let mut number =
            |limit: f32| (random() * limit * steps).round() / steps;

        areas.push(rectangle(
            number(bounds.width - 12.0),
            number(bounds.height - 12.0),
            1.0 + number(largest),
            1.0 + number(largest),
        ));
    }

    // Next to the edges of what is drawn
    let edges = [
        8.0, 14.7, 20.3, 32.3, 40.7, 60.0, 90.0, 110.5, 138.0, 150.0, 161.0,
        170.4, 200.0, 221.3, 230.4, 250.0, 262.0,
    ];

    for _ in 0..27 {
        let mut edge = || {
            let i = (random() * edges.len() as f32) as usize;

            edges[i] + (random() * 5.0).floor() / 4.0 - 0.5
        };

        let (left, right, top, bottom) = (edge(), edge(), edge(), edge());

        areas.push(rectangle(
            left.min(right),
            top.min(bottom),
            (left - right).abs() + 1.0,
            (top - bottom).abs() + 1.0,
        ));
    }

    areas
        .into_iter()
        .filter_map(|area| area.intersection(&bounds))
        .collect()
}

pub fn viewport(scale_factor: f64) -> Viewport {
    Viewport::with_physical_size(Size::new(WIDTH, HEIGHT), scale_factor)
}

/// Pixels that nothing in the scenes leaves behind, to find what is not drawn.
fn garbage() -> tiny_skia::Pixmap {
    let mut pixels = tiny_skia::Pixmap::new(WIDTH, HEIGHT).unwrap();
    pixels.fill(tiny_skia::Color::from_rgba8(255, 0, 255, 255));
    pixels
}

/// An antialiased edge is blended in another way when the quad is cut off, which
/// rounds differently.
const ROUNDING: u8 = 2;

/// Returns the largest difference of a color channel.
pub fn difference(
    a: tiny_skia::PremultipliedColorU8,
    b: tiny_skia::PremultipliedColorU8,
) -> u8 {
    [
        a.red().abs_diff(b.red()),
        a.green().abs_diff(b.green()),
        a.blue().abs_diff(b.blue()),
        a.alpha().abs_diff(b.alpha()),
    ]
    .into_iter()
    .max()
    .unwrap_or(0)
}

#[test]
fn a_part_that_is_drawn_again_is_the_same_as_in_a_whole_frame() {
    let assets = Assets::new();
    let mut failures = vec![];

    for scale_factor in SCALES {
        let viewport = viewport(scale_factor);
        let bounds = Rectangle::with_size(viewport.logical_size());

        for scene in 0..SCENES {
            let mut renderer = Renderer::new(FONT, Pixels(16.0));
            let mut clip_mask = tiny_skia::Mask::new(WIDTH, HEIGHT).unwrap();

            draw_scene(&mut renderer, &assets, bounds, scene);

            let mut draw = |pixels: &mut tiny_skia::Pixmap, area| {
                renderer.draw(
                    &mut pixels.as_mut(),
                    &mut clip_mask,
                    &viewport,
                    &[area],
                    BACKGROUND,
                );
            };

            let garbage = garbage();
            let mut whole = garbage.clone();
            draw(&mut whole, bounds);

            for area in damaged_areas(bounds) {
                // Drawn on the finished frame, nothing may change
                let mut again = whole.clone();
                draw(&mut again, area);

                // Drawn on something else, all of the area must be replaced and
                // nothing outside of it
                let mut part = garbage.clone();
                draw(&mut part, area);

                // The pixels with their center in the area
                let round = |edge: f32| {
                    (((edge * scale_factor as f32 * 64.0) as i32 + 32) >> 6)
                        as usize
                };
                let columns = round(area.x)..round(area.x + area.width);
                let rows = round(area.y)..round(area.y + area.height);

                let mut wrong = vec![];
                let mut largest = 0;

                for y in 0..HEIGHT as usize {
                    let start = y * WIDTH as usize;
                    let row = start..start + WIDTH as usize;
                    let whole = &whole.pixels()[row.clone()];
                    let again = &again.pixels()[row.clone()];
                    let part = &part.pixels()[row.clone()];

                    let mut expected = garbage.pixels()[row].to_vec();
                    if rows.contains(&y) {
                        expected[columns.clone()]
                            .copy_from_slice(&whole[columns.clone()]);
                    }

                    if again == whole && part == expected {
                        continue;
                    }

                    for x in 0..WIDTH as usize {
                        let difference = difference(again[x], whole[x])
                            .max(difference(part[x], expected[x]));

                        largest = largest.max(difference);

                        if difference > ROUNDING {
                            wrong.push((x, y));
                        }
                    }
                }

                if let Some(first) = wrong.first() {
                    failures.push(format!(
                        "scene {scene}, scale {scale_factor}, area {area:?}: \
                         {} pixels by up to {largest}, first {first:?}",
                        wrong.len()
                    ));
                }
            }
        }
    }

    assert!(
        failures.is_empty(),
        "{} differences\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[test]
fn a_picture_without_a_size_is_skipped() {
    let assets = Assets::new();
    let viewport = viewport(1.5);
    let bounds = Rectangle::with_size(viewport.logical_size());

    for size in [Size::ZERO, Size::new(0.0, 40.0), Size::new(40.0, 1.0e-7)] {
        let area = Rectangle::new(Point::new(100.0, 80.0), size);
        let mut renderer = Renderer::new(FONT, Pixels(16.0));

        core::Renderer::reset(&mut renderer, bounds);
        core::image::Renderer::draw_image(
            &mut renderer,
            core::Image::new(assets.image.clone()),
            area,
            area,
        );
        core::svg::Renderer::draw_svg(
            &mut renderer,
            core::Svg::new(assets.icon.clone()),
            area,
            area,
        );

        let mut pixels = garbage();
        let mut clip_mask = tiny_skia::Mask::new(WIDTH, HEIGHT).unwrap();

        renderer.draw(
            &mut pixels.as_mut(),
            &mut clip_mask,
            &viewport,
            &[bounds],
            Color::WHITE,
        );

        assert!(pixels.data().iter().all(|value| *value == 255), "{size:?}");
    }
}

#[test]
fn a_border_wider_than_its_inside_is_no_problem() {
    let viewport = viewport(1.5);
    let bounds = Rectangle::with_size(viewport.logical_size());
    let mut renderer = Renderer::new(FONT, Pixels(16.0));

    core::Renderer::reset(&mut renderer, bounds);
    fill(
        &mut renderer,
        Quad {
            bounds: rectangle(20.0, 20.0, 60.0, 10.0),
            border: Border {
                color: Color::BLACK,
                width: 4.0,
                radius: 1.5.into(),
            },
            ..Quad::default()
        },
        Color::WHITE,
    );

    let mut pixels = garbage();
    let mut clip_mask = tiny_skia::Mask::new(WIDTH, HEIGHT).unwrap();

    renderer.draw(
        &mut pixels.as_mut(),
        &mut clip_mask,
        &viewport,
        &[bounds],
        BACKGROUND,
    );
}
