# 参考源码与生态库索引

本套件在设计与实现时直接参考了以下开源项目与文档（所有链接均来自实测检索结果）：

## 1. 核心算法来源：Zennmn/AM-plus-plus
- 仓库地址：https://github.com/Zennmn/AM-plus-plus （GPL-3.0）
- 关键源码对照：
  - **共享背景采集与防重绘**：`backdrop/src/androidMain/kotlin/com/kyant/backdrop/backdrops/ViewBackdrop.kt`
    - 对应本套件思路：全局共享单一背景源，借助脏标记与版本号避免无变化时重复录制/降采样。
  - **13-Tap Mip 金字塔**：`backdrop/src/androidMain/kotlin/com/kyant/backdrop/regular/NativeGlassMipPyramid.kt`
    - 对应本套件：`shaders/downsample13tap.comp` 与 `src/mip_pyramid.rs`。在 Vulkan 中直接使用原生多级 Mip `VkImage` + Compute Shader，比 Android 通过 `RenderEffect` 链拼装图集更直接。
  - **单 Pass 折射与透镜参数**：`backdrop/src/androidMain/kotlin/com/kyant/backdrop/regular/NavigationGlassFilter.kt`
    - 对应本套件：`shaders/liquid_glass.frag`。
  - **明暗模式色调与亮度滚降**：`backdrop/src/androidMain/kotlin/com/kyant/backdrop/regular/NavigationMaterialRenderer.kt`
    - 对应本套件：`shaders/liquid_glass.frag` 中的 `luminance_roll_off` 与 `saturation` 调制逻辑。
  - **第三方许可说明**：`THIRD_PARTY_NOTICES.md` 与 `backdrop/UPSTREAM.md`（说明了来自 `Kyant0/AndroidLiquidGlass` Backdrop 2.0.1 与 `Glasmio` 的 Apache-2.0 衍生关系）。

## 2. 上游液态玻璃库：Kyant0/AndroidLiquidGlass
- 仓库地址：https://github.com/Kyant0/AndroidLiquidGlass （Apache-2.0）
- 说明：基于 Compose Multiplatform 的液态玻璃效果库（Backdrop），定义了 `Backdrop` 抽象与 SDF 透镜折射基础效果。

## 3. Smithay + Vulkan 1.3 渲染器底座
- **smithay-renderer-vulkan**：https://github.com/123llyrr/smithay-renderer-vulkan （MIT OR Apache-2.0）
  - 实现了 Smithay 的 `Renderer`、`Frame`、`ImportDma`、`ImportDmaWl`、`ImportMemWl`、`ExportMem`、`Offscreen` 等 Trait，基于 Vulkan 1.3 Dynamic Rendering 与 `linux-drm-syncobj-v1` 显式同步。
- **Smithay 官方文档（`smithay::backend::allocator::vulkan`）**：https://smithay.github.io/smithay/smithay/backend/allocator/vulkan/index.html
  - 说明了 `VulkanAllocator` 与所需的设备扩展（`VK_EXT_image_drm_format_modifier`、`VK_EXT_external_memory_dmabuf`、`VK_KHR_external_memory_fd`）。

## 4. Smithay + Vulkan + Web Shell 参考项目
- **Viewport**：https://codebam.ca/projects/viewport
  - 使用 Rust + Smithay + 独立 Vulkan 渲染器（`viewport-vulkan`）驱动全 Web 页面桌面 Shell（支持 Chromium / WPE / WebKitGTK / CEF / Servo 通过 DMA-BUF 零拷贝合成与实时模糊）。
