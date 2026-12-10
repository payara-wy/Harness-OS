# Liquid Glass Kit Architecture (Pure Wayland + Vulkan 1.3)

## 1. Overview

This repository provides a standalone, pure-Rust **Wayland + Vulkan 1.3 Liquid Glass GUI Kit** implementing 1:1 optical, structural, and kinematic parity with all **21 UI components** from `liquidglass.onemorethink.dev/docs` (`bilalgursen/liquid-glass` v3.2).

```text
+-----------------------------------------------------------------------------+
|  Native Rust Wayland Client (harness-glass-gallery / custom app)            |
|  · harness-glass-kit: 21 components, analytical spring physics, tiny-skia   |
|  · SF Pro Text/Display (cosmic-text fast loader + 1B/px alpha-mask LRU)     |
|  · RetainedLayerCache: 3-tier Static/Dynamic/Transient + 6-domain versions  |
|  · Dual wl_surface: Underlay (tracks/drums/marquees) + Overlay (text/icons) |
|  · z_glass_shell_v1 v3: 256B std430 GlassInstance[] + Pass 5 Wave/Gather    |
+--------------------------------------+--------------------------------------+
                                       | Wayland Socket (zwp_linux_dmabuf_v1 / pooled wl_shm + z_glass_shell_v1 v3)
                                       v
+-----------------------------------------------------------------------------+
|  Native Wayland Compositor Host (harness-compositor)                        |
|  · Atomic double-buffered commit of underlay, overlay, glass SSBO & sweep   |
|  · zwp_linux_dmabuf_v1 v3 -> Vulkan external memory zero-copy import        |
|  · GlassRuntimeConfig: Auto/Ultra/Balanced/Software/Live (x86_64 & aarch64) |
|  · Calibrated partial-damage switching (65% Half-Mip / 70% Full-Mip)        |
+--------------------------------------+--------------------------------------+
                                       | Vulkan 1.3 Dynamic Rendering (ash + smithay-liquid-glass)
                                       v
+-----------------------------------------------------------------------------+
|  5-Pass Physical Optical Pipeline (smithay-liquid-glass)                    |
|  · Persistent VkPipelineCache keyed by {arch}_{vendor}_{device}_{uuid}      |
|  · Multi-frame-in-flight ring (1..=3 slots) + persistent staging rings      |
|  Pass 1: Backdrop + Underlay -> HDR R16G16B16A16_SFLOAT mip 0               |
|  Pass 2: Tile-Scoped 13-Tap Compute Mip (Full or Half-res; 0ms static)      |
|  Pass 3: Single Instanced Draw (liquid_glass.frag) for ALL 21 components    |
|  Pass 4: Foreground Overlay Composite (overlay_composite.frag / DMA-BUF)    |
|  Pass 5: Full-Screen Wave Sweep (mode 0..4) / Page Gather+Ripple (mode 5)   |
+-----------------------------------------------------------------------------+
```

---

## 2. Five-Crate Modular Breakdown

1. **`crates/smithay-liquid-glass`** — Core Vulkan 1.3 rendering library:
   - `runtime_config.rs` & `pipeline_cache.rs`: Cross-architecture (`x86_64` / `aarch64`) hardware capability detection, ARM TBDR / VM / Live ISO read-only adaptation (`GlassRuntimeConfig`), empirically calibrated partial-damage thresholds (`0.65` Half-Mip / `0.70` Full-Mip), and persistent `VkPipelineCache`.
   - `GlassInstance` (256 bytes, `std430` aligned) encapsulating per-corner radii (`corner_radii[4]`), refraction & chromatic dispersion, center magnification (`magnification`), frost/tint/blur, press light position & intensity, up to 4 orbiting SDF droplets (`GlassDroplet[4]`), and seamless morphing blob (`GlassMorphBlob`).
   - `BackdropMipPyramid`: Compute-shader 13-tap Kawase-style mip pyramid with tile-scoped dirty-rect dispatch (`uDstOrigin`/`uDstExtent` + `+3` texel halo), optional half-resolution mode (`uMipLodBias = -1.0`), and dirty-sequence caching (static backdrops incur 0 compute dispatches).
   - `LiquidGlassRenderer`: Single instanced fragment pass with per-slot SSBO rings, warp-uniform droplet/blob early-outs, deduplicated SDF evaluation, Snell-law UV refraction, RGB dispersion, fresnel specular highlights, and localized press light.
   - `WaveSweepRenderer`: Pass 5 fullscreen post-process supporting 5 directional/radial 4-color refractive waves (`origin_mode = 0..4`) AND `origin_mode = 5` gravitational page gather/lean + 40px ring blur + outward ripple crest + optional `dusk` dimming.
2. **`crates/harness-glass-protocol`** — Custom Wayland protocol `z_glass_shell_v1` (v3):
   - Syncs `add_panel`, `set_last_optics`, `set_last_corners`, `set_last_lens`, `set_last_blob`, `add_last_droplet`, `set_last_motion`, and `set_sweep_wave` atomically with `wl_surface.commit()`.
3. **`crates/harness-glass-kit`** — Pure Rust 21-component UI & Motion Kit:
   - `physics.rs`: Analytical closed-form damped harmonic oscillators (`HOVER_X`, `HOVER_Y`, `PRESS_SPRING`, `TRAVEL_SPRING`, `POP_SPRING`, `POP_SPRING_QUICK`, `TILES_SPRING_*`), `GlassTempo` (`Default`/`Quick`), `rubber_band_pull`, `velocity_stretch`, `pressed_lens_style`, `accordion_ease`, `input_shake_x`, `date_reel_overdrag`, and `GlassGather`.
   - `theme.rs`: Light & Dark palettes, luminance-based `contrast_ink_for_rgb`, layout enums (`Orientation`, `IconPosition`, `LabelSide`, `PopupOver`, `PopupFrom`, `PopupSide`, `ControlSize`), and `GlassFrameBuilder`.
   - `canvas.rs`: `tiny-skia` + `cosmic-text` direct SF Pro Text/Display optical loader, glyph prewarming, zero-alloc 1B/px alpha-mask text LRU cache, and 40+ crisp vector icons (including animated self-drawing checkmark).
   - `retained_cache.rs`: Formal 3-tier `RetainedLayerCache` (`RenderLayerKind::{Static, Dynamic, Transient}`) + `InvalidationTracker` (`Geometry`, `Style`, `Content`, `Font`, `Scale`, `Background`, `Dynamic`, `Transient`) with calibrated `65%` partial-copy switching threshold and fixed-point rect merging.
   - `protocol_emit.rs`: `emit_glass_frame` + `DmaBufClientCapabilities` negotiation helper.
   - `components/{buttons,controls,overlays,inputs,surfaces}.rs`: All 21 components.
4. **`crates/harness-compositor`** — Native Wayland server (`wayland-server`, `wl_shm` + `zwp_linux_dmabuf_v1` v3) + Vulkan 1.3 host engine (`VulkanGlassEngine`, `dmabuf.rs`, `dmabuf_interop.rs`), supporting interactive `winit` multi-frame Vulkan swapchain windows (`--window`), headless offscreen PNG verification (`--headless-frame`), GPU microbenchmarking (`--bench-gpu`), 1%–100% partial-damage pressure tests (`--bench-damage-sweep`), continuous Sweep animation verification (`--verify-sweep-anim`), real end-to-end DMA-BUF export/import/present interop verification (`--test-dmabuf-interop`), and DRM/DMA-BUF probing (`--drm-probe`).
5. **`crates/harness-glass-gallery`** — 4-page 1440×900 Light & Dark interactive Wayland showcase exercising all 21 components, variants, 3-tier `RetainedLayerCache`, `--transient-demo`, `--bench-cpu`, `--bench-damage-sweep`, and Pass 5 wave/gather effects.

---

## 3. Dual-Surface Optical Separation (Underlay vs. Overlay)

To achieve true physical refraction where glass bends and magnifies tracks, marquee labels, and 3D drum text without blurring foreground icons or labels:
- **Underlay (`wl_surface` without `z_glass_surface_v1`)** draws elements located *behind* the glass (slider/switch tracks, tab labels, checkbox mark, date reel cylindrical drums, card marquee pills, calibration patterns). Pass 1 composites it before Pass 2 builds the mip pyramid.
- **Overlay (`wl_surface` with `z_glass_surface_v1`)** submits all `GlassInstance`s for Pass 3 and draws sharp foreground labels/icons for Pass 4 (via zero-copy `zwp_linux_dmabuf_v1` on bare-metal GPUs or pooled partial-damage `wl_shm` on VMs/software Vulkan).

---

## 4. Formal 3-Tier Render Resource Classification & 6-Domain Precision Invalidation

All client-side rendering resources are formally partitioned into three strictly isolated tiers managed by [`RetainedLayerCache`](file:///home/antigravity/payara-wy/Harness-OS/crates/harness-glass-kit/src/retained_cache.rs):

| Tier | Enum Variant | Owned Visual Resources | Triggering Invalidation Domains | Typical Frame Cost (`1440×900`) |
|---|---|---|---|---:|
| **1. Static Layer（静态层）** | `RenderLayerKind::Static` | Background, fixed panels, static decorations, fixed labels | `Geometry`, `Style`, `Content`, `Font`, `Scale`, `Background` (6 independent `u64` versions) | `~50 ms` (cold / rare resize or page change) |
| **2. Dynamic Layer（动态层）** | `RenderLayerKind::Dynamic` | Sweep, ripples, hover, press, scroll, spring animations | `Dynamic` (incremental restore from Static snapshot over `prev_dyn ∪ cur_dyn`) | `0.34 – 2.93 ms` (`341 – 2,934 FPS`) |
| **3. Transient Layer（瞬态层）** | `RenderLayerKind::Transient` | Cursor, temporary tooltips, drag previews, transition effects | `Transient` (incremental restore from `Static + Dynamic` base; skips Static & Dynamic!) | **`~0.10 ms`** (**`~10,000 FPS`**) |

