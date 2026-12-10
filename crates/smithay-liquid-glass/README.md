# Smithay Liquid Glass Kit (Wayland + Vulkan 1.3)

面向基于 **Debian + Wayland + Vulkan + Smithay** 的自研系统桌面渲染套件，参考 [Zennmn/AM-plus-plus](https://github.com/Zennmn/AM-plus-plus)（以及上游 [Kyant0/AndroidLiquidGlass](https://github.com/Kyant0/AndroidLiquidGlass)）的「共享背景采集 + 13-Tap Mip 金字塔 + 单 Pass SDF 折射」核心架构，解决桌面 Web UI「每块玻璃一个 Canvas」带来的高额性能开销。

## 为什么这套架构适合你的桌面？

1. **单背景层折射零冗余**：整个桌面只维护 **1 张**带 Mip 链的共享背景 `VkImage`（`uBackdrop`）。静态壁纸仅在启动或换图时运行一次 `Compute 13-Tap` 降采样，日常帧模糊开销为 **0**；动态背景每帧也只降采样一次。
2. **全屏玻璃 1 次 Draw Call**：所有 Dock、窗口顶栏、控制中心卡片统一打包进 Host-Visible SSBO（每块仅 64 字节），由单次 `vkCmdDraw(4, glassCount, 0, 0)` 完成 SDF 边缘折射、`textureLod` 模糊采样、色调映射与外扩阴影（Premultiplied Alpha 混合，无边缘黑边）。
3. **Web UI 零帧差同步**：上层 Web UI（CEF / WPE WebKit / Chromium）不再创建 `<canvas>` 或使用 `backdrop-filter`，而是通过自定义 Wayland 协议 `z_glass_shell_v1` 将玻璃几何参数随 `wl_surface.commit()` 原子提交，彻底避免拖动时的 1 帧错位。

## 目录结构

```text
smithay-liquid-glass-kit/
├── Cargo.toml                  # Rust crate 配置（ash 0.38 / bytemuck / wayland-server）
├── build.rs                    # 自动调用 glslc 将 shaders/*.comp|vert|frag 编译为 SPIR-V
├── README.md                   # 本说明文档
├── docs/
│   └── REFERENCES.md           # 上游参考源码、Smithay Vulkan 生态库与核心文件对照
├── protocol/
│   └── glass_shell_v1.xml      # Wayland 自定义协议：Web UI 原子提交玻璃矩形与材质参数
├── scripts/
│   └── compile_shaders.sh      # 手动编译 GLSL -> SPIR-V 的辅助脚本
├── shaders/
│   ├── downsample13tap.comp    # 13-Tap 硬件双线性降采样 Compute Shader（textureLod）
│   ├── liquid_glass.vert       # Instanced 顶点着色器（flat 属性传递 + 外阴影安全外扩）
│   └── liquid_glass.frag       # 单 Pass SDF 折射 + Mip LOD 采样 + Premultiplied 色调与阴影
└── src/
    ├── lib.rs                  # Crate 导出入口与 SPIR-V 字节安全对齐转换工具
    ├── types.rs                # 64 字节 std430 对齐的 GlassInstance 与编译期布局断言
    ├── mip_pyramid.rs          # 共享背景 VkImage 与 Compute 13-Tap Mip 金字塔管线
    ├── glass_renderer.rs       # Vulkan 1.3 Dynamic Rendering 单次 Instanced 玻璃渲染器
    ├── protocol.rs             # Wayland surface 双缓冲状态（GlassSurfaceState）挂载示例
    └── element.rs              # Smithay RenderElement 封装骨架（含 Damage 外扩逻辑）
```

## Debian 构建与运行环境依赖

```bash
sudo apt update
sudo apt install -y \
  build-essential pkg-config \
  libwayland-dev libdrm-dev libgbm-dev libudev-dev libinput-dev libseat-dev \
  libvulkan-dev vulkan-tools glslc
```

> 若 Debian 仓库中无独立 `glslc` 包，可安装 `glslang-tools`（使用 `glslangValidator -V`）或 Vulkan SDK。

## 集成到 Smithay 合成器的 4 个步骤

1. **接入 Vulkan 1.3 渲染底座**
   - 推荐使用现成的 [smithay-renderer-vulkan](https://github.com/123llyrr/smithay-renderer-vulkan)（已实现 Smithay `Renderer` / `Frame` / `ImportDmaWl` / `linux-drm-syncobj-v1`），或参考 [Viewport](https://codebam.ca/projects/viewport) 的自定义 Vulkan 渲染器架构。
2. **每帧背景阶段（Pass 1 & Pass 2）**
   - 将壁纸或底层背景 `WlSurface`（DMA-BUF 零拷贝导入）Blit/拷贝到 `BackdropMipPyramid` 的 `mip 0`（要求写入完毕后 `mip 0` 处于 `TRANSFER_DST_OPTIMAL`）。
   - 仅当背景层存在 Damage 时调用 `mip_pyramid.record_downsample(cmd)` 生成 `mip 1..N`。
   - 当屏幕分辨率变化重建 `BackdropMipPyramid` 后，调用 `glass_renderer.rebind_backdrop(&mip_pyramid)` 更新纹理描述符即可，无需重建图形管线。
3. **收集玻璃实例并执行单次绘制（Pass 3）**
   - 从 `GlassSurfaceState` 收集当前帧所有可见窗口/Web UI 提交的 `GlassInstance`。
   - 双缓冲/多帧并发（Frames-in-Flight）场景下，使用 `LiquidGlassRenderer::update_instances_at(frame_slot * max_per_frame, &instances)` 写入不同 SSBO 分片，再以相同偏移量调用 `record_draw()`，避免 CPU/GPU 数据竞争。
4. **Damage Tracking 外扩避坑**
   - 使用 `element::expanded_glass_damage()` 将每块玻璃的脏矩形向外扩出 `max(refraction_px, shadow_bleed_px) + 2` 像素，防止 Smithay `OutputDamageTracker` 局部重绘时出现边缘折射撕裂或阴影残影。
