#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "${ROOT_DIR}"

echo "==> [1/4] 检查 Vulkan 着色器编译器 (glslc / glslangValidator)"
if command -v glslc >/dev/null 2>&1; then
  glslc --version | head -n 1
elif command -v glslangValidator >/dev/null 2>&1; then
  glslangValidator --version | head -n 1
else
  echo "ERROR: 未找到 glslc 或 glslangValidator。" >&2
  exit 1
fi

echo "==> [2/4] 严格 Clippy 审计、编译 5-Crate 纯 Wayland + Vulkan 1.3 液态玻璃 GUI 套件并运行全部单元测试"
cargo clippy --workspace --all-targets -- -D warnings
cargo build --workspace
cargo test --workspace

echo "==> [3/4] 探测本机 Vulkan 1.3 + DRM/DMA-BUF 能力"
./target/debug/harness-compositor --drm-probe

echo "==> [4/4] 启动原生 Wayland Server + 21 组件 Gallery Client，执行五阶段 Vulkan 1.3 端到端渲染校验（Light + Dark + Gather + Sweep）"
mkdir -p "${ROOT_DIR}/build"
./target/debug/harness-compositor \
  --headless-frame "${ROOT_DIR}/build/kit_p1_controls_light.png" \
  --atmosphere gallery \
  --spawn-client "${ROOT_DIR}/target/debug/harness-glass-gallery" \
  --client-arg --page --client-arg controls
./target/debug/harness-compositor \
  --headless-frame "${ROOT_DIR}/build/kit_p2_overlays_light.png" \
  --atmosphere gallery \
  --spawn-client "${ROOT_DIR}/target/debug/harness-glass-gallery" \
  --client-arg --page --client-arg overlays
./target/debug/harness-compositor \
  --headless-frame "${ROOT_DIR}/build/kit_p3_surfaces_light.png" \
  --atmosphere gallery \
  --spawn-client "${ROOT_DIR}/target/debug/harness-glass-gallery" \
  --client-arg --page --client-arg surfaces
./target/debug/harness-compositor \
  --headless-frame "${ROOT_DIR}/build/kit_p4_sweep_top_light.png" \
  --atmosphere gallery \
  --spawn-client "${ROOT_DIR}/target/debug/harness-glass-gallery" \
  --client-arg --page --client-arg sweep \
  --client-arg --sweep-origin --client-arg top
./target/debug/harness-compositor \
  --headless-frame "${ROOT_DIR}/build/kit_p4_gather_ripple_light.png" \
  --atmosphere gallery \
  --spawn-client "${ROOT_DIR}/target/debug/harness-glass-gallery" \
  --client-arg --page --client-arg sweep \
  --client-arg --sweep-origin --client-arg gather \
  --client-arg --sweep-progress --client-arg 0.36
./target/debug/harness-compositor \
  --headless-frame "${ROOT_DIR}/build/kit_p1_controls_dark.png" \
  --atmosphere gallery-dark \
  --spawn-client "${ROOT_DIR}/target/debug/harness-glass-gallery" \
  --client-arg --page --client-arg controls

echo "==> 全部 5-Crate 纯 Wayland + Vulkan 1.3 全 21 组件液态玻璃 GUI 套件验证通过！"
