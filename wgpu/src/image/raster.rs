use crate::core::Size;
use crate::core::image;
use crate::graphics;
use crate::image::atlas::{self, Atlas};
use crate::image::usage;

use rustc_hash::FxHashMap;
use std::sync::{Arc, Weak};

pub type Image = graphics::image::Buffer;

/// Entry in cache corresponding to an image handle
#[derive(Debug)]
pub enum Memory {
    /// Image data on host
    Host(Image),
    /// Storage entry
    Device {
        entry: atlas::Entry,
        bind_group: Option<Arc<wgpu::BindGroup>>,
        allocation: Option<Weak<image::Memory>>,
    },
    /// Loaded before, only the dimensions are still known
    Measured(Size<u32>),
    Error(image::Error),
}

impl Memory {
    pub fn load(handle: &image::Handle) -> Self {
        match graphics::image::load(handle) {
            Ok(image) => Self::Host(image),
            Err(error) => Self::Error(error),
        }
    }

    pub fn dimensions(&self) -> Size<u32> {
        match self {
            Memory::Host(image) => {
                let (width, height) = image.dimensions();

                Size::new(width, height)
            }
            Memory::Device { entry, .. } => entry.size(),
            Memory::Measured(size) => *size,
            Memory::Error(_) => Size::new(1, 1),
        }
    }

    pub fn host(&self) -> Option<Image> {
        match self {
            Memory::Host(image) => Some(image.clone()),
            Memory::Device { .. } | Memory::Measured(_) | Memory::Error(_) => {
                None
            }
        }
    }

    /// The number of bytes of its pixels, in the atlas and anywhere else.
    fn size(&self) -> (usize, usize) {
        let Size { width, height } = self.dimensions();
        let size = width as usize * height as usize * 4;

        match self {
            Memory::Device {
                bind_group: None, ..
            } => (size, 0),
            Memory::Host(_) | Memory::Device { .. } => (0, size),
            Memory::Measured(_) | Memory::Error(_) => (0, 0),
        }
    }

    fn is_allocated(&self) -> bool {
        matches!(
            self,
            Memory::Device { allocation: Some(allocation), .. }
                if allocation.strong_count() > 0
        )
    }
}

/// The number of bytes to keep in the atlas.
const MAX_ATLAS: usize = 2 * 1024 * 1024;

/// The number of bytes to keep of decoded pictures and textures.
const MAX_LARGE: usize = 8 * 1024 * 1024;

#[derive(Debug, Default)]
pub struct Cache {
    map: FxHashMap<image::Id, Entry>,
    /// What was replaced since the last frame. The current one may still draw it.
    replaced: Vec<Memory>,
    frame: u64,
    should_trim: bool,
}

#[derive(Debug)]
struct Entry {
    memory: Memory,
    last_used: u64,
    /// Layout measures pictures outside of the view too, so that does not count.
    last_drawn: u64,
}

impl Cache {
    pub fn get_mut(&mut self, handle: &image::Handle) -> Option<&mut Memory> {
        let entry = self.map.get_mut(&handle.id())?;
        entry.last_used = self.frame;

        Some(&mut entry.memory)
    }

    /// Like [`get_mut`](Self::get_mut), for a picture that is in the view.
    pub fn draw(&mut self, handle: &image::Handle) -> Option<&mut Memory> {
        let entry = self.map.get_mut(&handle.id())?;
        entry.last_used = self.frame;
        entry.last_drawn = self.frame;

        Some(&mut entry.memory)
    }

    pub fn insert(&mut self, handle: &image::Handle, memory: Memory) {
        let replaced = self.map.insert(
            handle.id(),
            Entry {
                memory,
                last_used: self.frame,
                last_drawn: self.frame,
            },
        );

        if let Some(Entry {
            memory: memory @ Memory::Device { .. },
            ..
        }) = replaced
        {
            self.replaced.push(memory);
        }

        self.should_trim = true;
    }

    pub fn contains(&self, handle: &image::Handle) -> bool {
        self.map.contains_key(&handle.id())
    }

    pub fn trim(
        &mut self,
        atlas: &mut Atlas,
        on_drop: impl Fn(Arc<wgpu::BindGroup>),
    ) {
        for memory in self.replaced.drain(..) {
            free(memory, atlas, &on_drop);
        }

        let frame = self.frame;
        self.frame += 1;

        if !self.should_trim && !frame.is_multiple_of(usage::TRIM_INTERVAL) {
            return;
        }
        self.should_trim = false;

        // Retain active allocations
        let items = |size: fn(&Memory) -> usize| {
            self.map
                .iter()
                .filter(move |(_, entry)| {
                    size(&entry.memory) > 0 && !entry.memory.is_allocated()
                })
                .map(move |(id, entry)| usage::Item {
                    key: *id,
                    last_used: entry.last_drawn,
                    size: size(&entry.memory),
                })
        };

        let mut expired =
            usage::expired(items(|memory| memory.size().0), frame, MAX_ATLAS);
        expired.extend(usage::expired(
            items(|memory| memory.size().1),
            frame,
            MAX_LARGE,
        ));

        for id in expired {
            log::debug!("Dropping image allocation: {id:?}");

            let Some(entry) = self.map.get_mut(&id) else {
                continue;
            };
            let measured = Memory::Measured(entry.memory.dimensions());

            free(
                std::mem::replace(&mut entry.memory, measured),
                atlas,
                &on_drop,
            );
        }

        self.map.retain(|_, entry| {
            frame - entry.last_used <= usage::MAX_AGE
                || entry.memory.size() != (0, 0)
        });
    }
}

fn free(
    memory: Memory,
    atlas: &mut Atlas,
    on_drop: impl Fn(Arc<wgpu::BindGroup>),
) {
    if let Memory::Device {
        entry, bind_group, ..
    } = memory
    {
        if let Some(bind_group) = bind_group {
            on_drop(bind_group);
        } else {
            atlas.remove(&entry);
        }
    }
}
