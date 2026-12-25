use crate::core::{Color, Rectangle, Size};
use crate::graphics::compositor::{self, Information};
use crate::graphics::damage;
use crate::graphics::error::{self, Error};
use crate::graphics::{self, Shell, Viewport};
use crate::{Layer, Renderer, Settings};

use std::collections::VecDeque;
use std::num::NonZeroU32;

pub struct Compositor {
    context: softbuffer::Context<Box<dyn compositor::Display>>,
    settings: Settings,
}

pub struct Surface {
    window: softbuffer::Surface<
        Box<dyn compositor::Display>,
        Box<dyn compositor::Window>,
    >,
    clip_mask: tiny_skia::Mask,
    layer_stack: VecDeque<Vec<Layer>>,
    background_color: Color,
    max_age: u8,
}

impl crate::graphics::Compositor for Compositor {
    type Renderer = Renderer;
    type Surface = Surface;

    async fn with_backend(
        settings: graphics::Settings,
        display: impl compositor::Display,
        _compatible_window: impl compositor::Window,
        _shell: Shell,
        backend: Option<&str>,
    ) -> Result<Self, Error> {
        match backend {
            None | Some("tiny-skia") | Some("tiny_skia") => {
                Ok(new(settings.into(), display))
            }
            Some(backend) => Err(Error::GraphicsAdapterNotFound {
                backend: "tiny-skia",
                reason: error::Reason::DidNotMatch {
                    preferred_backend: backend.to_owned(),
                },
            }),
        }
    }

    fn create_renderer(&self) -> Self::Renderer {
        Renderer::new(
            self.settings.default_font,
            self.settings.default_text_size,
        )
    }

    fn create_surface<W: compositor::Window + Clone>(
        &mut self,
        window: W,
        width: u32,
        height: u32,
    ) -> Self::Surface {
        let window = softbuffer::Surface::new(
            &self.context,
            Box::new(window.clone()) as _,
        )
        .expect("Create softbuffer surface for window");

        let mut surface = Surface {
            window,
            clip_mask: tiny_skia::Mask::new(1, 1).expect("Create clip mask"),
            layer_stack: VecDeque::new(),
            background_color: Color::TRANSPARENT,
            max_age: 0,
        };

        if width > 0 && height > 0 {
            self.configure_surface(&mut surface, width, height);
        }

        surface
    }

    fn configure_surface(
        &mut self,
        surface: &mut Self::Surface,
        width: u32,
        height: u32,
    ) {
        surface
            .window
            .resize(
                NonZeroU32::new(width).expect("Non-zero width"),
                NonZeroU32::new(height).expect("Non-zero height"),
            )
            .expect("Resize surface");

        surface.clip_mask =
            tiny_skia::Mask::new(width, height).expect("Create clip mask");
        surface.layer_stack.clear();
    }

    fn information(&self) -> Information {
        Information {
            adapter: String::from("CPU"),
            backend: String::from("tiny-skia"),
        }
    }

    fn present(
        &mut self,
        renderer: &mut Self::Renderer,
        surface: &mut Self::Surface,
        viewport: &Viewport,
        background_color: Color,
        on_pre_present: impl FnOnce(),
    ) -> Result<(), compositor::SurfaceError> {
        present(
            renderer,
            surface,
            viewport,
            background_color,
            on_pre_present,
        )
    }

    fn screenshot(
        &mut self,
        renderer: &mut Self::Renderer,
        viewport: &Viewport,
        background_color: Color,
    ) -> Vec<u8> {
        screenshot(renderer, viewport, background_color)
    }
}

pub fn new(
    settings: Settings,
    display: impl compositor::Display,
) -> Compositor {
    #[allow(unsafe_code)]
    let context = softbuffer::Context::new(Box::new(display) as _)
        .expect("Create softbuffer context");

    Compositor { context, settings }
}

pub fn present(
    renderer: &mut Renderer,
    surface: &mut Surface,
    viewport: &Viewport,
    background_color: Color,
    on_pre_present: impl FnOnce(),
) -> Result<(), compositor::SurfaceError> {
    let physical_size = viewport.physical_size();

    // Drawing with another size than the one of the buffer would go wrong. The
    // shell configures the surface again and asks for another frame.
    if !is_configured_for(&surface.clip_mask, physical_size) {
        return Err(compositor::SurfaceError::Outdated);
    }

    let mut buffer = surface
        .window
        .buffer_mut()
        .map_err(|_| compositor::SurfaceError::Lost)?;

    // What changed on the screen. The buffer may be older than the last frame, so
    // this is not the same as what has to be drawn below.
    let presented_damage = surface
        .layer_stack
        .front()
        .filter(|_| surface.background_color == background_color)
        .map_or_else(
            || vec![to_damage(Rectangle::with_size(physical_size))],
            |last_layers| {
                let damage = damage::diff(
                    last_layers,
                    renderer.layers(),
                    |layer| vec![layer.bounds],
                    Layer::damage,
                );

                presented_damage(&damage, viewport)
            },
        );

    if surface.background_color != background_color {
        // Older buffers still have the old background everywhere
        surface.layer_stack.clear();
    }

    let last_layers = {
        let age = buffer.age();

        surface.max_age = surface.max_age.max(age);
        surface.layer_stack.truncate(surface.max_age as usize);

        if age > 0 {
            surface.layer_stack.get(age as usize - 1)
        } else {
            None
        }
    };

    let damage = last_layers
        .and_then(|last_layers| {
            (surface.background_color == background_color).then(|| {
                damage::diff(
                    last_layers,
                    renderer.layers(),
                    |layer| vec![layer.bounds],
                    Layer::damage,
                )
            })
        })
        .unwrap_or_else(|| vec![Rectangle::with_size(viewport.logical_size())]);

    if damage.is_empty() {
        if let Some(last_layers) = last_layers {
            surface.layer_stack.push_front(last_layers.clone());
        }
    } else {
        surface.layer_stack.push_front(renderer.layers().to_vec());
        surface.background_color = background_color;

        let damage = damage::group(
            damage,
            Rectangle::with_size(viewport.logical_size()),
        );

        let mut pixels = tiny_skia::PixmapMut::from_bytes(
            bytemuck::cast_slice_mut(&mut buffer),
            physical_size.width,
            physical_size.height,
        )
        .expect("Create pixel map");

        renderer.draw(
            &mut pixels,
            &mut surface.clip_mask,
            viewport,
            &damage,
            background_color,
        );
    }

    on_pre_present();
    buffer
        .present_with_damage(&presented_damage)
        .map_err(|_| compositor::SurfaceError::Lost)
}

/// Returns whether the surface with the given clip mask was configured with the
/// given size. The clip mask is always as large as the buffers of its surface.
fn is_configured_for(clip_mask: &tiny_skia::Mask, size: Size<u32>) -> bool {
    clip_mask.width() == size.width && clip_mask.height() == size.height
}

/// Converts damage in logical coordinates to the pixels it touches.
///
/// The result is never empty, so that the frame is always a complete commit.
fn presented_damage(
    damage: &[Rectangle],
    viewport: &Viewport,
) -> Vec<softbuffer::Rect> {
    let scale_factor = viewport.scale_factor() as f32;
    let bounds =
        Rectangle::<f32>::from(Rectangle::with_size(viewport.physical_size()));

    let damage = damage
        .iter()
        .filter_map(|region| (*region * scale_factor).intersection(&bounds))
        .map(|region| {
            let x = region.x.floor();
            let y = region.y.floor();

            Rectangle {
                x,
                y,
                width: (region.x + region.width).ceil().min(bounds.width) - x,
                height: (region.y + region.height).ceil().min(bounds.height)
                    - y,
            }
        })
        .collect();

    let damage: Vec<_> = damage::group(damage, bounds)
        .into_iter()
        .map(|region| {
            to_damage(Rectangle {
                x: region.x as u32,
                y: region.y as u32,
                width: region.width as u32,
                height: region.height as u32,
            })
        })
        .collect();

    if damage.is_empty() {
        vec![to_damage(Rectangle::with_size(Size::new(1, 1)))]
    } else {
        damage
    }
}

fn to_damage(region: Rectangle<u32>) -> softbuffer::Rect {
    softbuffer::Rect {
        x: region.x,
        y: region.y,
        width: NonZeroU32::new(region.width).unwrap_or(NonZeroU32::MIN),
        height: NonZeroU32::new(region.height).unwrap_or(NonZeroU32::MIN),
    }
}

pub fn screenshot(
    renderer: &mut Renderer,
    viewport: &Viewport,
    background_color: Color,
) -> Vec<u8> {
    let size = viewport.physical_size();

    let mut offscreen_buffer: Vec<u32> =
        vec![0; size.width as usize * size.height as usize];

    let mut clip_mask = tiny_skia::Mask::new(size.width, size.height)
        .expect("Create clip mask");

    renderer.draw(
        &mut tiny_skia::PixmapMut::from_bytes(
            bytemuck::cast_slice_mut(&mut offscreen_buffer),
            size.width,
            size.height,
        )
        .expect("Create offscreen pixel map"),
        &mut clip_mask,
        viewport,
        &[Rectangle::with_size(Size::new(
            size.width as f32,
            size.height as f32,
        ))],
        background_color,
    );

    offscreen_buffer.iter().fold(
        Vec::with_capacity(offscreen_buffer.len() * 4),
        |mut acc, pixel| {
            const A_MASK: u32 = 0xFF_00_00_00;
            const R_MASK: u32 = 0x00_FF_00_00;
            const G_MASK: u32 = 0x00_00_FF_00;
            const B_MASK: u32 = 0x00_00_00_FF;

            let a = ((A_MASK & pixel) >> 24) as u8;
            let r = ((R_MASK & pixel) >> 16) as u8;
            let g = ((G_MASK & pixel) >> 8) as u8;
            let b = (B_MASK & pixel) as u8;

            acc.extend([r, g, b, a]);
            acc
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn damage_of(regions: &[Rectangle]) -> Vec<(u32, u32, u32, u32)> {
        let viewport = Viewport::with_physical_size(Size::new(1200, 1920), 1.5);

        presented_damage(regions, &viewport)
            .into_iter()
            .map(|rect| (rect.x, rect.y, rect.width.get(), rect.height.get()))
            .collect()
    }

    fn region(x: f32, y: f32, width: f32, height: f32) -> Rectangle {
        Rectangle {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn a_surface_of_another_size_is_not_drawn_to() {
        let clip_mask = tiny_skia::Mask::new(1536, 960).unwrap();
        let fits = |width, height| {
            is_configured_for(&clip_mask, Size::new(width, height))
        };

        assert!(fits(1536, 960));
        // The buffer would be too small
        assert!(!fits(1920, 1200));
        // The buffer would be large enough, but its rows have another length
        assert!(!fits(1280, 800));
        assert!(!fits(960, 1536));
    }

    #[test]
    fn damage_covers_every_pixel_it_touches() {
        // 16.5 to 31.5 pixels in both directions
        assert_eq!(
            damage_of(&[region(11.0, 11.0, 10.0, 10.0)]),
            [(16, 16, 16, 16)]
        );
        // Also when it is thinner than a pixel
        assert_eq!(
            damage_of(&[region(11.0, 11.0, 0.5, 0.1)]),
            [(16, 16, 2, 1)]
        );
    }

    #[test]
    fn damage_stays_inside_of_the_surface() {
        assert_eq!(damage_of(&[Rectangle::INFINITE]), [(0, 0, 1200, 1920)]);
        assert_eq!(
            damage_of(&[region(-10.0, -10.0, 20.0, 20.0)]),
            [(0, 0, 15, 15)]
        );
        assert_eq!(
            damage_of(&[region(799.5, 1279.5, 20.0, 20.0)]),
            [(1199, 1919, 1, 1)]
        );
    }

    #[test]
    fn an_unchanged_frame_still_has_damage() {
        assert_eq!(damage_of(&[]), [(0, 0, 1, 1)]);
        assert_eq!(
            damage_of(&[region(900.0, 0.0, 10.0, 10.0)]),
            [(0, 0, 1, 1)]
        );
    }
}
