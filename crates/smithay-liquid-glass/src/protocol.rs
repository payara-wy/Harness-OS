use std::sync::Mutex;

use crate::types::{
    GlassDroplet, GlassInstance, GlassMaterial, GlassMorphBlob, GlassStyle, SweepWaveParams,
};

#[derive(Debug, Clone, Copy)]
pub struct PendingGlassPanel {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub style: GlassStyle,
}

/// 挂载到 Smithay / Wayland `WlSurface` 的双缓冲状态
/// 实现原生 Wayland 客户端液态玻璃几何、SDF 水滴/融液颈部、全屏色波与 `wl_surface.commit()` 的零帧差原子同步。
#[derive(Debug, Default)]
pub struct GlassSurfaceState {
    inner: Mutex<DoubleBufferedGlass>,
}

#[derive(Debug, Default)]
struct DoubleBufferedGlass {
    pending: Vec<PendingGlassPanel>,
    committed: Vec<PendingGlassPanel>,
    pending_sweep: SweepWaveParams,
    committed_sweep: SweepWaveParams,
    generation: u64,
}

/// 单个 Wayland Surface 允许挂起的最大玻璃面板数上限（防客户端恶意 OOM DoS）
pub const MAX_PENDING_GLASS_PANELS: usize = 512;

impl GlassSurfaceState {
    #[inline]
    fn lock_inner(&self) -> std::sync::MutexGuard<'_, DoubleBufferedGlass> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn clear_pending(&self) {
        let mut guard = self.lock_inner();
        guard.pending.clear();
        guard.pending_sweep = SweepWaveParams::default();
    }

    pub fn push_pending(&self, panel: PendingGlassPanel) {
        let mut guard = self.lock_inner();
        if guard.pending.len() < MAX_PENDING_GLASS_PANELS {
            guard.pending.push(panel);
        }
    }

    pub fn set_last_pending_optics(
        &self,
        material: GlassMaterial,
        dispersion: f32,
        bevel_ratio: f32,
        press_amount: f32,
        press_light: [f32; 4],
    ) {
        let mut guard = self.lock_inner();
        if let Some(last) = guard.pending.last_mut() {
            last.style.material = material;
            last.style.dispersion = dispersion;
            last.style.bevel_ratio = bevel_ratio;
            last.style.press_amount = press_amount;
            last.style.press_light = press_light;
        }
    }

    pub fn set_last_pending_corners(&self, radii: [f32; 4]) {
        let mut guard = self.lock_inner();
        if let Some(last) = guard.pending.last_mut() {
            last.style.corner_radii = radii;
            last.style.corner_radius = radii[0].max(radii[1]).max(radii[2]).max(radii[3]);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn set_last_pending_lens(
        &self,
        blur_edge: f32,
        magnification: f32,
        frost_amount: f32,
        inner_shading: f32,
        rim_intensity: f32,
        caustic_strength: f32,
        outline_rgba: [f32; 4],
        outline_width_px: f32,
    ) {
        let mut guard = self.lock_inner();
        if let Some(last) = guard.pending.last_mut() {
            last.style.blur_edge = blur_edge;
            last.style.magnification = magnification;
            last.style.frost_amount = frost_amount;
            last.style.inner_shading = inner_shading;
            last.style.rim_intensity = rim_intensity;
            last.style.caustic_strength = caustic_strength;
            last.style.outline_rgba = outline_rgba;
            last.style.outline_width_px = outline_width_px;
        }
    }

    pub fn set_last_pending_blob(&self, blob: GlassMorphBlob) {
        let mut guard = self.lock_inner();
        if let Some(last) = guard.pending.last_mut() {
            last.style.blob = blob;
        }
    }

    pub fn add_last_pending_droplet(&self, droplet: GlassDroplet) {
        let mut guard = self.lock_inner();
        if let Some(last) = guard.pending.last_mut() {
            for slot in &mut last.style.droplets {
                if slot.radius <= 0.0 {
                    *slot = droplet;
                    break;
                }
            }
        }
    }

    pub fn set_last_pending_motion(&self, stretch_x: f32, stretch_y: f32, glow_amount: f32) {
        let mut guard = self.lock_inner();
        if let Some(last) = guard.pending.last_mut() {
            last.style.stretch = [stretch_x.max(0.25), stretch_y.max(0.25)];
            last.style.glow_amount = glow_amount.max(0.0);
        }
    }

    pub fn set_pending_sweep(&self, sweep: SweepWaveParams) {
        let mut guard = self.lock_inner();
        guard.pending_sweep = sweep;
    }

    /// 在 `wl_surface.commit()` 回调中调用，将全部 pending 面板与色波参数原子切换为 committed
    pub fn commit(&self) {
        let mut guard = self.lock_inner();
        guard.committed = guard.pending.clone();
        guard.committed_sweep = guard.pending_sweep;
        guard.generation = guard.generation.wrapping_add(1);
    }

    pub fn committed_sweep(&self, surface_origin_x: f32, surface_origin_y: f32, scale: f32) -> SweepWaveParams {
        let guard = self.lock_inner();
        let mut s = guard.committed_sweep;
        s.origin_px[0] = (surface_origin_x + s.origin_px[0]) * scale;
        s.origin_px[1] = (surface_origin_y + s.origin_px[1]) * scale;
        s
    }

    /// 读取已提交的面板并转换为屏幕物理像素坐标下的 `GlassInstance`
    pub fn collect_instances(
        &self,
        surface_origin_x: f32,
        surface_origin_y: f32,
        scale: f32,
        out: &mut Vec<GlassInstance>,
    ) -> u64 {
        let guard = self.lock_inner();
        for panel in &guard.committed {
            let rect = [
                (surface_origin_x + panel.x) * scale,
                (surface_origin_y + panel.y) * scale,
                panel.width * scale,
                panel.height * scale,
            ];
            let mut style = panel.style;
            for r in &mut style.corner_radii {
                *r *= scale;
            }
            style.corner_radius *= scale;
            style.refraction_px *= scale;
            style.rim_width_px *= scale;
            style.shadow_bleed_px *= scale;
            style.outline_width_px *= scale;
            style.press_light[0] *= scale;
            style.press_light[1] *= scale;
            style.press_light[2] *= scale;
            style.blob.dx *= scale;
            style.blob.dy *= scale;
            style.blob.width *= scale;
            style.blob.height *= scale;
            style.blob.radius *= scale;
            style.blob.melt_k *= scale;
            style.blob.neck_x *= scale;
            style.blob.neck_width *= scale;
            for d in &mut style.droplets {
                d.dx *= scale;
                d.dy *= scale;
                d.radius *= scale;
                d.melt_k *= scale;
            }
            out.push(GlassInstance::from_rect_and_style(rect, style));
        }
        guard.generation
    }
}
