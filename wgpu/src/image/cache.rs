use crate::core::{self, Size};
use crate::graphics::Shell;
use crate::image::atlas::{self, Atlas};
#[cfg(feature = "image")]
use crate::image::{atlas::Picture, usage};

#[cfg(all(feature = "image", not(target_arch = "wasm32")))]
use worker::Worker;

#[cfg(feature = "image")]
use rustc_hash::FxHashMap;
#[cfg(feature = "image")]
use std::collections::HashMap;

use std::sync::Arc;

pub struct Cache {
    atlas: Atlas,
    #[cfg(feature = "image")]
    raster: Raster,
    #[cfg(feature = "svg")]
    vector: crate::image::vector::Cache,
    #[cfg(all(feature = "image", not(target_arch = "wasm32")))]
    worker: Worker,
}

impl Cache {
    pub fn new(
        _device: &wgpu::Device,
        _queue: &wgpu::Queue,
        backend: wgpu::Backend,
        layout: wgpu::BindGroupLayout,
        _shell: &Shell,
    ) -> Self {
        #[cfg(all(feature = "image", not(target_arch = "wasm32")))]
        let worker =
            Worker::new(_device, _queue, backend, layout.clone(), _shell);

        Self {
            atlas: Atlas::new(backend, layout),
            #[cfg(feature = "image")]
            raster: Raster {
                cache: crate::image::raster::Cache::default(),
                pending: HashMap::new(),
                resampled: FxHashMap::default(),
                resampling: FxHashMap::default(),
                frame: 0,
                is_synchronous: false,
                should_trim: false,
                belt: wgpu::util::StagingBelt::new(
                    _device.clone(),
                    2 * 1024 * 1024,
                ),
            },
            #[cfg(feature = "svg")]
            vector: crate::image::vector::Cache::default(),
            #[cfg(all(feature = "image", not(target_arch = "wasm32")))]
            worker,
        }
    }

    /// Sets whether pictures are loaded at once, instead of appearing in a later
    /// frame. Something that is drawn only once needs that. Returns the last value.
    #[cfg(feature = "image")]
    pub fn set_synchronous(&mut self, is_synchronous: bool) -> bool {
        std::mem::replace(&mut self.raster.is_synchronous, is_synchronous)
    }

    #[cfg(feature = "image")]
    pub fn allocate_image(
        &mut self,
        handle: &core::image::Handle,
        callback: impl FnOnce(Result<core::image::Allocation, core::image::Error>)
        + Send
        + 'static,
    ) {
        use crate::image::raster::Memory;

        let callback = Box::new(callback);

        if let Some(callbacks) = self.raster.pending.get_mut(&handle.id()) {
            callbacks.push(callback);
            return;
        }

        if let Some(Memory::Device {
            allocation, entry, ..
        }) = self.raster.cache.get_mut(handle)
        {
            if let Some(allocation) = allocation
                .as_ref()
                .and_then(core::image::Allocation::upgrade)
            {
                callback(Ok(allocation));
                return;
            }

            #[allow(unsafe_code)]
            let new = unsafe { core::image::allocate(handle, entry.size()) };
            *allocation = Some(new.downgrade());
            callback(Ok(new));

            return;
        }

        let _ = self.raster.pending.insert(handle.id(), vec![callback]);

        #[cfg(not(target_arch = "wasm32"))]
        self.worker.load(handle);
    }

    #[cfg(feature = "image")]
    pub fn load_image(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        handle: &core::image::Handle,
    ) -> Result<core::image::Allocation, core::image::Error> {
        use crate::image::raster::Memory;

        if matches!(
            self.raster.cache.get_mut(handle),
            None | Some(Memory::Measured(_))
        ) {
            self.raster.cache.insert(handle, Memory::load(handle));
        }

        match self.raster.cache.get_mut(handle).unwrap() {
            Memory::Measured(_) => Err(core::image::Error::Empty),
            Memory::Host(image) => {
                let mut encoder = device.create_command_encoder(
                    &wgpu::CommandEncoderDescriptor {
                        label: Some("raster image upload"),
                    },
                );

                let picture = self.atlas.upload_picture(
                    device,
                    &mut encoder,
                    &mut self.raster.belt,
                    image.width(),
                    image.height(),
                    image,
                );

                self.raster.belt.finish();
                let submission = queue.submit([encoder.finish()]);
                self.raster.belt.recall();

                let Some(Picture { entry, bind_group }) = picture else {
                    return Err(core::image::Error::OutOfMemory);
                };

                let _ = device.poll(wgpu::PollType::Wait {
                    submission_index: Some(submission),
                    timeout: None,
                });

                #[allow(unsafe_code)]
                let allocation = unsafe {
                    core::image::allocate(
                        handle,
                        Size::new(image.width(), image.height()),
                    )
                };

                self.raster.cache.insert(
                    handle,
                    Memory::Device {
                        entry,
                        bind_group,
                        allocation: Some(allocation.downgrade()),
                    },
                );

                Ok(allocation)
            }
            Memory::Device {
                entry, allocation, ..
            } => {
                if let Some(allocation) = allocation
                    .as_ref()
                    .and_then(core::image::Allocation::upgrade)
                {
                    return Ok(allocation);
                }

                #[allow(unsafe_code)]
                let new =
                    unsafe { core::image::allocate(handle, entry.size()) };

                *allocation = Some(new.downgrade());

                Ok(new)
            }
            Memory::Error(error) => Err(error.clone()),
        }
    }

    #[cfg(all(test, feature = "image"))]
    pub fn is_loading(&mut self) -> bool {
        self.receive();

        !self.raster.pending.is_empty() || !self.raster.resampling.is_empty()
    }

    #[cfg(feature = "image")]
    pub fn measure_image(
        &mut self,
        handle: &core::image::Handle,
    ) -> Option<Size<u32>> {
        self.receive();

        let image = load_image(
            &mut self.raster.cache,
            &mut self.raster.pending,
            #[cfg(not(target_arch = "wasm32"))]
            &self.worker,
            handle,
            self.raster.is_synchronous,
        )?;

        Some(image.dimensions())
    }

    #[cfg(feature = "svg")]
    pub fn measure_svg(&mut self, handle: &core::svg::Handle) -> Size<u32> {
        // TODO: Concurrency
        self.vector.measure(handle)
    }

    #[cfg(feature = "image")]
    pub fn upload_raster(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        belt: &mut wgpu::util::StagingBelt,
        handle: &core::image::Handle,
        bounds: Size<f32>,
    ) -> Option<(&atlas::Entry, &Arc<wgpu::BindGroup>)> {
        use crate::graphics::image::{downsample, downsample_target, load};
        use crate::image::raster::Memory;

        // The size of a picture that is still being loaded is unknown
        if !(bounds.width.is_finite() && bounds.height.is_finite()) {
            return None;
        }

        self.receive();

        let dimensions = load_image(
            &mut self.raster.cache,
            &mut self.raster.pending,
            #[cfg(not(target_arch = "wasm32"))]
            &self.worker,
            handle,
            self.raster.is_synchronous,
        )?
        .dimensions();

        let is_synchronous = self.raster.is_synchronous || is_cheap(handle);

        if let Some(target) = downsample_target(dimensions, bounds) {
            let key = (handle.id(), target.width, target.height);

            if !self.raster.resampled.contains_key(&key) {
                let memory = self.raster.cache.draw(handle)?;

                let pixels = if is_synchronous {
                    let image = memory.host().or_else(|| load(handle).ok())?;

                    Some(downsample(&image, target).into_raw())
                } else {
                    let resampling = &mut self.raster.resampling;
                    let is_running =
                        matches!(resampling.get(&handle.id()), Some(None));

                    let copy = if is_running {
                        None
                    } else {
                        resampling
                            .remove(&handle.id())
                            .flatten()
                            .filter(|copy| copy.size == target)
                    };

                    // Also when the size has changed in the meantime
                    if copy.is_none() && !is_running {
                        let _ = resampling.insert(handle.id(), None);

                        #[cfg(not(target_arch = "wasm32"))]
                        self.worker.resample(handle, memory.host(), target);
                    }

                    copy.map(|copy| copy.pixels)
                };

                // The small copy is enough from now on
                if let Memory::Host(_) = memory {
                    *memory = Memory::Measured(dimensions);
                }

                let Some(pixels) = pixels else {
                    return self.locate_another_size(handle);
                };

                let picture = self.atlas.upload_picture(
                    device,
                    encoder,
                    belt,
                    target.width,
                    target.height,
                    &pixels,
                )?;

                let _ = self.raster.resampled.insert(
                    key,
                    Resampled {
                        picture,
                        last_used: self.raster.frame,
                    },
                );
                self.raster.should_trim = true;
            }

            let resampled = self.raster.resampled.get_mut(&key)?;
            resampled.last_used = self.raster.frame;

            return self.atlas.locate(&resampled.picture);
        }

        if let Some(Memory::Measured(_)) = self.raster.cache.get_mut(handle) {
            if !is_synchronous {
                if !self.raster.pending.contains_key(&handle.id()) {
                    let _ = self.raster.pending.insert(handle.id(), Vec::new());

                    #[cfg(not(target_arch = "wasm32"))]
                    self.worker.decode(handle);
                }

                return self.locate_another_size(handle);
            }

            self.raster.cache.insert(handle, Memory::load(handle));
        }

        let memory = self.raster.cache.draw(handle)?;

        if let Memory::Device { .. } = memory {
            return self.locate_texture(handle);
        }

        let image = memory.host()?;

        const MAX_SYNC_SIZE: usize = 2 * 1024 * 1024;

        // TODO: Concurrent Wasm support
        if image.len() < MAX_SYNC_SIZE || cfg!(target_arch = "wasm32") {
            let Picture { entry, bind_group } = self.atlas.upload_picture(
                device,
                encoder,
                belt,
                image.width(),
                image.height(),
                &image,
            )?;

            *memory = Memory::Device {
                entry,
                bind_group,
                allocation: None,
            };

            return self.locate_texture(handle);
        }

        if !self.raster.pending.contains_key(&handle.id()) {
            let _ = self.raster.pending.insert(handle.id(), Vec::new());

            #[cfg(not(target_arch = "wasm32"))]
            self.worker.upload(handle, image);
        }

        self.locate_another_size(handle)
    }

    /// Returns what is already in a texture of a picture, to draw it until the size
    /// that is needed is ready.
    #[cfg(feature = "image")]
    fn locate_another_size(
        &mut self,
        handle: &core::image::Handle,
    ) -> Option<(&atlas::Entry, &Arc<wgpu::BindGroup>)> {
        let key = self
            .raster
            .resampled
            .iter()
            .filter(|((id, _, _), _)| *id == handle.id())
            .max_by_key(|(_, resampled)| resampled.last_used)
            .map(|(key, _)| *key);

        let Some(key) = key else {
            return self.locate_texture(handle);
        };

        let resampled = self.raster.resampled.get_mut(&key)?;
        resampled.last_used = self.raster.frame;

        self.atlas.locate(&resampled.picture)
    }

    /// Returns the texture of a picture in its own size.
    #[cfg(feature = "image")]
    fn locate_texture(
        &mut self,
        handle: &core::image::Handle,
    ) -> Option<(&atlas::Entry, &Arc<wgpu::BindGroup>)> {
        use crate::image::raster::Memory;

        let Memory::Device {
            entry, bind_group, ..
        } = self.raster.cache.draw(handle)?
        else {
            return None;
        };

        Some((entry, bind_group.as_ref().or(self.atlas.bind_group())?))
    }

    #[cfg(feature = "svg")]
    pub fn upload_vector(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        belt: &mut wgpu::util::StagingBelt,
        handle: &core::svg::Handle,
        color: Option<core::Color>,
        size: Size,
        scale: f32,
    ) -> Option<(&atlas::Entry, &Arc<wgpu::BindGroup>)> {
        // TODO: Concurrency
        let picture = self.vector.upload(
            device,
            encoder,
            belt,
            handle,
            color,
            size,
            scale,
            &mut self.atlas,
        )?;

        self.atlas.locate(picture)
    }

    pub fn trim(&mut self) {
        #[cfg(feature = "image")]
        {
            self.receive();
            self.raster.cache.trim(&mut self.atlas, |_bind_group| {
                #[cfg(not(target_arch = "wasm32"))]
                self.worker.drop(_bind_group);
            });

            let frame = self.raster.frame;
            self.raster.frame += 1;

            // A copy that was not drawn at once left the view, or changed its size
            self.raster.resampling.retain(|_, copy| {
                copy.as_ref().is_none_or(|copy| {
                    frame - copy.received <= usage::TRIM_INTERVAL
                })
            });

            if self.raster.should_trim
                || frame.is_multiple_of(usage::TRIM_INTERVAL)
            {
                self.raster.should_trim = false;

                let items =
                    self.raster.resampled.iter().map(|(key, resampled)| {
                        usage::Item {
                            key: *key,
                            last_used: resampled.last_used,
                            size: resampled.picture.size(),
                        }
                    });

                for key in usage::expired(items, frame, MAX_RESAMPLED) {
                    if let Some(resampled) = self.raster.resampled.remove(&key)
                    {
                        self.atlas.remove_picture(&resampled.picture);
                    }
                }
            }
        }

        #[cfg(feature = "svg")]
        self.vector.trim(&mut self.atlas); // TODO: Concurrency
    }

    #[cfg(feature = "image")]
    fn receive(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        while let Ok(work) = self.worker.try_recv() {
            use crate::image::raster::Memory;

            match work {
                worker::Work::Upload {
                    handle,
                    entry,
                    bind_group,
                } => {
                    let callbacks = self.raster.pending.remove(&handle.id());

                    let allocation = if let Some(callbacks) = callbacks {
                        #[allow(unsafe_code)]
                        let allocation = unsafe {
                            core::image::allocate(&handle, entry.size())
                        };

                        let reference = allocation.downgrade();

                        for callback in callbacks {
                            callback(Ok(allocation.clone()));
                        }

                        Some(reference)
                    } else {
                        None
                    };

                    self.raster.cache.insert(
                        &handle,
                        Memory::Device {
                            entry,
                            bind_group: Some(bind_group),
                            allocation,
                        },
                    );
                }
                worker::Work::Decoded { handle, image } => {
                    let is_allocated = self
                        .raster
                        .pending
                        .get(&handle.id())
                        .is_some_and(|callbacks| !callbacks.is_empty());

                    if is_allocated {
                        // Someone asked for a texture in the meantime
                        self.worker.upload(&handle, image);
                    } else {
                        let _ = self.raster.pending.remove(&handle.id());

                        // It may have been loaded at once in the meantime, and
                        // somebody may hold on to that texture
                        if !matches!(
                            self.raster.cache.get_mut(&handle),
                            Some(Memory::Device { .. })
                        ) {
                            self.raster
                                .cache
                                .insert(&handle, Memory::Host(image));
                        }
                    }
                }
                worker::Work::Resampled {
                    handle,
                    size,
                    pixels,
                } => {
                    let _ = self.raster.resampling.insert(
                        handle.id(),
                        Some(SmallCopy {
                            size,
                            pixels,
                            received: self.raster.frame,
                        }),
                    );
                }
                worker::Work::Error { handle, error } => {
                    let _ = self.raster.resampling.remove(&handle.id());
                    let callbacks = self.raster.pending.remove(&handle.id());

                    if let Some(callbacks) = callbacks {
                        for callback in callbacks {
                            callback(Err(error.clone()));
                        }
                    }

                    self.raster.cache.insert(&handle, Memory::Error(error));
                }
            }
        }
    }
}

#[cfg(all(feature = "image", not(target_arch = "wasm32")))]
impl Drop for Cache {
    fn drop(&mut self) {
        self.worker.quit();
    }
}

#[cfg(feature = "image")]
struct Raster {
    cache: crate::image::raster::Cache,
    pending: HashMap<core::image::Id, Vec<Callback>>,
    resampled: FxHashMap<(core::image::Id, u32, u32), Resampled>,
    /// The pictures the worker resamples, or has resampled.
    resampling: FxHashMap<core::image::Id, Option<SmallCopy>>,
    frame: u64,
    is_synchronous: bool,
    should_trim: bool,
    belt: wgpu::util::StagingBelt,
}

/// The number of bytes of resampled pictures to keep in the atlas, 200 thumbnails of
/// 72 by 72 pixels.
#[cfg(feature = "image")]
const MAX_RESAMPLED: usize = 4 * 1024 * 1024;

/// A small copy of a picture that is not in the atlas yet.
#[cfg(feature = "image")]
struct SmallCopy {
    size: Size<u32>,
    pixels: Vec<u8>,
    received: u64,
}

#[cfg(feature = "image")]
struct Resampled {
    picture: Picture,
    last_used: u64,
}

#[cfg(feature = "image")]
type Callback =
    Box<dyn FnOnce(Result<core::image::Allocation, core::image::Error>) + Send>;

/// Whether a picture needs no decoding, or cannot be loaded by the worker.
#[cfg(feature = "image")]
fn is_cheap(handle: &core::image::Handle) -> bool {
    // TODO: Concurrent support for Wasm
    cfg!(target_arch = "wasm32")
        || matches!(handle, core::image::Handle::Rgba { .. })
}

/// Returns a picture, or nothing while the worker decodes it.
#[cfg(feature = "image")]
fn load_image<'a>(
    cache: &'a mut crate::image::raster::Cache,
    pending: &mut HashMap<core::image::Id, Vec<Callback>>,
    #[cfg(not(target_arch = "wasm32"))] worker: &Worker,
    handle: &core::image::Handle,
    is_synchronous: bool,
) -> Option<&'a mut crate::image::raster::Memory> {
    use crate::image::raster::Memory;

    if !cache.contains(handle) {
        if is_synchronous || is_cheap(handle) {
            cache.insert(handle, Memory::load(handle));
        } else if !pending.contains_key(&handle.id()) {
            let _ = pending.insert(handle.id(), Vec::new());

            #[cfg(not(target_arch = "wasm32"))]
            worker.decode(handle);
        }
    }

    cache.get_mut(handle)
}

#[cfg(all(feature = "image", not(target_arch = "wasm32")))]
mod worker {
    use crate::core::image;
    use crate::core::{Bytes, Size};
    use crate::graphics::Shell;
    use crate::image::atlas::{self, Atlas};
    use crate::image::raster;

    use std::sync::Arc;
    use std::sync::mpsc;
    use std::thread;

    pub struct Worker {
        jobs: mpsc::Sender<Job>,
        quit: mpsc::SyncSender<()>,
        work: mpsc::Receiver<Work>,
        handle: Option<std::thread::JoinHandle<()>>,
    }

    impl Worker {
        pub fn new(
            device: &wgpu::Device,
            queue: &wgpu::Queue,
            backend: wgpu::Backend,
            texture_layout: wgpu::BindGroupLayout,
            shell: &Shell,
        ) -> Self {
            // A long list asks for all of its pictures at once. The interface must
            // not wait for the worker then.
            let (jobs_sender, jobs_receiver) = mpsc::channel();
            let (quit_sender, quit_receiver) = mpsc::sync_channel(1);
            let (work_sender, work_receiver) = mpsc::channel();

            let instance = Instance {
                device: device.clone(),
                queue: queue.clone(),
                backend,
                texture_layout,
                shell: shell.clone(),
                belt: wgpu::util::StagingBelt::new(
                    device.clone(),
                    4 * 1024 * 1024,
                ),
                jobs: jobs_receiver,
                output: work_sender,
                quit: quit_receiver,
            };

            let handle = thread::spawn(move || instance.run());

            Self {
                jobs: jobs_sender,
                quit: quit_sender,
                work: work_receiver,
                handle: Some(handle),
            }
        }

        pub fn load(&self, handle: &image::Handle) {
            let _ = self.jobs.send(Job::Load(handle.clone()));
        }

        /// Loads a picture into memory. It becomes a texture when it is drawn.
        pub fn decode(&self, handle: &image::Handle) {
            let _ = self.jobs.send(Job::Decode(handle.clone()));
        }

        /// Makes a small copy of a picture, and loads it first if necessary.
        pub fn resample(
            &self,
            handle: &image::Handle,
            image: Option<raster::Image>,
            size: Size<u32>,
        ) {
            let _ = self.jobs.send(Job::Resample {
                handle: handle.clone(),
                image,
                size,
            });
        }

        pub fn upload(&self, handle: &image::Handle, image: raster::Image) {
            let _ = self.jobs.send(Job::Upload {
                handle: handle.clone(),
                width: image.width(),
                height: image.height(),
                rgba: image.into_raw(),
            });
        }

        pub fn drop(&self, bind_group: Arc<wgpu::BindGroup>) {
            let _ = self.jobs.send(Job::Drop(bind_group));
        }

        pub fn try_recv(&self) -> Result<Work, mpsc::TryRecvError> {
            self.work.try_recv()
        }

        pub fn quit(&mut self) {
            let _ = self.quit.try_send(());
            let _ = self.jobs.send(Job::Quit);
            let _ = self.handle.take().map(thread::JoinHandle::join);
        }
    }

    pub struct Instance {
        device: wgpu::Device,
        queue: wgpu::Queue,
        backend: wgpu::Backend,
        texture_layout: wgpu::BindGroupLayout,
        shell: Shell,
        belt: wgpu::util::StagingBelt,
        jobs: mpsc::Receiver<Job>,
        output: mpsc::Sender<Work>,
        quit: mpsc::Receiver<()>,
    }

    #[derive(Debug)]
    enum Job {
        Load(image::Handle),
        Decode(image::Handle),
        Resample {
            handle: image::Handle,
            image: Option<raster::Image>,
            size: Size<u32>,
        },
        Upload {
            handle: image::Handle,
            rgba: Bytes,
            width: u32,
            height: u32,
        },
        Drop(Arc<wgpu::BindGroup>),
        Quit,
    }

    pub enum Work {
        Decoded {
            handle: image::Handle,
            image: raster::Image,
        },
        Resampled {
            handle: image::Handle,
            size: Size<u32>,
            pixels: Vec<u8>,
        },
        Upload {
            handle: image::Handle,
            entry: atlas::Entry,
            bind_group: Arc<wgpu::BindGroup>,
        },
        Error {
            handle: image::Handle,
            error: image::Error,
        },
    }

    impl Instance {
        fn run(mut self) {
            loop {
                if self.quit.try_recv().is_ok() {
                    return;
                }

                let Ok(job) = self.jobs.recv() else {
                    return;
                };

                match job {
                    Job::Load(handle) => {
                        match crate::graphics::image::load(&handle) {
                            Ok(image) => self.upload(
                                handle,
                                image.width(),
                                image.height(),
                                image.into_raw(),
                                Shell::invalidate_layout,
                            ),
                            Err(error) => {
                                let _ = self
                                    .output
                                    .send(Work::Error { handle, error });
                            }
                        }
                    }
                    Job::Decode(handle) => {
                        let _ = self.output.send(
                            match crate::graphics::image::load(&handle) {
                                Ok(image) => Work::Decoded { handle, image },
                                Err(error) => Work::Error { handle, error },
                            },
                        );
                        self.shell.invalidate_layout();
                    }
                    Job::Resample {
                        handle,
                        image,
                        size,
                    } => {
                        use crate::graphics::image::{downsample, load};

                        let image = image.map_or_else(|| load(&handle), Ok);

                        let _ = self.output.send(match image {
                            Ok(image) => Work::Resampled {
                                handle,
                                size,
                                pixels: downsample(&image, size).into_raw(),
                            },
                            Err(error) => Work::Error { handle, error },
                        });
                        self.shell.request_redraw();
                    }
                    Job::Upload {
                        handle,
                        rgba,
                        width,
                        height,
                    } => {
                        self.upload(
                            handle,
                            width,
                            height,
                            rgba,
                            Shell::request_redraw,
                        );
                    }
                    Job::Drop(bind_group) => {
                        drop(bind_group);
                    }
                    Job::Quit => return,
                }
            }
        }

        fn upload(
            &mut self,
            handle: image::Handle,
            width: u32,
            height: u32,
            rgba: Bytes,
            callback: fn(&Shell),
        ) {
            let mut encoder = self.device.create_command_encoder(
                &wgpu::CommandEncoderDescriptor {
                    label: Some("raster image upload"),
                },
            );

            let mut atlas = Atlas::with_size(
                self.backend,
                self.texture_layout.clone(),
                Size::new(width, height),
            );

            let Some(entry) = atlas.upload(
                &self.device,
                &mut encoder,
                &mut self.belt,
                width,
                height,
                &rgba,
            ) else {
                return;
            };

            let output = self.output.clone();
            let shell = self.shell.clone();

            self.belt.finish();
            let submission = self.queue.submit([encoder.finish()]);
            self.belt.recall();

            let Some(bind_group) = atlas.bind_group().cloned() else {
                return;
            };

            self.queue.on_submitted_work_done(move || {
                let _ = output.send(Work::Upload {
                    handle,
                    entry,
                    bind_group,
                });

                callback(&shell);
            });

            let _ = self.device.poll(wgpu::PollType::Wait {
                submission_index: Some(submission),
                timeout: None,
            });
        }
    }
}
