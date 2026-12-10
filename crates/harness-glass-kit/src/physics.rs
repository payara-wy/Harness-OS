//! 精确解析弹簧物理与液态形变动力学
//!
//! 完整复刻 `bilalgursen/liquid-glass` (`controls/glass/physics.ts`) 的解析闭式二阶阻尼弹簧、
//! 双轴异相果冻悬停晃动（HOVER_X / HOVER_Y）、橡皮筋拖拽回弹、速度拉伸、
//! `pressedLens` 磨砂-水晶透镜动态材质映射、Accordion 三次贝塞尔曲线与 Input 报错抖动。

use smithay_liquid_glass::{GlassStyle, SweepWaveParams};

/// 全局/单组件动效节拍（对齐 `bilalgursen/liquid-glass` `tempo: 'default' | 'quick'`）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GlassTempo {
    /// 套件原生沉稳弹性节拍
    #[default]
    Default,
    /// Emil Kowalski 快速利落节拍（250ms 展开 / 200ms 收起 / 0.30s 手风琴）
    Quick,
}

impl GlassTempo {
    pub fn popup_spring(self) -> SpringParams {
        match self {
            Self::Default => POP_SPRING,
            Self::Quick => POP_SPRING_QUICK,
        }
    }

    pub fn accordion_pill_duration(self, opening: bool) -> f32 {
        match (self, opening) {
            (Self::Default, true) => 0.45,
            (Self::Default, false) => 0.38,
            (Self::Quick, true) => 0.30,
            (Self::Quick, false) => 0.25,
        }
    }

    pub fn accordion_tiles_spring(self, bounce: bool) -> SpringParams {
        match (self, bounce) {
            (Self::Default, true) => TILES_SPRING_BOUNCE,
            (Self::Default, false) => TILES_SPRING_FLAT,
            (Self::Quick, true) => TILES_SPRING_QUICK_BOUNCE,
            (Self::Quick, false) => TILES_SPRING_QUICK_FLAT,
        }
    }

    pub fn reveal_duration(self) -> f32 {
        match self {
            Self::Default => 0.32,
            Self::Quick => 0.25,
        }
    }
}

/// 弹簧参数（自然角频率 `omega` 与阻尼比 `zeta`）
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpringParams {
    pub omega: f32,
    pub zeta: f32,
}

/// X 轴悬停果冻弹簧（较快，与 Y 轴异相形成真实液滴晃动）
pub const HOVER_X: SpringParams = SpringParams {
    omega: 17.0,
    zeta: 0.42,
};

/// Y 轴悬停果冻弹簧（较慢低阻尼，滞后于 X 轴形成柔和果冻波纹）
pub const HOVER_Y: SpringParams = SpringParams {
    omega: 12.0,
    zeta: 0.34,
};

/// 按压胀大与透镜绽放弹簧
pub const PRESS_SPRING: SpringParams = SpringParams {
    omega: 16.0,
    zeta: 0.60,
};

/// Tabs / Slider / Switch 位置追随弹簧
pub const TRAVEL_SPRING: SpringParams = SpringParams {
    omega: 19.0,
    zeta: 0.72,
};

/// 弹窗 / 下拉 / Popover / Menu 默认弹性弹簧（轻度超调落定）
pub const POP_SPRING: SpringParams = SpringParams {
    omega: 15.0,
    zeta: 0.64,
};

/// Quick 节拍弹窗弹簧（250ms 级收放）
pub const POP_SPRING_QUICK: SpringParams = SpringParams {
    omega: 22.0,
    zeta: 0.74,
};

/// Accordion Tiles 弹性展开弹簧（~10% 超调落定，对应 `bounce: true`）
pub const TILES_SPRING_BOUNCE: SpringParams = SpringParams {
    omega: 16.5,
    zeta: 0.58,
};

/// Accordion Tiles 无超调平滑弹簧（对应 `bounce: false`）
pub const TILES_SPRING_FLAT: SpringParams = SpringParams {
    omega: 16.5,
    zeta: 1.0,
};

/// Accordion Tiles Quick 节拍弹性弹簧
pub const TILES_SPRING_QUICK_BOUNCE: SpringParams = SpringParams {
    omega: 23.0,
    zeta: 0.64,
};

/// Accordion Tiles Quick 节拍无超调弹簧
pub const TILES_SPRING_QUICK_FLAT: SpringParams = SpringParams {
    omega: 23.0,
    zeta: 1.0,
};

/// 一维解析阻尼弹簧状态（无欧拉数值漂移）
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spring1D {
    pub value: f32,
    pub velocity: f32,
    pub target: f32,
    pub params: SpringParams,
}

impl Spring1D {
    pub fn new(initial: f32, params: SpringParams) -> Self {
        Self {
            value: initial,
            velocity: 0.0,
            target: initial,
            params,
        }
    }

    pub fn set_target(&mut self, target: f32) {
        self.target = target;
    }

    pub fn snap(&mut self, value: f32) {
        self.value = value;
        self.target = value;
        self.velocity = 0.0;
    }

    /// 闭式解析步进 `dt` 秒，返回是否仍在运动中
    pub fn step(&mut self, dt: f32) -> bool {
        let (v, vel, moving) = step_spring(
            self.value,
            self.velocity,
            self.target,
            self.params.omega,
            self.params.zeta,
            dt,
        );
        self.value = v;
        self.velocity = vel;
        moving
    }
}

/// 精确闭式二阶阻尼谐振子步进（兼容欠阻尼 `zeta < 1`、临界阻尼 `zeta == 1`、过阻尼 `zeta > 1`）
pub fn step_spring(
    value: f32,
    velocity: f32,
    target: f32,
    omega: f32,
    zeta: f32,
    dt: f32,
) -> (f32, f32, bool) {
    let dt = dt.clamp(0.0, 0.05);
    let x0 = value - target;
    let v0 = velocity;

    if x0.abs() < 1e-4 && v0.abs() < 1e-4 {
        return (target, 0.0, false);
    }

    let (x, v) = if zeta < 0.999 {
        let wd = omega * (1.0 - zeta * zeta).sqrt();
        let decay = (-zeta * omega * dt).exp();
        let cos_t = (wd * dt).cos();
        let sin_t = (wd * dt).sin();
        let a = x0;
        let b = (v0 + zeta * omega * x0) / wd;
        let x_new = decay * (a * cos_t + b * sin_t);
        let v_new = decay
            * ((-zeta * omega * a + wd * b) * cos_t + (-zeta * omega * b - wd * a) * sin_t);
        (x_new, v_new)
    } else if zeta <= 1.001 {
        let decay = (-omega * dt).exp();
        let a = x0;
        let b = v0 + omega * x0;
        let x_new = decay * (a + b * dt);
        let v_new = decay * (b - omega * (a + b * dt));
        (x_new, v_new)
    } else {
        let s = (zeta * zeta - 1.0).sqrt();
        let r1 = -omega * (zeta - s);
        let r2 = -omega * (zeta + s);
        let c1 = (v0 - r2 * x0) / (r1 - r2);
        let c2 = x0 - c1;
        let e1 = (r1 * dt).exp();
        let e2 = (r2 * dt).exp();
        let x_new = c1 * e1 + c2 * e2;
        let v_new = c1 * r1 * e1 + c2 * r2 * e2;
        (x_new, v_new)
    };

    if x.abs() < 1e-4 && v.abs() < 1e-4 {
        (target, 0.0, false)
    } else {
        (target + x, v, true)
    }
}

/// 悬停双轴果冻形变（`sx`, `sy`）：按钮悬停时 X 轴快于 Y 轴产生液滴弹性轻颤
#[derive(Debug, Clone, Copy)]
pub struct WobbleSpring {
    pub x: Spring1D,
    pub y: Spring1D,
}

impl WobbleSpring {
    pub fn new() -> Self {
        Self {
            x: Spring1D::new(1.0, HOVER_X),
            y: Spring1D::new(1.0, HOVER_Y),
        }
    }

    pub fn set_target(&mut self, scale_x: f32, scale_y: f32) {
        self.x.set_target(scale_x);
        self.y.set_target(scale_y);
    }

    pub fn impulse(&mut self, vx: f32, vy: f32) {
        self.x.velocity += vx;
        self.y.velocity += vy;
    }

    pub fn step(&mut self, dt: f32) -> bool {
        let a = self.x.step(dt);
        let b = self.y.step(dt);
        a || b
    }
}

impl Default for WobbleSpring {
    fn default() -> Self {
        Self::new()
    }
}

/// 橡皮筋牵拉位移与体积守恒果冻拉伸（对齐 Button `pull`：窄按钮 `<= 72px` 从按压点跟随，宽按钮越界后跟随，最大 10px）
/// 返回 `(offset_x, offset_y, stretch_x, stretch_y)`
pub fn rubber_band_pull(dx: f32, dy: f32, max_pull: f32) -> (f32, f32, f32, f32) {
    let dist = (dx * dx + dy * dy).sqrt();
    if dist < 1e-3 || max_pull <= 0.0 {
        return (0.0, 0.0, 1.0, 1.0);
    }
    let damp = max_pull * (1.0 - (-dist / (max_pull * 2.2)).exp());
    let nx = dx / dist;
    let ny = dy / dist;
    let pull_ratio = (damp / max_pull).clamp(0.0, 1.0);
    let sx = 1.0 + nx.abs() * 0.14 * pull_ratio - ny.abs() * 0.06 * pull_ratio;
    let sy = 1.0 + ny.abs() * 0.14 * pull_ratio - nx.abs() * 0.06 * pull_ratio;
    (nx * damp, ny * damp, sx.clamp(0.84, 1.22), sy.clamp(0.84, 1.22))
}

/// 根据水平/垂直瞬时速度计算体积守恒果冻拉伸 `[stretch_x, stretch_y]`（Tabs / Slider / Switch 拖动专用）
pub fn velocity_stretch(vx: f32, vy: f32) -> [f32; 2] {
    let ax = (vx.abs() / 900.0).clamp(0.0, 0.22);
    let ay = (vy.abs() / 900.0).clamp(0.0, 0.22);
    let sx = (1.0 + ax - ay * 0.45).clamp(0.84, 1.24);
    let sy = (1.0 + ay - ax * 0.45).clamp(0.84, 1.24);
    [sx, sy]
}

/// 对齐 `pressedLens()`：根据按压度 `press` 在静息磨砂胶囊与通透放大水晶透镜之间连续插值
pub fn pressed_lens_style(
    height: f32,
    press: f32,
    frost_at_rest: f32,
    magnification: f32,
    light_mode: bool,
    stretch: [f32; 2],
) -> GlassStyle {
    let mut style =
        GlassStyle::morphing_lens(height, press, frost_at_rest, magnification, light_mode);
    style.stretch = stretch;
    style
}

/// Accordion `pills` 标准三次贝塞尔缓动 `cubic-bezier(0.645, 0.045, 0.355, 1.0)`
pub fn accordion_ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    cubic_bezier_y(t, 0.645, 0.045, 0.355, 1.0)
}

/// 牛顿迭代求解 1D 三次贝塞尔曲线 `y(x)`
pub fn cubic_bezier_y(x: f32, x1: f32, y1: f32, x2: f32, y2: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    let mut u = x;
    for _ in 0..6 {
        let inv = 1.0 - u;
        let bx = 3.0 * inv * inv * u * x1 + 3.0 * inv * u * u * x2 + u * u * u;
        let dbx = 3.0 * inv * inv * x1 + 6.0 * inv * u * (x2 - x1) + 3.0 * u * u * (1.0 - x2);
        if dbx.abs() < 1e-5 {
            break;
        }
        u = (u - (bx - x) / dbx).clamp(0.0, 1.0);
    }
    let inv = 1.0 - u;
    3.0 * inv * inv * u * y1 + 3.0 * inv * u * u * y2 + u * u * u
}

/// Input 校验失败水平微抖动（严格对齐参考 `[0, -2, 2, -2, 2, 0]` 200ms 关键帧）
pub fn input_shake_x(progress: f32) -> f32 {
    let p = progress.clamp(0.0, 1.0);
    const KEYS: [f32; 6] = [0.0, -2.0, 2.0, -2.0, 2.0, 0.0];
    let scaled = p * (KEYS.len() - 1) as f32;
    let idx = (scaled.floor() as usize).min(KEYS.len() - 2);
    let frac = scaled - idx as f32;
    KEYS[idx] + (KEYS[idx + 1] - KEYS[idx]) * frac
}

/// DateReel 有限端（如 Year / AM-PM）超界橡皮筋阻力阻尼函数
pub fn date_reel_overdrag(offset: f32, min_idx: f32, max_idx: f32) -> f32 {
    if offset < min_idx {
        let over = min_idx - offset;
        min_idx - 1.35 * (1.0 - (-over * 0.72).exp())
    } else if offset > max_idx {
        let over = offset - max_idx;
        max_idx + 1.35 * (1.0 - (-over * 0.72).exp())
    } else {
        offset
    }
}

/// 页面引力倾斜 + 环形柔焦 + 外扩涟漪控制器（对齐 `glass-gather.ts`：`gatherPage` / `leanPage` / `pullPage`）
///
/// 通过 Vulkan 1.3 Pass 5 (`wave_sweep.frag`, `origin_mode = 5`) 在单次全屏 Pass 中无色带执行。
#[derive(Debug, Clone)]
pub struct GlassGather {
    pub active: bool,
    pub origin_px: [f32; 2],
    /// 引力内收强度 `0.0..=1.5`（1.0 = Toast 到来标准倾斜）
    pub lean: f32,
    /// 外扩涟漪进度 `0.0..=1.0`
    pub ripple_progress: f32,
    /// 可选页面微暗化（0.0 = Toast 默认无暗化，0.09 = Theme Turn dusk）
    pub dusk: f32,
    elapsed: f32,
    gather_duration: f32,
    ripple_duration: f32,
    manual: bool,
}

impl GlassGather {
    pub fn new(origin_px: [f32; 2]) -> Self {
        Self {
            active: false,
            origin_px,
            lean: 0.0,
            ripple_progress: 0.0,
            dusk: 0.0,
            elapsed: 0.0,
            gather_duration: 0.34,
            ripple_duration: 0.56,
            manual: false,
        }
    }

    /// 触发一次完整的「页面向 `(x, y)` 倾斜 → 释放并扩散涟漪」动画（对应 `gatherPage({ x, y })`）
    pub fn trigger(&mut self, origin_px: [f32; 2]) {
        self.origin_px = origin_px;
        self.active = true;
        self.manual = false;
        self.elapsed = 0.0;
        self.lean = 0.0;
        self.ripple_progress = 0.0;
    }

    /// 手动驱动引力倾斜与涟漪（对应 `leanPage` / `pullPage`）
    pub fn set_manual(&mut self, origin_px: [f32; 2], lean: f32, ripple_progress: f32, dusk: f32) {
        self.origin_px = origin_px;
        self.manual = true;
        self.lean = lean.clamp(0.0, 2.0);
        self.ripple_progress = ripple_progress.clamp(0.0, 1.0);
        self.dusk = dusk.clamp(0.0, 0.35);
        self.active = self.lean > 0.005 || (self.ripple_progress > 0.005 && self.ripple_progress < 0.995);
    }

    pub fn step(&mut self, dt: f32) -> bool {
        if !self.active || self.manual {
            return false;
        }
        self.elapsed += dt;
        let total = self.gather_duration + self.ripple_duration;
        if self.elapsed >= total {
            self.active = false;
            self.lean = 0.0;
            self.ripple_progress = 0.0;
            return false;
        }
        if self.elapsed <= self.gather_duration {
            let t = (self.elapsed / self.gather_duration).clamp(0.0, 1.0);
            self.lean = smoothstep(0.0, 1.0, t);
            self.ripple_progress = 0.0;
        } else {
            let t = ((self.elapsed - self.gather_duration) / self.ripple_duration).clamp(0.0, 1.0);
            self.lean = (1.0 - smoothstep(0.0, 0.45, t)).max(0.0);
            self.ripple_progress = t;
        }
        true
    }

    pub fn to_wave_params(&self) -> SweepWaveParams {
        SweepWaveParams {
            active: self.active,
            origin_mode: 5,
            origin_px: self.origin_px,
            progress: self.ripple_progress,
            lean: self.lean,
            colors: [
                [0.0, 0.0, 0.0, self.dusk],
                [0.0; 4],
                [0.0; 4],
                [1.0, 1.0, 1.0, 1.0],
            ],
        }
    }
}

pub fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

pub fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}
