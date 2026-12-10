# Liquid Glass Kit (Pure Wayland + Vulkan 1.3)

A pure, high-performance **Wayland (`z_glass_shell_v1` v3) + Vulkan 1.3** native Rust Liquid Glass UI & Motion Kit — 1:1 feature, optics, and kinematics parity with all **21 components** from [`liquidglass.onemorethink.dev/docs`](https://liquidglass.onemorethink.dev/docs) (MIT reference `bilalgursen/liquid-glass` v3.2).

Zero browser engine, zero Electron, zero WebGL, zero OS/kernel scaffolding — **only the pure Wayland + Vulkan 1.3 Liquid Glass GUI Kit**.

---

## Core Architecture

- **Native Wayland Protocol (`z_glass_shell_v1` v3)**: Dual-surface architecture (`underlay_surface` for refracted tracks/marquees/drums + `overlay_surface` bound to `z_glass_surface_v1`) commits 256-byte `std430` glass instances and full-screen Pass 5 wave/gather uniforms atomically with `wl_surface.commit()` for zero-frame-lag tracking.
- **Vulkan 1.3 Five-Pass Dynamic Rendering Engine**:
  1. **Pass 1 — Backdrop & Underlay**: Renders scene backdrop + client `underlay_surface` (via pooled `wl_shm` or zero-copy `zwp_linux_dmabuf_v1`) into HDR `R16G16B16A16_SFLOAT` mip 0.
  2. **Pass 2 — 13-Tap Compute Mip Pyramid**: Half-resolution dual-filter downsample (`downsample13tap.comp`), skipped automatically on static backdrops (zero idle blur overhead).
  3. **Pass 3 — Single Instanced SDF Metaball Glass Draw**: Renders all 21 components in a single Vulkan draw call (`liquid_glass.frag`) with Snell edge refraction, RGB chromatic dispersion, center magnification (`pressedLens`), up to 4 orbiting smooth-min SDF droplets, seamless morphing blobs (`GlassMorphBlob`), independent 4-corner radii, and localized press-light conduction.
  4. **Pass 4 — Crisp Foreground Overlay**: Composites client typography & vector icons cleanly above the glass.
  5. **Pass 5 — Full-Screen Wave Sweep & Page Gather**: Executes `wave_sweep.frag` for 4-color refractive waves (`Top`/`Bottom`/`Left`/`Right`/`Center` ring + `dusk`) and `origin_mode = 5` gravitational page lean + 40px ring blur + outward ripple (`GlassGather`, used by `GlassToaster` & `GlassSweep`).

- **Unified SF Pro Typography (`SF Pro Text` & `SF Pro Display`)**: `KitPainter` automatically loads locally installed Apple SF Pro fonts (`~/.local/share/fonts/SFPro`, `assets/fonts`, or `LIQUID_GLASS_FONT_DIR`) and switches optical families per Apple HIG (`SF Pro Text` below 20pt, `SF Pro Display` at ≥20pt). On a fresh personal Linux machine, run `./scripts/install-sf-pro.sh` (personal, non-commercial use).
- **Toolchain Requirement (MSRV)**: Requires **Rust 1.88+** (`rust-version = "1.88"` declared in workspace `Cargo.toml`, using `slice::as_chunks` / `as_chunks_mut`), a Vulkan 1.3 driver (or Mesa `lavapipe`), and `glslc` (or bundled precompiled SPIR-V via `build.rs`).

---

## Workspace Layout (5 Pure GUI Kit Crates)

```text
.
├── Cargo.toml
├── scripts/dev-check.sh             # Strict clippy (-D warnings), tests, DRM/Vulkan readiness probe & E2E renders
├── scripts/install-sf-pro.sh        # Personal-use installer for official Apple SF Pro fonts (supports SHA-256 verification)
├── docs/ARCHITECTURE.md             # Deep dive into Wayland v3 + Vulkan 1.3 5-pass pipeline
└── crates/
    ├── smithay-liquid-glass/        # Vulkan 1.3 optical engine, 256B std430 SSBO & GLSL→SPIR-V shaders
    ├── harness-glass-protocol/      # Native Wayland z_glass_shell_v1 v3 XML + server/client bindings
    ├── harness-glass-kit/           # Complete 21-component UI kit, analytical spring physics & 2D vector canvas
    ├── harness-compositor/          # Native Wayland compositor, Vulkan 1.3 5-pass host runtime & DRM/KMS readiness probe
    └── harness-glass-gallery/       # Interactive 4-page 21/21 component Light & Dark showcase client
```

---

## All 21 Components (1:1 Parity Matrix)

| # | Component | Key 1:1 Optics, Variants & Motion Physics |
|---|---|---|
| 1 | `GlassButton` | Clear (`tint 0→1`), Tinted (auto luminance contrast ink), square `corner_radius`, `icon_position`, `pull` rubber-band, `GlassTempo` (`Default`/`Quick`), Neighbor Cohesion SDF bridge + press-light conduction |
| 2 | `GlassActionButton` | 6-phase state machine (`Idle` → `Melting` → `Pending` → `Done` with landing swell + center light burst + self-drawing check → `Splitting`/`Idle` auto-reset, plus `Error` split retry droplet) |
| 3 | `GlassButtonGroup` | `Horizontal` & `Vertical` orientation, `Reveal` smooth-expanding label, `Text` non-button slot, auto-rotating `Separator`, `Clear`/`Tinted` material, whole-body hover wobble |
| 4 | `GlassTabs` | `Horizontal` & `Vertical` orientation, icon+label `TabOption`, velocity-stretched magnifying `pressedLens` indicator |
| 5 | `GlassBadge` | Clear & Colored (`bg_rgb`/`text_rgb`), `dot_rgb` square marquee separator, 2.2× hover flow acceleration |
| 6 | `GlassSlideToConfirm` | Full-fill & Bare+Mirror track, shimmer sweep, periodic nudge hint, `Pending` contracted ring spinner, `Success` self-drawing check + auto-reset, `Error` state |
| 7 | `GlassCard` | 6 presets (`Weather`, `Schedule`, `ActivityRing`, `Batteries`, `NowPlaying`, `Custom`) + dual counter-scrolling edge-faded pill marquee underlay |
| 8 | `GlassSlider` / `RangeSlider` | Single & dual-thumb range, `label` + live `show_value`, `start_icon`/`end_icon` (Moon/Sun), 4 track sizes (`Sm`/`Md`/`Lg`/`Xl`), frosted rest → clear crystal magnifying lens |
| 9 | `GlassSwitch` | Frosted rest → clear magnifying lens crossing, `label` + `description` (`Left`/`Right`), custom accent color, 4 sizes |
| 10 | `GlassCheckbox` | `Rounded` & `Circle` shapes, custom color, `description`, under-lens animated check refracted by always-clear glass cap |
| 11 | `GlassSelect` | `stretch` liquid neck → `parted` snap + recoil jolt, staggered option reveal, `label`, `placeholder`, `disabled` options |
| 12 | `GlassDropdownMenu` | Dual opening modes (`Stretch` liquid blob + `OverCenter`/`OverEdge` morph with `from: Top/Bottom`), `disabled` & `destructive` items |
| 13 | `GlassPopover` | `morph` opening (`over: Center/Edge`, `from: Bottom/Top`), directional throw + corners-last settle, description + Quiet/Solid `GlassPopoverClose` actions |
| 14 | `GlassMenu` | 4-side `Grow` (`Bottom`/`Top`/`Left`/`Right`, leading edge ahead of trailing edge), `Section`, `Checkbox`, `Radio`, openable floating `Submenu`, `Destructive`, shortcuts |
| 15 | `GlassSearch` | Up to 4 layer-icon SDF droplets budding off trailing edge + field retraction, inline muted autocomplete `completion`, top layer filter chips, `"No results"` state |
| 16 | `GlassInput` | `label`, `Start`/`End` `InputAdornment` (icon or text), right-edge retraction for pinched `×` clear droplet, 200ms `[0,-2,2,-2,2,0]` shake, floating `GlassInputError` red glass pill |
| 17 | `GlassDialog` | Pure center-scale spring rise (no vertical shift), `icon`, `form_input`, `dont_ask_again` `GlassCheckbox`, Apple HIG 2-button row & 3-button vertical stack with concentric outer radius |
| 18 | `GlassAccordion` | Compact `Pills` (sized to label, growing width+height + `Prev`/`Next`/`Close` glass discs) & `Tiles` (spring `bounce` vs flat, 10px parting gap, 4-corner independent SDF radii) |
| 19 | `GlassToaster` / `GlassToast` | 6 kinds (`Default`/`Success`/`Info`/`Warning`/`Error`/`Loading`), description, avatar, collapsed pile (10px peek + scale depth), expanded notification center (`Show less`/`Clear`), Vulkan Pass 5 `GlassGather` ripple |
| 20 | `GlassDateReel` | `DateTime` (5/6-wheel), `Date`, `Time` modes, exact 20°/row 3D cylindrical drum, momentum `flick_column`, bounded `date_reel_overdrag`, out-of-range red text, central crystal lens bar |
| 21 | `GlassSweep` | 3-phase `Idle` / `Gather` (`pullPage` lean) / `Run`, 5 origins (`Top`/`Bottom`/`Left`/`Right`/`Center` ring), all 8 palette presets + `custom_colors` + `dusk` dimming |

---

## Quick Start

### 1. Run Full Verification Suite (Clippy `-D warnings`, Tests, DRM Probe, Light/Dark E2E Renders)
```bash
./scripts/dev-check.sh
```

### 2. Launch Interactive Wayland + Vulkan 1.3 Showcase Window
```bash
cargo build --release --workspace
./target/release/harness-compositor --window --atmosphere gallery \
  --spawn-client ./target/release/harness-glass-gallery --client-arg --live
```
- Press `1` / `2` / `3` / `4` (or click the top glass nav pills) to switch between all 4 pages of the 21-component kit.
- Press `Space` on Page 4 to cycle wave sweep origins (`Top` / `Center` / `Left` / `Bottom` / `Right`).
- Pass `--atmosphere gallery-dark` for Dark Mode.

### 3. Render Any Page Headlessly via Vulkan 1.3 Offscreen Pipeline
```bash
./target/release/harness-compositor \
  --headless-frame ./build/page1_controls.png \
  --atmosphere gallery \
  --spawn-client ./target/release/harness-glass-gallery \
  --client-arg --page --client-arg controls
```

---

## Multi-Architecture & Multi-Environment Performance Tuning (`x86_64` & `aarch64`)

Built on a **memory-for-fluidity** design targeting zero cold-start jank and 120Hz+ optical smoothness across **x86_64 & ARM64 (`aarch64`)**, **bare-metal GPUs**, **VMs / software Vulkan (`llvmpipe`/`lavapipe`)**, and **read-only Live ISO** environments:

- **Adaptive Runtime Profiles (`GlassRuntimeConfig`)**: Auto-detects GPU class (discrete GPU, ARM TBDR Mali/Adreno/Apple/VideoCore, VM/software Vulkan) and read-only Live filesystems, selecting optimal `frames_in_flight` (`1..=3`), `MipScale` (`Full`/`Half`), `PresentMode` (`Mailbox`/`Fifo`), `VkPipelineCache` fallback (`$XDG_CACHE_HOME` → `/tmp` → in-memory), and `zwp_linux_dmabuf_v1` vs pooled `wl_shm`.
- **Cold-Start Elimination**: Persistent `VkPipelineCache` keyed by `{arch}_{vendor}_{device}_{uuid}.vkcache`, direct SF Pro optical font loading (`~8 ms`), glyph prewarming, and zero-alloc 1B/px alpha-mask text LRU cache.
- **Formal 3-Tier Render Resource Architecture & 6-Domain Precision Invalidation (`RetainedLayerCache` + `InvalidationTracker`)**:
  1. **Static Layer（静态层）**: Background, fixed panels, static decorations, fixed typography — rebuilt *only* when one of 6 independent monotonic version domains (`Geometry`, `Style`, `Content`, `Font`, `Scale`, `Background`) changes, eliminating hash collisions and stale cache reuse.
  2. **Dynamic Layer（动态层）**: Sweep waves, ripples, hover, press, scroll, and spring animations — incrementally restores only dirty rects from Static snapshot and maintains a `Static + Dynamic` base (`0.34–2.93 ms/frame`, 341–2,934 CPU FPS).
  3. **Transient Layer（瞬态层）**: Cursor, tooltips, drag previews, transition badges — composited on top of the Dynamic base; pointer/tooltip-only frames skip *both* Static and Dynamic layers completely (`~0.10 ms/frame`, **~10,000 CPU FPS**).
- **Empirically Calibrated Partial-Update Thresholds**: Validated across `1%`, `5.8%`, `25%`, `50%`, `65%`, `75%`, and `100%` damage (`max_diff = 0` bit-exact):
  - Client CPU `RetainedLayerCache`: **`65%`** (`DEFAULT_CLIENT_PARTIAL_THRESHOLD = 0.65`, overridable via `LIQUID_GLASS_CLIENT_PARTIAL_THRESHOLD`).
  - Compositor GPU Partial Upload + Tile-Scoped 13-Tap Compute Mip: **`65%`** for Half-Mip (`DEFAULT_GPU_PARTIAL_DAMAGE_THRESHOLD = 0.65`, right before the 75% causal-cone crossover) and **`70%`** for Full-Mip (`DEFAULT_GPU_FULL_MIP_DAMAGE_THRESHOLD = 0.70`), overridable via `--damage-threshold` / `LIQUID_GLASS_DAMAGE_THRESHOLD`.
- **Real DMA-BUF Zero-Copy Interop (`zwp_linux_dmabuf_v1` v3 ↔ Vulkan 1.3)**: Verified end-to-end (FD export → Wayland Unix socket `SCM_RIGHTS` → `wl_shm_bytes = 0` → `import_dmabuf_to_vulkan` → Pass 4 composite → 4-quadrant pixel check `max_color_error = 0 / 255`), automatically routing real kernel `dma-buf` FDs through `VK_EXTERNAL_MEMORY_HANDLE_TYPE_DMA_BUF_BIT_EXT` on bare-metal GPUs and `OPAQUE_FD` on `/dev/udmabuf`-less software containers.

### Compositor CLI Options (`harness-compositor`)

| Flag | Values / Default | Purpose |
|---|---|---|
| `--profile` | `auto` (default) \| `ultra` \| `balanced` \| `software` \| `live` | Select adaptive hardware/environment performance preset |
| `--frames-in-flight` | `1` \| `2` \| `3` (auto by profile) | Override multi-frame Vulkan command/SSBO/staging ring depth |
| `--mip-scale` | `auto` (default) \| `full` \| `half` | Full-res 6-level or Half-res 5-level (`lod_bias=-1.0`) 13-Tap Mip |
| `--damage-threshold` | `0.0..1.05` (auto `0.65` Half / `0.70` Full) | Partial-update vs full-frame upload/Compute Mip switching threshold |
| `--present-mode` | `auto` (default) \| `mailbox` \| `fifo` \| `immediate` | Vulkan swapchain presentation mode preference |
| `--dmabuf` | `auto` (default) \| `on` \| `off` | `zwp_linux_dmabuf_v1` zero-copy GPU import vs pooled `wl_shm` |
| `--retained-cache` | `on` (default) \| `off` | Toggle client 3-layer `RetainedLayerCache` |
| `--pipeline-cache` | `on` (default) \| `off` | Enable/disable persistent `VkPipelineCache` |
| `--cache-dir` | `<path>` | Custom pipeline cache directory (auto-falls back to `/tmp` on RO FS) |
| `--text-cache-mb` | `4..256` (auto 24–64 MB) | Override client 1B/px alpha-mask text LRU memory budget |
| `--font-mode` | `fast` (default) \| `system` | Direct SF Pro fast loader vs full system fontdb fallback |
| `--bench-gpu` / `--bench-png` | `<iters>` / `<out.png>` | Run GPU 5-pass Full / Partial-Damage / Static-BG microbenchmark |
| `--bench-damage-sweep` | `<iters>` (e.g. `8`) | Stress-test `1% / 5.8% / 25% / 50% / 65% / 75% / 100%` GPU damage & `MaxDiff` |
| `--verify-sweep-anim` | `<frames> <out_dir>` | Live Wayland continuous Sweep verification (`Retained ON vs OFF MaxDiff == 0`) |
| `--test-dmabuf-interop` | `<out.png>` | Real Vulkan FD export → Wayland `zwp_linux_dmabuf_v1` → Vulkan import & pixel check |

### Client CLI Options (`harness-glass-gallery`)

| Flag | Values / Default | Purpose |
|---|---|---|
| `--page` | `controls` \| `overlays` \| `surfaces` \| `sweep` | Select showcase page |
| `--retained-cache` | `on` (default) \| `off` | Toggle 3-layer `RetainedLayerCache` |
| `--transient-demo` | flag | Render Layer 3 Transient cursor, tooltip, drag preview & transition badge |
| `--sweep-step` | `<f32>` (e.g. `0.16`) | Advance Sweep progress deterministically per live frame |
| `--bench-cpu` | `<frames>` (e.g. `120`) | Run 1440×900 3-layer CPU benchmark (Dynamic Avg + Transient-Only Avg) |
| `--bench-damage-sweep` | `<iters>` (e.g. `120`) | Stress-test `1% / 5.8% / 25% / 50% / 65% / 75% / 100%` Client CPU damage |
| `--live` | flag | Continuous 60/120Hz live animation loop |

### Environment Variables (`LIQUID_GLASS_*`)

All runtime controls can also be configured system-wide (e.g. Live ISO boot scripts, systemd sessions, or ARM64/x86_64 image presets):

- `LIQUID_GLASS_PROFILE=auto|ultra|balanced|software|live`
- `LIQUID_GLASS_FRAMES=1|2|3`
- `LIQUID_GLASS_MIP_SCALE=auto|full|half`
- `LIQUID_GLASS_PARTIAL_MIP=1|0`
- `LIQUID_GLASS_DAMAGE_THRESHOLD=0.65`
- `LIQUID_GLASS_CLIENT_PARTIAL_THRESHOLD=0.65`
- `LIQUID_GLASS_PRESENT_MODE=auto|mailbox|fifo|immediate`
- `LIQUID_GLASS_DMABUF=auto|on|off`
- `LIQUID_GLASS_RETAINED_CACHE=1|0`
- `LIQUID_GLASS_PIPELINE_CACHE=1|0`
- `LIQUID_GLASS_CACHE_DIR=/path/to/cache`
- `LIQUID_GLASS_TEXT_CACHE_MB=48`
- `LIQUID_GLASS_PREWARM_GLYPHS=1|0`
- `LIQUID_GLASS_FONT_MODE=fast|system`
- `LIQUID_GLASS_FONT_DIR=/path/to/sf-pro`

### Cross-Architecture Verification (`x86_64` & `aarch64`)
```bash
# Native x86_64 strict check + all unit & real DMA-BUF interop tests
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# ARM64 (aarch64) cross-compilation check
rustup target add aarch64-unknown-linux-gnu
cargo clippy --target aarch64-unknown-linux-gnu --workspace --all-targets -- -D warnings
```