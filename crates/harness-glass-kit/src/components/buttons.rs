//! 按钮家族组件（1:1 复刻 `liquidglass.onemorethink.dev/docs`）：
//! 1. `GlassButton` — Clear/Tinted、Tint 0..1、四尺寸 sm/md/lg/xl、自定义圆角（如 Square Corners）、
//!    `icon_position` Start/End、悬停双轴异相果冻（HOVER_X/Y）、按压白光、橡皮筋牵拉 `pull`、相邻融液 `Cohesion`
//! 2. `GlassActionButton` — 悬空液滴 SDF 融桥吸入 → Pending 旋转弧 → Success 胀大注光 + 自绘对勾（可选 `reset_after` 裂回）/ Error 裂回重试
//! 3. `GlassButtonGroup` — 横向/纵向共享单玻璃体、Tinted/Clear、分隔线、`GlassButtonGroupText`、
//!    悬停/聚焦 `reveal` 图标文字展开动画（320ms / 250ms Quick）、整组悬停果冻微胀与分段注光

use smithay_liquid_glass::{GlassDroplet, GlassMorphBlob, GlassStyle};
use tiny_skia::Color;

use crate::canvas::{IconKind, KitPainter};
use crate::physics::{
    lerp, rubber_band_pull, smoothstep, GlassTempo, Spring1D, WobbleSpring, PRESS_SPRING,
};
use crate::theme::{
    contrast_ink_for_rgb, rgba_from_rgb, ControlSize, GlassFrameBuilder, IconPosition,
    Orientation, RectF,
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ButtonVariant {
    /// 通透折射水晶玻璃（`tint` 0.0 = 纯光学水滴，1.0 = 全不透明覆色）
    Clear { tint: f32 },
    /// 彩色实体透光玻璃（保留 3D 凸面暗槽、边缘透薄与锐利高光；自动根据明度切换深/白前景字）
    Tinted { rgb: [f32; 3] },
}

/// #1 `GlassButton` — 1:1 对齐 `liquidglass.onemorethink.dev/docs/button`
#[derive(Debug, Clone)]
pub struct GlassButton {
    pub label: String,
    pub icon: Option<IconKind>,
    pub icon_position: IconPosition,
    pub variant: ButtonVariant,
    pub size: ControlSize,
    pub rect: RectF,
    /// 可选自定义圆角（`None` = 全圆胶囊 `h * 0.5`；`Some(16.0)` = Square Corners `rounded-2xl`）
    pub corner_radius: Option<f32>,
    /// 按住拖拽橡皮筋跟随开关（默认 `true`；`false` 保持原位）
    pub pull: bool,
    pub disabled: bool,
    pub tempo: GlassTempo,
    pub hovered: bool,
    pub pressed: bool,
    pub hover_wobble: WobbleSpring,
    pub press_spring: Spring1D,
    pub drag_delta: (f32, f32),
    pub press_local: (f32, f32),
}

impl GlassButton {
    pub fn clear(label: impl Into<String>, rect: RectF, size: ControlSize, tint: f32) -> Self {
        Self {
            label: label.into(),
            icon: None,
            icon_position: IconPosition::Start,
            variant: ButtonVariant::Clear {
                tint: tint.clamp(0.0, 1.0),
            },
            size,
            rect,
            corner_radius: None,
            pull: true,
            disabled: false,
            tempo: GlassTempo::Default,
            hovered: false,
            pressed: false,
            hover_wobble: WobbleSpring::new(),
            press_spring: Spring1D::new(0.0, PRESS_SPRING),
            drag_delta: (0.0, 0.0),
            press_local: (0.0, 0.0),
        }
    }

    pub fn tinted(label: impl Into<String>, rect: RectF, size: ControlSize, rgb: [f32; 3]) -> Self {
        Self {
            label: label.into(),
            icon: None,
            icon_position: IconPosition::Start,
            variant: ButtonVariant::Tinted { rgb },
            size,
            rect,
            corner_radius: None,
            pull: true,
            disabled: false,
            tempo: GlassTempo::Default,
            hovered: false,
            pressed: false,
            hover_wobble: WobbleSpring::new(),
            press_spring: Spring1D::new(0.0, PRESS_SPRING),
            drag_delta: (0.0, 0.0),
            press_local: (0.0, 0.0),
        }
    }

    pub fn with_icon(mut self, icon: IconKind) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn with_icon_position(mut self, pos: IconPosition) -> Self {
        self.icon_position = pos;
        self
    }

    pub fn with_corner_radius(mut self, radius: f32) -> Self {
        self.corner_radius = Some(radius);
        self
    }

    pub fn with_pull(mut self, pull: bool) -> Self {
        self.pull = pull;
        self
    }

    pub fn with_tempo(mut self, tempo: GlassTempo) -> Self {
        self.tempo = tempo;
        self
    }

    pub fn set_hovered(&mut self, hovered: bool) {
        if self.disabled {
            return;
        }
        if self.hovered != hovered {
            self.hovered = hovered;
            if hovered {
                self.hover_wobble.set_target(1.045, 1.038);
                self.hover_wobble.impulse(0.65, -0.45);
            } else {
                self.hover_wobble.set_target(1.0, 1.0);
            }
        }
    }

    pub fn set_pressed(&mut self, pressed: bool, pointer_xy: Option<(f32, f32)>) {
        if self.disabled {
            return;
        }
        self.pressed = pressed;
        self.press_spring.set_target(if pressed { 1.0 } else { 0.0 });
        if let Some((px, py)) = pointer_xy {
            let (cx, cy) = self.rect.center();
            self.press_local = (px - cx, py - cy);
        }
        if !pressed {
            self.drag_delta = (0.0, 0.0);
        }
    }

    pub fn set_drag_delta(&mut self, dx: f32, dy: f32) {
        if self.pull && !self.disabled {
            self.drag_delta = (dx, dy);
        }
    }

    pub fn step(&mut self, dt: f32) -> bool {
        let a = self.hover_wobble.step(dt);
        let b = self.press_spring.step(dt);
        a || b
    }

    pub fn current_rect_and_style(&self, light_mode: bool) -> (RectF, GlassStyle) {
        let press = if self.disabled {
            0.0
        } else {
            self.press_spring.value.clamp(0.0, 1.0)
        };
        // 对齐上游 pull 物理：<= 72px 窄/圆钮从按压点立即跟随，宽按钮待指针越过边缘再跟随，最大 10px
        let (ox, oy, pull_sx, pull_sy) = if self.pull && !self.disabled {
            let max_pull = if self.rect.w <= 72.0 { 12.0 } else { 10.0 };
            let (eff_dx, eff_dy) = if self.rect.w <= 72.0 {
                self.drag_delta
            } else {
                let edge_x = (self.drag_delta.0.abs() - self.rect.w * 0.25).max(0.0)
                    * self.drag_delta.0.signum();
                let edge_y = (self.drag_delta.1.abs() - self.rect.h * 0.25).max(0.0)
                    * self.drag_delta.1.signum();
                (edge_x, edge_y)
            };
            rubber_band_pull(eff_dx, eff_dy, max_pull)
        } else {
            (0.0, 0.0, 1.0, 1.0)
        };

        let swell = 1.0 + 0.055 * press;
        let sx = (self.hover_wobble.x.value * swell).clamp(0.92, 1.16);
        let sy = (self.hover_wobble.y.value * swell).clamp(0.92, 1.16);

        let mut r = self.rect.scaled_from_center(sx, sy);
        r.x += ox;
        r.y += oy;

        let mut style = match self.variant {
            ButtonVariant::Clear { tint } => {
                let tint_rgb = if light_mode {
                    [1.0, 1.0, 1.0]
                } else {
                    [0.86, 0.93, 1.0]
                };
                GlassStyle::crystal_clear_button(r.h, tint_rgb, tint, press)
            }
            ButtonVariant::Tinted { rgb } => GlassStyle::crystal_tinted_button(r.h, rgb, press),
        };

        if let Some(cr) = self.corner_radius {
            let clamped = cr.clamp(0.0, r.h * 0.5);
            style.corner_radius = clamped;
            style.corner_radii = [clamped; 4];
        }

        style.stretch = [pull_sx, pull_sy];
        if press > 0.01 {
            style.press_light = [
                self.press_local.0,
                self.press_local.1,
                r.w.max(r.h) * 0.72,
                0.38 * press,
            ];
            style.glow_amount = 0.22 * press;
        }
        (r, style)
    }

    pub fn render(&self, frame: &mut GlassFrameBuilder) {
        let (r, style) = self.current_rect_and_style(frame.palette.is_light());
        frame.push_glass(r, style);
        self.paint_label(r, frame);
    }

    /// 相邻按钮 Cohesion 融液渲染：当两枚按钮靠近（间距 < 6px）或按压牵拉时共享单个连续液态 SDF 融合桥，
    /// 并且按压其中一枚时光芒可传导至另一枚。
    pub fn render_cohesion_pair(
        left: &GlassButton,
        right: &GlassButton,
        melt_k: f32,
        frame: &mut GlassFrameBuilder,
    ) {
        let (rl, mut sl) = left.current_rect_and_style(frame.palette.is_light());
        let (rr, sr) = right.current_rect_and_style(frame.palette.is_light());
        let (lcx, lcy) = rl.center();
        let (rcx, rcy) = rr.center();

        sl.blob = GlassMorphBlob {
            dx: rcx - lcx,
            dy: rcy - lcy,
            width: rr.w,
            height: rr.h,
            radius: sr.corner_radius,
            melt_k: melt_k.max(0.0),
            neck_x: (rcx - lcx) * 0.5,
            neck_width: 0.0,
        };
        // 若右钮被按压，将部分白光跨液桥传导进共享玻璃体
        if sr.press_light[3] > sl.press_light[3] {
            sl.press_light = [
                rcx - lcx + sr.press_light[0],
                rcy - lcy + sr.press_light[1],
                sr.press_light[2] * 1.2,
                sr.press_light[3] * 0.85,
            ];
        }
        frame.push_glass(rl, sl);
        left.paint_label(rl, frame);
        right.paint_label(rr, frame);
    }

    fn paint_label(&self, r: RectF, frame: &mut GlassFrameBuilder) {
        let alpha = if self.disabled { 128 } else { 246 };
        let fg = match self.variant {
            ButtonVariant::Tinted { rgb } => contrast_ink_for_rgb(rgb, alpha),
            ButtonVariant::Clear { tint } => {
                if !frame.palette.is_light() && tint > 0.62 {
                    Color::from_rgba8(18, 22, 28, alpha)
                } else if self.disabled {
                    frame.palette.ink_muted
                } else {
                    frame.palette.ink_primary
                }
            }
        };
        let fs = self.size.font_size();
        if let Some(icon) = self.icon {
            if self.label.is_empty() {
                let (cx, cy) = r.center();
                KitPainter::draw_icon(frame.overlay, icon, cx, cy, fs * 1.12, fg);
            } else {
                let icon_sz = fs * 0.94;
                let gap = 7.0;
                let tw = frame.painter.measure_text_width(&self.label, fs, true);
                let total = icon_sz + gap + tw;
                let start_x = r.x + (r.w - total) * 0.5;
                let cy = r.y + r.h * 0.5;
                let ty = r.y + (r.h - fs * 1.18) * 0.5;
                match self.icon_position {
                    IconPosition::Start => {
                        KitPainter::draw_icon(
                            frame.overlay,
                            icon,
                            start_x + icon_sz * 0.5,
                            cy,
                            icon_sz,
                            fg,
                        );
                        frame.painter.draw_text_left(
                            frame.overlay,
                            &self.label,
                            start_x + icon_sz + gap,
                            ty,
                            tw + 12.0,
                            fs,
                            true,
                            fg,
                        );
                    }
                    IconPosition::End => {
                        frame.painter.draw_text_left(
                            frame.overlay,
                            &self.label,
                            start_x,
                            ty,
                            tw + 12.0,
                            fs,
                            true,
                            fg,
                        );
                        KitPainter::draw_icon(
                            frame.overlay,
                            icon,
                            start_x + tw + gap + icon_sz * 0.5,
                            cy,
                            icon_sz,
                            fg,
                        );
                    }
                }
            }
        } else if !self.label.is_empty() {
            frame
                .painter
                .draw_text_centered(frame.overlay, &self.label, r, fs, true, fg);
        }
    }
}

/// #2 `GlassActionButton` — 悬空圆箭头液滴 SDF 融液吸入 + 异步状态机（Idle / Melting / Pending / Done / Error / Reset）
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ActionPhase {
    Idle,
    /// 按压瞬间液滴滑入胶囊形成液桥（`0.0..1.0`）
    Melting(f32),
    /// 异步执行中（旋转进度弧）
    Pending(f32),
    /// 执行完成（绿色/自定义色 Tinted 水晶态，带落定膨胀与自绘勾选）
    Done {
        /// 完成后的经过时间（秒）：`0..0.35s` 自绘勾选与落定胀大注光，超 `reset_after_sec` 裂回
        elapsed: f32,
    },
    /// 异步失败：液滴立刻重新裂出，显示 `error_label` 等待下次重试
    Error {
        /// 裂出动画进度 `0.0..=1.0`
        split: f32,
    },
    /// `reset()` / `resetAfter` 触发：液滴重新从胶囊平滑裂回悬空态
    Splitting(f32),
}

#[derive(Debug, Clone)]
pub struct GlassActionButton {
    pub idle_label: String,
    pub pending_label: String,
    pub done_label: String,
    pub error_label: String,
    pub icon: IconKind,
    pub variant: ButtonVariant,
    pub success_rgb: Option<[f32; 3]>,
    pub size: ControlSize,
    pub rect: RectF,
    pub phase: ActionPhase,
    /// 成功后自动裂回等待秒数（`0.0` = 保持融合态不重置）
    pub reset_after_sec: f32,
    /// 模拟演示失败开关（调用 `fail()` 可直接从代码触发）
    pub will_fail: bool,
    pub press_spring: Spring1D,
}

impl GlassActionButton {
    pub fn new(
        idle_label: impl Into<String>,
        pending_label: impl Into<String>,
        done_label: impl Into<String>,
        rect: RectF,
    ) -> Self {
        Self {
            idle_label: idle_label.into(),
            pending_label: pending_label.into(),
            done_label: done_label.into(),
            error_label: "Not sent, retry".into(),
            icon: IconKind::ArrowUpRight,
            variant: ButtonVariant::Clear { tint: 0.10 },
            success_rgb: None,
            size: ControlSize::Md,
            rect,
            phase: ActionPhase::Idle,
            reset_after_sec: 0.0,
            will_fail: false,
            press_spring: Spring1D::new(0.0, PRESS_SPRING),
        }
    }

    pub fn with_variant(mut self, variant: ButtonVariant) -> Self {
        self.variant = variant;
        self
    }

    pub fn with_icon(mut self, icon: IconKind) -> Self {
        self.icon = icon;
        self
    }

    pub fn with_error_label(mut self, label: impl Into<String>) -> Self {
        self.error_label = label.into();
        self
    }

    pub fn with_reset_after(mut self, seconds: f32) -> Self {
        self.reset_after_sec = seconds.max(0.0);
        self
    }

    pub fn trigger(&mut self) {
        self.phase = ActionPhase::Melting(0.0);
        self.press_spring.set_target(1.0);
    }

    pub fn fail(&mut self) {
        self.phase = ActionPhase::Error { split: 0.0 };
        self.press_spring.set_target(0.0);
    }

    /// 对应 `resetKey` 变化：从任意状态平滑裂出液滴返回 Idle
    pub fn reset(&mut self) {
        if !matches!(self.phase, ActionPhase::Idle) {
            self.phase = ActionPhase::Splitting(0.0);
            self.press_spring.set_target(0.0);
        }
    }

    pub fn step(&mut self, dt: f32) -> bool {
        let mut moving = self.press_spring.step(dt);
        match self.phase {
            ActionPhase::Idle => {}
            ActionPhase::Melting(p) => {
                let next = p + dt * 2.8;
                if next >= 1.0 {
                    self.phase = ActionPhase::Pending(0.0);
                    self.press_spring.set_target(0.0);
                } else {
                    self.phase = ActionPhase::Melting(next);
                }
                moving = true;
            }
            ActionPhase::Pending(t) => {
                let next = t + dt;
                if next >= 1.1 {
                    if self.will_fail {
                        self.phase = ActionPhase::Error { split: 0.0 };
                    } else {
                        self.phase = ActionPhase::Done { elapsed: 0.0 };
                    }
                } else {
                    self.phase = ActionPhase::Pending(next);
                }
                moving = true;
            }
            ActionPhase::Done { elapsed } => {
                let next = elapsed + dt;
                if self.reset_after_sec > 0.0 && next >= self.reset_after_sec {
                    self.phase = ActionPhase::Splitting(0.0);
                    moving = true;
                } else {
                    self.phase = ActionPhase::Done { elapsed: next };
                    if next < 0.65 || self.reset_after_sec > 0.0 {
                        moving = true;
                    }
                }
            }
            ActionPhase::Error { split } => {
                if split < 1.0 {
                    self.phase = ActionPhase::Error {
                        split: (split + dt * 3.0).min(1.0),
                    };
                    moving = true;
                }
            }
            ActionPhase::Splitting(s) => {
                let next = s + dt * 3.0;
                if next >= 1.0 {
                    self.phase = ActionPhase::Idle;
                } else {
                    self.phase = ActionPhase::Splitting(next);
                }
                moving = true;
            }
        }
        moving
    }

    fn base_style(&self, h: f32, press: f32, frame: &GlassFrameBuilder) -> (GlassStyle, Color) {
        match self.variant {
            ButtonVariant::Clear { tint } => (
                GlassStyle::crystal_clear_button(h, frame.palette.clear_glass_tint(), tint, press),
                frame.palette.ink_primary,
            ),
            ButtonVariant::Tinted { rgb } => (
                GlassStyle::crystal_tinted_button(h, rgb, press),
                contrast_ink_for_rgb(rgb, 248),
            ),
        }
    }

    pub fn render(&self, frame: &mut GlassFrameBuilder) {
        let light = frame.palette.is_light();
        let drop_r = self.rect.h * 0.46;

        match self.phase {
            ActionPhase::Idle => {
                let press = self.press_spring.value.clamp(0.0, 1.0);
                let (mut style, fg) = self.base_style(self.rect.h, press, frame);
                let dx = self.rect.w * 0.5 + 10.0 + drop_r;
                style.droplets[0] = GlassDroplet {
                    dx,
                    dy: 0.0,
                    radius: drop_r,
                    melt_k: 4.5,
                };
                frame.push_glass(self.rect, style);
                frame.painter.draw_text_centered(
                    frame.overlay,
                    &self.idle_label,
                    self.rect,
                    14.0,
                    true,
                    fg,
                );
                let (cx, cy) = self.rect.center();
                KitPainter::draw_icon(frame.overlay, self.icon, cx + dx, cy, 15.5, fg);
            }
            ActionPhase::Melting(m) => {
                let m = m.clamp(0.0, 1.0);
                let r = self.rect.scaled_from_center(1.0 + 0.04 * m, 1.0 + 0.04 * m);
                let (mut style, fg) = self.base_style(r.h, 0.75 * m, frame);
                let dx = lerp(r.w * 0.5 + 11.0 + drop_r, r.w * 0.5 + 1.0, m);
                let cur_r = drop_r * lerp(1.0, 0.80, m);
                let melt_k = lerp(16.0, 25.0, (m * std::f32::consts::PI).sin().max(0.55));
                style.droplets[0] = GlassDroplet {
                    dx,
                    dy: 0.0,
                    radius: cur_r,
                    melt_k,
                };
                style.press_light = [r.w * 0.35, 0.0, r.w * 0.65, 0.32 * m];
                frame.push_glass(r, style);
                frame.painter.draw_text_centered(
                    frame.overlay,
                    &self.idle_label,
                    r,
                    14.0,
                    true,
                    fg,
                );
                let (cx, cy) = r.center();
                let icon_a = ((1.0 - m * 0.85) * 235.0).round() as u8;
                let ic = Color::from_rgba8(
                    (fg.red() * 255.0).round() as u8,
                    (fg.green() * 255.0).round() as u8,
                    (fg.blue() * 255.0).round() as u8,
                    icon_a,
                );
                KitPainter::draw_icon(frame.overlay, self.icon, cx + dx, cy, 15.0, ic);
            }
            ActionPhase::Splitting(s) => {
                let m = 1.0 - s.clamp(0.0, 1.0);
                let (mut style, fg) = self.base_style(self.rect.h, 0.25 * m, frame);
                let dx = lerp(self.rect.w * 0.5 + 10.0 + drop_r, self.rect.w * 0.5, m);
                let melt_k = lerp(4.5, 22.0, (m * std::f32::consts::PI).sin());
                style.droplets[0] = GlassDroplet {
                    dx,
                    dy: 0.0,
                    radius: drop_r * lerp(1.0, 0.82, m),
                    melt_k,
                };
                frame.push_glass(self.rect, style);
                frame.painter.draw_text_centered(
                    frame.overlay,
                    &self.idle_label,
                    self.rect,
                    14.0,
                    true,
                    fg,
                );
                let (cx, cy) = self.rect.center();
                KitPainter::draw_icon(frame.overlay, self.icon, cx + dx, cy, 15.0, fg);
            }
            ActionPhase::Pending(t) => {
                let (mut style, fg) = self.base_style(self.rect.h, 0.15, frame);
                if matches!(self.variant, ButtonVariant::Clear { .. }) {
                    style.outline_rgba = if light {
                        [0.0, 0.48, 1.0, 0.30]
                    } else {
                        [0.35, 0.72, 1.0, 0.38]
                    };
                    style.outline_width_px = 1.0;
                }
                frame.push_glass(self.rect, style);
                let cy = self.rect.y + self.rect.h * 0.5;
                let spin_x = self.rect.x + 22.0;
                let spin_col = match self.variant {
                    ButtonVariant::Clear { .. } => rgba_from_rgb(frame.palette.accent_blue, 240),
                    ButtonVariant::Tinted { .. } => fg,
                };
                KitPainter::stroke_arc(
                    frame.overlay,
                    spin_x,
                    cy,
                    6.8,
                    t * 5.6,
                    3.8,
                    2.1,
                    spin_col,
                );
                frame.painter.draw_text_left(
                    frame.overlay,
                    &self.pending_label,
                    spin_x + 15.0,
                    self.rect.y + (self.rect.h - 16.5) * 0.5,
                    self.rect.w - 38.0,
                    13.8,
                    true,
                    fg,
                );
            }
            ActionPhase::Done { elapsed } => {
                // 落定瞬间从中心胀大并注光（0..0.45s），随后回落，同时勾选符号逐笔自绘
                let pop = (1.0 - (elapsed / 0.45).clamp(0.0, 1.0)) * (elapsed * 14.0).sin().max(0.0);
                let r = self
                    .rect
                    .scaled_from_center(1.0 + 0.065 * pop, 1.0 + 0.055 * pop);
                let rgb = self.success_rgb.unwrap_or(frame.palette.accent_green);
                let mut style = GlassStyle::crystal_tinted_button(r.h, rgb, pop * 0.6);
                if pop > 0.02 {
                    style.press_light = [0.0, 0.0, r.w * 0.72, 0.45 * pop];
                    style.glow_amount = 0.25 * pop;
                }
                frame.push_glass(r, style);
                let fg = contrast_ink_for_rgb(rgb, 248);
                let tw = frame.painter.measure_text_width(&self.done_label, 14.0, true);
                let total = 15.5 + 7.0 + tw;
                let sx = r.x + (r.w - total) * 0.5;
                let cy = r.y + r.h * 0.5;
                let check_p = smoothstep(0.0, 0.28, elapsed.max(0.28));
                KitPainter::draw_check_animated(frame.overlay, sx + 8.0, cy, 15.0, check_p, fg);
                frame.painter.draw_text_left(
                    frame.overlay,
                    &self.done_label,
                    sx + 22.5,
                    r.y + (r.h - 16.5) * 0.5,
                    tw + 8.0,
                    14.0,
                    true,
                    fg,
                );
            }
            ActionPhase::Error { split } => {
                let s = split.clamp(0.0, 1.0);
                let rgb = frame.palette.accent_red;
                let mut style = GlassStyle::crystal_tinted_button(self.rect.h, rgb, 0.0);
                let dx = lerp(self.rect.w * 0.5, self.rect.w * 0.5 + 10.0 + drop_r, s);
                style.droplets[0] = GlassDroplet {
                    dx,
                    dy: 0.0,
                    radius: drop_r * lerp(0.8, 1.0, s),
                    melt_k: lerp(18.0, 4.5, s),
                };
                frame.push_glass(self.rect, style);
                let white = Color::from_rgba8(255, 255, 255, 248);
                frame.painter.draw_text_centered(
                    frame.overlay,
                    &self.error_label,
                    self.rect,
                    13.5,
                    true,
                    white,
                );
                let (cx, cy) = self.rect.center();
                KitPainter::draw_icon(frame.overlay, IconKind::RotateCcw, cx + dx, cy, 14.0, white);
            }
        }
    }
}

/// #3 `GlassButtonGroup` 内部条目：可点击按钮项（支持 `reveal` 图标展开文字）、非按钮静态文字、或分隔线
#[derive(Debug, Clone)]
pub enum ButtonGroupEntry {
    Item {
        icon: Option<IconKind>,
        label: String,
        /// `Some(word)` = 静息仅图标，悬停/聚焦平滑展开文字（320ms / 250ms Quick）
        reveal_label: Option<String>,
        /// 展开进度 `0.0..=1.0`（`--glass-open: 1` 可固定展开）
        reveal_progress: f32,
        reveal_open: bool,
        disabled: bool,
    },
    /// `GlassButtonGroupText` — 不可点击的上下文标签（如分支名 `main` 或计数）
    Text {
        icon: Option<IconKind>,
        text: String,
    },
    /// `GlassButtonGroupSeparator` — 自动随水平/垂直方向旋转的分隔细线
    Separator,
}

/// #3 `GlassButtonGroup` — 多个操作共享一枚连续液态玻璃本体（支持横/纵向、Tinted/Clear、Reveal 展开、整组悬停果冻微胀）
#[derive(Debug, Clone)]
pub struct GlassButtonGroup {
    pub entries: Vec<ButtonGroupEntry>,
    pub rect: RectF,
    pub orientation: Orientation,
    pub material: ButtonVariant,
    pub size: ControlSize,
    pub tempo: GlassTempo,
    pub hovered: bool,
    pub active_index: Option<usize>,
    pub pressed_index: Option<usize>,
    pub hover_wobble: WobbleSpring,
    pub press_spring: Spring1D,
}

impl GlassButtonGroup {
    /// 快捷构建水平文字/图标按钮组（兼容旧调用签名）
    pub fn new(items: Vec<(Option<IconKind>, String)>, rect: RectF, active_index: usize) -> Self {
        let mut entries = Vec::with_capacity(items.len() * 2);
        for (i, (icon, label)) in items.into_iter().enumerate() {
            if i > 0 {
                entries.push(ButtonGroupEntry::Separator);
            }
            entries.push(ButtonGroupEntry::Item {
                icon,
                label,
                reveal_label: None,
                reveal_progress: 0.0,
                reveal_open: false,
                disabled: false,
            });
        }
        Self {
            entries,
            rect,
            orientation: Orientation::Horizontal,
            material: ButtonVariant::Clear { tint: 0.14 },
            size: ControlSize::Md,
            tempo: GlassTempo::Default,
            hovered: false,
            active_index: Some(active_index),
            pressed_index: None,
            hover_wobble: WobbleSpring::new(),
            press_spring: Spring1D::new(0.0, PRESS_SPRING),
        }
    }

    pub fn from_entries(
        entries: Vec<ButtonGroupEntry>,
        rect: RectF,
        orientation: Orientation,
        material: ButtonVariant,
    ) -> Self {
        Self {
            entries,
            rect,
            orientation,
            material,
            size: ControlSize::Md,
            tempo: GlassTempo::Default,
            hovered: false,
            active_index: None,
            pressed_index: None,
            hover_wobble: WobbleSpring::new(),
            press_spring: Spring1D::new(0.0, PRESS_SPRING),
        }
    }

    pub fn set_hovered(&mut self, hovered: bool) {
        if self.hovered != hovered {
            self.hovered = hovered;
            if hovered {
                self.hover_wobble.set_target(1.035, 1.030);
                self.hover_wobble.impulse(0.45, -0.30);
            } else {
                self.hover_wobble.set_target(1.0, 1.0);
            }
        }
    }

    pub fn set_pressed_index(&mut self, idx: Option<usize>) {
        self.pressed_index = idx;
        self.press_spring
            .set_target(if idx.is_some() { 1.0 } else { 0.0 });
    }

    pub fn step(&mut self, dt: f32) -> bool {
        let mut moving = self.hover_wobble.step(dt) | self.press_spring.step(dt);
        let speed = 1.0 / self.tempo.reveal_duration();
        for entry in &mut self.entries {
            if let ButtonGroupEntry::Item {
                reveal_label: Some(_),
                reveal_progress,
                reveal_open,
                ..
            } = entry
            {
                let target = if *reveal_open { 1.0 } else { 0.0 };
                if (*reveal_progress - target).abs() > 0.002 {
                    if *reveal_progress < target {
                        *reveal_progress = (*reveal_progress + dt * speed).min(target);
                    } else {
                        *reveal_progress = (*reveal_progress - dt * speed).max(target);
                    }
                    moving = true;
                }
            }
        }
        moving
    }

    pub fn render(&self, frame: &mut GlassFrameBuilder) {
        if self.entries.is_empty() {
            return;
        }
        let press = self.press_spring.value.clamp(0.0, 1.0);
        let swell = 1.0 + 0.03 * press;
        let r = self.rect.scaled_from_center(
            (self.hover_wobble.x.value * swell).clamp(0.95, 1.09),
            (self.hover_wobble.y.value * swell).clamp(0.95, 1.09),
        );

        let content_entries: Vec<(usize, &ButtonGroupEntry)> = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| !matches!(e, ButtonGroupEntry::Separator))
            .collect();
        let n = content_entries.len().max(1);

        // 权重计算：支持 reveal 项展开时动态扩张占用宽度，其余项平滑让位
        let mut weights = Vec::with_capacity(n);
        for (_, e) in &content_entries {
            let w = match e {
                ButtonGroupEntry::Item {
                    label,
                    reveal_label: Some(_),
                    reveal_progress,
                    ..
                } => lerp(0.75, 1.65, smoothstep(0.0, 1.0, *reveal_progress))
                    .max(if label.is_empty() { 0.75 } else { 1.2 }),
                ButtonGroupEntry::Item {
                    icon: Some(_),
                    label,
                    ..
                } if label.is_empty() => 0.78,
                _ => 1.0,
            };
            weights.push(w);
        }
        let w_sum: f32 = weights.iter().sum::<f32>().max(1.0);

        let mut seg_rects = Vec::with_capacity(n);
        match self.orientation {
            Orientation::Horizontal => {
                let mut cur_x = r.x;
                for &w in &weights {
                    let sw = r.w * (w / w_sum);
                    seg_rects.push(RectF::new(cur_x, r.y, sw, r.h));
                    cur_x += sw;
                }
            }
            Orientation::Vertical => {
                let mut cur_y = r.y;
                for &w in &weights {
                    let sh = r.h * (w / w_sum);
                    seg_rects.push(RectF::new(r.x, cur_y, r.w, sh));
                    cur_y += sh;
                }
            }
        }

        // 活跃段柔色底衬画在 Underlay（仅 Clear 模式）
        if matches!(self.material, ButtonVariant::Clear { .. }) {
            if let Some(aidx) = self.active_index.filter(|&i| i < seg_rects.len()) {
                let ar = seg_rects[aidx].inset(4.0, 4.0);
                let tint_col = if frame.palette.is_light() {
                    rgba_from_rgb(frame.palette.accent_blue, 34)
                } else {
                    rgba_from_rgb(frame.palette.accent_blue, 68)
                };
                KitPainter::fill_rounded_rect(
                    frame.underlay,
                    ar,
                    (ar.h.min(ar.w) * 0.5).max(8.0),
                    tint_col,
                );
            }
        }

        let short_side = r.w.min(r.h);
        let mut style = match self.material {
            ButtonVariant::Clear { tint } => GlassStyle::crystal_clear_button(
                short_side,
                frame.palette.clear_glass_tint(),
                tint,
                press * 0.45,
            ),
            ButtonVariant::Tinted { rgb } => {
                GlassStyle::crystal_tinted_button(short_side, rgb, press * 0.45)
            }
        };
        if self.orientation == Orientation::Vertical {
            let vr = (r.w * 0.44).min(22.0);
            style.corner_radius = vr;
            style.corner_radii = [vr; 4];
        }
        if let Some(pidx) = self.pressed_index.filter(|&i| i < seg_rects.len()) {
            let (cx, cy) = r.center();
            let (scx, scy) = seg_rects[pidx].center();
            style.press_light = [
                scx - cx,
                scy - cy,
                seg_rects[pidx].w.max(seg_rects[pidx].h) * 0.95,
                0.46 * press.max(0.6),
            ];
        }
        frame.push_glass(r, style);

        // 计算分隔线位置与前景文字颜色
        let base_fg = match self.material {
            ButtonVariant::Tinted { rgb } => contrast_ink_for_rgb(rgb, 246),
            ButtonVariant::Clear { .. } => frame.palette.ink_primary,
        };
        let sep_col = match self.material {
            ButtonVariant::Tinted { rgb } => contrast_ink_for_rgb(rgb, 56),
            ButtonVariant::Clear { .. } => frame.palette.divider,
        };

        let mut content_slot = 0usize;
        for entry in &self.entries {
            match entry {
                ButtonGroupEntry::Separator => {
                    if content_slot > 0 && content_slot < seg_rects.len() {
                        let seg = seg_rects[content_slot];
                        match self.orientation {
                            Orientation::Horizontal => {
                                KitPainter::stroke_line(
                                    frame.overlay,
                                    seg.x,
                                    r.y + 9.0,
                                    seg.x,
                                    r.y + r.h - 9.0,
                                    1.0,
                                    sep_col,
                                );
                            }
                            Orientation::Vertical => {
                                KitPainter::stroke_line(
                                    frame.overlay,
                                    r.x + 9.0,
                                    seg.y,
                                    r.x + r.w - 9.0,
                                    seg.y,
                                    1.0,
                                    sep_col,
                                );
                            }
                        }
                    }
                }
                ButtonGroupEntry::Text { icon, text } => {
                    let seg = seg_rects[content_slot];
                    let muted_fg = Color::from_rgba8(
                        (base_fg.red() * 255.0).round() as u8,
                        (base_fg.green() * 255.0).round() as u8,
                        (base_fg.blue() * 255.0).round() as u8,
                        185,
                    );
                    Self::paint_segment(frame, seg, *icon, text, 1.0, muted_fg);
                    content_slot += 1;
                }
                ButtonGroupEntry::Item {
                    icon,
                    label,
                    reveal_label,
                    reveal_progress,
                    disabled,
                    ..
                } => {
                    let seg = seg_rects[content_slot];
                    let is_active = self.active_index == Some(content_slot)
                        && matches!(self.material, ButtonVariant::Clear { .. });
                    let fg = if *disabled {
                        Color::from_rgba8(
                            (base_fg.red() * 255.0).round() as u8,
                            (base_fg.green() * 255.0).round() as u8,
                            (base_fg.blue() * 255.0).round() as u8,
                            110,
                        )
                    } else if is_active {
                        rgba_from_rgb(frame.palette.accent_blue, 245)
                    } else {
                        base_fg
                    };

                    if let Some(rev) = reveal_label {
                        let rp = smoothstep(0.0, 1.0, *reveal_progress);
                        Self::paint_segment(frame, seg, *icon, rev, rp, fg);
                    } else {
                        Self::paint_segment(frame, seg, *icon, label, 1.0, fg);
                    }
                    content_slot += 1;
                }
            }
        }
    }

    fn paint_segment(
        frame: &mut GlassFrameBuilder,
        seg: RectF,
        icon: Option<IconKind>,
        label: &str,
        label_vis: f32,
        fg: Color,
    ) {
        let fs = 13.0;
        let show_text = !label.is_empty() && label_vis > 0.08;
        match (icon, show_text) {
            (Some(ic), false) => {
                let (cx, cy) = seg.center();
                KitPainter::draw_icon(frame.overlay, ic, cx, cy, 15.0, fg);
            }
            (Some(ic), true) => {
                let tw = frame.painter.measure_text_width(label, fs, true) * label_vis;
                let gap = 5.5 * label_vis;
                let total = 14.5 + gap + tw;
                let lx = seg.x + (seg.w - total) * 0.5;
                let cy = seg.y + seg.h * 0.5;
                KitPainter::draw_icon(frame.overlay, ic, lx + 7.2, cy, 14.2, fg);
                let text_col = Color::from_rgba8(
                    (fg.red() * 255.0).round() as u8,
                    (fg.green() * 255.0).round() as u8,
                    (fg.blue() * 255.0).round() as u8,
                    ((fg.alpha() * 255.0) * label_vis).round() as u8,
                );
                frame.painter.draw_text_clipped(
                    frame.overlay,
                    label,
                    lx + 14.5 + gap,
                    seg.y + (seg.h - fs * 1.18) * 0.5,
                    fs,
                    true,
                    text_col,
                    seg.inset(3.0, 1.0),
                );
            }
            (None, true) => {
                frame
                    .painter
                    .draw_text_centered(frame.overlay, label, seg, fs, true, fg);
            }
            (None, false) => {}
        }
    }
}
