//! Liquid Glass Kit — 21-Component Wayland + Vulkan 1.3 Showcase Client
//!
//! Uses a dual native Wayland `wl_surface` architecture:
//! - `underlay_surface` (without `z_glass_surface_v1`): paints tracks, marquees, cylindrical drums,
//!   and optical calibration patterns into the compositor backdrop before 13-Tap Compute Mip blurring,
//!   so Vulkan refracts & magnifies them in real time.
//! - `overlay_surface` (bound to `z_glass_surface_v1` v3): atomically submits all 21 components'
//!   256B `GlassInstance` SSBOs, optional `GlassSweep` / `GlassGather` Pass 5 waves, and crisp
//!   foreground typography & vector icons.

mod pages;

use std::os::unix::io::AsFd;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use harness_glass_kit::{
    copy_pixmap_subrect, emit_glass_frame, DmaBufClientCapabilities, GlassFrameBuilder,
    GlassPalette, InvalidationDomain, InvalidationTracker, KitPainter, RectF, RetainedLayerCache,
    SweepOrigin, SweepPalettePreset,
};
use harness_glass_protocol::client::{z_glass_shell_v1, z_glass_surface_v1};
use memmap2::MmapMut;
use smithay_liquid_glass::PhysicalRect;
use tiny_skia::Pixmap;
use wayland_client::protocol::{
    wl_buffer, wl_callback, wl_compositor, wl_keyboard, wl_output, wl_pointer, wl_registry,
    wl_seat, wl_shm, wl_shm_pool, wl_surface,
};
use wayland_client::{Connection, Dispatch, QueueHandle, WEnum};

use crate::pages::{
    page_nav_rects, render_gallery_page_dynamic, render_gallery_page_static,
    render_gallery_page_transient, GalleryConfig, GalleryPage, TransientOverlayState,
};

const MAX_PENDING_SLOT_DAMAGE: usize = 16;

/// 每个 `wl_buffer` 专属的释放信号标志：
/// 即使窗口重建销毁旧 `DoubleShmPool`，旧缓冲延迟到达的 `wl_buffer.release` 也仅更新旧标志，绝不误改新槽位状态。
struct ShmBufferReleaseFlag(Arc<AtomicBool>);

struct ShmSlot {
    _file: tempfile::NamedTempFile,
    mmap: MmapMut,
    pool: wl_shm_pool::WlShmPool,
    buffer: wl_buffer::WlBuffer,
    busy: Arc<AtomicBool>,
    width: u32,
    height: u32,
}

impl Drop for ShmSlot {
    fn drop(&mut self) {
        self.buffer.destroy();
        self.pool.destroy();
    }
}

impl ShmSlot {
    fn create(shm: &wl_shm::WlShm, width: u32, height: u32, qh: &QueueHandle<GalleryApp>) -> Self {
        let stride = (width * 4) as i32;
        let size = (stride as usize) * (height as usize);
        let named = tempfile::NamedTempFile::new().expect("create wl_shm backing file");
        named.as_file().set_len(size as u64).expect("set shm len");
        let mmap = unsafe { MmapMut::map_mut(named.as_file()).expect("mmap shm") };
        let pool = shm.create_pool(named.as_file().as_fd(), size as i32, qh, ());
        let busy = Arc::new(AtomicBool::new(false));
        let buffer = pool.create_buffer(
            0,
            width as i32,
            height as i32,
            stride,
            wl_shm::Format::Argb8888,
            qh,
            ShmBufferReleaseFlag(Arc::clone(&busy)),
        );
        Self {
            _file: named,
            mmap,
            pool,
            buffer,
            busy,
            width,
            height,
        }
    }
}

fn upload_pixmap_regions_into_slice(
    dst_bgra: &mut [u8],
    width: u32,
    height: u32,
    pixmap: &Pixmap,
    rects: &[PhysicalRect],
    force_full: bool,
) {
    // Premultiplied RGBA -> Wayland wl_shm ARGB8888 (little-endian BGRA)
    let w = width as usize;
    let h = height as usize;
    if pixmap.width() as usize != w || pixmap.height() as usize != h || dst_bgra.len() < w * h * 4 {
        return;
    }
    let is_full = force_full
        || rects.is_empty()
        || rects
            .iter()
            .any(|r| r.x <= 0 && r.y <= 0 && r.width >= width as i32 && r.height >= height as i32);
    if is_full {
        for (dst, src) in dst_bgra[..w * h * 4]
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(pixmap.data().as_chunks::<4>().0.iter())
        {
            dst[0] = src[2];
            dst[1] = src[1];
            dst[2] = src[0];
            dst[3] = src[3];
        }
        return;
    }
    let src_all = pixmap.data();
    let stride = w * 4;
    for r in rects {
        let x0 = r.x.max(0) as usize;
        let y0 = r.y.max(0) as usize;
        let x1 = (r.x.saturating_add(r.width).max(0) as usize).min(w);
        let y1 = (r.y.saturating_add(r.height).max(0) as usize).min(h);
        if x1 <= x0 || y1 <= y0 {
            continue;
        }
        let row_bytes = (x1 - x0) * 4;
        for y in y0..y1 {
            let off = y * stride + x0 * 4;
            let dst_row = &mut dst_bgra[off..off + row_bytes];
            let src_row = &src_all[off..off + row_bytes];
            for (dst, src) in dst_row
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(src_row.as_chunks::<4>().0.iter())
            {
                dst[0] = src[2];
                dst[1] = src[1];
                dst[2] = src[0];
                dst[3] = src[3];
            }
        }
    }
}

struct SlotSync {
    busy: Arc<AtomicBool>,
    /// 新分配槽位或另一槽位发生全屏重绘/脏区溢出时置 true，保证下次复用该槽位时整帧同步
    needs_full_sync: bool,
    /// 自本槽位上次提交以来，另一槽位所提交的增量脏区（Wayland buffer_age=2 同步集合）
    pending_damage: Vec<PhysicalRect>,
}

impl SlotSync {
    fn new(busy: Arc<AtomicBool>) -> Self {
        Self {
            busy,
            needs_full_sync: true,
            pending_damage: Vec::new(),
        }
    }

    fn is_busy(&self) -> bool {
        self.busy.load(Ordering::Acquire)
    }
}

struct DoubleSlotScheduler {
    slots: [SlotSync; 2],
    width: u32,
    height: u32,
    next_hint: usize,
    upload_scratch: Vec<PhysicalRect>,
}

impl DoubleSlotScheduler {
    fn new(busy0: Arc<AtomicBool>, busy1: Arc<AtomicBool>, width: u32, height: u32) -> Self {
        Self {
            slots: [SlotSync::new(busy0), SlotSync::new(busy1)],
            width,
            height,
            next_hint: 0,
            upload_scratch: Vec::with_capacity(MAX_PENDING_SLOT_DAMAGE + 8),
        }
    }

    fn has_free_slot(&self) -> bool {
        !self.slots[0].is_busy() || !self.slots[1].is_busy()
    }

    fn pick_free_slot(&self) -> Option<usize> {
        let first = self.next_hint & 1;
        let second = 1 - first;
        if !self.slots[first].is_busy() {
            Some(first)
        } else if !self.slots[second].is_busy() {
            Some(second)
        } else {
            None
        }
    }

    /// 选取空闲槽位、计算 (chosen_slot, force_full, &upload_rects) 并原子置位 busy + 同步对端槽位脏区欠账
    fn plan_acquire(&mut self, damage: &[PhysicalRect]) -> Option<(usize, bool)> {
        let chosen = self.pick_free_slot()?;
        let other = 1 - chosen;
        let damage_is_full = damage.is_empty()
            || damage.iter().any(|r| {
                r.x <= 0 && r.y <= 0 && r.width >= self.width as i32 && r.height >= self.height as i32
            });

        self.upload_scratch.clear();
        let force_full = self.slots[chosen].needs_full_sync || damage_is_full;
        if !force_full {
            self.upload_scratch
                .extend_from_slice(&self.slots[chosen].pending_damage);
            self.upload_scratch.extend_from_slice(damage);
        }

        {
            let slot = &mut self.slots[chosen];
            slot.needs_full_sync = false;
            slot.pending_damage.clear();
            slot.busy.store(true, Ordering::Release);
        }

        let other_slot = &mut self.slots[other];
        if !other_slot.needs_full_sync {
            if damage_is_full
                || other_slot.pending_damage.len().saturating_add(damage.len())
                    > MAX_PENDING_SLOT_DAMAGE
            {
                other_slot.needs_full_sync = true;
                other_slot.pending_damage.clear();
            } else {
                other_slot.pending_damage.extend_from_slice(damage);
            }
        }

        self.next_hint = other;
        Some((chosen, force_full))
    }
}

/// 2-slot 双缓冲 `wl_shm` 缓冲池：
/// - 严格遵循 `wl_buffer::Event::Release` 释放语义，绝不覆写合成器仍在读取的在途槽位；
/// - 自动维护跨槽位 `pending_damage`（buffer_age = 2），保证局部更新在双槽交替下 100% 位精确无撕裂。
struct DoubleShmPool {
    slots: [ShmSlot; 2],
    scheduler: DoubleSlotScheduler,
}

impl DoubleShmPool {
    fn create(shm: &wl_shm::WlShm, width: u32, height: u32, qh: &QueueHandle<GalleryApp>) -> Self {
        let s0 = ShmSlot::create(shm, width, height, qh);
        let s1 = ShmSlot::create(shm, width, height, qh);
        let scheduler = DoubleSlotScheduler::new(
            Arc::clone(&s0.busy),
            Arc::clone(&s1.busy),
            width,
            height,
        );
        Self {
            slots: [s0, s1],
            scheduler,
        }
    }

    fn matches_size(&self, width: u32, height: u32) -> bool {
        self.scheduler.width == width && self.scheduler.height == height
    }

    fn has_free_slot(&self) -> bool {
        self.scheduler.has_free_slot()
    }

    /// 选取空闲槽位、应用（本槽历史欠账 + 当前帧脏区）并标记为占用，返回待 attach 的 `WlBuffer` 引用
    fn acquire_and_upload(
        &mut self,
        pixmap: &Pixmap,
        damage: &[PhysicalRect],
    ) -> Option<&wl_buffer::WlBuffer> {
        let (chosen, force_full) = self.scheduler.plan_acquire(damage)?;
        let slot = &mut self.slots[chosen];
        upload_pixmap_regions_into_slice(
            &mut slot.mmap,
            slot.width,
            slot.height,
            pixmap,
            &self.scheduler.upload_scratch,
            force_full,
        );
        Some(&self.slots[chosen].buffer)
    }
}

struct GalleryApp {
    compositor: Option<wl_compositor::WlCompositor>,
    shm: Option<wl_shm::WlShm>,
    glass_shell: Option<z_glass_shell_v1::ZGlassShellV1>,
    seat: Option<wl_seat::WlSeat>,
    pointer: Option<wl_pointer::WlPointer>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    output: Option<wl_output::WlOutput>,
    dmabuf_caps: DmaBufClientCapabilities,

    /// Surface 1: Underlay（不绑定 z_glass_surface_v1，位于液态玻璃下方供折射，2-slot 双缓冲防撕裂）
    underlay_surface: Option<wl_surface::WlSurface>,
    underlay_shm: Option<DoubleShmPool>,

    /// Surface 2: Glass + Foreground Overlay（绑定 z_glass_surface_v1 v3，2-slot 双缓冲防撕裂）
    overlay_surface: Option<wl_surface::WlSurface>,
    glass_surface: Option<z_glass_surface_v1::ZGlassSurfaceV1>,
    overlay_shm: Option<DoubleShmPool>,

    /// 内存换流畅度：持久化复用双 `Pixmap`、三层保留缓存（Static/Dynamic/Transient）与 6 域精确版本号追踪器
    underlay_px: Option<Pixmap>,
    overlay_px: Option<Pixmap>,
    panels_scratch: Vec<smithay_liquid_glass::PendingGlassPanel>,
    retained: RetainedLayerCache,
    tracker: InvalidationTracker,
    transient: TransientOverlayState,

    width: u32,
    height: u32,
    palette: GlassPalette,
    cfg: GalleryConfig,
    animate_live: bool,
    sweep_step: f32,
    transient_demo: bool,
    pointer_pos: (f32, f32),
    painter: KitPainter,
    needs_redraw: bool,
}

impl GalleryApp {
    fn new(
        palette: GlassPalette,
        cfg: GalleryConfig,
        animate_live: bool,
        retained_enabled: bool,
        sweep_step: f32,
        transient_demo: bool,
    ) -> Self {
        let transient = if transient_demo {
            TransientOverlayState {
                cursor_visible: true,
                cursor_pos: (520.0, 310.0),
                tooltip: Some("Transient Layer · Cursor & Tooltip".into()),
                drag_preview: Some((
                    RectF::new(540.0, 340.0, 178.0, 34.0),
                    "Drag Preview · Layer 3".into(),
                )),
                transition_alpha: 0.85,
            }
        } else {
            TransientOverlayState::default()
        };
        Self {
            compositor: None,
            shm: None,
            glass_shell: None,
            seat: None,
            pointer: None,
            keyboard: None,
            output: None,
            dmabuf_caps: DmaBufClientCapabilities::default(),
            underlay_surface: None,
            underlay_shm: None,
            overlay_surface: None,
            glass_surface: None,
            overlay_shm: None,
            underlay_px: None,
            overlay_px: None,
            panels_scratch: Vec::with_capacity(64),
            retained: RetainedLayerCache::new(retained_enabled),
            tracker: InvalidationTracker::new(1440, 900, 1.0),
            transient,
            width: 1440,
            height: 900,
            palette,
            cfg,
            animate_live,
            sweep_step,
            transient_demo,
            pointer_pos: (500.0, 240.0),
            painter: KitPainter::new(),
            needs_redraw: true,
        }
    }

    fn ensure_surfaces(&mut self, qh: &QueueHandle<Self>) {
        if let Some(comp) = &self.compositor {
            if self.underlay_surface.is_none() {
                self.underlay_surface = Some(comp.create_surface(qh, ()));
            }
            if self.overlay_surface.is_none() {
                let surf = comp.create_surface(qh, ());
                if let Some(gs) = &self.glass_shell {
                    self.glass_surface = Some(gs.get_glass_surface(&surf, qh, ()));
                }
                self.overlay_surface = Some(surf);
            }
        }
        if let Some(shm) = &self.shm {
            let need_u = self
                .underlay_shm
                .as_ref()
                .map(|p| !p.matches_size(self.width, self.height))
                .unwrap_or(true);
            if need_u {
                self.underlay_shm = Some(DoubleShmPool::create(shm, self.width, self.height, qh));
            }
            let need_o = self
                .overlay_shm
                .as_ref()
                .map(|p| !p.matches_size(self.width, self.height))
                .unwrap_or(true);
            if need_o {
                self.overlay_shm = Some(DoubleShmPool::create(shm, self.width, self.height, qh));
            }
        }
        let need_px = self
            .underlay_px
            .as_ref()
            .map(|p| p.width() != self.width || p.height() != self.height)
            .unwrap_or(true);
        if need_px {
            self.underlay_px = Some(Pixmap::new(self.width, self.height).expect("underlay pixmap"));
            self.overlay_px = Some(Pixmap::new(self.width, self.height).expect("overlay pixmap"));
            self.tracker.set_viewport(self.width, self.height);
            self.retained.invalidate();
        }
    }

    fn render_and_commit(&mut self, qh: &QueueHandle<Self>) {
        self.ensure_surfaces(qh);

        let (
            Some(u_surf),
            Some(u_shm),
            Some(o_surf),
            Some(o_shm),
            Some(underlay_px),
            Some(overlay_px),
        ) = (
            self.underlay_surface.as_ref(),
            self.underlay_shm.as_mut(),
            self.overlay_surface.as_ref(),
            self.overlay_shm.as_mut(),
            self.underlay_px.as_mut(),
            self.overlay_px.as_mut(),
        ) else {
            return;
        };

        // 若任一表面的双缓冲槽位均被合成器占用，暂缓渲染等待 wl_buffer::Event::Release 到达（避免帧内读写竞争与丢失脏区）
        if !u_shm.has_free_slot() || !o_shm.has_free_slot() {
            self.needs_redraw = true;
            return;
        }

        let palette = self.palette;
        let pointer_pos = self.pointer_pos;
        let cfg = &self.cfg;
        let transient = &self.transient;
        let painter = &mut self.painter;
        let mut sweep = None;

        // 三层正式渲染管线：Static Layer（6 域精确失效）→ Dynamic Layer（Sweep/动画）→ Transient Layer（光标/提示/拖拽）
        let res = self.retained.render_three_layers(
            painter,
            self.tracker.static_stamp(),
            self.tracker.dynamic_version(),
            self.tracker.transient_version(),
            underlay_px,
            overlay_px,
            &mut self.panels_scratch,
            &mut sweep,
            |painter, u, o, p| {
                let mut static_sweep = None;
                let mut static_frame = GlassFrameBuilder {
                    palette,
                    painter,
                    underlay: u,
                    overlay: o,
                    panels: p,
                    sweep: &mut static_sweep,
                    pointer_pos,
                };
                render_gallery_page_static(&mut static_frame, cfg);
            },
            |painter, u, o, p, sw| {
                let mut dyn_frame = GlassFrameBuilder {
                    palette,
                    painter,
                    underlay: u,
                    overlay: o,
                    panels: p,
                    sweep: sw,
                    pointer_pos,
                };
                render_gallery_page_dynamic(&mut dyn_frame, cfg)
            },
            |painter, u, o, p| {
                let mut trans_sweep = None;
                let mut trans_frame = GlassFrameBuilder {
                    palette,
                    painter,
                    underlay: u,
                    overlay: o,
                    panels: p,
                    sweep: &mut trans_sweep,
                    pointer_pos,
                };
                render_gallery_page_transient(&mut trans_frame, transient)
            },
        );
        let damage = &res.damage_rects;

        // 1. 选取空闲 Underlay 槽位做局部 RGBA->BGRA 转换并向 Underlay 表面推送精确 damage_buffer（完全静止帧跳过上传）
        if !damage.is_empty() {
            if let Some(u_buf) = u_shm.acquire_and_upload(underlay_px, damage) {
                u_surf.attach(Some(u_buf), 0, 0);
                for d in damage {
                    u_surf.damage_buffer(d.x, d.y, d.width, d.height);
                }
                u_surf.commit();
            }
        }

        // 2. 通过 z_glass_surface_v1 v3 发射全部液态玻璃与色波参数，并向空闲 Overlay 槽位局部更新
        if let Some(gs) = &self.glass_surface {
            emit_glass_frame(gs, &self.panels_scratch, sweep.as_ref());
        }
        if !damage.is_empty() {
            if let Some(o_buf) = o_shm.acquire_and_upload(overlay_px, damage) {
                o_surf.attach(Some(o_buf), 0, 0);
                for d in damage {
                    o_surf.damage_buffer(d.x, d.y, d.width, d.height);
                }
            }
        }
        let _cb = o_surf.frame(qh, ());
        o_surf.commit();
        self.needs_redraw = false;
    }
}

impl Dispatch<wl_registry::WlRegistry, ()> for GalleryApp {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        {
            state.dmabuf_caps.observe_registry_global(name, &interface, version);
            match interface.as_str() {
                "wl_compositor" => {
                    state.compositor = Some(registry.bind(name, version.min(4), qh, ()));
                }
                "wl_shm" => {
                    state.shm = Some(registry.bind(name, 1, qh, ()));
                }
                "wl_output" => {
                    state.output = Some(registry.bind(name, version.min(2), qh, ()));
                }
                "wl_seat" => {
                    state.seat = Some(registry.bind(name, version.min(5), qh, ()));
                }
                "z_glass_shell_v1" => {
                    state.glass_shell = Some(registry.bind(name, version.min(3), qh, ()));
                }
                _ => {}
            }
        }
    }
}

impl Dispatch<wl_compositor::WlCompositor, ()> for GalleryApp {
    fn event(_: &mut Self, _: &wl_compositor::WlCompositor, _: wl_compositor::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<wl_surface::WlSurface, ()> for GalleryApp {
    fn event(_: &mut Self, _: &wl_surface::WlSurface, _: wl_surface::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<wl_shm::WlShm, ()> for GalleryApp {
    fn event(_: &mut Self, _: &wl_shm::WlShm, _: wl_shm::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<wl_shm_pool::WlShmPool, ()> for GalleryApp {
    fn event(_: &mut Self, _: &wl_shm_pool::WlShmPool, _: wl_shm_pool::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<wl_buffer::WlBuffer, ShmBufferReleaseFlag> for GalleryApp {
    fn event(
        _: &mut Self,
        _: &wl_buffer::WlBuffer,
        event: wl_buffer::Event,
        data: &ShmBufferReleaseFlag,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_buffer::Event::Release = event {
            data.0.store(false, Ordering::Release);
        }
    }
}
impl Dispatch<z_glass_shell_v1::ZGlassShellV1, ()> for GalleryApp {
    fn event(_: &mut Self, _: &z_glass_shell_v1::ZGlassShellV1, _: z_glass_shell_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<z_glass_surface_v1::ZGlassSurfaceV1, ()> for GalleryApp {
    fn event(_: &mut Self, _: &z_glass_surface_v1::ZGlassSurfaceV1, _: z_glass_surface_v1::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<wl_callback::WlCallback, ()> for GalleryApp {
    fn event(
        state: &mut Self,
        _: &wl_callback::WlCallback,
        _: wl_callback::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if state.animate_live {
            state.cfg.anim_t += 1.0 / 60.0;
            if state.cfg.page == GalleryPage::Sweep {
                state.cfg.sweep_progress = (state.cfg.sweep_progress + state.sweep_step) % 1.0;
            }
            state.tracker.bump(InvalidationDomain::Dynamic);
            if state.transient_demo {
                let p = state.cfg.anim_t;
                state.transient.cursor_pos = (
                    720.0 + 360.0 * (p * 1.4).sin(),
                    440.0 + 180.0 * (p * 1.1).cos(),
                );
                state.transient.tooltip = Some(format!(
                    "Sweep {:.0}% · Transient Cursor",
                    state.cfg.sweep_progress * 100.0
                ));
                state.tracker.bump(InvalidationDomain::Transient);
            }
            state.needs_redraw = true;
        }
    }
}

impl Dispatch<wl_output::WlOutput, ()> for GalleryApp {
    fn event(
        state: &mut Self,
        _: &wl_output::WlOutput,
        event: wl_output::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_output::Event::Mode { width, height, .. } => {
                if width > 0 && height > 0 {
                    state.width = width as u32;
                    state.height = height as u32;
                    state.tracker.set_viewport(state.width, state.height);
                    state.needs_redraw = true;
                }
            }
            wl_output::Event::Scale { factor }
                if factor > 0 && state.tracker.set_scale(factor as f32) =>
            {
                state.needs_redraw = true;
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for GalleryApp {
    fn event(
        state: &mut Self,
        seat: &wl_seat::WlSeat,
        event: wl_seat::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(caps),
        } = event
        {
            if caps.contains(wl_seat::Capability::Pointer) && state.pointer.is_none() {
                state.pointer = Some(seat.get_pointer(qh, ()));
            }
            if caps.contains(wl_seat::Capability::Keyboard) && state.keyboard.is_none() {
                state.keyboard = Some(seat.get_keyboard(qh, ()));
            }
        }
    }
}

impl Dispatch<wl_pointer::WlPointer, ()> for GalleryApp {
    fn event(
        state: &mut Self,
        _: &wl_pointer::WlPointer,
        event: wl_pointer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_pointer::Event::Motion {
                surface_x,
                surface_y,
                ..
            } => {
                let pos = (surface_x as f32, surface_y as f32);
                state.pointer_pos = pos;
                state.transient.cursor_visible = true;
                state.transient.cursor_pos = pos;
                state.transient.tooltip = Some(format!("({:.0}, {:.0})", pos.0, pos.1));
                state.tracker.bump(InvalidationDomain::Transient);
                state.needs_redraw = true;
            }
            wl_pointer::Event::Button {
                button: 0x110,
                state: WEnum::Value(wl_pointer::ButtonState::Pressed),
                ..
            } => {
                let (px, py) = state.pointer_pos;
                for (page, rect, _) in page_nav_rects() {
                    if rect.contains(px, py) {
                        if state.cfg.page != page {
                            state.cfg.page = page;
                            state.tracker.bump(InvalidationDomain::Content);
                            state.needs_redraw = true;
                        }
                        break;
                    }
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for GalleryApp {
    fn event(
        state: &mut Self,
        _: &wl_keyboard::WlKeyboard,
        event: wl_keyboard::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_keyboard::Event::Key {
            key,
            state: WEnum::Value(wl_keyboard::KeyState::Pressed),
            ..
        } = event
        {
            match key {
                2 => {
                    state.cfg.page = GalleryPage::Controls;
                    state.tracker.bump(InvalidationDomain::Content);
                    state.needs_redraw = true;
                }
                3 => {
                    state.cfg.page = GalleryPage::Overlays;
                    state.tracker.bump(InvalidationDomain::Content);
                    state.needs_redraw = true;
                }
                4 => {
                    state.cfg.page = GalleryPage::Surfaces;
                    state.tracker.bump(InvalidationDomain::Content);
                    state.needs_redraw = true;
                }
                5 => {
                    state.cfg.page = GalleryPage::Sweep;
                    state.tracker.bump(InvalidationDomain::Content);
                    state.needs_redraw = true;
                }
                57 => {
                    // Space 切换波源方向（Style + Dynamic 精确失效）
                    state.cfg.sweep_origin = match state.cfg.sweep_origin {
                        SweepOrigin::Top => SweepOrigin::Center,
                        SweepOrigin::Center => SweepOrigin::Left,
                        SweepOrigin::Left => SweepOrigin::Bottom,
                        SweepOrigin::Bottom => SweepOrigin::Right,
                        SweepOrigin::Right => SweepOrigin::Top,
                    };
                    state.cfg.sweep_progress = 0.05;
                    state.animate_live = true;
                    state.tracker.bump(InvalidationDomain::Style);
                    state.tracker.bump(InvalidationDomain::Dynamic);
                    state.needs_redraw = true;
                }
                _ => {}
            }
        }
    }
}

fn main() {
    let mut palette = GlassPalette::light();
    let mut cfg = GalleryConfig::default();
    let mut animate_live = false;
    let mut sweep_step: f32 = 0.012;
    let mut transient_demo = false;
    let mut retained_enabled = RetainedLayerCache::from_env().is_enabled();
    let mut bench_cpu_frames: Option<usize> = None;
    let mut bench_damage_sweep_iters: Option<usize> = None;

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--atmosphere" => {
                if let Some(a) = args.next() {
                    let low = a.to_lowercase();
                    if low.contains("dark") || low == "glacier" || low == "obsidian" {
                        palette = GlassPalette::dark();
                    } else {
                        palette = GlassPalette::light();
                    }
                }
            }
            "--page" => {
                if let Some(p) = args.next() {
                    cfg.page = GalleryPage::from_str_lossy(&p);
                }
            }
            "--anim-t" => {
                if let Some(v) = args.next() {
                    cfg.anim_t = v.parse().unwrap_or(0.45);
                }
            }
            "--sweep-origin" => {
                if let Some(o) = args.next() {
                    let low = o.to_lowercase();
                    if low == "gather" || low == "ripple" {
                        cfg.gather_mode = true;
                    } else {
                        cfg.gather_mode = false;
                        cfg.sweep_origin = match low.as_str() {
                            "bottom" => SweepOrigin::Bottom,
                            "left" => SweepOrigin::Left,
                            "right" => SweepOrigin::Right,
                            "center" | "ring" => SweepOrigin::Center,
                            _ => SweepOrigin::Top,
                        };
                    }
                }
            }
            "--sweep-palette" => {
                if let Some(p) = args.next() {
                    cfg.sweep_palette = match p.to_lowercase().as_str() {
                        "green" => SweepPalettePreset::Green,
                        "ocean" => SweepPalettePreset::Ocean,
                        "sunset" | "coral" => SweepPalettePreset::SunsetCoral,
                        "aurora" | "violet" => SweepPalettePreset::AuroraViolet,
                        "emerald" | "mint" => SweepPalettePreset::EmeraldMint,
                        "candy" => SweepPalettePreset::Candy,
                        "mono" => SweepPalettePreset::Mono,
                        _ => SweepPalettePreset::GlacierCyan,
                    };
                }
            }
            "--sweep-progress" => {
                if let Some(v) = args.next() {
                    cfg.sweep_progress = v.parse().unwrap_or(0.46);
                }
            }
            "--sweep-step" => {
                if let Some(v) = args.next() {
                    sweep_step = v.parse().unwrap_or(0.012);
                }
            }
            "--dusk" => {
                if let Some(v) = args.next() {
                    cfg.sweep_dusk = v.parse().unwrap_or(0.09);
                }
            }
            "--retained-cache" => {
                if let Some(v) = args.next() {
                    retained_enabled =
                        !matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "false" | "off");
                }
            }
            "--transient-demo" => {
                transient_demo = true;
            }
            "--live" => {
                animate_live = true;
            }
            "--bench-cpu" => {
                let n: usize = args
                    .next()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(60)
                    .max(1);
                bench_cpu_frames = Some(n);
            }
            "--bench-damage-sweep" => {
                let n: usize = args
                    .next()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(80)
                    .max(5);
                bench_damage_sweep_iters = Some(n);
            }
            _ => {}
        }
    }

    if let Some(iters) = bench_damage_sweep_iters {
        run_client_damage_sweep_bench(iters);
        return;
    }

    if let Some(n) = bench_cpu_frames {
        let t_init0 = std::time::Instant::now();
        let mut painter = KitPainter::new();
        let init_ms = t_init0.elapsed().as_secs_f64() * 1000.0;

        let mut underlay_px = Pixmap::new(1440, 900).expect("underlay");
        let mut overlay_px = Pixmap::new(1440, 900).expect("overlay");
        let mut panels = Vec::with_capacity(64);
        let mut retained = RetainedLayerCache::new(retained_enabled);
        let mut tracker = InvalidationTracker::new(1440, 900, 1.0);
        let mut sweep = None;
        let mut tr = TransientOverlayState {
            cursor_visible: transient_demo,
            cursor_pos: (500.0, 240.0),
            tooltip: transient_demo.then(|| "Transient Cursor".into()),
            drag_preview: None,
            transition_alpha: 0.0,
        };

        let t_f1 = std::time::Instant::now();
        {
            let _ = retained.render_three_layers(
                &mut painter,
                tracker.static_stamp(),
                tracker.dynamic_version(),
                tracker.transient_version(),
                &mut underlay_px,
                &mut overlay_px,
                &mut panels,
                &mut sweep,
                |painter, u, o, p| {
                    let mut ss = None;
                    let mut sf = GlassFrameBuilder {
                        palette,
                        painter,
                        underlay: u,
                        overlay: o,
                        panels: p,
                        sweep: &mut ss,
                        pointer_pos: (500.0, 240.0),
                    };
                    render_gallery_page_static(&mut sf, &cfg);
                },
                |painter, u, o, p, sw| {
                    let mut df = GlassFrameBuilder {
                        palette,
                        painter,
                        underlay: u,
                        overlay: o,
                        panels: p,
                        sweep: sw,
                        pointer_pos: (500.0, 240.0),
                    };
                    render_gallery_page_dynamic(&mut df, &cfg)
                },
                |painter, u, o, p| {
                    let mut ts = None;
                    let mut tf = GlassFrameBuilder {
                        palette,
                        painter,
                        underlay: u,
                        overlay: o,
                        panels: p,
                        sweep: &mut ts,
                        pointer_pos: tr.cursor_pos,
                    };
                    render_gallery_page_transient(&mut tf, &tr)
                },
            );
        }
        let frame1_ms = t_f1.elapsed().as_secs_f64() * 1000.0;

        // 阶段 A：Dynamic Layer 动画帧均值（Static 命中，Dynamic 推进）
        let t_warm = std::time::Instant::now();
        for i in 0..n {
            cfg.anim_t += 1.0 / 60.0;
            if cfg.page == GalleryPage::Sweep {
                cfg.sweep_progress = (cfg.sweep_progress + 0.012) % 1.0;
            }
            tracker.bump(InvalidationDomain::Dynamic);
            let ptr = (500.0 + (i as f32 * 0.5) % 40.0, 240.0);
            if transient_demo {
                tr.cursor_pos = ptr;
                tracker.bump(InvalidationDomain::Transient);
            }
            let _ = retained.render_three_layers(
                &mut painter,
                tracker.static_stamp(),
                tracker.dynamic_version(),
                tracker.transient_version(),
                &mut underlay_px,
                &mut overlay_px,
                &mut panels,
                &mut sweep,
                |painter, u, o, p| {
                    let mut ss = None;
                    let mut sf = GlassFrameBuilder {
                        palette,
                        painter,
                        underlay: u,
                        overlay: o,
                        panels: p,
                        sweep: &mut ss,
                        pointer_pos: ptr,
                    };
                    render_gallery_page_static(&mut sf, &cfg);
                },
                |painter, u, o, p, sw| {
                    let mut df = GlassFrameBuilder {
                        palette,
                        painter,
                        underlay: u,
                        overlay: o,
                        panels: p,
                        sweep: sw,
                        pointer_pos: ptr,
                    };
                    render_gallery_page_dynamic(&mut df, &cfg)
                },
                |painter, u, o, p| {
                    let mut ts = None;
                    let mut tf = GlassFrameBuilder {
                        palette,
                        painter,
                        underlay: u,
                        overlay: o,
                        panels: p,
                        sweep: &mut ts,
                        pointer_pos: tr.cursor_pos,
                    };
                    render_gallery_page_transient(&mut tf, &tr)
                },
            );
        }
        let warm_avg_ms = t_warm.elapsed().as_secs_f64() * 1000.0 / n as f64;

        // 阶段 B：Transient-Only 光标/提示移动均值（Static 与 Dynamic 双命中，仅重绘 Layer 3）
        tr.cursor_visible = true;
        tr.tooltip = Some("Transient Cursor".into());
        let t_tr = std::time::Instant::now();
        for i in 0..n {
            tr.cursor_pos = (240.0 + (i as f32 * 7.0) % 900.0, 220.0 + (i as f32 * 4.0) % 460.0);
            tracker.bump(InvalidationDomain::Transient);
            let _ = retained.render_three_layers(
                &mut painter,
                tracker.static_stamp(),
                tracker.dynamic_version(),
                tracker.transient_version(),
                &mut underlay_px,
                &mut overlay_px,
                &mut panels,
                &mut sweep,
                |painter, u, o, p| {
                    let mut ss = None;
                    let mut sf = GlassFrameBuilder {
                        palette,
                        painter,
                        underlay: u,
                        overlay: o,
                        panels: p,
                        sweep: &mut ss,
                        pointer_pos: tr.cursor_pos,
                    };
                    render_gallery_page_static(&mut sf, &cfg);
                },
                |painter, u, o, p, sw| {
                    let mut df = GlassFrameBuilder {
                        palette,
                        painter,
                        underlay: u,
                        overlay: o,
                        panels: p,
                        sweep: sw,
                        pointer_pos: tr.cursor_pos,
                    };
                    render_gallery_page_dynamic(&mut df, &cfg)
                },
                |painter, u, o, p| {
                    let mut ts = None;
                    let mut tf = GlassFrameBuilder {
                        palette,
                        painter,
                        underlay: u,
                        overlay: o,
                        panels: p,
                        sweep: &mut ts,
                        pointer_pos: tr.cursor_pos,
                    };
                    render_gallery_page_transient(&mut tf, &tr)
                },
            );
        }
        let transient_avg_ms = t_tr.elapsed().as_secs_f64() * 1000.0 / n as f64;

        let stats = painter.text_cache_stats();
        let hit_rate = if stats.hits + stats.misses > 0 {
            100.0 * stats.hits as f64 / (stats.hits + stats.misses) as f64
        } else {
            0.0
        };
        let rstats = retained.stats();
        println!(
            "=== Liquid Glass Kit · 3-Layer Client CPU Benchmark (1440x900, Page={:?}, RetainedCache={}) ===",
            cfg.page, rstats.enabled
        );
        println!(
            "Font Family         : text={:?}, display={:?}",
            painter.text_family_name(),
            painter.display_family_name()
        );
        println!("Cold KitPainter::new: {:.2} ms", init_ms);
        println!("Cold Frame 1 CPU    : {:.2} ms (panels={})", frame1_ms, panels.len());
        println!(
            "Dynamic Layer Avg   : {:.2} ms/frame ({:.1} CPU FPS)",
            warm_avg_ms,
            1000.0 / warm_avg_ms.max(0.001)
        );
        println!(
            "Transient-Only Avg  : {:.3} ms/frame ({:.1} CPU FPS, Static+Dynamic hits)",
            transient_avg_ms,
            1000.0 / transient_avg_ms.max(0.001)
        );
        println!(
            "3-Layer Cache Stats : static_hits={}, static_misses={}, dynamic_hits={}, transient_updates={}, mem={:.2} MB, last_damage={:.2}%",
            rstats.hits,
            rstats.misses,
            rstats.dynamic_hits,
            rstats.transient_updates,
            rstats.memory_bytes as f64 / (1024.0 * 1024.0),
            rstats.last_damage_area_pct
        );
        println!(
            "Text LRU Cache      : hits={}, misses={}, hit_rate={:.1}%, entries={}, mem={:.1} KB",
            stats.hits,
            stats.misses,
            hit_rate,
            stats.entries,
            stats.bytes as f64 / 1024.0,
        );
        return;
    }

    let conn = Connection::connect_to_env().expect(
        "Failed to connect to Wayland compositor (set WAYLAND_DISPLAY and XDG_RUNTIME_DIR)",
    );
    let mut event_queue = conn.new_event_queue();
    let qh = event_queue.handle();

    let display = conn.display();
    let _registry = display.get_registry(&qh, ());

    let mut app = GalleryApp::new(
        palette,
        cfg,
        animate_live,
        retained_enabled,
        sweep_step,
        transient_demo,
    );
    event_queue.roundtrip(&mut app).expect("wayland initial roundtrip");
    event_queue.roundtrip(&mut app).expect("wayland output configure roundtrip");

    app.render_and_commit(&qh);
    conn.flush().expect("flush initial Wayland gallery commit");

    loop {
        if let Err(err) = event_queue.blocking_dispatch(&mut app) {
            eprintln!("Wayland gallery connection closed: {err}");
            break;
        }
        if app.needs_redraw {
            app.render_and_commit(&qh);
            if conn.flush().is_err() {
                break;
            }
        }
    }
}

fn swizzle_subrect(dst_bgra: &mut [u8], src_rgba: &[u8], w: usize, r: PhysicalRect) {
    let x0 = r.x.max(0) as usize;
    let y0 = r.y.max(0) as usize;
    let x1 = (r.x + r.width).max(0) as usize;
    let y1 = (r.y + r.height).max(0) as usize;
    let row_bytes = (x1 - x0) * 4;
    let stride = w * 4;
    for y in y0..y1 {
        let off = y * stride + x0 * 4;
        for (dst, src) in dst_bgra[off..off + row_bytes]
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(src_rgba[off..off + row_bytes].as_chunks::<4>().0.iter())
        {
            dst[0] = src[2];
            dst[1] = src[1];
            dst[2] = src[0];
            dst[3] = src[3];
        }
    }
}

fn run_client_damage_sweep_bench(iters: usize) {
    let (w, h) = (1440u32, 900u32);
    let mut src_u = Pixmap::new(w, h).unwrap();
    let mut src_o = Pixmap::new(w, h).unwrap();
    for (i, b) in src_u.data_mut().iter_mut().enumerate() {
        *b = (i.wrapping_mul(31) & 0xFF) as u8;
    }
    for (i, b) in src_o.data_mut().iter_mut().enumerate() {
        *b = (i.wrapping_mul(17) & 0xFF) as u8;
    }
    let mut dst_u = Pixmap::new(w, h).unwrap();
    let mut dst_o = Pixmap::new(w, h).unwrap();
    let mut shm_u = vec![0u8; (w * h * 4) as usize];
    let mut shm_o = vec![0u8; (w * h * 4) as usize];

    // 先测全屏连续基线（copy_from_slice + 线性 BGRA swizzle）
    let t_full = std::time::Instant::now();
    for _ in 0..iters {
        dst_u.data_mut().copy_from_slice(src_u.data());
        dst_o.data_mut().copy_from_slice(src_o.data());
        for (dst, src) in shm_u
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(dst_u.data().as_chunks::<4>().0.iter())
        {
            dst[0] = src[2];
            dst[1] = src[1];
            dst[2] = src[0];
            dst[3] = src[3];
        }
        for (dst, src) in shm_o
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(dst_o.data().as_chunks::<4>().0.iter())
        {
            dst[0] = src[2];
            dst[1] = src[1];
            dst[2] = src[0];
            dst[3] = src[3];
        }
    }
    let full_ms = t_full.elapsed().as_secs_f64() * 1000.0 / iters as f64;

    println!("=== Liquid Glass Kit · Client CPU Damage Sweep Stress Test (1440x900, {iters} iters) ===");
    println!("Full Contiguous Baseline (Restore + BGRA Swizzle x2): {:.3} ms/frame", full_ms);
    println!("| Target % | Rect (WxH) | Actual % | Partial (ms) | Full (ms) | Speedup | Winner |");
    println!("|---:|---|---:|---:|---:|---:|---|");

    for pct in [1.0f64, 5.8, 25.0, 50.0, 65.0, 75.0, 100.0] {
        let scale = (pct / 100.0).sqrt();
        let rw = ((w as f64 * scale).round() as i32).clamp(2, w as i32);
        let rh = ((h as f64 * scale).round() as i32).clamp(2, h as i32);
        let rect = PhysicalRect {
            x: (w as i32 - rw) / 2,
            y: (h as i32 - rh) / 2,
            width: rw,
            height: rh,
        };
        let actual_pct = 100.0 * (rw as f64 * rh as f64) / (w as f64 * h as f64);

        let t0 = std::time::Instant::now();
        for _ in 0..iters {
            copy_pixmap_subrect(&mut dst_u, &src_u, rect);
            copy_pixmap_subrect(&mut dst_o, &src_o, rect);
            swizzle_subrect(&mut shm_u, dst_u.data(), w as usize, rect);
            swizzle_subrect(&mut shm_o, dst_o.data(), w as usize, rect);
        }
        let partial_ms = t0.elapsed().as_secs_f64() * 1000.0 / iters as f64;
        let speedup = full_ms / partial_ms.max(0.0001);
        let winner = if partial_ms < full_ms { "Partial" } else { "Full" };
        println!(
            "| {:5.1}% | {:4}x{:<4} | {:6.2}% | {:12.3} | {:9.3} | {:6.2}x | {} |",
            pct, rw, rh, actual_pct, partial_ms, full_ms, speedup, winner
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paint_rect(px: &mut Pixmap, rect: PhysicalRect, rgba: [u8; 4]) {
        let w = px.width() as usize;
        let data = px.data_mut();
        for y in rect.y.max(0) as usize..(rect.y + rect.height) as usize {
            for x in rect.x.max(0) as usize..(rect.x + rect.width) as usize {
                let off = (y * w + x) * 4;
                data[off..off + 4].copy_from_slice(&rgba);
            }
        }
    }

    fn expected_bgra(px: &Pixmap) -> Vec<u8> {
        let mut out = vec![0u8; px.data().len()];
        upload_pixmap_regions_into_slice(&mut out, px.width(), px.height(), px, &[], true);
        out
    }

    #[test]
    fn double_buffered_shm_scheduler_prevents_tearing_and_syncs_partial_damage_bit_exact() {
        let (w, h) = (32u32, 24u32);
        let busy0 = Arc::new(AtomicBool::new(false));
        let busy1 = Arc::new(AtomicBool::new(false));
        let mut sched = DoubleSlotScheduler::new(Arc::clone(&busy0), Arc::clone(&busy1), w, h);
        let mut bufs = [vec![0u8; (w * h * 4) as usize], vec![0u8; (w * h * 4) as usize]];

        let mut px = Pixmap::new(w, h).unwrap();
        paint_rect(
            &mut px,
            PhysicalRect {
                x: 0,
                y: 0,
                width: w as i32,
                height: h as i32,
            },
            [10, 20, 30, 255],
        );

        // Frame 1: 全屏写入 Slot 0，Slot 0 保持 busy（模拟合成器正在持有/读取）
        let full = [PhysicalRect {
            x: 0,
            y: 0,
            width: w as i32,
            height: h as i32,
        }];
        let (s0, f0) = sched.plan_acquire(&full).expect("slot 0 must be free");
        assert_eq!(s0, 0);
        assert!(f0);
        upload_pixmap_regions_into_slice(&mut bufs[s0], w, h, &px, &sched.upload_scratch, f0);
        assert_eq!(bufs[0], expected_bgra(&px));
        assert!(busy0.load(Ordering::Acquire));

        // Frame 2: 局部脏区 A 写入 Slot 1（Slot 0 仍 busy，不可覆写！Slot 1 首次使用自动全量同步）
        let rect_a = PhysicalRect {
            x: 2,
            y: 2,
            width: 8,
            height: 6,
        };
        paint_rect(&mut px, rect_a, [200, 40, 80, 255]);
        let (s1, f1) = sched.plan_acquire(&[rect_a]).expect("slot 1 must be free");
        assert_eq!(s1, 1);
        assert!(f1, "fresh slot 1 must perform initial full sync");
        upload_pixmap_regions_into_slice(&mut bufs[s1], w, h, &px, &sched.upload_scratch, f1);
        assert_eq!(bufs[1], expected_bgra(&px));

        // 此时双槽均 busy：再次申请必须返回 None，绝不覆写正在读取的槽位
        assert!(!sched.has_free_slot());
        assert!(sched.plan_acquire(&[rect_a]).is_none());

        // 模拟合成器处理 Frame 2 commit 后发送 wl_buffer.release() 释放 Slot 0
        busy0.store(false, Ordering::Release);
        assert!(sched.has_free_slot());

        // Frame 3: 局部脏区 B 写入已释放的 Slot 0，自动补齐 Frame 2 的 rect_a 欠账 + Frame 3 的 rect_b
        let rect_b = PhysicalRect {
            x: 16,
            y: 10,
            width: 10,
            height: 8,
        };
        paint_rect(&mut px, rect_b, [30, 220, 140, 255]);
        let (s2, f2) = sched
            .plan_acquire(&[rect_b])
            .expect("released slot 0 must be acquired");
        assert_eq!(s2, 0);
        assert!(!f2, "steady-state partial damage should not force full upload");
        upload_pixmap_regions_into_slice(&mut bufs[s2], w, h, &px, &sched.upload_scratch, f2);
        assert_eq!(
            bufs[0],
            expected_bgra(&px),
            "slot 0 must be 100% bit-exact after syncing buffer_age=2 pending damage (rect_a + rect_b)"
        );

        // 模拟合成器释放 Slot 1 -> Frame 4 写入局部脏区 C 到 Slot 1，同步 rect_b + rect_c
        busy1.store(false, Ordering::Release);
        let rect_c = PhysicalRect {
            x: 4,
            y: 14,
            width: 6,
            height: 6,
        };
        paint_rect(&mut px, rect_c, [250, 190, 20, 255]);
        let (s3, f3) = sched
            .plan_acquire(&[rect_c])
            .expect("released slot 1 must be acquired");
        assert_eq!(s3, 1);
        assert!(!f3);
        upload_pixmap_regions_into_slice(&mut bufs[s3], w, h, &px, &sched.upload_scratch, f3);
        assert_eq!(bufs[1], expected_bgra(&px));
    }
}
