use std::os::unix::io::{AsRawFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Once};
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

/// Wayland 客户端缓冲区与挂起队列硬上限（防异常/恶意客户端触发 OOM DoS 或整数溢出）
const MAX_BUFFER_DIM: usize = 16_384;
const MAX_SHM_POOL_SIZE: usize = 512 * 1024 * 1024;
const MAX_PENDING_DAMAGE_RECTS: usize = 64;
const MAX_PENDING_CALLBACKS: usize = 64;
const MAX_GLOBAL_FRAME_CALLBACKS: usize = 128;
const MAX_DMABUF_PLANES: usize = 4;

#[inline]
fn lock_or_recover<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// ---------- 异步信号安全 SHM SIGBUS 守卫（对齐 Weston / Smithay wayland::shm） ----------

struct SigbusSlot {
    base: AtomicUsize,
    end: AtomicUsize,
    tripped: AtomicBool,
}

impl SigbusSlot {
    const fn new() -> Self {
        Self {
            base: AtomicUsize::new(0),
            end: AtomicUsize::new(0),
            tripped: AtomicBool::new(false),
        }
    }
}

// 采用 `const` 初始化的线程局部槽位（参考 Weston / Smithay 设计）：
// 1. SIGBUS 内存缺页信号按 POSIX 规范同步投递至触发访问的当前线程，O(1) 命中且无全局锁竞争；
// 2. 彻底消除固定 32 槽位耗尽误杀健康 SHM 池的风险，支持任意线程并发与嵌套守卫。
thread_local! {
    static TLS_SIGBUS: SigbusSlot = const { SigbusSlot::new() };
}
static SIGBUS_INIT: Once = Once::new();

extern "C" fn shm_sigbus_handler(
    sig: libc::c_int,
    info: *mut libc::siginfo_t,
    _ucontext: *mut libc::c_void,
) {
    let fault_addr = if info.is_null() {
        0
    } else {
        unsafe { (*info).si_addr() as usize }
    };
    let handled = TLS_SIGBUS
        .try_with(|slot| {
            let base = slot.base.load(Ordering::Acquire);
            let end = slot.end.load(Ordering::Acquire);
            if base != 0 && fault_addr >= base && fault_addr < end {
                slot.tripped.store(true, Ordering::Release);
                unsafe {
                    // 以匿名只读零页原地覆盖被截断的映射区间，确保当前与后续读取不再二次触发 SIGBUS
                    libc::mmap(
                        base as *mut libc::c_void,
                        end - base,
                        libc::PROT_READ,
                        libc::MAP_PRIVATE | libc::MAP_FIXED | libc::MAP_ANONYMOUS,
                        -1,
                        0,
                    );
                }
                true
            } else {
                false
            }
        })
        .unwrap_or(false);
    if handled {
        return;
    }
    // 非 SHM 映射区触发的真实 SIGBUS：恢复默认处理器并重新触发，绝不掩盖合成器自身内存缺陷
    unsafe {
        let mut dfl: libc::sigaction = std::mem::zeroed();
        dfl.sa_sigaction = libc::SIG_DFL;
        libc::sigemptyset(&mut dfl.sa_mask);
        libc::sigaction(sig, &dfl, std::ptr::null_mut());
        libc::raise(sig);
    }
}

fn ensure_sigbus_handler_installed() {
    SIGBUS_INIT.call_once(|| unsafe {
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = shm_sigbus_handler as *const () as usize;
        sa.sa_flags = libc::SA_SIGINFO;
        libc::sigemptyset(&mut sa.sa_mask);
        libc::sigaction(libc::SIGBUS, &sa, std::ptr::null_mut());
    });
}

fn page_aligned_len(len: usize) -> usize {
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) }.max(4096) as usize;
    let rem = len % page;
    if rem == 0 {
        len.max(page)
    } else {
        len.saturating_add(page - rem)
    }
}

/// 在线程局部 `SIGBUS` 守卫保护下读取共享内存切片；若客户端中途 `ftruncate` 截断导致 `SIGBUS`，返回 `Err(())` 而不终止合成器。
fn with_sigbus_guard<R>(base: *const u8, len: usize, f: impl FnOnce() -> R) -> Result<R, ()> {
    ensure_sigbus_handler_installed();
    let start = base as usize;
    let end = start.saturating_add(page_aligned_len(len));

    let (prev_base, prev_end, prev_tripped) = TLS_SIGBUS.with(|slot| {
        let pb = slot.base.load(Ordering::Acquire);
        let pe = slot.end.load(Ordering::Acquire);
        let pt = slot.tripped.load(Ordering::Acquire);
        slot.tripped.store(false, Ordering::Release);
        slot.end.store(end, Ordering::Release);
        slot.base.store(start, Ordering::Release);
        (pb, pe, pt)
    });

    struct TlsSlotRestore {
        prev_base: usize,
        prev_end: usize,
        prev_tripped: bool,
    }
    impl Drop for TlsSlotRestore {
        fn drop(&mut self) {
            let _ = TLS_SIGBUS.try_with(|slot| {
                slot.base.store(self.prev_base, Ordering::Release);
                slot.end.store(self.prev_end, Ordering::Release);
                slot.tripped.store(self.prev_tripped, Ordering::Release);
            });
        }
    }
    let _restore = TlsSlotRestore {
        prev_base,
        prev_end,
        prev_tripped,
    };

    let result = f();
    let tripped = TLS_SIGBUS.with(|slot| slot.tripped.load(Ordering::Acquire));
    if tripped {
        Err(())
    } else {
        Ok(result)
    }
}

fn fd_file_len(fd: &OwnedFd) -> std::io::Result<usize> {
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::fstat(fd.as_raw_fd(), &mut st) };
    if rc != 0 {
        return Err(std::io::Error::last_os_error());
    }
    if st.st_size < 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "negative shm fd size",
        ));
    }
    usize::try_from(st.st_size).map_err(|_| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "shm fd size overflow")
    })
}

fn fd_has_seal_shrink(fd: &OwnedFd) -> bool {
    let seals = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GET_SEALS) };
    seals >= 0 && (seals & libc::F_SEAL_SHRINK) != 0
}

#[derive(Debug, Default)]
struct HarnessClientData;

impl ClientData for HarnessClientData {
    fn initialized(&self, _client_id: ClientId) {}
    fn disconnected(&self, _client_id: ClientId, _reason: DisconnectReason) {}
}

/// 映射到合成器地址空间的 `wl_shm_pool` 共享内存（具备 `fstat` 校验、`F_SEAL_SHRINK` 快速路径与 `SIGBUS` 截断防护）
pub struct ShmPoolData {
    inner: Mutex<Option<ShmPoolInner>>,
    shm_resource: Option<wl_shm::WlShm>,
}

struct ShmPoolInner {
    fd: OwnedFd,
    mmap: Mmap,
    size: usize,
    sealed_shrink: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShmCopyError {
    InvalidBounds,
    TruncatedSigbus,
}

impl ShmPoolData {
    fn invalid() -> Self {
        Self {
            inner: Mutex::new(None),
            shm_resource: None,
        }
    }

    #[cfg(test)]
    fn new(fd: OwnedFd, size: usize) -> std::io::Result<Self> {
        Self::new_with_shm(fd, size, None)
    }

    fn new_with_shm(
        fd: OwnedFd,
        size: usize,
        shm_resource: Option<wl_shm::WlShm>,
    ) -> std::io::Result<Self> {
        if size == 0 || size > MAX_SHM_POOL_SIZE {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "invalid wl_shm_pool size",
            ));
        }
        let file_len = fd_file_len(&fd)?;
        if file_len < size {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                format!("shm fd length {file_len} < requested pool size {size}"),
            ));
        }
        let sealed_shrink = fd_has_seal_shrink(&fd);
        let mmap = unsafe { memmap2::MmapOptions::new().len(size).map(&fd)? };
        Ok(Self {
            inner: Mutex::new(Some(ShmPoolInner {
                fd,
                mmap,
                size,
                sealed_shrink,
            })),
            shm_resource,
        })
    }

    /// 按 Wayland 协议规范在对应的 `wl_shm` 对象上回报 `wl_shm::Error`（避免在 `wl_surface` 上误发 `wl_shm` 错误码导致枚举错乱）
    fn post_shm_error(&self, err: wl_shm::Error, msg: &str) {
        if let Some(shm) = &self.shm_resource {
            if shm.is_alive() {
                shm.post_error(err, msg);
                return;
            }
        }
        eprintln!("[harness-compositor] wl_shm error ({err:?}, shm resource already destroyed): {msg}");
    }

    fn logical_size(&self) -> usize {
        lock_or_recover(&self.inner)
            .as_ref()
            .map(|g| g.size.min(g.mmap.len()))
            .unwrap_or(0)
    }

    fn resize(&self, new_size: usize) -> Result<(), &'static str> {
        let mut opt = lock_or_recover(&self.inner);
        let Some(guard) = opt.as_mut() else {
            return Err("invalid shm pool");
        };
        if new_size < guard.size || new_size > MAX_SHM_POOL_SIZE {
            return Err("wl_shm_pool.resize cannot shrink or exceed max pool size");
        }
        let file_len = fd_file_len(&guard.fd).map_err(|_| "fstat failed during wl_shm_pool.resize")?;
        if file_len < new_size {
            return Err("backing fd smaller than requested wl_shm_pool.resize");
        }
        let new_map = unsafe {
            memmap2::MmapOptions::new()
                .len(new_size)
                .map(&guard.fd)
                .map_err(|_| "mmap failed during wl_shm_pool.resize")?
        };
        guard.size = new_size;
        guard.mmap = new_map;
        guard.sealed_shrink = fd_has_seal_shrink(&guard.fd);
        Ok(())
    }

    fn copy_pixels_into(
        &self,
        offset: usize,
        stride: usize,
        width: usize,
        height: usize,
        mut out: Vec<u8>,
    ) -> Result<Vec<u8>, ShmCopyError> {
        if width == 0 || height == 0 || width > MAX_BUFFER_DIM || height > MAX_BUFFER_DIM {
            return Err(ShmCopyError::InvalidBounds);
        }
        let row_bytes = width.checked_mul(4).ok_or(ShmCopyError::InvalidBounds)?;
        if stride < row_bytes {
            return Err(ShmCopyError::InvalidBounds);
        }
        let total = row_bytes
            .checked_mul(height)
            .ok_or(ShmCopyError::InvalidBounds)?;
        let last_row_off = height
            .checked_sub(1)
            .and_then(|h| h.checked_mul(stride))
            .ok_or(ShmCopyError::InvalidBounds)?;
        let last_byte = offset
            .checked_add(last_row_off)
            .and_then(|v| v.checked_add(row_bytes))
            .ok_or(ShmCopyError::InvalidBounds)?;

        let mut opt = lock_or_recover(&self.inner);
        let Some(guard) = opt.as_ref() else {
            return Err(ShmCopyError::InvalidBounds);
        };
        let effective_len = guard.mmap.len().min(guard.size);
        if last_byte > effective_len {
            return Err(ShmCopyError::InvalidBounds);
        }

        out.resize(total, 0);
        let mut do_copy = || {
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
        };

        if guard.sealed_shrink {
            do_copy();
            Ok(out)
        } else {
            match with_sigbus_guard(guard.mmap.as_ptr(), guard.mmap.len(), do_copy) {
                Ok(()) => Ok(out),
                Err(()) => {
                    // 客户端在映射后截断了底层文件：永久废止该 SHM 池并返回错误而非崩溃合成器
                    *opt = None;
                    Err(ShmCopyError::TruncatedSigbus)
                }
            }
        }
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

/// 延迟释放零拷贝 DMA-BUF `wl_buffer` 的 RAII 句柄：
/// 仅当该缓冲区既已被新帧替换、且所有引用它的 Vulkan `FrameSlot` GPU Fence 均已完成时，才在 `Drop` 中向客户端发送 `wl_buffer.release()`，
/// 彻底根除 GPU 仍在采样显存时客户端覆写缓冲区的读写竞争！
pub struct DeferredWlBufferRelease {
    buffer: wl_buffer::WlBuffer,
}

impl DeferredWlBufferRelease {
    pub fn new(buffer: wl_buffer::WlBuffer) -> Self {
        Self { buffer }
    }
}

impl Drop for DeferredWlBufferRelease {
    fn drop(&mut self) {
        if self.buffer.is_alive() {
            self.buffer.release();
        }
    }
}

/// 统一的 Wayland `wl_buffer` 后端：同时支持零拷贝 `zwp_linux_dmabuf_v1` 与池化 `wl_shm` 回退
pub enum WaylandBufferData {
    Shm(ShmBufferData),
    DmaBuf(Arc<DmaBufBufferData>),
    Invalid,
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
    /// 前景 `wl_buffer` 独立递增版本号（仅当客户端 attach 新前景缓冲时递增；纯玻璃面板动画帧保持不变，避免 DMA-BUF 缓存失效！）
    pub overlay_buffer_seq: u64,
    pub width: u32,
    pub height: u32,
    /// 前景覆盖层 BGRA8 Premultiplied Alpha 像素（`wl_shm` 路径，零拷贝共享引用）
    pub bgra_pixels: Arc<Vec<u8>>,
    /// 可选前景零拷贝 DMA-BUF 缓冲区（真机 GPU 通过 `zwp_linux_dmabuf_v1` 提交时非空）
    pub overlay_dmabuf: Option<Arc<DmaBufBufferData>>,
    /// 前景零拷贝 DMA-BUF 延迟 `wl_buffer.release()` 令牌（绑定到 Vulkan `in_flight` Fence 后再释放）
    pub overlay_dmabuf_release: Option<Arc<DeferredWlBufferRelease>>,
    /// 客户端通过 `wl_surface.damage_buffer` 提交的前景脏矩形列表
    pub overlay_damage: Vec<PhysicalRect>,
    /// 可选底层可折射层序列号（0 = 无底层表面）
    pub underlay_seq: u64,
    /// 可选底层可折射层真实像素尺寸（用于自由缩放与 HiDPI 跨尺寸容错合成）
    pub underlay_width: u32,
    pub underlay_height: u32,
    /// 可选底层可折射层 BGRA8 Premultiplied Alpha 像素（位于液态玻璃下方，零拷贝共享引用）
    pub underlay_bgra: Option<Arc<Vec<u8>>>,
    /// 可选底层零拷贝 DMA-BUF 缓冲区
    pub underlay_dmabuf: Option<Arc<DmaBufBufferData>>,
    /// 底层零拷贝 DMA-BUF 延迟 `wl_buffer.release()` 令牌
    pub underlay_dmabuf_release: Option<Arc<DeferredWlBufferRelease>>,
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
    pub output_refresh_mhz: i32,
    pub outputs: Vec<wl_output::WlOutput>,
    pub start_time: Instant,
    pub commit_seq: u64,
    pub overlay_buffer_seq: u64,
    pub underlay_seq: u64,
    pub underlay_width: u32,
    pub underlay_height: u32,
    pub underlay_bgra: Option<Arc<Vec<u8>>>,
    pub underlay_dmabuf: Option<Arc<DmaBufBufferData>>,
    pub underlay_dmabuf_release: Option<Arc<DeferredWlBufferRelease>>,
    pub underlay_damage: Vec<PhysicalRect>,
    pub latest_frame: Option<CommittedFrame>,
    pub active_surface: Option<wl_surface::WlSurface>,
    pub pointers: Vec<(wl_pointer::WlPointer, bool)>,
    pub keyboards: Vec<(wl_keyboard::WlKeyboard, bool)>,
    pub pointer_pos: [f32; 2],
    pub pointer_active: bool,
    pending_frame_callbacks: Vec<wl_callback::WlCallback>,
    last_committed_shm_buffer: Option<wl_buffer::WlBuffer>,
    last_underlay_shm_buffer: Option<wl_buffer::WlBuffer>,
    pixel_pool: PixelBufferPool,
    serial_counter: u32,
}

impl CompositorState {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            output_width: width,
            output_height: height,
            output_scale: 1.0,
            output_refresh_mhz: 60_000,
            outputs: Vec::new(),
            start_time: Instant::now(),
            commit_seq: 0,
            overlay_buffer_seq: 0,
            underlay_seq: 0,
            underlay_width: 0,
            underlay_height: 0,
            underlay_bgra: None,
            underlay_dmabuf: None,
            underlay_dmabuf_release: None,
            underlay_damage: Vec::new(),
            latest_frame: None,
            active_surface: None,
            pointers: Vec::new(),
            keyboards: Vec::new(),
            pointer_pos: [width as f32 * 0.5, height as f32 * 0.3],
            pointer_active: false,
            pending_frame_callbacks: Vec::new(),
            last_committed_shm_buffer: None,
            last_underlay_shm_buffer: None,
            pixel_pool: PixelBufferPool::new(4),
            serial_counter: 1,
        }
    }

    /// 计算当前输出对应的逻辑布局尺寸（供客户端流式重排与鼠标逻辑坐标映射共用）
    pub fn output_logical_size(&self) -> (u32, u32) {
        let s = self.output_scale.round().clamp(1.0, 4.0) as u32;
        ((self.output_width / s).max(1), (self.output_height / s).max(1))
    }

    /// 当宿主机窗口自由缩放、切换全屏或 DPI 缩放系数变化时，向所有在线 Wayland 客户端广播最新
    /// `wl_output.mode`（物理像素）+ `wl_output.scale` + `wl_output.done`。
    pub fn update_output_mode(
        &mut self,
        phys_width: u32,
        phys_height: u32,
        scale_factor: f64,
        refresh_mhz: i32,
    ) -> bool {
        let new_w = phys_width.max(1);
        let new_h = phys_height.max(1);
        let new_scale_int = if scale_factor.is_finite() && scale_factor > 0.25 {
            scale_factor.round().clamp(1.0, 4.0) as i32
        } else {
            1
        };
        let new_refresh = if refresh_mhz > 0 { refresh_mhz } else { 60_000 };
        self.outputs.retain(|o| o.is_alive());

        let unchanged = self.output_width == new_w
            && self.output_height == new_h
            && (self.output_scale.round() as i32) == new_scale_int
            && self.output_refresh_mhz == new_refresh;
        if unchanged {
            return false;
        }

        self.output_width = new_w;
        self.output_height = new_h;
        self.output_scale = new_scale_int as f32;
        self.output_refresh_mhz = new_refresh;

        for out in &self.outputs {
            out.mode(
                wl_output::Mode::Current | wl_output::Mode::Preferred,
                new_w as i32,
                new_h as i32,
                new_refresh,
            );
            if out.version() >= 2 {
                out.scale(new_scale_int);
                out.done();
            }
        }
        true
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

    pub fn send_pointer_axis(&mut self, vertical_delta: f64) {
        if vertical_delta.abs() < 1e-4 {
            return;
        }
        let Some(surface) = self.active_surface.clone() else {
            return;
        };
        if !surface.is_alive() {
            self.active_surface = None;
            return;
        }
        self.pointers.retain(|(p, _)| p.is_alive());
        let ts = self.timestamp_ms();
        let target_client = surface.client();
        for (ptr, _) in &self.pointers {
            if ptr.client() != target_client {
                continue;
            }
            ptr.axis(ts, wl_pointer::Axis::VerticalScroll, vertical_delta);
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

fn validate_dmabuf_params(
    data: &DmaBufParamsState,
    width: i32,
    height: i32,
    format: u32,
    flags: u32,
) -> Result<DmaBufBufferData, (zwp_linux_buffer_params_v1::Error, &'static str)> {
    if data.used.swap(true, Ordering::AcqRel) {
        return Err((
            zwp_linux_buffer_params_v1::Error::AlreadyUsed,
            "zwp_linux_buffer_params_v1 was already used",
        ));
    }
    if width <= 0
        || height <= 0
        || (width as usize) > MAX_BUFFER_DIM
        || (height as usize) > MAX_BUFFER_DIM
    {
        return Err((
            zwp_linux_buffer_params_v1::Error::InvalidDimensions,
            "invalid DMA-BUF dimensions",
        ));
    }
    if drm_fourcc_to_vk_format(format).is_none() {
        return Err((
            zwp_linux_buffer_params_v1::Error::InvalidFormat,
            "unsupported DMA-BUF DRM FourCC format",
        ));
    }
    let mut planes = std::mem::take(&mut *lock_or_recover(&data.planes));
    if planes.is_empty() {
        return Err((
            zwp_linux_buffer_params_v1::Error::Incomplete,
            "no DMA-BUF planes added",
        ));
    }
    planes.sort_by_key(|p| p.plane_idx);
    if planes[0].plane_idx != 0 {
        return Err((
            zwp_linux_buffer_params_v1::Error::Incomplete,
            "missing DMA-BUF plane 0",
        ));
    }
    let min_stride = (width as u32)
        .checked_mul(4)
        .ok_or((
            zwp_linux_buffer_params_v1::Error::InvalidDimensions,
            "DMA-BUF row stride overflow",
        ))?;
    if planes[0].stride < min_stride {
        return Err((
            zwp_linux_buffer_params_v1::Error::OutOfBounds,
            "DMA-BUF plane 0 stride smaller than width * 4",
        ));
    }
    Ok(DmaBufBufferData {
        width: width as u32,
        height: height as u32,
        format,
        flags,
        planes,
    })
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
                let mut pending = lock_or_recover(&data.pending);
                pending.buffer = buffer;
            }
            wl_surface::Request::Frame { callback } => {
                let cb = data_init.init(callback, ());
                let mut pending = lock_or_recover(&data.pending);
                if pending.callbacks.len() >= MAX_PENDING_CALLBACKS {
                    if let Some(old) = pending.callbacks.first() {
                        if old.is_alive() {
                            old.done(state.timestamp_ms());
                        }
                    }
                    pending.callbacks.remove(0);
                }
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
                    let mut pending = lock_or_recover(&data.pending);
                    if pending.buffer_damage.len() >= MAX_PENDING_DAMAGE_RECTS {
                        // 超出单帧脏矩形硬上限时自动收敛为单枚整帧脏区，防客户端不 commit 造成内存耗尽
                        pending.buffer_damage.clear();
                        pending.buffer_damage.push(PhysicalRect {
                            x: 0,
                            y: 0,
                            width: state.output_width as i32,
                            height: state.output_height as i32,
                        });
                    } else {
                        pending.buffer_damage.push(PhysicalRect {
                            x,
                            y,
                            width,
                            height,
                        });
                    }
                }
            }
            wl_surface::Request::Commit => {
                let mut pending = lock_or_recover(&data.pending);
                let next_buf = pending.buffer.take();
                let buf_damage = std::mem::take(&mut pending.buffer_damage);
                for cb in pending.callbacks.drain(..) {
                    if state.pending_frame_callbacks.len() >= MAX_GLOBAL_FRAME_CALLBACKS {
                        if let Some(old) = state.pending_frame_callbacks.first() {
                            if old.is_alive() {
                                old.done(state.timestamp_ms());
                            }
                        }
                        state.pending_frame_callbacks.remove(0);
                    }
                    state.pending_frame_callbacks.push(cb);
                }
                drop(pending);

                if !data.has_glass_role.load(Ordering::Relaxed) {
                    // 未绑定 z_glass_surface_v1 的 wl_surface 自动作为「底层可折射内容层（Underlay）」
                    if let Some(buf) = next_buf {
                        match buf.data::<WaylandBufferData>() {
                            Some(WaylandBufferData::Shm(buf_data)) => {
                                let hint = (buf_data.width as usize)
                                    .saturating_mul(buf_data.height as usize)
                                    .saturating_mul(4);
                                let scratch = state.pixel_pool.take(hint);
                                match buf_data.pool.copy_pixels_into(
                                    buf_data.offset,
                                    buf_data.stride,
                                    buf_data.width as usize,
                                    buf_data.height as usize,
                                    scratch,
                                ) {
                                    Ok(mut pixels) => {
                                        if buf_data.format == wl_shm::Format::Xrgb8888 {
                                            for px in pixels.as_chunks_mut::<4>().0 {
                                                px[3] = 255;
                                            }
                                        }
                                        let shared = Arc::new(pixels);
                                        state.underlay_seq += 1;
                                        state.underlay_width = buf_data.width;
                                        state.underlay_height = buf_data.height;
                                        state.underlay_dmabuf = None;
                                        state.underlay_dmabuf_release = None;
                                        if let Some(old) =
                                            state.underlay_bgra.replace(Arc::clone(&shared))
                                        {
                                            state.pixel_pool.recycle_arc(old);
                                        }
                                        state.underlay_damage = buf_damage.clone();
                                        if let Some(existing) = state.latest_frame.as_mut() {
                                            existing.underlay_seq = state.underlay_seq;
                                            existing.underlay_width = state.underlay_width;
                                            existing.underlay_height = state.underlay_height;
                                            existing.underlay_dmabuf = None;
                                            existing.underlay_dmabuf_release = None;
                                            if let Some(old) = existing.underlay_bgra.replace(shared)
                                            {
                                                state.pixel_pool.recycle_arc(old);
                                            }
                                            existing.underlay_damage = buf_damage;
                                        }
                                    }
                                    Err(ShmCopyError::TruncatedSigbus) => {
                                        buf_data.pool.post_shm_error(
                                            wl_shm::Error::InvalidFd,
                                            "wl_shm backing file truncated during read (SIGBUS guarded)",
                                        );
                                    }
                                    Err(ShmCopyError::InvalidBounds) => {
                                        buf_data.pool.post_shm_error(
                                            wl_shm::Error::InvalidStride,
                                            "wl_shm buffer bounds or stride invalid",
                                        );
                                    }
                                }
                                // SHM 像素已在 CPU 侧完整拷贝，可安全释放上一份 SHM 缓冲区
                                if let Some(prev) = state.last_underlay_shm_buffer.replace(buf) {
                                    if prev.is_alive() {
                                        prev.release();
                                    }
                                }
                            }
                            Some(WaylandBufferData::DmaBuf(dmabuf)) => {
                                // 零拷贝 DMA-BUF 不在 commit 时立即 release，交由 RAII 令牌在 GPU Fence 完成后释放
                                let dmabuf = Arc::clone(dmabuf);
                                let rel = Arc::new(DeferredWlBufferRelease::new(buf));
                                state.underlay_seq += 1;
                                state.underlay_width = dmabuf.width;
                                state.underlay_height = dmabuf.height;
                                state.underlay_dmabuf = Some(Arc::clone(&dmabuf));
                                state.underlay_dmabuf_release = Some(Arc::clone(&rel));
                                state.underlay_damage = buf_damage.clone();
                                if let Some(existing) = state.latest_frame.as_mut() {
                                    existing.underlay_seq = state.underlay_seq;
                                    existing.underlay_width = state.underlay_width;
                                    existing.underlay_height = state.underlay_height;
                                    existing.underlay_dmabuf = Some(dmabuf);
                                    existing.underlay_dmabuf_release = Some(rel);
                                    existing.underlay_damage = buf_damage;
                                }
                            }
                            Some(WaylandBufferData::Invalid) | None => {}
                        }
                    }
                    return;
                }

                // 零帧差原子提交：将 z_glass_shell_v1 的 pending 面板、全屏色波与 wl_buffer 像素在同一 commit 切换
                // 保持在表面自身逻辑缓冲坐标系（1.0），由 Vulkan 侧以 uScreenSize = frame.(width, height) 精确映射至原生物理视口
                data.glass.commit();

                let mut glass_instances = Vec::new();
                let _gen = data.glass.collect_instances(
                    0.0,
                    0.0,
                    1.0,
                    &mut glass_instances,
                );
                let sweep = data.glass.committed_sweep(0.0, 0.0, 1.0);
                let damage_rects = glass_instances
                    .iter()
                    .map(expanded_glass_damage)
                    .collect();

                state.set_active_surface(resource);

                if let Some(buf) = next_buf {
                    match buf.data::<WaylandBufferData>() {
                        Some(WaylandBufferData::Shm(buf_data)) => {
                            let hint = (buf_data.width as usize)
                                .saturating_mul(buf_data.height as usize)
                                .saturating_mul(4);
                            let scratch = state.pixel_pool.take(hint);
                            match buf_data.pool.copy_pixels_into(
                                buf_data.offset,
                                buf_data.stride,
                                buf_data.width as usize,
                                buf_data.height as usize,
                                scratch,
                            ) {
                                Ok(mut pixels) => {
                                    if buf_data.format == wl_shm::Format::Xrgb8888 {
                                        for px in pixels.as_chunks_mut::<4>().0 {
                                            px[3] = 255;
                                        }
                                    }
                                    let shared = Arc::new(pixels);
                                    state.commit_seq += 1;
                                    state.overlay_buffer_seq += 1;
                                    if let Some(prev_frame) =
                                        state.latest_frame.replace(CommittedFrame {
                                            commit_seq: state.commit_seq,
                                            overlay_buffer_seq: state.overlay_buffer_seq,
                                            width: buf_data.width,
                                            height: buf_data.height,
                                            bgra_pixels: shared,
                                            overlay_dmabuf: None,
                                            overlay_dmabuf_release: None,
                                            overlay_damage: buf_damage,
                                            underlay_seq: state.underlay_seq,
                                            underlay_width: state.underlay_width,
                                            underlay_height: state.underlay_height,
                                            underlay_bgra: state.underlay_bgra.clone(),
                                            underlay_dmabuf: state.underlay_dmabuf.clone(),
                                            underlay_dmabuf_release: state
                                                .underlay_dmabuf_release
                                                .clone(),
                                            underlay_damage: state.underlay_damage.clone(),
                                            glass_instances,
                                            sweep,
                                            damage_rects,
                                        })
                                    {
                                        state.pixel_pool.recycle_arc(prev_frame.bgra_pixels);
                                        if let Some(u) = prev_frame.underlay_bgra {
                                            state.pixel_pool.recycle_arc(u);
                                        }
                                    }
                                }
                                Err(ShmCopyError::TruncatedSigbus) => {
                                    buf_data.pool.post_shm_error(
                                        wl_shm::Error::InvalidFd,
                                        "wl_shm backing file truncated during read (SIGBUS guarded)",
                                    );
                                }
                                Err(ShmCopyError::InvalidBounds) => {
                                    buf_data.pool.post_shm_error(
                                        wl_shm::Error::InvalidStride,
                                        "wl_shm buffer bounds or stride invalid",
                                    );
                                }
                            }
                            if let Some(prev) = state.last_committed_shm_buffer.replace(buf) {
                                if prev.is_alive() {
                                    prev.release();
                                }
                            }
                        }
                        Some(WaylandBufferData::DmaBuf(dmabuf)) => {
                            let dmabuf = Arc::clone(dmabuf);
                            let rel = Arc::new(DeferredWlBufferRelease::new(buf));
                            state.commit_seq += 1;
                            state.overlay_buffer_seq += 1;
                            if let Some(prev_frame) = state.latest_frame.replace(CommittedFrame {
                                commit_seq: state.commit_seq,
                                overlay_buffer_seq: state.overlay_buffer_seq,
                                width: dmabuf.width,
                                height: dmabuf.height,
                                bgra_pixels: Arc::new(Vec::new()),
                                overlay_dmabuf: Some(dmabuf),
                                overlay_dmabuf_release: Some(rel),
                                overlay_damage: buf_damage,
                                underlay_seq: state.underlay_seq,
                                underlay_width: state.underlay_width,
                                underlay_height: state.underlay_height,
                                underlay_bgra: state.underlay_bgra.clone(),
                                underlay_dmabuf: state.underlay_dmabuf.clone(),
                                underlay_dmabuf_release: state.underlay_dmabuf_release.clone(),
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
                        Some(WaylandBufferData::Invalid) | None => {}
                    }
                } else if let Some(existing) = state.latest_frame.as_mut() {
                    // 纯玻璃动画提交（未 attach 新 wl_buffer）：仅递增 commit_seq，保持 overlay_buffer_seq 不变，
                    // 避免前景 DMA-BUF / SHM 纹理缓存失效与重复导入！
                    state.commit_seq += 1;
                    existing.commit_seq = state.commit_seq;
                    existing.overlay_damage = buf_damage;
                    existing.underlay_seq = state.underlay_seq;
                    existing.underlay_width = state.underlay_width;
                    existing.underlay_height = state.underlay_height;
                    existing.underlay_bgra = state.underlay_bgra.clone();
                    existing.underlay_dmabuf = state.underlay_dmabuf.clone();
                    existing.underlay_dmabuf_release = state.underlay_dmabuf_release.clone();
                    existing.underlay_damage = state.underlay_damage.clone();
                    existing.glass_instances = glass_instances;
                    existing.sweep = sweep;
                    existing.damage_rects = damage_rects;
                }
            }
            wl_surface::Request::SetBufferScale { scale } if scale <= 0 => {
                resource.post_error(
                    wl_surface::Error::InvalidScale,
                    "wl_surface.set_buffer_scale must be positive",
                );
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
        resource: &wl_shm::WlShm,
        request: wl_shm::Request,
        _data: &(),
        _dhandle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        if let wl_shm::Request::CreatePool { id, fd, size } = request {
            if size <= 0 || (size as usize) > MAX_SHM_POOL_SIZE {
                data_init.init(id, Arc::new(ShmPoolData::invalid()));
                resource.post_error(
                    wl_shm::Error::InvalidStride,
                    format!("invalid wl_shm_pool size: {size}"),
                );
                return;
            }
            match ShmPoolData::new_with_shm(fd, size as usize, Some(resource.clone())) {
                Ok(pool) => {
                    data_init.init(id, Arc::new(pool));
                }
                Err(err) => {
                    data_init.init(id, Arc::new(ShmPoolData::invalid()));
                    resource.post_error(
                        wl_shm::Error::InvalidFd,
                        format!("failed to mmap client wl_shm_pool: {err}"),
                    );
                }
            }
        }
    }
}

impl Dispatch<wl_shm_pool::WlShmPool, Arc<ShmPoolData>> for CompositorState {
    fn request(
        _state: &mut Self,
        _client: &Client,
        resource: &wl_shm_pool::WlShmPool,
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
                    WEnum::Value(f @ (wl_shm::Format::Argb8888 | wl_shm::Format::Xrgb8888)) => f,
                    _ => {
                        data_init.init(id, WaylandBufferData::Invalid);
                        resource.post_error(
                            wl_shm::Error::InvalidFormat,
                            "unsupported wl_shm format (expected ARGB8888 or XRGB8888)",
                        );
                        return;
                    }
                };
                if offset < 0
                    || width <= 0
                    || height <= 0
                    || stride <= 0
                    || (width as usize) > MAX_BUFFER_DIM
                    || (height as usize) > MAX_BUFFER_DIM
                {
                    data_init.init(id, WaylandBufferData::Invalid);
                    resource.post_error(
                        wl_shm::Error::InvalidStride,
                        "invalid wl_shm buffer dimensions, offset, or stride",
                    );
                    return;
                }
                let u_off = offset as usize;
                let u_w = width as usize;
                let u_h = height as usize;
                let u_stride = stride as usize;
                let row_bytes = match u_w.checked_mul(4) {
                    Some(rb) if u_stride >= rb => rb,
                    _ => {
                        data_init.init(id, WaylandBufferData::Invalid);
                        resource.post_error(
                            wl_shm::Error::InvalidStride,
                            "wl_shm stride smaller than width * 4",
                        );
                        return;
                    }
                };
                let bounds_ok = u_h
                    .checked_sub(1)
                    .and_then(|rows| rows.checked_mul(u_stride))
                    .and_then(|v| u_off.checked_add(v))
                    .and_then(|v| v.checked_add(row_bytes))
                    .is_some_and(|end| end <= data.logical_size());
                if !bounds_ok {
                    data_init.init(id, WaylandBufferData::Invalid);
                    resource.post_error(
                        wl_shm::Error::InvalidStride,
                        "wl_shm buffer exceeds pool bounds",
                    );
                    return;
                }
                data_init.init(
                    id,
                    WaylandBufferData::Shm(ShmBufferData {
                        pool: Arc::clone(data),
                        offset: u_off,
                        width: width as u32,
                        height: height as u32,
                        stride: u_stride,
                        format: fmt,
                    }),
                );
            }
            wl_shm_pool::Request::Resize { size } => {
                if size <= 0 {
                    resource.post_error(wl_shm::Error::InvalidStride, "wl_shm_pool.resize size <= 0");
                    return;
                }
                if let Err(msg) = data.resize(size as usize) {
                    resource.post_error(wl_shm::Error::InvalidFd, msg);
                }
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
                if data.used.load(Ordering::Acquire) {
                    resource.post_error(
                        zwp_linux_buffer_params_v1::Error::AlreadyUsed,
                        "cannot add plane after create/create_immed",
                    );
                    return;
                }
                if (plane_idx as usize) >= MAX_DMABUF_PLANES {
                    resource.post_error(
                        zwp_linux_buffer_params_v1::Error::PlaneIdx,
                        format!("plane_idx {plane_idx} out of range (max 0..3)"),
                    );
                    return;
                }
                if stride == 0 {
                    resource.post_error(
                        zwp_linux_buffer_params_v1::Error::OutOfBounds,
                        "DMA-BUF plane stride cannot be 0",
                    );
                    return;
                }
                let modifier = ((modifier_hi as u64) << 32) | (modifier_lo as u64);
                let mut planes = lock_or_recover(&data.planes);
                if planes.iter().any(|p| p.plane_idx == plane_idx) {
                    resource.post_error(
                        zwp_linux_buffer_params_v1::Error::PlaneSet,
                        format!("duplicate DMA-BUF plane_idx {plane_idx}"),
                    );
                    return;
                }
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
            } => match validate_dmabuf_params(data, width, height, format, flags.into()) {
                Ok(buf_data) => {
                    match client.create_resource::<wl_buffer::WlBuffer, _, CompositorState>(
                        dhandle,
                        1,
                        WaylandBufferData::DmaBuf(Arc::new(buf_data)),
                    ) {
                        Ok(buf) => resource.created(&buf),
                        Err(_) => resource.failed(),
                    }
                }
                Err((zwp_linux_buffer_params_v1::Error::AlreadyUsed, msg)) => {
                    resource.post_error(zwp_linux_buffer_params_v1::Error::AlreadyUsed, msg);
                }
                Err(_) => resource.failed(),
            },
            zwp_linux_buffer_params_v1::Request::CreateImmed {
                buffer_id,
                width,
                height,
                format,
                flags,
            } => match validate_dmabuf_params(data, width, height, format, flags.into()) {
                Ok(buf_data) => {
                    data_init.init(buffer_id, WaylandBufferData::DmaBuf(Arc::new(buf_data)));
                }
                Err((err_code, msg)) => {
                    data_init.init(buffer_id, WaylandBufferData::Invalid);
                    resource.post_error(err_code, msg);
                }
            },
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
        state.outputs.retain(|o| o.is_alive());
        state.outputs.push(out.clone());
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
            state.output_refresh_mhz,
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
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if runtime_dir != Path::new("/tmp") && runtime_dir != Path::new("/var/tmp") {
                let _ = std::fs::set_permissions(
                    runtime_dir,
                    std::fs::Permissions::from_mode(0o700),
                );
            }
        }
        let socket_path = runtime_dir.join(socket_name);
        let lock_path = runtime_dir.join(format!("{socket_name}.lock"));
        let _ = std::fs::remove_file(&socket_path);
        let _ = std::fs::remove_file(&lock_path);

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
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&socket_path, std::fs::Permissions::from_mode(0o600));
            if lock_path.exists() {
                let _ =
                    std::fs::set_permissions(&lock_path, std::fs::Permissions::from_mode(0o600));
            }
        }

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

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::os::unix::io::FromRawFd;

    fn make_memfd(bytes: &[u8]) -> OwnedFd {
        let raw = unsafe { libc::memfd_create(c"lg-shm-test".as_ptr(), libc::MFD_CLOEXEC) };
        assert!(raw >= 0, "memfd_create failed");
        let mut file = unsafe { std::fs::File::from_raw_fd(raw) };
        file.write_all(bytes).expect("write memfd");
        OwnedFd::from(file)
    }

    #[test]
    fn shm_rejects_malicious_stride_overflow_and_logical_size_violation() {
        // 物理文件 16KB，但逻辑 pool 大小声明为 4096B
        let fd = make_memfd(&vec![0xAAu8; 16384]);
        let pool = ShmPoolData::new(fd, 4096).expect("valid pool");

        // 1. 恶意 stride < width * 4（曾绕过 offset + stride*height 检查并在 copy_from_slice 越界 Panic）
        let err = pool.copy_pixels_into(0, 4, 1920, 1, Vec::new());
        assert_eq!(err, Err(ShmCopyError::InvalidBounds));

        // 2. 整数溢出 / 超大分辨率
        let err_ovf = pool.copy_pixels_into(0, usize::MAX, 16, 16, Vec::new());
        assert_eq!(err_ovf, Err(ShmCopyError::InvalidBounds));
        let err_huge = pool.copy_pixels_into(0, 100_000, 20_000, 1, Vec::new());
        assert_eq!(err_huge, Err(ShmCopyError::InvalidBounds));

        // 3. 超出逻辑 pool.size（4096B），即使物理文件更大（16KB）也必须拒绝
        let err_oob = pool.copy_pixels_into(0, 64 * 4, 64, 32, Vec::new());
        assert_eq!(err_oob, Err(ShmCopyError::InvalidBounds));

        // 4. 合法拷贝正常通过
        let ok = pool
            .copy_pixels_into(0, 32 * 4, 32, 32, Vec::new())
            .expect("valid 32x32 copy");
        assert_eq!(ok.len(), 4096);
        assert!(ok.iter().all(|&b| b == 0xAA));
    }

    #[test]
    fn shm_truncated_fd_triggers_sigbus_guard_without_crashing() {
        let fd = make_memfd(&vec![0x55u8; 16384]);
        let trunc_fd = fd.try_clone().expect("dup memfd");
        let pool = ShmPoolData::new(fd, 16384).expect("valid pool");

        // 模拟恶意客户端在 wl_shm.create_pool 之后调用 ftruncate(fd, 0)
        let rc = unsafe { libc::ftruncate(trunc_fd.as_raw_fd(), 0) };
        assert_eq!(rc, 0, "ftruncate failed");

        // 在 SIGBUS 守卫下读取：合成器不得崩溃，且必须返回 TruncatedSigbus 并废止该池
        let res = pool.copy_pixels_into(0, 64 * 4, 64, 64, Vec::new());
        assert_eq!(res, Err(ShmCopyError::TruncatedSigbus));
        // 废止后的再次读取直接返回 InvalidBounds
        assert_eq!(
            pool.copy_pixels_into(0, 4, 1, 1, Vec::new()),
            Err(ShmCopyError::InvalidBounds)
        );
    }

    #[test]
    fn dmabuf_params_validation_rejects_empty_bad_format_bad_stride_and_reuse() {
        use crate::dmabuf::{DRM_FORMAT_ARGB8888, DRM_FORMAT_MOD_LINEAR};

        // 空 planes 拒绝
        let p_empty = DmaBufParamsState::default();
        assert_eq!(
            validate_dmabuf_params(&p_empty, 64, 64, DRM_FORMAT_ARGB8888, 0).unwrap_err().0,
            zwp_linux_buffer_params_v1::Error::Incomplete
        );
        // 重入使用同一 params 对象拒绝
        assert_eq!(
            validate_dmabuf_params(&p_empty, 64, 64, DRM_FORMAT_ARGB8888, 0).unwrap_err().0,
            zwp_linux_buffer_params_v1::Error::AlreadyUsed
        );

        // 非法尺寸 / 格式拒绝
        let p_dim = DmaBufParamsState::default();
        assert_eq!(
            validate_dmabuf_params(&p_dim, 0, 64, DRM_FORMAT_ARGB8888, 0).unwrap_err().0,
            zwp_linux_buffer_params_v1::Error::InvalidDimensions
        );
        let p_fmt = DmaBufParamsState::default();
        assert_eq!(
            validate_dmabuf_params(&p_fmt, 64, 64, 0xDEAD_BEEF, 0).unwrap_err().0,
            zwp_linux_buffer_params_v1::Error::InvalidFormat
        );

        // stride < width * 4 拒绝
        let p_stride = DmaBufParamsState::default();
        lock_or_recover(&p_stride.planes).push(DmaBufPlane {
            fd: make_memfd(&[0u8; 4096]),
            plane_idx: 0,
            offset: 0,
            stride: 16, // < 64 * 4
            modifier: DRM_FORMAT_MOD_LINEAR,
        });
        assert_eq!(
            validate_dmabuf_params(&p_stride, 64, 64, DRM_FORMAT_ARGB8888, 0)
                .unwrap_err()
                .0,
            zwp_linux_buffer_params_v1::Error::OutOfBounds
        );
    }

    #[test]
    fn glass_surface_state_caps_pending_panels_against_oom_dos() {
        let gs = GlassSurfaceState::default();
        for i in 0..2000 {
            gs.push_pending(PendingGlassPanel {
                x: i as f32,
                y: 0.0,
                width: 40.0,
                height: 40.0,
                style: GlassStyle::default(),
            });
        }
        gs.commit();
        let mut out = Vec::new();
        gs.collect_instances(0.0, 0.0, 1.0, &mut out);
        assert_eq!(out.len(), smithay_liquid_glass::MAX_PENDING_GLASS_PANELS);
    }

    #[test]
    fn sigbus_guard_scales_beyond_32_concurrent_threads() {
        use std::sync::Barrier;

        let n_threads = 48usize;
        let barrier = Arc::new(Barrier::new(n_threads));
        let mut handles = Vec::with_capacity(n_threads);
        for tid in 0..n_threads {
            let b = Arc::clone(&barrier);
            handles.push(std::thread::spawn(move || {
                let data = vec![(tid as u8).wrapping_add(1); 4096];
                let res = with_sigbus_guard(data.as_ptr(), data.len(), || {
                    b.wait();
                    data.iter().map(|&x| x as usize).sum::<usize>()
                });
                assert_eq!(res, Ok(4096 * ((tid as u8).wrapping_add(1) as usize)));
            }));
        }
        for h in handles {
            h.join().expect("thread panicked");
        }
    }

    #[cfg(unix)]
    #[test]
    fn wayland_socket_and_runtime_dir_enforce_owner_only_permissions() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!(
            "lg-wl-perm-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let server = WaylandCompositorServer::start(&dir, "wayland-perm-0", 320, 200)
            .expect("start wayland server");
        let dir_mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        let sock_mode = std::fs::metadata(&server.socket_path)
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(dir_mode, 0o700, "runtime_dir must be owner-only 0700");
        assert_eq!(sock_mode, 0o600, "wayland socket must be owner-only 0600");
        drop(server);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn wl_output_broadcasts_live_mode_scale_and_done_to_connected_clients() {
        use std::os::unix::net::UnixStream;
        use wayland_client::protocol::{wl_output as c_output, wl_registry as c_registry};
        use wayland_client::{Connection, Dispatch as CDispatch, QueueHandle};

        #[derive(Default)]
        struct ProbeClient {
            output: Option<c_output::WlOutput>,
            modes: Vec<(i32, i32, i32)>,
            scales: Vec<i32>,
            done_count: usize,
        }
        impl CDispatch<c_registry::WlRegistry, ()> for ProbeClient {
            fn event(
                state: &mut Self,
                reg: &c_registry::WlRegistry,
                ev: c_registry::Event,
                _: &(),
                _: &Connection,
                qh: &QueueHandle<Self>,
            ) {
                if let c_registry::Event::Global {
                    name,
                    interface,
                    version,
                } = ev
                {
                    if interface == "wl_output" && state.output.is_none() {
                        state.output = Some(reg.bind(name, version.min(2), qh, ()));
                    }
                }
            }
        }
        impl CDispatch<c_output::WlOutput, ()> for ProbeClient {
            fn event(
                state: &mut Self,
                _: &c_output::WlOutput,
                ev: c_output::Event,
                _: &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                match ev {
                    c_output::Event::Mode {
                        width,
                        height,
                        refresh,
                        ..
                    } => state.modes.push((width, height, refresh)),
                    c_output::Event::Scale { factor } => state.scales.push(factor),
                    c_output::Event::Done => state.done_count += 1,
                    _ => {}
                }
            }
        }

        let dir = std::env::temp_dir().join(format!(
            "lg-wl-out-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let mut server = WaylandCompositorServer::start(&dir, "wayland-out-0", 1280, 720)
            .expect("start wayland server");
        let stream = UnixStream::connect(&server.socket_path).expect("connect client");
        let conn = Connection::from_socket(stream).expect("wayland client conn");
        let mut eq = conn.new_event_queue::<ProbeClient>();
        let qh = eq.handle();
        let _reg = conn.display().get_registry(&qh, ());
        let mut client = ProbeClient::default();

        // 1. 完成初始绑定并接收初始 wl_output 1280x720@60Hz, scale=1
        conn.flush().unwrap();
        for _ in 0..10 {
            server.poll_once().unwrap();
            let _ = eq.dispatch_pending(&mut client);
            if let Some(guard) = conn.prepare_read() {
                let _ = guard.read();
            }
            let _ = eq.dispatch_pending(&mut client);
            conn.flush().unwrap();
            if client.done_count >= 1 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(client.modes.last().copied(), Some((1280, 720, 60_000)));
        assert_eq!(client.scales.last().copied(), Some(1));
        assert_eq!(client.done_count, 1);

        // 2. 宿主机动态缩放至 2560x1440 @ 120Hz (2x HiDPI) -> 验证实时广播
        assert!(server.state.update_output_mode(2560, 1440, 2.0, 120_000));
        assert_eq!(server.state.output_logical_size(), (1280, 720));
        server.display.flush_clients().unwrap();

        for _ in 0..10 {
            if let Some(guard) = conn.prepare_read() {
                let _ = guard.read();
            }
            let _ = eq.dispatch_pending(&mut client);
            if client.done_count >= 2 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(client.modes.last().copied(), Some((2560, 1440, 120_000)));
        assert_eq!(client.scales.last().copied(), Some(2));
        assert_eq!(client.done_count, 2);

        drop(conn);
        drop(server);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
