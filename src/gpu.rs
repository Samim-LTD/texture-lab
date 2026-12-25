//! Linux/NVIDIA probe. Only the calling process is sampled. A set of optimal
//! tiled images lives in one device-local block. Staging lives in system RAM.
use super::{Optimizer, plan};
use ash::{Entry, vk};
use image::{RgbaImage, imageops};
use nvml_wrapper::{Nvml, enums::device::UsedGpuMemory};
use serde::Serialize;
use std::{error::Error, process, ptr};

type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;
const FORMAT: vk::Format = vk::Format::R8G8B8A8_UNORM;

struct Instance(ash::Instance);
impl Drop for Instance {
    fn drop(&mut self) {
        unsafe { self.0.destroy_instance(None) }
    }
}

struct Probe<'a> {
    device: ash::Device,
    memory: vk::PhysicalDeviceMemoryProperties,
    queue: vk::Queue,
    family: u32,
    counter: nvml_wrapper::Device<'a>,
    // Drop the logical device before its parent instance and Vulkan loader.
    _instance: Instance,
    _loader: Entry,
}

impl Drop for Probe<'_> {
    fn drop(&mut self) {
        unsafe { self.device.destroy_device(None) }
    }
}

// Own partial allocations as well, including on out-of-memory errors.
struct Batch<'a> {
    device: &'a ash::Device,
    pool: vk::CommandPool,
    buffer: vk::Buffer,
    staging: vk::DeviceMemory,
    images: Vec<vk::Image>,
    block: vk::DeviceMemory,
    image_bytes: Vec<u64>,
}
impl Drop for Batch<'_> {
    fn drop(&mut self) {
        unsafe {
            let d = self.device;
            d.destroy_command_pool(self.pool, None);
            d.destroy_buffer(self.buffer, None);
            d.free_memory(self.staging, None);
            for image in &self.images {
                d.destroy_image(*image, None);
            }
            d.free_memory(self.block, None);
        }
    }
}

#[derive(Serialize, Clone)]
struct Reading {
    before: u64,
    loaded: u64,
    released: u64,
    delta: u64,
    allocation: u64,
    image_bytes: Vec<u64>,
}

fn image_info(w: u32, h: u32) -> vk::ImageCreateInfo<'static> {
    vk::ImageCreateInfo::default()
        .image_type(vk::ImageType::TYPE_2D)
        .format(FORMAT)
        .extent(vk::Extent3D {
            width: w,
            height: h,
            depth: 1,
        })
        .array_layers(1)
        .mip_levels(w.max(h).ilog2() + 1)
        .samples(vk::SampleCountFlags::TYPE_1)
        .tiling(vk::ImageTiling::OPTIMAL)
        .usage(vk::ImageUsageFlags::TRANSFER_DST | vk::ImageUsageFlags::SAMPLED)
        .sharing_mode(vk::SharingMode::EXCLUSIVE)
}

impl<'a> Probe<'a> {
    fn open(nvml: &'a Nvml) -> Result<Self> {
        // No surface, window, swapchain or competing renderer in this process.
        unsafe {
            let loader = Entry::load()?;
            let app = vk::ApplicationInfo::default()
                .application_name(c"Texture Lab")
                .api_version(vk::API_VERSION_1_1);
            let instance = Instance(loader.create_instance(
                &vk::InstanceCreateInfo::default().application_info(&app),
                None,
            )?);
            let api = &instance.0;
            for gpu in api.enumerate_physical_devices()? {
                let props = api.get_physical_device_properties(gpu);
                if props.device_type != vk::PhysicalDeviceType::DISCRETE_GPU
                    || props.vendor_id != 0x10de
                    || props.limits.max_image_dimension2_d < 8192
                {
                    continue;
                }
                if !api
                    .enumerate_device_extension_properties(gpu)?
                    .iter()
                    .any(|ext| ext.extension_name_as_c_str() == Ok(ash::ext::pci_bus_info::NAME))
                {
                    continue;
                }
                let mut pci = vk::PhysicalDevicePCIBusInfoPropertiesEXT::default();
                api.get_physical_device_properties2(
                    gpu,
                    &mut vk::PhysicalDeviceProperties2::default().push_next(&mut pci),
                );
                let bus = format!(
                    "{:04x}:{:02x}:{:02x}.{}",
                    pci.pci_domain, pci.pci_bus, pci.pci_device, pci.pci_function
                );
                let Ok(counter) = nvml.device_by_pci_bus_id(bus) else {
                    continue;
                };
                let Some(family) = api
                    .get_physical_device_queue_family_properties(gpu)
                    .iter()
                    .position(|q| q.queue_flags.contains(vk::QueueFlags::GRAPHICS))
                else {
                    continue;
                };
                let family = family as u32;
                let queues = [vk::DeviceQueueCreateInfo::default()
                    .queue_family_index(family)
                    .queue_priorities(&[1.])];
                let device = api.create_device(
                    gpu,
                    &vk::DeviceCreateInfo::default().queue_create_infos(&queues),
                    None,
                )?;
                return Ok(Self {
                    queue: device.get_device_queue(family, 0),
                    family,
                    memory: api.get_physical_device_memory_properties(gpu),
                    counter,
                    device,
                    _instance: instance,
                    _loader: loader,
                });
            }
            Err("No matching discrete NVIDIA Vulkan device and NVML counter".into())
        }
    }

    fn usage(&self) -> Result<u64> {
        let used = self
            .counter
            .running_graphics_processes()?
            .into_iter()
            .find(|p| p.pid == process::id())
            .map(|p| p.used_gpu_memory);
        match used {
            Some(UsedGpuMemory::Used(bytes)) => Ok(bytes),
            _ => Err("Per-process graphics memory counter unavailable".into()),
        }
    }

    fn allocate(&self, size: u64, types: u32, local: bool) -> Result<vk::DeviceMemory> {
        use vk::MemoryPropertyFlags as F;
        let index = (0..self.memory.memory_type_count)
            .find(|&i| {
                let t = self.memory.memory_types[i as usize];
                let heap = self.memory.memory_heaps[t.heap_index as usize];
                types & (1 << i) != 0
                    && heap.flags.contains(vk::MemoryHeapFlags::DEVICE_LOCAL) == local
                    && t.property_flags.contains(if local {
                        F::DEVICE_LOCAL
                    } else {
                        F::HOST_VISIBLE | F::HOST_COHERENT
                    })
            })
            .ok_or("Missing device-local VRAM or host staging memory")?;
        Ok(unsafe {
            self.device.allocate_memory(
                &vk::MemoryAllocateInfo::default()
                    .allocation_size(size)
                    .memory_type_index(index),
                None,
            )?
        })
    }

    fn cost(&self, img: &RgbaImage) -> Result<u64> {
        unsafe {
            let image = self
                .device
                .create_image(&image_info(img.width(), img.height()), None)?;
            let req = self.device.get_image_memory_requirements(image);
            self.device.destroy_image(image, None);
            Ok(req.size.next_multiple_of(req.alignment))
        }
    }

    // One allocation per set. Pack the level chains into a separate host buffer
    // and copy all mips before reading the per-process driver counter.
    fn upload(&self, sources: &[&[RgbaImage]]) -> Result<Batch<'_>> {
        let d = &self.device;
        let mut batch = Batch {
            device: d,
            pool: vk::CommandPool::null(),
            buffer: vk::Buffer::null(),
            staging: vk::DeviceMemory::null(),
            images: vec![],
            block: vk::DeviceMemory::null(),
            image_bytes: vec![],
        };
        unsafe {
            let mut offsets = vec![];
            let mut total = 0u64;
            let mut types = u32::MAX;
            let mut host_bytes = 0;
            for chain in sources {
                let (w, h) = chain[0].dimensions();
                let image = d.create_image(&image_info(w, h), None)?;
                batch.images.push(image);
                let req = d.get_image_memory_requirements(image);
                types &= req.memory_type_bits;
                let previous = total;
                total = total.next_multiple_of(req.alignment);
                offsets.push(total);
                total += req.size;
                batch.image_bytes.push(total - previous);
                host_bytes += plan::bytes(w, h);
            }
            if total + 128 * 1024 * 1024 > self.counter.memory_info()?.free {
                return Err("Insufficient free VRAM to safely measure these textures".into());
            }
            batch.block = self.allocate(total, types, true)?;
            for (&img, offset) in batch.images.iter().zip(offsets) {
                d.bind_image_memory(img, batch.block, offset)?;
            }
            batch.buffer = d.create_buffer(
                &vk::BufferCreateInfo::default()
                    .size(host_bytes)
                    .usage(vk::BufferUsageFlags::TRANSFER_SRC)
                    .sharing_mode(vk::SharingMode::EXCLUSIVE),
                None,
            )?;
            let req = d.get_buffer_memory_requirements(batch.buffer);
            batch.staging = self.allocate(req.size, req.memory_type_bits, false)?;
            d.bind_buffer_memory(batch.buffer, batch.staging, 0)?;
            batch.pool = d.create_command_pool(
                &vk::CommandPoolCreateInfo::default().queue_family_index(self.family),
                None,
            )?;
            let cmd = d.allocate_command_buffers(
                &vk::CommandBufferAllocateInfo::default()
                    .command_pool(batch.pool)
                    .command_buffer_count(1)
                    .level(vk::CommandBufferLevel::PRIMARY),
            )?[0];
            d.begin_command_buffer(
                cmd,
                &vk::CommandBufferBeginInfo::default()
                    .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
            )?;
            let base = d
                .map_memory(batch.staging, 0, host_bytes, vk::MemoryMapFlags::empty())?
                .cast::<u8>();
            let mut offset = 0usize;
            for (&image, chain) in batch.images.iter().zip(sources) {
                let mut copies = vec![];
                let mut append = |level: &RgbaImage| {
                    let (w, h) = level.dimensions();
                    let mip = copies.len() as u32;
                    let len = level.as_raw().len();
                    // The validated RGBA8 chains halve each dimension (min 1).
                    // Check the mapped range independently before each copy.
                    assert!(offset + len <= host_bytes as usize);
                    ptr::copy_nonoverlapping(level.as_ptr(), base.add(offset), len);
                    copies.push(
                        vk::BufferImageCopy::default()
                            .buffer_offset(offset as u64)
                            .image_subresource(
                                vk::ImageSubresourceLayers::default()
                                    .aspect_mask(vk::ImageAspectFlags::COLOR)
                                    .mip_level(mip)
                                    .layer_count(1),
                            )
                            .image_extent(vk::Extent3D {
                                width: w,
                                height: h,
                                depth: 1,
                            }),
                    );
                    offset += len;
                };
                for level in *chain {
                    append(level);
                }
                let mut tail = chain.last().unwrap().clone();
                while tail.width().max(tail.height()) > 1 {
                    tail = imageops::resize(
                        &tail,
                        (tail.width() / 2).max(1),
                        (tail.height() / 2).max(1),
                        imageops::FilterType::Triangle,
                    );
                    append(&tail);
                }
                let range = vk::ImageSubresourceRange::default()
                    .aspect_mask(vk::ImageAspectFlags::COLOR)
                    .level_count(copies.len() as u32)
                    .layer_count(1);
                let barrier = vk::ImageMemoryBarrier::default()
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .image(image)
                    .subresource_range(range);
                d.cmd_pipeline_barrier(
                    cmd,
                    vk::PipelineStageFlags::TOP_OF_PIPE,
                    vk::PipelineStageFlags::TRANSFER,
                    vk::DependencyFlags::empty(),
                    &[],
                    &[],
                    &[barrier
                        .old_layout(vk::ImageLayout::UNDEFINED)
                        .new_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
                        .dst_access_mask(vk::AccessFlags::TRANSFER_WRITE)],
                );
                d.cmd_copy_buffer_to_image(
                    cmd,
                    batch.buffer,
                    image,
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    &copies,
                );
                d.cmd_pipeline_barrier(
                    cmd,
                    vk::PipelineStageFlags::TRANSFER,
                    vk::PipelineStageFlags::FRAGMENT_SHADER,
                    vk::DependencyFlags::empty(),
                    &[],
                    &[],
                    &[barrier
                        .old_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
                        .new_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
                        .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                        .dst_access_mask(vk::AccessFlags::SHADER_READ)],
                );
            }
            d.unmap_memory(batch.staging);
            d.end_command_buffer(cmd)?;
            d.queue_submit(
                self.queue,
                &[vk::SubmitInfo::default().command_buffers(&[cmd])],
                vk::Fence::null(),
            )?;
            d.queue_wait_idle(self.queue)?;
        }
        Ok(batch)
    }

    fn read(&self, app: &Optimizer, levels: &[usize]) -> Result<Reading> {
        let images: Vec<_> = app
            .scene
            .maps
            .iter()
            .zip(levels)
            .map(|(m, &l)| &m.levels[l..])
            .collect();
        let before = self.usage()?;
        let batch = self.upload(&images)?;
        let loaded = self.usage()?;
        let image_bytes = batch.image_bytes.clone();
        drop(batch);
        let released = self.usage()?;
        let delta = loaded
            .checked_sub(before)
            .ok_or("Driver reading decreased during upload")?;
        if delta == 0 || released != before {
            return Err("Unstable VRAM counter. Rerun the measurement".into());
        }
        Ok(Reading {
            before,
            loaded,
            released,
            delta,
            allocation: image_bytes.iter().sum(),
            image_bytes,
        })
    }
}

impl Optimizer {
    /// Replan against actual Vulkan image requirements. Never return a result
    /// above the requested budget. NVML can round up even one small allocation.
    pub fn measure(&mut self, budget: u64) -> Result<String> {
        self.measure_inner(budget, false)
    }

    /// Clamp the interactive control to limits measured on this device.
    pub fn measure_interactive(&mut self, budget: u64) -> Result<String> {
        self.measure_inner(budget, true)
    }

    fn measure_inner(&mut self, budget: u64, interactive: bool) -> Result<String> {
        let nvml = Nvml::init()?;
        let gpu = Probe::open(&nvml)?;
        // Warm up command submission and the graphics context before sampling.
        drop(gpu.upload(&[&[RgbaImage::new(16, 16)]])?);
        let mut curves = self.curves.clone();
        for (options, map) in curves.iter_mut().zip(&self.scene.maps) {
            for ((cost, _), img) in options.iter_mut().zip(&map.levels) {
                *cost = gpu.cost(img)?;
            }
        }
        let minimum: u64 = curves
            .iter()
            .map(|c| c.iter().map(|p| p.0).min().unwrap())
            .sum();
        let full = vec![0; curves.len()];
        let original = gpu.read(self, &full)?;
        let cheapest = plan::solve(&curves, minimum).ok_or("No minimum plan")?;
        let floor = gpu.read(self, &cheapest)?;
        if floor.delta > original.delta {
            return Err("Inconsistent minimum VRAM reading".into());
        }
        let budget = if interactive {
            budget.clamp(floor.delta, original.delta)
        } else if budget < floor.delta {
            return Err(format!("Minimum measured VRAM is {} bytes", floor.delta).into());
        } else {
            budget
        };
        let mut cap = budget.max(minimum);
        let mut attempts = 0;
        let optimized = loop {
            self.selected = if cap >= original.allocation {
                full.clone()
            } else {
                plan::solve(&curves, cap).ok_or("No feasible texture plan")?
            };
            let reading = if self.selected == full {
                original.clone()
            } else if self.selected == cheapest {
                floor.clone()
            } else {
                gpu.read(self, &self.selected)?
            };
            attempts += 1;
            if reading.delta <= budget {
                break reading;
            }
            // Subtract the observed overrun from the failing allocation, not
            // the cap. Never retry the exact same plan.
            if attempts >= 4 || cap == minimum {
                self.selected = cheapest;
                break floor.clone();
            }
            cap = reading
                .allocation
                .saturating_sub(reading.delta - budget)
                .min(cap - 1)
                .max(minimum);
        };
        let mut report: serde_json::Value = serde_json::from_str(&self.report(budget)?)?;
        report["gpu"] = serde_json::json!({
            "device":gpu.counter.name()?, "driver":nvml.sys_driver_version()?,
            "method":"Vulkan RGBA8 mip chains / NVML process bytes", "original":original,
            "optimized":optimized, "minimum":floor.delta, "attempts":attempts,
        });
        Ok(serde_json::to_string_pretty(&report)?)
    }
}
