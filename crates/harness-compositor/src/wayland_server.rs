use std::os::unix::io::OwnedFd;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use harness_glass_protocol::server::{z_glass_shell_v1, z_glass_surface_v1};
use harness_glass_protocol::unpack_rgba8;
use memmap2::Mmap;
use smithay_liquid_glass::{
    expanded_glass_damage, GlassDroplet, GlassInstance, GlassMaterial, GlassMorphBlob, GlassStyle,
    GlassSurfaceState, PendingGlassPanel, PhysicalRect, SweepWaveParams,
};
use wayland_protocols::wp::linux_dmabuf::zv1::server::{
    zwp_linux_buffer_params_v1, zwp_linux_dmabuf_v1,
};
use wayland_server::backend::{ClientData, ClientId, DisconnectReason};
use wayland_server::protocol::{
    wl_buffer, wl_callback, wl_compositor, wl_keyboard, wl_output, wl_pointer, wl_region, wl_seat,
    wl_shm, wl_shm_pool, wl_surface,
};
use wayland_server::{
    Client, DataInit, Dispatch, Display, DisplayHandle, GlobalDispatch, ListeningSocket, New,
    Resource, WEnum,
};

use crate::dmabuf::{
    drm_fourcc_to_vk_format, DmaBufBufferData, DmaBufPlane, ADVERTISED_DMABUF_FORMATS,
};

#[derive(Debug, Default)]
struct HarnessClientData;

impl ClientData for HarnessClientData {
    fn initialized(&self, _client_id: ClientId) {}
    fn disconnected(&self, _client_id: ClientId, _reason: DisconnectReason) {}
}

/// 映射到合成器地址空间的 `wl_shm_pool` 共享内存
pub struct ShmPoolData {
    inner: Mutex<ShmPoolInner>,
}

struct ShmPoolInner {
    fd: OwnedFd,
    mmap: Mmap,
    size: usize,
}

impl ShmPoolData {
    fn new(fd: OwnedFd, size: usize) -> std::io::Result<Self> {
        let mmap = unsafe { Mmap::map(&fd)? };
        Ok(Self {
            inner: Mutex::new(ShmPoolInner { fd, mmap, size }),
        })
    }

    fn resize(&self, new_size: usize) {
        let mut guard = self.inner.lock().unwrap();
        guard.size = new_size;
        if let Ok(new_map) = unsafe { Mmap::map(&guard.fd) } {
            guard.mmap = new_map;
        }
    }

    fn copy_pixels_into(
        &self,
        offset: usize,
        stride: usize,
        width: usize,
        height: usize,
        mut out: Vec<u8>,
    ) -> Option<Vec<u8>> {
        let guard = self.inner.lock().unwrap();
        let needed = offset.checked_add(stride.checked_mul(height)?)?;
        if needed > guard.mmap.len() {
            return None;
        }
        let row_bytes = width * 4;
        let total = row_bytes * height;
        out.resize(total, 0);
        if stride == row_bytes {
            out.copy_from_slice(&guard.mmap[offset..offset + total]);
        } else {
            for y in 0..height {
                let src_start = offset + y * stride;
                let dst_start = y * row_bytes;
                out[dst_start..dst_start + row_bytes]
                    .copy_from_slice(&guard.mmap[src_start..src_start + row_bytes]);
            }
        }
        Some(out)
    }
}

/// 可复用像素缓冲池（内存换流畅度：避免每帧分配/释放 5.2MB–10.4MB 堆内存）
struct PixelBufferPool {
    spare: Vec<Vec<u8>>,
    max_entries: usize,
}

impl PixelBufferPool {
    fn new(max_entries: usize) -> Self {
        Self {
            spare: Vec::with_capacity(max_entries),
            max_entries,
        }
    }

    fn take(&mut self, capacity_hint: usize) -> Vec<u8> {
        self.spare
            .pop()
            .unwrap_or_else(|| Vec::with_capacity(capacity_hint))
    }

    fn recycle_arc(&mut self, arc: Arc<Vec<u8>>) {
        if self.spare.len() >= self.max_entries {
            return;
        }
        if let Ok(buf) = Arc::try_unwrap(arc) {
            self.spare.push(buf);
        }
    }
}

pub struct ShmBufferData {
    pool: Arc<ShmPoolData>,
    offset: usize,
    width: u32,
    height: u32,
    stride: usize,
    format: wl_shm::Format,
}

/// 统一的 Wayland `wl_buffer` 后端：同时支持零拷贝 `zwp_linux_dmabuf_v1` 与池化 `wl_shm` 回退
pub enum WaylandBufferData {
    Shm(ShmBufferData),
    DmaBuf(Arc<DmaBufBufferData>),
}

/// `zwp_linux_buffer_params_v1` 临时参数收集状态
#[derive(Default)]
pub struct DmaBufParamsState {
    planes: Mutex<Vec<DmaBufPlane>>,
    used: AtomicBool,
}

/// 绑定在 `wl_surface` 上的双缓冲状态：
/// - 若通过 `z_glass_shell_v1.get_glass_surface` 绑定了玻璃角色，则作为「玻璃 + 前景 UI 覆盖层」
/// - 若未绑定玻璃角色，则作为「底层可折射内容层（Underlay）」，先合入 Backdrop 再经 13-Tap Mip 金字塔被液态玻璃物理折射
pub struct SurfaceUserData {
    pub glass: Arc<GlassSurfaceState>,
    pub has_glass_role: AtomicBool,
    pending: Mutex<PendingSurfaceState>,
}

#[derive(Default)]
struct PendingSurfaceState {
    buffer: Option<wl_buffer::WlBuffer>,
    callbacks: Vec<wl_callback::WlCallback>,
    buffer_damage: Vec<PhysicalRect>,
}

pub struct GlassSurfaceUserData {
    pub glass: Arc<GlassSurfaceState>,
}

/// 已原子提交的一帧 Wayland Surface 数据（支持 `zwp_linux_dmabuf_v1` 零拷贝句柄与 `Arc<Vec<u8>>` 池化 `wl_shm` 零深拷贝传递）
#[derive(Clone)]
pub struct CommittedFrame {
    pub commit_seq: u64,
    pub width: u32,
    pub height: u32,
    /// 前景覆盖层 BGRA8 Premultiplied Alpha 像素（`wl_shm` 路径，零拷贝共享引用）
    pub bgra_pixels: Arc<Vec<u8>>,
    /// 可选前景零拷贝 DMA-BUF 缓冲区（真机 GPU 通过 `zwp_linux_dmabuf_v1` 提交时非空）
    pub overlay_dmabuf: Option<Arc<DmaBufBufferData>>,
    /// 客户端通过 `wl_surface.damage_buffer` 提交的前景脏矩形列表
    pub overlay_damage: Vec<PhysicalRect>,
    /// 可选底层可折射层序列号（0 = 无底层表面）
    pub underlay_seq: u64,
    /// 可选底层可折射层 BGRA8 Premultiplied Alpha 像素（位于液态玻璃下方，零拷贝共享引用）
    pub underlay_bgra: Option<Arc<Vec<u8>>>,
    /// 可选底层零拷贝 DMA-BUF 缓冲区
    pub underlay_dmabuf: Option<Arc<DmaBufBufferData>>,
    /// 客户端通过 `wl_surface.damage_buffer` 提交的底层脏矩形列表
    pub underlay_damage: Vec<PhysicalRect>,
    pub glass_instances: Vec<GlassInstance>,
    pub sweep: SweepWaveParams,
    pub damage_rects: Vec<PhysicalRect>,
}

pub struct CompositorState {
    pub output_width: u32,
    pub output_height: u32,
    pub output_scale: f32,
    pub start_time: Instant,
    pub commit_seq: u64,
    pub underlay_seq: u64,
    pub underlay_bgra: Option<Arc<Vec<u8>>>,
    pub underlay_dmabuf: Option<Arc<DmaBufBufferData>>,
    pub underlay_damage: Vec<PhysicalRect>,
    pub latest_frame: Option<CommittedFrame>,
    pub active_surface: Option<wl_surface::WlSurface>,
    pub pointers: Vec<(wl_pointer::WlPointer, bool)>,
    pub keyboards: Vec<(wl_keyboard::WlKeyboard, bool)>,
    pub pointer_pos: [f32; 2],
    pub pointer_active: bool,
    pending_frame_callbacks: Vec<wl_callback::WlCallback>,
    last_committed_buffer: Option<wl_buffer::WlBuffer>,
    last_underlay_buffer: Option<wl_buffer::WlBuffer>,
    pixel_pool: PixelBufferPool,
    serial_counter: u32,
}

impl CompositorState {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            output_width: width,
            output_height: height,
            output_scale: 1.0,
            start_time: Instant::now(),
            commit_seq: 0,
            underlay_seq: 0,
            underlay_bgra: None,
            underlay_dmabuf: None,
            underlay_damage: Vec::new(),
            latest_frame: None,
            active_surface: None,
            pointers: Vec::new(),
            keyboards: Vec::new(),
            pointer_pos: [width as f32 * 0.5, height as f32 * 0.3],
            pointer_active: false,
            pending_frame_callbacks: Vec::new(),
            last_committed_buffer: None,
            last_underlay_buffer: None,
            pixel_pool: PixelBufferPool::new(4),
            serial_counter: 1,
        }
    }

    fn next_serial(&mut self) -> u32 {
        let s = self.serial_counter;
        self.serial_counter = self.serial_counter.wrapping_add(1);
        s
    }

    fn timestamp_ms(&self) -> u32 {
        self.start_time.elapsed().as_millis() as u32
    }

    /// 通知 Wayland 客户端本帧已呈现，触发下一帧调度
    pub fn notify_frame_presented(&mut self) {
        let ts = self.timestamp_ms();
        for cb in self.pending_frame_callbacks.drain(..) {
            if cb.is_alive() {
                cb.done(ts);
            }
        }
    }

    fn set_active_surface(&mut self, surface: &wl_surface::WlSurface) {
        let changed = self.active_surface.as_ref() != Some(surface);
        if changed {
            self.active_surface = Some(surface.clone());
            for (_, entered) in &mut self.pointers {
                *entered = false;
            }
            for (_, entered) in &mut self.keyboards {
                *entered = false;
            }
        }
    }

    pub fn send_pointer_motion(&mut self, x: f64, y: f64) {
        self.pointer_pos = [x as f32, y as f32];
        self.pointer_active = true;
        let Some(surface) = self.active_surface.clone() else {
            return;
        };
        if !surface.is_alive() {
            self.active_surface = None;
            return;
        }
        self.pointers.retain(|(p, _)| p.is_alive());
        let ts = self.timestamp_ms();
        let serial = self.next_serial();
        let target_client = surface.client();
        for (ptr, entered) in &mut self.pointers {
            if ptr.client() != target_client {
                continue;
            }
            if !*entered {
                ptr.enter(serial, &surface, x, y);
                *entered = true;
            }
            ptr.motion(ts, x, y);
            if ptr.version() >= 5 {
                ptr.frame();
            }
        }
    }

    pub fn send_pointer_button(&mut self, linux_button: u32, pressed: bool) {
        let Some(surface) = self.active_surface.clone() else {
            return;
        };
        if !surface.is_alive() {
            self.active_surface = None;
            return;
        }
        self.pointers.retain(|(p, _)| p.is_alive());
        let ts = self.timestamp_ms();
        let serial = self.next_serial();
        let state = if pressed {
            wl_pointer::ButtonState::Pressed
        } else {
            wl_pointer::ButtonState::Released
        };
        let target_client = surface.client();
        for (ptr, _) in &self.pointers {
            if ptr.client() != target_client {
                continue;
            }
            ptr.button(serial, ts, linux_button, state);
            if ptr.version() >= 5 {
                ptr.frame();
            }
        }
    }

    pub fn send_key(&mut self, evdev_key: u32, pressed: bool) {
        let Some(surface) = self.active_surface.clone() else {
            return;
        };
        if !surface.is_alive() {
            self.active_surface = None;
            return;
        }
        self.keyboards.retain(|(k, _)| k.is_alive());
        let ts = self.timestamp_ms();
        let serial = self.next_serial();
        let state = if pressed {
            wl_keyboard::KeyState::Pressed
        } else {
            wl_keyboard::KeyState::Released
        };
        let target_client = surface.client();
        for (kb, entered) in &mut self.keyboards {
            if kb.client() != target_client {
                continue;
            }
            if !*entered {
                kb.enter(serial, &surface, Vec::new());
                *entered = true;
            }
            kb.key(serial, ts, evdev_key, state);
        }
    }
}

// ---------- wl_compositor & wl_surface & wl_region ----------

impl GlobalDispatch<wl_compositor::WlCompositor, ()> for CompositorState {
    fn bind(
        _state: &mut Self,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: New<wl_compositor::WlCompositor>,
        _global_data: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<wl_compositor::WlCompositor, ()> for CompositorState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _resource: &wl_compositor::WlCompositor,
        request: wl_compositor::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            wl_compositor::Request::CreateSurface { id } => {
                data_init.init(
                    id,
                    SurfaceUserData {
                        glass: Arc::new(GlassSurfaceState::default()),
                        has_glass_role: AtomicBool::new(false),
                        pending: Mutex::new(PendingSurfaceState::default()),
                    },
                );
            }
            wl_compositor::Request::CreateRegion { id } => {
                data_init.init(id, ());
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_region::WlRegion, ()> for CompositorState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _resource: &wl_region::WlRegion,
        _request: wl_region::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
    }
}

impl Dispatch<wl_callback::WlCallback, ()> for CompositorState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _resource: &wl_callback::WlCallback,
        _request: wl_callback::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
    }
}

impl Dispatch<wl_surface::WlSurface, SurfaceUserData> for CompositorState {
    fn request(
        state: &mut Self,
        _client: &Client,
        resource: &wl_surface::WlSurface,
        request: wl_surface::Request,
        data: &SurfaceUserData,
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            wl_surface::Request::Attach { buffer, .. } => {
                let mut pending = data.pending.lock().unwrap();
                pending.buffer = buffer;
            }
            wl_surface::Request::Frame { callback } => {
                let cb = data_init.init(callback, ());
                let mut pending = data.pending.lock().unwrap();
                pending.callbacks.push(cb);
            }
            wl_surface::Request::Damage {
                x,
                y,
                width,
                height,
            }
            | wl_surface::Request::DamageBuffer {
                x,
                y,
                width,
                height,
            } => {
                if width > 0 && height > 0 {
                    let mut pending = data.pending.lock().unwrap();
                    pending.buffer_damage.push(PhysicalRect {
                        x,
                        y,
                        width,
                        height,
                    });
                }
            }
            wl_surface::Request::Commit => {
                let mut pending = data.pending.lock().unwrap();
                let next_buf = pending.buffer.take();
                let buf_damage = std::mem::take(&mut pending.buffer_damage);
                state.pending_frame_callbacks.append(&mut pending.callbacks);
                drop(pending);

                if !data.has_glass_role.load(Ordering::Relaxed) {
                    // 未绑定 z_glass_surface_v1 的 wl_surface 自动作为「底层可折射内容层（Underlay）」
                    if let Some(buf) = next_buf {
                        match buf.data::<WaylandBufferData>() {
                            Some(WaylandBufferData::Shm(buf_data)) => {
                                let hint = (buf_data.width as usize) * (buf_data.height as usize) * 4;
                                let scratch = state.pixel_pool.take(hint);
                                if let Some(mut pixels) = buf_data.pool.copy_pixels_into(
                                    buf_data.offset,
                                    buf_data.stride,
                                    buf_data.width as usize,
                                    buf_data.height as usize,
                                    scratch,
                                ) {
                                    if buf_data.format == wl_shm::Format::Xrgb8888 {
                                        for px in pixels.as_chunks_mut::<4>().0 {
                                            px[3] = 255;
                                        }
                                    }
                                    let shared = Arc::new(pixels);
                                    state.underlay_seq += 1;
                                    state.underlay_dmabuf = None;
                                    if let Some(old) = state.underlay_bgra.replace(Arc::clone(&shared)) {
                                        state.pixel_pool.recycle_arc(old);
                                    }
                                    state.underlay_damage = buf_damage.clone();
                                    if let Some(existing) = state.latest_frame.as_mut() {
                                        existing.underlay_seq = state.underlay_seq;
                                        existing.underlay_dmabuf = None;
                                        if let Some(old) = existing.underlay_bgra.replace(shared) {
                                            state.pixel_pool.recycle_arc(old);
                                        }
                                        existing.underlay_damage = buf_damage;
                                    }
                                }
                            }
                            Some(WaylandBufferData::DmaBuf(dmabuf)) => {
                                state.underlay_seq += 1;
                                state.underlay_dmabuf = Some(Arc::clone(dmabuf));
                                state.underlay_damage = buf_damage.clone();
                                if let Some(existing) = state.latest_frame.as_mut() {
                                    existing.underlay_seq = state.underlay_seq;
                                    existing.underlay_dmabuf = Some(Arc::clone(dmabuf));
                                    existing.underlay_damage = buf_damage;
                                }
                            }
                            None => {}
                        }
                        if let Some(prev) = state.last_underlay_buffer.replace(buf) {
                            if prev.is_alive() {
                                prev.release();
                            }
                        }
                    }
                    return;
                }

                // 零帧差原子提交：将 z_glass_shell_v1 的 pending 面板、全屏色波与 wl_buffer 像素在同一 commit 切换
                data.glass.commit();

                let mut glass_instances = Vec::new();
                let _gen = data.glass.collect_instances(
                    0.0,
                    0.0,
                    state.output_scale,
                    &mut glass_instances,
                );
                let sweep = data.glass.committed_sweep(0.0, 0.0, state.output_scale);
                let damage_rects = glass_instances
                    .iter()
                    .map(expanded_glass_damage)
                    .collect();

                state.set_active_surface(resource);

                if let Some(buf) = next_buf {
                    match buf.data::<WaylandBufferData>() {
                        Some(WaylandBufferData::Shm(buf_data)) => {
                            let hint = (buf_data.width as usize) * (buf_data.height as usize) * 4;
                            let scratch = state.pixel_pool.take(hint);
                            if let Some(mut pixels) = buf_data.pool.copy_pixels_into(
                                buf_data.offset,
                                buf_data.stride,
                                buf_data.width as usize,
                                buf_data.height as usize,
                                scratch,
                            ) {
                                if buf_data.format == wl_shm::Format::Xrgb8888 {
                                    for px in pixels.as_chunks_mut::<4>().0 {
                                        px[3] = 255;
                                    }
                                }
                                let shared = Arc::new(pixels);
                                state.commit_seq += 1;
                                if let Some(prev_frame) = state.latest_frame.replace(CommittedFrame {
                                    commit_seq: state.commit_seq,
                                    width: buf_data.width,
                                    height: buf_data.height,
                                    bgra_pixels: shared,
                                    overlay_dmabuf: None,
                                    overlay_damage: buf_damage,
                                    underlay_seq: state.underlay_seq,
                                    underlay_bgra: state.underlay_bgra.clone(),
                                    underlay_dmabuf: state.underlay_dmabuf.clone(),
                                    underlay_damage: state.underlay_damage.clone(),
                                    glass_instances,
                                    sweep,
                                    damage_rects,
                                }) {
                                    state.pixel_pool.recycle_arc(prev_frame.bgra_pixels);
                                    if let Some(u) = prev_frame.underlay_bgra {
                                        state.pixel_pool.recycle_arc(u);
                                    }
                                }
                            }
                        }
                        Some(WaylandBufferData::DmaBuf(dmabuf)) => {
                            state.commit_seq += 1;
                            if let Some(prev_frame) = state.latest_frame.replace(CommittedFrame {
                                commit_seq: state.commit_seq,
                                width: dmabuf.width,
                                height: dmabuf.height,
                                bgra_pixels: Arc::new(Vec::new()),
                                overlay_dmabuf: Some(Arc::clone(dmabuf)),
                                overlay_damage: buf_damage,
                                underlay_seq: state.underlay_seq,
                                underlay_bgra: state.underlay_bgra.clone(),
                                underlay_dmabuf: state.underlay_dmabuf.clone(),
                                underlay_damage: state.underlay_damage.clone(),
                                glass_instances,
                                sweep,
                                damage_rects,
                            }) {
                                state.pixel_pool.recycle_arc(prev_frame.bgra_pixels);
                                if let Some(u) = prev_frame.underlay_bgra {
                                    state.pixel_pool.recycle_arc(u);
                                }
                            }
                        }
                        None => {}
                    }
                    if let Some(prev) = state.last_committed_buffer.replace(buf) {
                        if prev.is_alive() {
                            prev.release();
                        }
                    }
                } else if let Some(existing) = state.latest_frame.as_mut() {
                    state.commit_seq += 1;
                    existing.commit_seq = state.commit_seq;
                    existing.overlay_damage = buf_damage;
                    existing.underlay_seq = state.underlay_seq;
                    existing.underlay_bgra = state.underlay_bgra.clone();
                    existing.underlay_dmabuf = state.underlay_dmabuf.clone();
                    existing.underlay_damage = state.underlay_damage.clone();
                    existing.glass_instances = glass_instances;
                    existing.sweep = sweep;
                    existing.damage_rects = damage_rects;
                }
            }
            _ => {}
        }
    }
}

// ---------- wl_shm & wl_shm_pool & wl_buffer ----------

impl GlobalDispatch<wl_shm::WlShm, ()> for CompositorState {
    fn bind(
        _state: &mut Self,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: New<wl_shm::WlShm>,
        _global_data: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        let shm = data_init.init(resource, ());
        shm.format(wl_shm::Format::Argb8888);
        shm.format(wl_shm::Format::Xrgb8888);
    }
}

impl Dispatch<wl_shm::WlShm, ()> for CompositorState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _resource: &wl_shm::WlShm,
        request: wl_shm::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        if let wl_shm::Request::CreatePool { id, fd, size } = request {
            let pool = Arc::new(
                ShmPoolData::new(fd, size.max(1) as usize).expect("mmap client wl_shm_pool"),
            );
            data_init.init(id, pool);
        }
    }
}

impl Dispatch<wl_shm_pool::WlShmPool, Arc<ShmPoolData>> for CompositorState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _resource: &wl_shm_pool::WlShmPool,
        request: wl_shm_pool::Request,
        data: &Arc<ShmPoolData>,
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            wl_shm_pool::Request::CreateBuffer {
                id,
                offset,
                width,
                height,
                stride,
                format,
            } => {
                let fmt = match format {
                    WEnum::Value(f) => f,
                    WEnum::Unknown(_) => wl_shm::Format::Argb8888,
                };
                data_init.init(
                    id,
                    WaylandBufferData::Shm(ShmBufferData {
                        pool: Arc::clone(data),
                        offset: offset.max(0) as usize,
                        width: width.max(1) as u32,
                        height: height.max(1) as u32,
                        stride: stride.max(4) as usize,
                        format: fmt,
                    }),
                );
            }
            wl_shm_pool::Request::Resize { size } => {
                data.resize(size.max(1) as usize);
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_buffer::WlBuffer, WaylandBufferData> for CompositorState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _resource: &wl_buffer::WlBuffer,
        _request: wl_buffer::Request,
        _data: &WaylandBufferData,
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
    }
}

// ---------- zwp_linux_dmabuf_v1 (v3) 零拷贝 GPU 缓冲协议 ----------

impl GlobalDispatch<zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1, ()> for CompositorState {
    fn bind(
        _state: &mut Self,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: New<zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1>,
        _global_data: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        let dmabuf = data_init.init(resource, ());
        for &(fourcc, modifier) in ADVERTISED_DMABUF_FORMATS {
            dmabuf.format(fourcc);
            if dmabuf.version() >= 3 {
                dmabuf.modifier(fourcc, (modifier >> 32) as u32, modifier as u32);
            }
        }
    }
}

impl Dispatch<zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1, ()> for CompositorState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _resource: &zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1,
        request: zwp_linux_dmabuf_v1::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        if let zwp_linux_dmabuf_v1::Request::CreateParams { params_id } = request {
            data_init.init(params_id, DmaBufParamsState::default());
        }
    }
}

impl Dispatch<zwp_linux_buffer_params_v1::ZwpLinuxBufferParamsV1, DmaBufParamsState>
    for CompositorState
{
    fn request(
        _state: &mut Self,
        client: &Client,
        resource: &zwp_linux_buffer_params_v1::ZwpLinuxBufferParamsV1,
        request: zwp_linux_buffer_params_v1::Request,
        data: &DmaBufParamsState,
        dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            zwp_linux_buffer_params_v1::Request::Add {
                fd,
                plane_idx,
                offset,
                stride,
                modifier_hi,
                modifier_lo,
            } => {
                let modifier = ((modifier_hi as u64) << 32) | (modifier_lo as u64);
                let mut planes = data.planes.lock().unwrap();
                planes.push(DmaBufPlane {
                    fd,
                    plane_idx,
                    offset,
                    stride,
                    modifier,
                });
            }
            zwp_linux_buffer_params_v1::Request::Create {
                width,
                height,
                format,
                flags,
            } => {
                if data.used.swap(true, Ordering::AcqRel)
                    || width <= 0
                    || height <= 0
                    || drm_fourcc_to_vk_format(format).is_none()
                {
                    resource.failed();
                    return;
                }
                let planes = std::mem::take(&mut *data.planes.lock().unwrap());
                if planes.is_empty() {
                    resource.failed();
                    return;
                }
                let buf_data = Arc::new(DmaBufBufferData {
                    width: width as u32,
                    height: height as u32,
                    format,
                    flags: flags.into(),
                    planes,
                });
                match client.create_resource::<wl_buffer::WlBuffer, _, CompositorState>(
                    dhandle,
                    1,
                    WaylandBufferData::DmaBuf(buf_data),
                ) {
                    Ok(buf) => resource.created(&buf),
                    Err(_) => resource.failed(),
                }
            }
            zwp_linux_buffer_params_v1::Request::CreateImmed {
                buffer_id,
                width,
                height,
                format,
                flags,
            } => {
                let planes = std::mem::take(&mut *data.planes.lock().unwrap());
                let buf_data = Arc::new(DmaBufBufferData {
                    width: width.max(1) as u32,
                    height: height.max(1) as u32,
                    format,
                    flags: flags.into(),
                    planes,
                });
                data_init.init(buffer_id, WaylandBufferData::DmaBuf(buf_data));
            }
            zwp_linux_buffer_params_v1::Request::Destroy => {}
            _ => {}
        }
    }
}

// ---------- wl_output ----------

impl GlobalDispatch<wl_output::WlOutput, ()> for CompositorState {
    fn bind(
        state: &mut Self,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: New<wl_output::WlOutput>,
        _global_data: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        let out = data_init.init(resource, ());
        out.geometry(
            0,
            0,
            340,
            212,
            wl_output::Subpixel::HorizontalRgb,
            "Liquid Glass Kit".into(),
            "Vulkan 1.3 Direct Display".into(),
            wl_output::Transform::Normal,
        );
        out.mode(
            wl_output::Mode::Current | wl_output::Mode::Preferred,
            state.output_width as i32,
            state.output_height as i32,
            60_000,
        );
        if out.version() >= 2 {
            out.scale(state.output_scale.round().max(1.0) as i32);
            out.done();
        }
    }
}

impl Dispatch<wl_output::WlOutput, ()> for CompositorState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _resource: &wl_output::WlOutput,
        _request: wl_output::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
    }
}

// ---------- wl_seat / wl_pointer / wl_keyboard ----------

impl GlobalDispatch<wl_seat::WlSeat, ()> for CompositorState {
    fn bind(
        _state: &mut Self,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: New<wl_seat::WlSeat>,
        _global_data: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        let seat = data_init.init(resource, ());
        seat.capabilities(wl_seat::Capability::Pointer | wl_seat::Capability::Keyboard);
        if seat.version() >= 2 {
            seat.name("seat0".into());
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for CompositorState {
    fn request(
        state: &mut Self,
        _client: &Client,
        _resource: &wl_seat::WlSeat,
        request: wl_seat::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            wl_seat::Request::GetPointer { id } => {
                let ptr = data_init.init(id, ());
                state.pointers.push((ptr, false));
            }
            wl_seat::Request::GetKeyboard { id } => {
                let kb = data_init.init(id, ());
                state.keyboards.push((kb, false));
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_pointer::WlPointer, ()> for CompositorState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _resource: &wl_pointer::WlPointer,
        _request: wl_pointer::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for CompositorState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _resource: &wl_keyboard::WlKeyboard,
        _request: wl_keyboard::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
    }
}

// ---------- z_glass_shell_v1 & z_glass_surface_v1 ----------

impl GlobalDispatch<z_glass_shell_v1::ZGlassShellV1, ()> for CompositorState {
    fn bind(
        _state: &mut Self,
        _handle: &DisplayHandle,
        _client: &Client,
        resource: New<z_glass_shell_v1::ZGlassShellV1>,
        _global_data: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<z_glass_shell_v1::ZGlassShellV1, ()> for CompositorState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _resource: &z_glass_shell_v1::ZGlassShellV1,
        request: z_glass_shell_v1::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        if let z_glass_shell_v1::Request::GetGlassSurface { id, surface } = request {
            let glass = surface
                .data::<SurfaceUserData>()
                .map(|ud| {
                    ud.has_glass_role.store(true, Ordering::Relaxed);
                    Arc::clone(&ud.glass)
                })
                .unwrap_or_else(|| Arc::new(GlassSurfaceState::default()));
            data_init.init(id, GlassSurfaceUserData { glass });
        }
    }
}

impl Dispatch<z_glass_surface_v1::ZGlassSurfaceV1, GlassSurfaceUserData> for CompositorState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _resource: &z_glass_surface_v1::ZGlassSurfaceV1,
        request: z_glass_surface_v1::Request,
        data: &GlassSurfaceUserData,
        _dhandle: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            z_glass_surface_v1::Request::ClearPanels => {
                data.glass.clear_pending();
            }
            z_glass_surface_v1::Request::AddPanel {
                x,
                y,
                width,
                height,
                corner_radius,
                blur_lod,
                refraction_px,
                rim_width_px,
                tint_rgba8,
                saturation,
                luminance_roll_off,
                shadow_bleed_px,
                shadow_alpha,
            } => {
                let r = corner_radius as f32;
                data.glass.push_pending(PendingGlassPanel {
                    x: x as f32,
                    y: y as f32,
                    width: width as f32,
                    height: height as f32,
                    style: GlassStyle {
                        corner_radii: [r; 4],
                        corner_radius: r,
                        blur_lod: blur_lod as f32,
                        refraction_px: refraction_px as f32,
                        rim_width_px: rim_width_px as f32,
                        tint: unpack_rgba8(tint_rgba8),
                        saturation: saturation as f32,
                        luminance_roll_off: luminance_roll_off as f32,
                        shadow_bleed_px: shadow_bleed_px as f32,
                        shadow_alpha: shadow_alpha as f32,
                        ..Default::default()
                    },
                });
            }
            z_glass_surface_v1::Request::SetLastOptics {
                material_mode,
                dispersion,
                bevel_ratio,
                press_amount,
                light_x,
                light_y,
                light_radius,
                light_strength,
            } => {
                let material = if material_mode == 0 {
                    GlassMaterial::Clear
                } else {
                    GlassMaterial::Tinted
                };
                data.glass.set_last_pending_optics(
                    material,
                    dispersion as f32,
                    bevel_ratio as f32,
                    press_amount as f32,
                    [
                        light_x as f32,
                        light_y as f32,
                        light_radius as f32,
                        light_strength as f32,
                    ],
                );
            }
            z_glass_surface_v1::Request::SetLastCorners {
                r_tl,
                r_tr,
                r_br,
                r_bl,
            } => {
                data.glass
                    .set_last_pending_corners([r_tl as f32, r_tr as f32, r_br as f32, r_bl as f32]);
            }
            z_glass_surface_v1::Request::SetLastLens {
                blur_edge,
                magnification,
                frost_amount,
                inner_shading,
                rim_intensity,
                caustic_strength,
                outline_rgba8,
                outline_width_px,
            } => {
                data.glass.set_last_pending_lens(
                    blur_edge as f32,
                    magnification as f32,
                    frost_amount as f32,
                    inner_shading as f32,
                    rim_intensity as f32,
                    caustic_strength as f32,
                    unpack_rgba8(outline_rgba8),
                    outline_width_px as f32,
                );
            }
            z_glass_surface_v1::Request::SetLastBlob {
                dx,
                dy,
                width,
                height,
                radius,
                melt_k,
                neck_x,
                neck_width,
            } => {
                data.glass.set_last_pending_blob(GlassMorphBlob {
                    dx: dx as f32,
                    dy: dy as f32,
                    width: width as f32,
                    height: height as f32,
                    radius: radius as f32,
                    melt_k: melt_k as f32,
                    neck_x: neck_x as f32,
                    neck_width: neck_width as f32,
                });
            }
            z_glass_surface_v1::Request::AddLastDroplet {
                dx,
                dy,
                radius,
                melt_k,
            } => {
                data.glass.add_last_pending_droplet(GlassDroplet {
                    dx: dx as f32,
                    dy: dy as f32,
                    radius: radius as f32,
                    melt_k: melt_k as f32,
                });
            }
            z_glass_surface_v1::Request::SetLastMotion {
                stretch_x,
                stretch_y,
                glow_amount,
            } => {
                data.glass.set_last_pending_motion(
                    stretch_x as f32,
                    stretch_y as f32,
                    glow_amount as f32,
                );
            }
            z_glass_surface_v1::Request::SetSweepWave {
                active,
                origin_mode,
                origin_x,
                origin_y,
                progress,
                lean,
                color0_rgba8,
                color1_rgba8,
                color2_rgba8,
                color3_rgba8,
            } => {
                data.glass.set_pending_sweep(SweepWaveParams {
                    active: active != 0,
                    origin_mode,
                    origin_px: [origin_x as f32, origin_y as f32],
                    progress: progress as f32,
                    lean: lean as f32,
                    colors: [
                        unpack_rgba8(color0_rgba8),
                        unpack_rgba8(color1_rgba8),
                        unpack_rgba8(color2_rgba8),
                        unpack_rgba8(color3_rgba8),
                    ],
                });
            }
            z_glass_surface_v1::Request::Destroy => {}
            _ => {}
        }
    }
}

/// 封装真实 Wayland Display 与 Unix Socket 监听循环
pub struct WaylandCompositorServer {
    pub display: Display<CompositorState>,
    pub state: CompositorState,
    socket: ListeningSocket,
    pub runtime_dir: PathBuf,
    pub socket_name: String,
    pub socket_path: PathBuf,
}

impl WaylandCompositorServer {
    pub fn start(
        runtime_dir: &Path,
        socket_name: &str,
        width: u32,
        height: u32,
    ) -> std::io::Result<Self> {
        Self::start_with_dmabuf(runtime_dir, socket_name, width, height, false)
    }

    /// 启动 Wayland 合成器监听服务；当 `advertise_dmabuf == true` 时同时广播 `zwp_linux_dmabuf_v1` v3 零拷贝全局对象
    pub fn start_with_dmabuf(
        runtime_dir: &Path,
        socket_name: &str,
        width: u32,
        height: u32,
        advertise_dmabuf: bool,
    ) -> std::io::Result<Self> {
        std::fs::create_dir_all(runtime_dir)?;
        let socket_path = runtime_dir.join(socket_name);
        let _ = std::fs::remove_file(&socket_path);
        let _ = std::fs::remove_file(runtime_dir.join(format!("{socket_name}.lock")));

        let display: Display<CompositorState> =
            Display::new().map_err(|e| std::io::Error::other(e.to_string()))?;
        let dh = display.handle();

        dh.create_global::<CompositorState, wl_compositor::WlCompositor, ()>(4, ());
        dh.create_global::<CompositorState, wl_shm::WlShm, ()>(1, ());
        dh.create_global::<CompositorState, wl_output::WlOutput, ()>(2, ());
        dh.create_global::<CompositorState, wl_seat::WlSeat, ()>(5, ());
        dh.create_global::<CompositorState, z_glass_shell_v1::ZGlassShellV1, ()>(3, ());
        if advertise_dmabuf {
            dh.create_global::<CompositorState, zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1, ()>(3, ());
        }

        let socket = ListeningSocket::bind_absolute(socket_path.clone())
            .map_err(|e| std::io::Error::other(e.to_string()))?;

        Ok(Self {
            display,
            state: CompositorState::new(width, height),
            socket,
            runtime_dir: runtime_dir.to_path_buf(),
            socket_name: socket_name.to_string(),
            socket_path,
        })
    }

    /// 接受新 Wayland 客户端并派发协议请求（非阻塞）
    pub fn poll_once(&mut self) -> std::io::Result<()> {
        let mut dh = self.display.handle();
        while let Some(stream) = self.socket.accept()? {
            dh.insert_client(stream, Arc::new(HarnessClientData))?;
        }
        self.display.dispatch_clients(&mut self.state)?;
        self.display.flush_clients()?;
        Ok(())
    }
}

impl Drop for WaylandCompositorServer {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.socket_path);
    }
}
