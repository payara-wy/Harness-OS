#version 450

layout(set = 0, binding = 0) uniform sampler2D uSurfaceTex;

layout(location = 0) in vec2 vUv;
layout(location = 0) out vec4 fragColor;

void main() {
    // Wayland wl_shm ARGB8888 纹理按 Premultiplied Alpha 约定输出，匹配 ONE / ONE_MINUS_SRC_ALPHA 混合
    fragColor = texture(uSurfaceTex, vUv);
}
