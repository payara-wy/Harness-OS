use crate::types::GlassInstance;

/// 整数像素矩形，可直接转换为 Smithay 的 `Rectangle<i32, Physical>`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhysicalRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// 计算单块玻璃包含外扩阴影与边缘折射采样区后的 Damage 矩形。
/// 在实现 Smithay `Element::geometry` 与 `Element::damage_since` 时必须使用此函数外扩，
/// 否则 `OutputDamageTracker` 局部重绘会导致玻璃边缘残留撕裂。
pub fn expanded_glass_damage(instance: &GlassInstance) -> PhysicalRect {
    let [x, y, w, h] = instance.expanded_bounds();
    let x0 = x.floor() as i32;
    let y0 = y.floor() as i32;
    let x1 = (x + w).ceil() as i32;
    let y1 = (y + h).ceil() as i32;
    PhysicalRect {
        x: x0,
        y: y0,
        width: (x1 - x0).max(0),
        height: (y1 - y0).max(0),
    }
}

/// Smithay `RenderElement` 批次封装骨架。
/// 在合成循环中收集完所有玻璃面板后，作为一个整体元素提交给你的 Vulkan Renderer。
#[derive(Debug, Clone)]
pub struct LiquidGlassBatchElement {
    pub instances: Vec<GlassInstance>,
    /// 由各 `GlassSurfaceState::generation` 组合或递增版本号生成，供 `damage_since` 判断是否变化
    pub commit_generation: u64,
}

impl LiquidGlassBatchElement {
    pub fn new(instances: Vec<GlassInstance>, commit_generation: u64) -> Self {
        Self {
            instances,
            commit_generation,
        }
    }

    pub fn bounding_boxes(&self) -> Vec<PhysicalRect> {
        self.instances.iter().map(expanded_glass_damage).collect()
    }
}
