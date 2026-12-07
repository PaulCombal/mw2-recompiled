// What the renderer's draw checks share: a pipeline of their own over an R32_UINT target,
// cleared to UNDRAWN, the draws a check records into it, and the target read back. The
// multi-draw check (multi_draw_check.rs) runs at every start; MW2_SUBGROUP_CHECK
// (subgroup_check.rs) in diagnostics builds.
//
// Unsafe by nature: every call is Vulkan's, on the renderer's device, before anything
// else records on it (the recorder starts after); the queue is held under the shared
// pipeline's queue lock for the submission, every object is made and destroyed here,
// and destroyed only after the fence says the GPU is done with it (after a failed wait,
// a lost device, they are left as they are).
#![deny(unsafe_op_in_unsafe_fn)]

use super::QueueLock;
use super::device::Vk;
use super::util::find_memory;
use ash::vk;
use std::ffi::CStr;

/// A target pixel no draw wrote.
pub const UNDRAWN: u32 = u32::MAX;

/// The device a check draws on.
#[derive(Clone, Copy)]
pub struct Device<'a> {
    pub vk: &'a Vk,
    pub queue: vk::Queue,
    pub queue_family: u32,
    pub memory: &'a vk::PhysicalDeviceMemoryProperties,
}

/// What a check draws: its two shaders (the vertex shader hands the record on at the
/// translated shaders' location, the pixel shader writes one u32 at location 0), its
/// target's size, and the 16-bit indices bound for its indexed draws.
pub struct Drawing<'a> {
    pub vertex: &'a [u32],
    pub pixel: &'a [u32],
    pub width: u32,
    pub height: u32,
    pub indices: &'a [u16],
}

/// The target read back, a row after another, and the GPU's time from the submission to
/// the fence.
pub struct Drawn {
    pub texels: Vec<u32>,
    pub milliseconds: f64,
}

#[derive(Default)]
struct Objects {
    pool: vk::CommandPool,
    command: vk::CommandBuffer,
    fence: vk::Fence,
    layout: vk::PipelineLayout,
    pipeline: vk::Pipeline,
    image: vk::Image,
    image_memory: vk::DeviceMemory,
    view: vk::ImageView,
    readback: vk::Buffer,
    readback_memory: vk::DeviceMemory,
    indices: vk::Buffer,
    indices_memory: vk::DeviceMemory,
    // Submitted and not seen done: the wait failed (a lost device), so nothing is destroyed.
    in_flight: bool,
}

impl Objects {
    /// # Safety
    /// `vk` made them; the GPU is done with them.
    unsafe fn destroy(&self, vk: &Vk) {
        // SAFETY: the caller's; each is null or made here.
        unsafe {
            if self.pipeline != vk::Pipeline::null() {
                vk.destroy_pipeline(self.pipeline);
            }
            if self.layout != vk::PipelineLayout::null() {
                vk.destroy_pipeline_layout(self.layout);
            }
            if self.view != vk::ImageView::null() {
                vk.destroy_image_view(self.view);
            }
            if self.image != vk::Image::null() {
                vk.destroy_image(self.image);
            }
            for buffer in [self.readback, self.indices] {
                if buffer != vk::Buffer::null() {
                    vk.destroy_buffer(buffer);
                }
            }
            for memory in [self.image_memory, self.readback_memory, self.indices_memory] {
                if memory != vk::DeviceMemory::null() {
                    vk.free_memory(memory);
                }
            }
            if self.fence != vk::Fence::null() {
                vk.destroy_fence(self.fence);
            }
            if self.pool != vk::CommandPool::null() {
                vk.destroy_command_pool(self.pool);
            }
        }
    }
}

/// Draws `drawing`, with `record` recording the draws inside the rendering instance (the
/// pipeline, the index buffer, the viewport and the scissor over the whole target set),
/// and reads the target back; Err names what could not be made or done.
///
/// # Safety
/// `device.vk` is the renderer's live device, with `queue` of `queue_family`; nothing else
/// records on the device yet. `record` records only draws, of no more indices than
/// `drawing.indices` holds, and may bind the index buffer it is handed again, at another
/// offset or as 32-bit indices.
pub unsafe fn draw(
    device: Device,
    drawing: &Drawing,
    record: impl FnOnce(&Vk, vk::CommandBuffer, vk::Buffer),
) -> Result<Drawn, &'static CStr> {
    let mut objects = Objects::default();
    // SAFETY: the caller's.
    let drawn = unsafe { draw_with(device, drawing, record, &mut objects) };
    if !objects.in_flight {
        // SAFETY: draw_with waited for its fence before it returned, or submitted nothing.
        unsafe { objects.destroy(device.vk) };
    }
    drawn
}

/// # Safety
/// draw's.
unsafe fn draw_with(
    device: Device,
    drawing: &Drawing,
    record: impl FnOnce(&Vk, vk::CommandBuffer, vk::Buffer),
    o: &mut Objects,
) -> Result<Drawn, &'static CStr> {
    let Device { vk, queue, queue_family, memory } = device;
    let (width, height) = (drawing.width, drawing.height);
    let ok = |result: vk::Result, what: &'static CStr| if result == vk::Result::SUCCESS { Ok(()) } else { Err(what) };
    // The indices as vkCmdUpdateBuffer takes them: a multiple of 4 bytes, at most 65536.
    let mut index_bytes: Vec<u8> = drawing.indices.iter().flat_map(|index| index.to_le_bytes()).collect();
    index_bytes.resize(index_bytes.len().next_multiple_of(4).max(4), 0);
    if index_bytes.len() > 65536 {
        return Err(c"indices");
    }

    // SAFETY (every call below): the caller's device; each structure lives across its call.
    unsafe {
        let pool = vk::CommandPoolCreateInfo { queue_family_index: queue_family, ..Default::default() };
        ok(vk.create_command_pool(&pool, &mut o.pool), c"command pool")?;
        let allocate = vk::CommandBufferAllocateInfo {
            command_pool: o.pool,
            level: vk::CommandBufferLevel::PRIMARY,
            command_buffer_count: 1,
            ..Default::default()
        };
        ok(vk.allocate_command_buffers(&allocate, std::slice::from_mut(&mut o.command)), c"command buffer")?;
        ok(vk.create_fence(&vk::FenceCreateInfo::default(), &mut o.fence), c"fence")?;

        // The attachment, R32_UINT (every device draws into it), and where it is read back.
        let image = vk::ImageCreateInfo {
            image_type: vk::ImageType::TYPE_2D,
            format: vk::Format::R32_UINT,
            extent: vk::Extent3D { width, height, depth: 1 },
            mip_levels: 1,
            array_layers: 1,
            samples: vk::SampleCountFlags::TYPE_1,
            tiling: vk::ImageTiling::OPTIMAL,
            usage: vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::TRANSFER_SRC,
            sharing_mode: vk::SharingMode::EXCLUSIVE,
            initial_layout: vk::ImageLayout::UNDEFINED,
            ..Default::default()
        };
        ok(vk.create_image(&image, &mut o.image), c"image")?;
        let needs = vk.get_image_memory_requirements(o.image);
        o.image_memory = allocate_memory(vk, memory, needs, vk::MemoryPropertyFlags::DEVICE_LOCAL)?;
        ok(vk.bind_image_memory(o.image, o.image_memory, 0), c"image memory")?;
        let colour = vk::ImageSubresourceRange {
            aspect_mask: vk::ImageAspectFlags::COLOR,
            level_count: 1,
            layer_count: 1,
            ..Default::default()
        };
        let view = vk::ImageViewCreateInfo {
            image: o.image,
            view_type: vk::ImageViewType::TYPE_2D,
            format: vk::Format::R32_UINT,
            subresource_range: colour,
            ..Default::default()
        };
        ok(vk.create_image_view(&view, &mut o.view), c"image view")?;
        let bytes = u64::from(width) * u64::from(height) * 4;
        o.readback = make_buffer(vk, bytes, vk::BufferUsageFlags::TRANSFER_DST)?;
        let needs = vk.get_buffer_memory_requirements(o.readback);
        // Coherent, so the host reads what the copy wrote once the fence is signalled.
        o.readback_memory = allocate_memory(
            vk,
            memory,
            needs,
            vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
        )?;
        ok(vk.bind_buffer_memory(o.readback, o.readback_memory, 0), c"readback memory")?;
        o.indices = make_buffer(
            vk,
            index_bytes.len() as u64,
            vk::BufferUsageFlags::INDEX_BUFFER | vk::BufferUsageFlags::TRANSFER_DST,
        )?;
        let needs = vk.get_buffer_memory_requirements(o.indices);
        o.indices_memory = allocate_memory(vk, memory, needs, vk::MemoryPropertyFlags::DEVICE_LOCAL)?;
        ok(vk.bind_buffer_memory(o.indices, o.indices_memory, 0), c"index memory")?;

        o.pipeline = make_pipeline(vk, drawing.vertex, drawing.pixel, &mut o.layout)?;

        let begin =
            vk::CommandBufferBeginInfo { flags: vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT, ..Default::default() };
        let c = o.command;
        ok(vk.begin_command_buffer(c, &begin), c"command buffer begin")?;
        vk.cmd_update_buffer(c, o.indices, 0, &index_bytes);
        let index_ready = vk::BufferMemoryBarrier {
            src_access_mask: vk::AccessFlags::TRANSFER_WRITE,
            dst_access_mask: vk::AccessFlags::INDEX_READ,
            src_queue_family_index: vk::QUEUE_FAMILY_IGNORED,
            dst_queue_family_index: vk::QUEUE_FAMILY_IGNORED,
            buffer: o.indices,
            offset: 0,
            size: vk::WHOLE_SIZE,
            ..Default::default()
        };
        let to_attachment = vk::ImageMemoryBarrier {
            src_access_mask: vk::AccessFlags::empty(),
            dst_access_mask: vk::AccessFlags::COLOR_ATTACHMENT_WRITE,
            old_layout: vk::ImageLayout::UNDEFINED,
            new_layout: vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
            src_queue_family_index: vk::QUEUE_FAMILY_IGNORED,
            dst_queue_family_index: vk::QUEUE_FAMILY_IGNORED,
            image: o.image,
            subresource_range: colour,
            ..Default::default()
        };
        vk.cmd_pipeline_barrier(
            c,
            vk::PipelineStageFlags::TRANSFER | vk::PipelineStageFlags::TOP_OF_PIPE,
            vk::PipelineStageFlags::VERTEX_INPUT | vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT,
            vk::DependencyFlags::empty(),
            &[],
            &[index_ready],
            &[to_attachment],
        );

        let attachment = vk::RenderingAttachmentInfo {
            image_view: o.view,
            image_layout: vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
            load_op: vk::AttachmentLoadOp::CLEAR,
            store_op: vk::AttachmentStoreOp::STORE,
            clear_value: vk::ClearValue { color: vk::ClearColorValue { uint32: [UNDRAWN; 4] } },
            ..Default::default()
        };
        let area = vk::Rect2D { offset: vk::Offset2D::default(), extent: vk::Extent2D { width, height } };
        let rendering = vk::RenderingInfo {
            render_area: area,
            layer_count: 1,
            color_attachment_count: 1,
            p_color_attachments: &attachment,
            ..Default::default()
        };
        vk.cmd_begin_rendering(c, &rendering);
        vk.cmd_bind_pipeline(c, vk::PipelineBindPoint::GRAPHICS, o.pipeline);
        let viewport =
            vk::Viewport { x: 0.0, y: 0.0, width: width as f32, height: height as f32, min_depth: 0.0, max_depth: 1.0 };
        vk.cmd_set_viewport(c, 0, &[viewport]);
        vk.cmd_set_scissor(c, 0, &[area]);
        vk.cmd_bind_index_buffer(c, o.indices, 0, vk::IndexType::UINT16);
        record(vk, c, o.indices);
        vk.cmd_end_rendering(c);

        let to_copy = vk::ImageMemoryBarrier {
            src_access_mask: vk::AccessFlags::COLOR_ATTACHMENT_WRITE,
            dst_access_mask: vk::AccessFlags::TRANSFER_READ,
            old_layout: vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
            new_layout: vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
            ..to_attachment
        };
        vk.cmd_pipeline_barrier(
            c,
            vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT,
            vk::PipelineStageFlags::TRANSFER,
            vk::DependencyFlags::empty(),
            &[],
            &[],
            &[to_copy],
        );
        let region = vk::BufferImageCopy {
            image_subresource: vk::ImageSubresourceLayers {
                aspect_mask: vk::ImageAspectFlags::COLOR,
                mip_level: 0,
                base_array_layer: 0,
                layer_count: 1,
            },
            image_extent: vk::Extent3D { width, height, depth: 1 },
            ..Default::default()
        };
        vk.cmd_copy_image_to_buffer(c, o.image, vk::ImageLayout::TRANSFER_SRC_OPTIMAL, o.readback, &[region]);
        let to_host = vk::BufferMemoryBarrier {
            src_access_mask: vk::AccessFlags::TRANSFER_WRITE,
            dst_access_mask: vk::AccessFlags::HOST_READ,
            buffer: o.readback,
            ..index_ready
        };
        vk.cmd_pipeline_barrier(
            c,
            vk::PipelineStageFlags::TRANSFER,
            vk::PipelineStageFlags::HOST,
            vk::DependencyFlags::empty(),
            &[],
            &[to_host],
            &[],
        );
        ok(vk.end_command_buffer(c), c"command buffer end")?;

        let submit = vk::SubmitInfo { command_buffer_count: 1, p_command_buffers: &c, ..Default::default() };
        let started = std::time::Instant::now();
        {
            let _queue = QueueLock::hold();
            ok(vk.queue_submit(queue, &[submit], o.fence), c"submission")?;
        }
        o.in_flight = true;
        ok(vk.wait_for_fences(&[o.fence], true, u64::MAX), c"the wait for the GPU")?;
        o.in_flight = false;
        let milliseconds = started.elapsed().as_secs_f64() * 1000.0;

        let mut mapped = std::ptr::null_mut();
        ok(vk.map_memory(o.readback_memory, 0, bytes, &mut mapped), c"readback map")?;
        // SAFETY: the mapping holds `bytes` bytes, which the copy wrote and the fence made
        // visible (coherent memory); nothing writes them while they are read.
        let texels = std::slice::from_raw_parts(mapped.cast::<u32>(), (bytes / 4) as usize).to_vec();
        vk.unmap_memory(o.readback_memory);
        Ok(Drawn { texels, milliseconds })
    }
}

/// # Safety
/// `vk` is a live device.
unsafe fn make_buffer(vk: &Vk, size: u64, usage: vk::BufferUsageFlags) -> Result<vk::Buffer, &'static CStr> {
    let info = vk::BufferCreateInfo { size, usage, sharing_mode: vk::SharingMode::EXCLUSIVE, ..Default::default() };
    let mut buffer = vk::Buffer::null();
    // SAFETY: the caller's.
    if unsafe { vk.create_buffer(&info, &mut buffer) } != vk::Result::SUCCESS {
        return Err(c"buffer");
    }
    Ok(buffer)
}

/// # Safety
/// `vk` is a live device of `memory`'s physical device.
unsafe fn allocate_memory(
    vk: &Vk,
    memory: &vk::PhysicalDeviceMemoryProperties,
    needs: vk::MemoryRequirements,
    want: vk::MemoryPropertyFlags,
) -> Result<vk::DeviceMemory, &'static CStr> {
    let kind = find_memory(memory, needs.memory_type_bits, want);
    if kind == u32::MAX {
        return Err(c"memory type");
    }
    let info = vk::MemoryAllocateInfo { allocation_size: needs.size, memory_type_index: kind, ..Default::default() };
    let mut out = vk::DeviceMemory::null();
    // SAFETY: the caller's.
    if unsafe { vk.allocate_memory(&info, &mut out) } != vk::Result::SUCCESS {
        return Err(c"memory");
    }
    Ok(out)
}

/// The check's pipeline (an R32_UINT attachment, no blending, no culling, the viewport and
/// scissor dynamic) and its empty layout.
///
/// # Safety
/// `vk` is a live device.
unsafe fn make_pipeline(
    vk: &Vk,
    vertex_words: &[u32],
    pixel_words: &[u32],
    layout: &mut vk::PipelineLayout,
) -> Result<vk::Pipeline, &'static CStr> {
    // SAFETY (every call): the caller's; each structure lives across its call.
    unsafe {
        if vk.create_pipeline_layout(&vk::PipelineLayoutCreateInfo::default(), layout) != vk::Result::SUCCESS {
            return Err(c"pipeline layout");
        }
        let mut modules = [vk::ShaderModule::null(); 2];
        for (module, words) in modules.iter_mut().zip([vertex_words, pixel_words]) {
            let info =
                vk::ShaderModuleCreateInfo { code_size: words.len() * 4, p_code: words.as_ptr(), ..Default::default() };
            let _ = vk.create_shader_module(&info, module);
        }
        let stages: [vk::PipelineShaderStageCreateInfo; 2] =
            std::array::from_fn(|i| vk::PipelineShaderStageCreateInfo {
                stage: if i != 0 { vk::ShaderStageFlags::FRAGMENT } else { vk::ShaderStageFlags::VERTEX },
                module: modules[i],
                p_name: c"main".as_ptr(),
                ..Default::default()
            });
        let input = vk::PipelineVertexInputStateCreateInfo::default();
        let assembly = vk::PipelineInputAssemblyStateCreateInfo {
            topology: vk::PrimitiveTopology::TRIANGLE_LIST,
            ..Default::default()
        };
        let viewport =
            vk::PipelineViewportStateCreateInfo { viewport_count: 1, scissor_count: 1, ..Default::default() };
        let raster = vk::PipelineRasterizationStateCreateInfo {
            polygon_mode: vk::PolygonMode::FILL,
            cull_mode: vk::CullModeFlags::NONE,
            line_width: 1.0,
            ..Default::default()
        };
        let multisample = vk::PipelineMultisampleStateCreateInfo {
            rasterization_samples: vk::SampleCountFlags::TYPE_1,
            ..Default::default()
        };
        let depth = vk::PipelineDepthStencilStateCreateInfo::default();
        let blend_attachment = vk::PipelineColorBlendAttachmentState {
            color_write_mask: vk::ColorComponentFlags::R,
            ..Default::default()
        };
        let blend = vk::PipelineColorBlendStateCreateInfo {
            attachment_count: 1,
            p_attachments: &blend_attachment,
            ..Default::default()
        };
        let dynamics = [vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR];
        let dynamic = vk::PipelineDynamicStateCreateInfo {
            dynamic_state_count: 2,
            p_dynamic_states: dynamics.as_ptr(),
            ..Default::default()
        };
        let format = vk::Format::R32_UINT;
        let rendering = vk::PipelineRenderingCreateInfo {
            color_attachment_count: 1,
            p_color_attachment_formats: &format,
            ..Default::default()
        };
        let info = vk::GraphicsPipelineCreateInfo {
            p_next: (&rendering as *const vk::PipelineRenderingCreateInfo).cast(),
            stage_count: 2,
            p_stages: stages.as_ptr(),
            p_vertex_input_state: &input,
            p_input_assembly_state: &assembly,
            p_viewport_state: &viewport,
            p_rasterization_state: &raster,
            p_multisample_state: &multisample,
            p_depth_stencil_state: &depth,
            p_color_blend_state: &blend,
            p_dynamic_state: &dynamic,
            layout: *layout,
            ..Default::default()
        };
        let mut made = [vk::Pipeline::null()];
        let made_ok = modules.iter().all(|&module| module != vk::ShaderModule::null())
            && vk.create_graphics_pipelines(vk::PipelineCache::null(), &[info], &mut made) == vk::Result::SUCCESS;
        for module in modules {
            if module != vk::ShaderModule::null() {
                vk.destroy_shader_module(module);
            }
        }
        if !made_ok {
            return Err(c"pipeline");
        }
        Ok(made[0])
    }
}
