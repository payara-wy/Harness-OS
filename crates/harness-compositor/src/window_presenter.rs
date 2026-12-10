//! 嵌套窗口实时交互呈现器（用于 Linux 桌面实时预览与调试 Wayland + Vulkan 1.3 液态玻璃 GUI 套件）
//!
//! - 通过 `winit` + `ash-window` 创建本地 Vulkan Swapchain
//! - 持续轮询内嵌的真实 Wayland 合成器 Socket (`WaylandCompositorServer`)
//! - 将真实鼠标移动、左键点击与键盘事件通过 Wayland `wl_seat` 转发给 Wayland 客户端
//! - 每帧以 Vulkan 1.3 五阶段管线（13-Tap Mip + 单 Draw SDF 玻璃 + Wayland Overlay + 全屏色波）呈现至屏幕

use std::process::Child;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ash::vk;
use raw_window_handle::{HasDisplayHandle, HasWindowHandle};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowId};

use crate::vulkan_engine::{Atmosphere, VulkanGlassEngine};
use crate::wayland_server::{DeferredWlBufferRelease, WaylandCompositorServer};
use smithay_liquid_glass::GlassRuntimeConfig;

struct FrameSlot {
    image_available: vk::Semaphore,
    render_finished: vk::Semaphore,
    in_flight: vk::Fence,
    cmd_buf: vk::CommandBuffer,
    /// 当前槽位在途 GPU 命令缓冲引用的零拷贝 DMA-BUF 释放令牌：
    /// 仅当下一轮 `wait_for_fences(&[slot.in_flight])` 完成后清空，保证 GPU 读完才发送 `wl_buffer.release()`！
    held_dmabuf_releases: Vec<Arc<DeferredWlBufferRelease>>,
}

struct SwapchainState {
    surface_loader: ash::khr::surface::Instance,
    swapchain_loader: ash::khr::swapchain::Device,
    surface: vk::SurfaceKHR,
    surface_format: vk::SurfaceFormatKHR,
    extent: vk::Extent2D,
    swapchain: vk::SwapchainKHR,
    images: Vec<vk::Image>,
    views: Vec<vk::ImageView>,
    images_in_flight: Vec<vk::Fence>,
    cmd_pool: vk::CommandPool,
    frame_slots: Vec<FrameSlot>,
    current_slot: usize,
    present_mode: vk::PresentModeKHR,
    needs_recreate: bool,
}

struct InteractiveApp {
    width: u32,
    height: u32,
    atmosphere: Atmosphere,
    runtime_cfg: GlassRuntimeConfig,
    wl_server: WaylandCompositorServer,
    child_client: Option<Child>,
    window: Option<Arc<Window>>,
    engine: Option<VulkanGlassEngine>,
    swapchain: Option<SwapchainState>,
    last_frame: Instant,
}

struct BuiltSwapchain {
    swapchain: vk::SwapchainKHR,
    images: Vec<vk::Image>,
    views: Vec<vk::ImageView>,
    extent: vk::Extent2D,
    present_mode: vk::PresentModeKHR,
}

impl InteractiveApp {
    unsafe fn create_swapchain_objects(
        engine: &VulkanGlassEngine,
        surface_loader: &ash::khr::surface::Instance,
        swapchain_loader: &ash::khr::swapchain::Device,
        surface: vk::SurfaceKHR,
        chosen_fmt: vk::SurfaceFormatKHR,
        desired_extent: vk::Extent2D,
        old_swapchain: vk::SwapchainKHR,
    ) -> Option<BuiltSwapchain> {
        let caps = surface_loader
            .get_physical_device_surface_capabilities(engine.phys_dev, surface)
            .ok()?;
        let extent = if caps.current_extent.width != u32::MAX && caps.current_extent.height != u32::MAX
        {
            caps.current_extent
        } else {
            vk::Extent2D {
                width: desired_extent
                    .width
                    .clamp(caps.min_image_extent.width, caps.max_image_extent.width),
                height: desired_extent
                    .height
                    .clamp(caps.min_image_extent.height, caps.max_image_extent.height),
            }
        };
        if extent.width == 0 || extent.height == 0 {
            return None;
        }

        let present_modes = surface_loader
            .get_physical_device_surface_present_modes(engine.phys_dev, surface)
            .unwrap_or_else(|_| vec![vk::PresentModeKHR::FIFO]);
        let chosen_present = engine.resolved_cfg.present_mode.pick(&present_modes);

        let frames_in_flight = engine.resolved_cfg.frames_in_flight.clamp(1, 3);
        let desired_images = (caps.min_image_count + 1).max(frames_in_flight as u32);
        let image_count = if caps.max_image_count > 0 {
            desired_images.min(caps.max_image_count)
        } else {
            desired_images.min(4)
        };

        let mut swap_usage = vk::ImageUsageFlags::COLOR_ATTACHMENT;
        if engine.hw_caps.is_software_or_vm
            && chosen_fmt.format == vk::Format::B8G8R8A8_UNORM
            && caps
                .supported_usage_flags
                .contains(vk::ImageUsageFlags::TRANSFER_DST)
        {
            swap_usage |= vk::ImageUsageFlags::TRANSFER_DST;
        }
        let sc_info = vk::SwapchainCreateInfoKHR::default()
            .surface(surface)
            .min_image_count(image_count)
            .image_format(chosen_fmt.format)
            .image_color_space(chosen_fmt.color_space)
            .image_extent(extent)
            .image_array_layers(1)
            .image_usage(swap_usage)
            .image_sharing_mode(vk::SharingMode::EXCLUSIVE)
            .pre_transform(caps.current_transform)
            .composite_alpha(vk::CompositeAlphaFlagsKHR::OPAQUE)
            .present_mode(chosen_present)
            .clipped(true)
            .old_swapchain(old_swapchain);
        let swapchain = swapchain_loader.create_swapchain(&sc_info, None).ok()?;
        let Ok(images) = swapchain_loader.get_swapchain_images(swapchain) else {
            swapchain_loader.destroy_swapchain(swapchain, None);
            return None;
        };
        let mut views = Vec::with_capacity(images.len());
        for &img in &images {
            let Ok(v) = engine.device.create_image_view(
                &vk::ImageViewCreateInfo::default()
                    .image(img)
                    .view_type(vk::ImageViewType::TYPE_2D)
                    .format(chosen_fmt.format)
                    .subresource_range(vk::ImageSubresourceRange {
                        aspect_mask: vk::ImageAspectFlags::COLOR,
                        base_mip_level: 0,
                        level_count: 1,
                        base_array_layer: 0,
                        layer_count: 1,
                    }),
                None,
            ) else {
                for created in views {
                    engine.device.destroy_image_view(created, None);
                }
                swapchain_loader.destroy_swapchain(swapchain, None);
                return None;
            };
            views.push(v);
        }
        Some(BuiltSwapchain {
            swapchain,
            images,
            views,
            extent,
            present_mode: chosen_present,
        })
    }

    fn init_vulkan_window(&mut self, event_loop: &ActiveEventLoop) {
        let attrs = Window::default_attributes()
            .with_title("Liquid Glass Kit — Wayland + Vulkan 1.3 21-Component Gallery")
            .with_inner_size(LogicalSize::new(self.width, self.height))
            .with_resizable(false);
        let window = Arc::new(event_loop.create_window(attrs).expect("create winit window"));

        let display_handle = window.display_handle().expect("display_handle").as_raw();
        let window_handle = window.window_handle().expect("window_handle").as_raw();
        let required_exts =
            ash_window::enumerate_required_extensions(display_handle).expect("vulkan window exts");

        unsafe {
            // 先创建 Instance + Surface 并探测真实支持的 Swapchain 色彩格式，再构建匹配格式的 Dynamic Rendering 管线
            let (entry, instance) = VulkanGlassEngine::create_vulkan_instance(required_exts);
            let (phys_dev, queue_family_idx, props) =
                VulkanGlassEngine::pick_vulkan_13_physical_device(&instance);

            let surface_loader = ash::khr::surface::Instance::new(&entry, &instance);
            let surface = ash_window::create_surface(
                &entry,
                &instance,
                display_handle,
                window_handle,
                None,
            )
            .expect("create VkSurfaceKHR");

            let formats = surface_loader
                .get_physical_device_surface_formats(phys_dev, surface)
                .expect("surface formats");
            let chosen_fmt = formats
                .iter()
                .copied()
                .find(|f| f.format == vk::Format::B8G8R8A8_UNORM)
                .or_else(|| {
                    formats
                        .iter()
                        .copied()
                        .find(|f| f.format == vk::Format::R8G8B8A8_UNORM)
                })
                .unwrap_or(formats[0]);

            let engine = VulkanGlassEngine::new_with_instance_and_format(
                entry,
                instance,
                phys_dev,
                queue_family_idx,
                props,
                self.width,
                self.height,
                self.atmosphere,
                true,
                chosen_fmt.format,
                &self.runtime_cfg,
            );

            let swapchain_loader = ash::khr::swapchain::Device::new(&engine.instance, &engine.device);
            let desired_extent = vk::Extent2D {
                width: self.width,
                height: self.height,
            };
            let BuiltSwapchain {
                swapchain,
                images,
                views,
                extent,
                present_mode: chosen_present,
            } = Self::create_swapchain_objects(
                &engine,
                &surface_loader,
                &swapchain_loader,
                surface,
                chosen_fmt,
                desired_extent,
                vk::SwapchainKHR::null(),
            )
            .expect("create initial swapchain");

            let frames_in_flight = engine.resolved_cfg.frames_in_flight.clamp(1, 3);
            let cmd_pool = engine
                .device
                .create_command_pool(
                    &vk::CommandPoolCreateInfo::default()
                        .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER)
                        .queue_family_index(engine.queue_family_idx),
                    None,
                )
                .expect("create presenter cmd_pool");
            let cmd_bufs = engine
                .device
                .allocate_command_buffers(
                    &vk::CommandBufferAllocateInfo::default()
                        .command_pool(cmd_pool)
                        .level(vk::CommandBufferLevel::PRIMARY)
                        .command_buffer_count(frames_in_flight as u32),
                )
                .expect("allocate presenter cmd_bufs");

            let sem_info = vk::SemaphoreCreateInfo::default();
            let fence_info = vk::FenceCreateInfo::default().flags(vk::FenceCreateFlags::SIGNALED);
            let mut frame_slots = Vec::with_capacity(frames_in_flight);
            for cmd_buf in cmd_bufs {
                frame_slots.push(FrameSlot {
                    image_available: engine.device.create_semaphore(&sem_info, None).unwrap(),
                    render_finished: engine.device.create_semaphore(&sem_info, None).unwrap(),
                    in_flight: engine.device.create_fence(&fence_info, None).unwrap(),
                    cmd_buf,
                    held_dmabuf_releases: Vec::with_capacity(2),
                });
            }
            let images_in_flight = vec![vk::Fence::null(); images.len()];

            println!("=== Liquid Glass Kit · Wayland + Vulkan 1.3 Interactive Window ===");
            println!("Wayland Socket : {}", self.wl_server.socket_path.display());
            println!("Vulkan Device  : {}", engine.device_name);
            println!(
                "Swapchain      : {}x{} format={:?} present={:?}",
                extent.width, extent.height, chosen_fmt.format, chosen_present
            );
            println!(
                "Runtime Profile: {:?} (frames_in_flight={}, half_mip={}, partial_mip={})",
                engine.resolved_cfg.effective_profile,
                frames_in_flight,
                engine.resolved_cfg.use_half_mip,
                engine.resolved_cfg.partial_damage_mip
            );
            println!("快捷键         : [1/2/3] 切换光场氛围 | [ESC] 退出");

            self.window = Some(window);
            self.engine = Some(engine);
            self.swapchain = Some(SwapchainState {
                surface_loader,
                swapchain_loader,
                surface,
                surface_format: chosen_fmt,
                extent,
                swapchain,
                images,
                views,
                images_in_flight,
                cmd_pool,
                frame_slots,
                current_slot: 0,
                present_mode: chosen_present,
                needs_recreate: false,
            });
        }
    }

    fn recreate_swapchain(&mut self) -> bool {
        let (Some(engine), Some(sc)) = (self.engine.as_ref(), self.swapchain.as_mut()) else {
            return false;
        };
        let desired = self
            .window
            .as_ref()
            .map(|w| {
                let sz = w.inner_size();
                vk::Extent2D {
                    width: sz.width,
                    height: sz.height,
                }
            })
            .unwrap_or(sc.extent);
        if desired.width == 0 || desired.height == 0 {
            return false;
        }
        unsafe {
            let _ = engine.device.device_wait_idle();
            // 设备已完全空闲，安全释放所有槽位上挂起的 DMA-BUF 令牌
            for slot in &mut sc.frame_slots {
                slot.held_dmabuf_releases.clear();
            }
            let old_swapchain = sc.swapchain;
            let Some(built) = Self::create_swapchain_objects(
                engine,
                &sc.surface_loader,
                &sc.swapchain_loader,
                sc.surface,
                sc.surface_format,
                desired,
                old_swapchain,
            ) else {
                return false;
            };
            for v in sc.views.drain(..) {
                engine.device.destroy_image_view(v, None);
            }
            sc.swapchain_loader.destroy_swapchain(old_swapchain, None);
            sc.swapchain = built.swapchain;
            sc.images = built.images;
            sc.views = built.views;
            sc.extent = built.extent;
            sc.present_mode = built.present_mode;
            sc.images_in_flight = vec![vk::Fence::null(); sc.images.len()];
            sc.needs_recreate = false;
        }
        let _ = self.wl_server.display.flush_clients();
        true
    }

    fn render_present(&mut self) {
        let _ = self.wl_server.poll_once();
        if self.swapchain.as_ref().is_some_and(|sc| sc.needs_recreate) && !self.recreate_swapchain()
        {
            return;
        }
        let (Some(engine), Some(sc)) = (self.engine.as_mut(), self.swapchain.as_mut()) else {
            return;
        };
        if sc.extent.width == 0 || sc.extent.height == 0 {
            return;
        }

        let frame = self.wl_server.state.latest_frame.clone();
        let slot_idx = sc.current_slot;
        let slot_in_flight = sc.frame_slots[slot_idx].in_flight;
        let slot_img_avail = sc.frame_slots[slot_idx].image_available;
        let slot_render_done = sc.frame_slots[slot_idx].render_finished;
        let slot_cmd = sc.frame_slots[slot_idx].cmd_buf;

        let mut trigger_recreate = false;
        unsafe {
            if slot_in_flight == vk::Fence::null() {
                sc.needs_recreate = true;
                return;
            }
            if engine
                .device
                .wait_for_fences(&[slot_in_flight], true, u64::MAX)
                .is_err()
            {
                return;
            }
            // 当前槽位的上一轮 GPU 提交已彻底完成：安全释放该槽位持有的 DMA-BUF wl_buffer.release() 令牌
            sc.frame_slots[slot_idx].held_dmabuf_releases.clear();

            let (img_idx, suboptimal_acquire) = match sc.swapchain_loader.acquire_next_image(
                sc.swapchain,
                u64::MAX,
                slot_img_avail,
                vk::Fence::null(),
            ) {
                Ok(pair) => pair,
                Err(vk::Result::ERROR_OUT_OF_DATE_KHR) => {
                    sc.needs_recreate = true;
                    return;
                }
                Err(_) => return,
            };
            if suboptimal_acquire {
                trigger_recreate = true;
            }
            let img_i = img_idx as usize;
            // 若该 Swapchain 图像仍被更早槽位引用，先等待其 Fence（标准三缓冲防冲突）
            if sc.images_in_flight[img_i] != vk::Fence::null()
                && sc.images_in_flight[img_i] != slot_in_flight
            {
                let _ = engine
                    .device
                    .wait_for_fences(&[sc.images_in_flight[img_i]], true, u64::MAX);
            }

            if engine
                .device
                .reset_command_buffer(slot_cmd, vk::CommandBufferResetFlags::empty())
                .is_err()
            {
                sc.needs_recreate = true;
                return;
            }
            if engine
                .device
                .begin_command_buffer(
                    slot_cmd,
                    &vk::CommandBufferBeginInfo::default()
                        .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
                )
                .is_err()
            {
                sc.needs_recreate = true;
                return;
            }

            let default_sweep = smithay_liquid_glass::SweepWaveParams::default();
            let mut pending_releases: Vec<Arc<crate::wayland_server::DeferredWlBufferRelease>> =
                Vec::with_capacity(2);
            let (
                instances,
                u_seq,
                u_pixels,
                u_dmabuf,
                u_dmg,
                o_buf_seq,
                mut pixels,
                o_dmg,
                sweep,
                o_dmabuf,
            ) = match &frame {
                Some(f) => {
                    if let Some(rel) = &f.overlay_dmabuf_release {
                        pending_releases.push(Arc::clone(rel));
                    }
                    if let Some(rel) = &f.underlay_dmabuf_release {
                        pending_releases.push(Arc::clone(rel));
                    }
                    (
                        f.glass_instances.as_slice(),
                        f.underlay_seq,
                        f.underlay_bgra.as_deref().map(|v| v.as_slice()),
                        f.underlay_dmabuf.as_deref(),
                        f.underlay_damage.as_slice(),
                        f.overlay_buffer_seq,
                        if f.bgra_pixels.is_empty() {
                            None
                        } else {
                            Some(f.bgra_pixels.as_slice())
                        },
                        f.overlay_damage.as_slice(),
                        &f.sweep,
                        f.overlay_dmabuf.as_deref(),
                    )
                }
                None => (
                    &[][..],
                    0,
                    None,
                    None,
                    &[][..],
                    0,
                    None,
                    &[][..],
                    &default_sweep,
                    None,
                ),
            };
            if let Some(dmabuf) = o_dmabuf {
                // 按独立 overlay_buffer_seq 复用已导入的 DMA-BUF（纯玻璃动画帧零重新导入，零 device_wait_idle 停顿！）
                if engine.try_bind_overlay_dmabuf_slot(slot_cmd, slot_idx, dmabuf, o_buf_seq) {
                    pixels = None;
                }
            }
            let ptr_pos = self.wl_server.state.pointer_pos;
            let light_mix = if self.wl_server.state.pointer_active {
                1.0
            } else {
                0.35
            };
            let _ = engine.record_composite_to_target_slot_full(
                slot_cmd,
                slot_idx,
                sc.images[img_i],
                sc.views[img_i],
                sc.extent,
                vk::ImageLayout::PRESENT_SRC_KHR,
                instances,
                u_seq,
                u_pixels,
                u_dmabuf,
                u_dmg,
                o_buf_seq,
                pixels,
                o_dmg,
                sweep,
                ptr_pos,
                light_mix,
            );
            if engine.device.end_command_buffer(slot_cmd).is_err() {
                sc.needs_recreate = true;
                return;
            }

            // 仅在 CommandBuffer 完整录制成功后、queue_submit 紧前重置 Fence，防止早退导致永久死锁！
            if engine.device.reset_fences(&[slot_in_flight]).is_err() {
                sc.needs_recreate = true;
                return;
            }

            let wait_sems = [slot_img_avail];
            let exact_extent_match =
                sc.extent.width == engine.width && sc.extent.height == engine.height;
            let wait_stages = [if engine.hw_caps.is_software_or_vm
                && engine.color_format == vk::Format::B8G8R8A8_UNORM
                && exact_extent_match
            {
                vk::PipelineStageFlags::TRANSFER | vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT
            } else {
                vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT
            }];
            let signal_sems = [slot_render_done];
            let cmds = [slot_cmd];
            let submit = [vk::SubmitInfo::default()
                .wait_semaphores(&wait_sems)
                .wait_dst_stage_mask(&wait_stages)
                .command_buffers(&cmds)
                .signal_semaphores(&signal_sems)];
            if engine
                .device
                .queue_submit(engine.queue, &submit, slot_in_flight)
                .is_err()
            {
                // queue_submit 失败时 slot_in_flight 已处于 Unsignaled：立即销毁并重建 Signaled Fence，防止下次轮转死锁
                engine.device.destroy_fence(slot_in_flight, None);
                sc.frame_slots[slot_idx].in_flight = vk::Fence::null();
                if let Ok(fresh_fence) = engine.device.create_fence(
                    &vk::FenceCreateInfo::default().flags(vk::FenceCreateFlags::SIGNALED),
                    None,
                ) {
                    sc.frame_slots[slot_idx].in_flight = fresh_fence;
                }
                sc.needs_recreate = true;
                return;
            }
            sc.images_in_flight[img_i] = slot_in_flight;
            sc.frame_slots[slot_idx]
                .held_dmabuf_releases
                .extend(pending_releases);

            let swapchains = [sc.swapchain];
            let indices = [img_idx];
            let present = vk::PresentInfoKHR::default()
                .wait_semaphores(&signal_sems)
                .swapchains(&swapchains)
                .image_indices(&indices);
            match sc.swapchain_loader.queue_present(engine.queue, &present) {
                Ok(true)
                | Err(vk::Result::ERROR_OUT_OF_DATE_KHR)
                | Err(vk::Result::SUBOPTIMAL_KHR) => {
                    trigger_recreate = true;
                }
                Ok(false) => {}
                Err(_) => {
                    trigger_recreate = true;
                }
            }
            sc.current_slot = (slot_idx + 1) % sc.frame_slots.len();
            if trigger_recreate {
                sc.needs_recreate = true;
            }
        }

        self.wl_server.state.notify_frame_presented();
        let _ = self.wl_server.display.flush_clients();
        if trigger_recreate {
            let _ = self.recreate_swapchain();
        }
    }
}

impl ApplicationHandler for InteractiveApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_none() {
            self.init_vulkan_window(event_loop);
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                if let Some(sc) = self.swapchain.as_mut() {
                    sc.needs_recreate = true;
                }
                let _ = self.recreate_swapchain();
            }
            WindowEvent::CursorMoved { position, .. } => {
                let (phys_w, phys_h) = self
                    .swapchain
                    .as_ref()
                    .filter(|sc| sc.extent.width > 0 && sc.extent.height > 0)
                    .map(|sc| (sc.extent.width, sc.extent.height))
                    .or_else(|| {
                        self.window.as_ref().map(|w| {
                            let s = w.inner_size();
                            (s.width, s.height)
                        })
                    })
                    .filter(|&(w, h)| w > 0 && h > 0)
                    .unwrap_or((self.width, self.height));
                let (lx, ly) = map_physical_cursor_to_logical(
                    position.x,
                    position.y,
                    self.width,
                    self.height,
                    phys_w,
                    phys_h,
                );
                self.wl_server.state.send_pointer_motion(lx, ly);
                let _ = self.wl_server.display.flush_clients();
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let code = match button {
                    MouseButton::Left => 0x110,   // BTN_LEFT
                    MouseButton::Right => 0x111,  // BTN_RIGHT
                    MouseButton::Middle => 0x112, // BTN_MIDDLE
                    _ => return,
                };
                self.wl_server
                    .state
                    .send_pointer_button(code, state == ElementState::Pressed);
                let _ = self.wl_server.display.flush_clients();
            }
            WindowEvent::KeyboardInput { event, .. } => {
                let pressed = event.state == ElementState::Pressed;
                if let PhysicalKey::Code(code) = event.physical_key {
                    let is_gallery_or_studio = matches!(
                        self.atmosphere,
                        Atmosphere::GalleryLight
                            | Atmosphere::GalleryDark
                            | Atmosphere::ShowcaseStudio
                    );
                    if pressed {
                        match code {
                            KeyCode::Escape => {
                                event_loop.exit();
                                return;
                            }
                            KeyCode::Digit1 if !is_gallery_or_studio => {
                                self.atmosphere = Atmosphere::Glacier;
                                if let Some(e) = self.engine.as_mut() {
                                    unsafe {
                                        let _ = e.device.device_wait_idle();
                                        e.update_backdrop(Atmosphere::Glacier, 0.0);
                                    }
                                }
                            }
                            KeyCode::Digit2 if !is_gallery_or_studio => {
                                self.atmosphere = Atmosphere::Alabaster;
                                if let Some(e) = self.engine.as_mut() {
                                    unsafe {
                                        let _ = e.device.device_wait_idle();
                                        e.update_backdrop(Atmosphere::Alabaster, 0.0);
                                    }
                                }
                            }
                            KeyCode::Digit3 if !is_gallery_or_studio => {
                                self.atmosphere = Atmosphere::Obsidian;
                                if let Some(e) = self.engine.as_mut() {
                                    unsafe {
                                        let _ = e.device.device_wait_idle();
                                        e.update_backdrop(Atmosphere::Obsidian, 0.0);
                                    }
                                }
                            }
                            KeyCode::Digit4 if !is_gallery_or_studio => {
                                self.atmosphere = Atmosphere::GalleryLight;
                                if let Some(e) = self.engine.as_mut() {
                                    unsafe {
                                        let _ = e.device.device_wait_idle();
                                        e.update_backdrop(Atmosphere::GalleryLight, 0.0);
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                    let evdev = match code {
                        KeyCode::Enter => 28,
                        KeyCode::Digit1 => 2,
                        KeyCode::Digit2 => 3,
                        KeyCode::Digit3 => 4,
                        KeyCode::Digit4 => 5,
                        KeyCode::KeyR => 19,
                        KeyCode::Space => 57,
                        KeyCode::Tab => 15,
                        KeyCode::ArrowUp => 103,
                        KeyCode::ArrowLeft => 105,
                        KeyCode::ArrowRight => 106,
                        KeyCode::ArrowDown => 108,
                        _ => 0,
                    };
                    if evdev != 0 {
                        self.wl_server.state.send_key(evdev, pressed);
                        let _ = self.wl_server.display.flush_clients();
                    }
                }
            }
            WindowEvent::RedrawRequested => {
                self.render_present();
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let now = Instant::now();
        // 高刷真机 (MAILBOX / 多帧并发) 放开至 240Hz 轮询（由 Swapchain 硬件自然限速），软渲保守 60Hz
        let interval_ms = match self.swapchain.as_ref() {
            Some(sc) if sc.present_mode == vk::PresentModeKHR::MAILBOX && sc.frame_slots.len() >= 2 => 4,
            _ => 16,
        };
        if now.duration_since(self.last_frame) >= Duration::from_millis(interval_ms) {
            self.last_frame = now;
            if let Some(w) = &self.window {
                w.request_redraw();
            }
        }
        event_loop.set_control_flow(ControlFlow::WaitUntil(
            now + Duration::from_millis((interval_ms / 2).max(2)),
        ));
    }
}

impl Drop for InteractiveApp {
    fn drop(&mut self) {
        if let Some(mut child) = self.child_client.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let (Some(engine), Some(sc)) = (self.engine.as_ref(), self.swapchain.take()) {
            unsafe {
                let _ = engine.device.device_wait_idle();
                engine.device.destroy_command_pool(sc.cmd_pool, None);
                for slot in sc.frame_slots {
                    if slot.in_flight != vk::Fence::null() {
                        engine.device.destroy_fence(slot.in_flight, None);
                    }
                    engine.device.destroy_semaphore(slot.render_finished, None);
                    engine.device.destroy_semaphore(slot.image_available, None);
                }
                for v in sc.views {
                    engine.device.destroy_image_view(v, None);
                }
                sc.swapchain_loader.destroy_swapchain(sc.swapchain, None);
                sc.surface_loader.destroy_surface(sc.surface, None);
            }
        }
    }
}

/// 将 winit 物理窗口像素坐标按当前 Swapchain 物理尺寸重映射回合成器逻辑尺寸（防止平铺缩放/HiDPI 下点击与追光偏移）
pub(crate) fn map_physical_cursor_to_logical(
    pos_x: f64,
    pos_y: f64,
    logical_w: u32,
    logical_h: u32,
    physical_w: u32,
    physical_h: u32,
) -> (f64, f64) {
    let sx = logical_w.max(1) as f64 / physical_w.max(1) as f64;
    let sy = logical_h.max(1) as f64 / physical_h.max(1) as f64;
    (pos_x * sx, pos_y * sy)
}

pub fn run_interactive_window(
    wl_server: WaylandCompositorServer,
    width: u32,
    height: u32,
    atmosphere: Atmosphere,
    runtime_cfg: GlassRuntimeConfig,
    child_client: Option<Child>,
) {
    let event_loop = EventLoop::new().expect("create winit event loop");
    let mut app = InteractiveApp {
        width,
        height,
        atmosphere,
        runtime_cfg,
        wl_server,
        child_client,
        window: None,
        engine: None,
        swapchain: None,
        last_frame: Instant::now(),
    };
    event_loop.run_app(&mut app).expect("run interactive window");
}

#[cfg(test)]
mod tests {
    use super::map_physical_cursor_to_logical;

    #[test]
    fn cursor_mapping_scales_physical_swapchain_extent_to_logical_compositor_coords() {
        // 1:1 无缩放
        let (x1, y1) = map_physical_cursor_to_logical(720.0, 450.0, 1440, 900, 1440, 900);
        assert!((x1 - 720.0).abs() < 1e-6 && (y1 - 450.0).abs() < 1e-6);

        // HiDPI 2x 放大（Swapchain = 2880x1800，逻辑 = 1440x900）
        let (x2, y2) = map_physical_cursor_to_logical(1440.0, 900.0, 1440, 900, 2880, 1800);
        assert!((x2 - 720.0).abs() < 1e-6 && (y2 - 450.0).abs() < 1e-6);

        // 平铺 WM 压缩窗口（Swapchain = 720x600，逻辑 = 1440x900）
        let (x3, y3) = map_physical_cursor_to_logical(360.0, 300.0, 1440, 900, 720, 600);
        assert!((x3 - 720.0).abs() < 1e-6 && (y3 - 450.0).abs() < 1e-6);
    }
}
