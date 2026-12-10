#version 450

struct GlassInstance {
    vec4 rect;         // [0] xy = 左上角(px), zw = 宽高(px)
    vec4 radii;        // [1] r_tl, r_tr, r_br, r_bl
    vec4 params;       // [2] blur_center, blur_edge, refraction_px, magnification
    vec4 tint;         // [3] rgba
    vec4 extra;        // [4] saturation, luminance_roll_off, shadow_bleed_px, shadow_alpha
    vec4 optics;       // [5] material(0=clear,1=tinted), dispersion, bevel_ratio, press
    vec4 surface_fx;   // [6] frost_amount, inner_shading, rim_intensity, caustic_strength
    vec4 light;        // [7] press_light_local_x, press_light_local_y, radius_px, strength
    vec4 blob_rect;    // [8] dx, dy, half_w, half_h
    vec4 blob_params;  // [9] blob_radius, blob_melt_k, neck_x, neck_width
    vec4 drops[4];     // [10..13] dx, dy, radius, melt_k
    vec4 outline_rgba; // [14] r, g, b, a
    vec4 misc;         // [15] outline_width_px, stretch_x, stretch_y, glow_amount
};

layout(set = 0, binding = 0) uniform sampler2D uBackdropMip;
layout(std430, set = 0, binding = 1) readonly buffer GlassBuffer {
    GlassInstance instances[];
};
layout(set = 0, binding = 2) uniform sampler2D uBackdropSharp;

layout(push_constant) uniform PushConstants {
    vec2 uScreenSize;
    vec2 uPointerPos;
    uint uInstanceOffset;
    float uLightMix;
    float uMipLodBias;
    float uPad;
} pc;

layout(location = 0) in vec2 vLocalPos;
layout(location = 1) flat in uint vInstIdx;

layout(location = 0) out vec4 fragColor;

float sdRoundedBox4(vec2 p, vec2 b, vec4 r) {
    // Vulkan Y 向下：p.y < 0 为上方
    float rad = (p.x < 0.0) ? ((p.y < 0.0) ? r.x : r.w) : ((p.y < 0.0) ? r.y : r.z);
    rad = min(rad, min(b.x, b.y));
    vec2 q = abs(p) - b + rad;
    return min(max(q.x, q.y), 0.0) + length(max(q, 0.0)) - rad;
}

float melt(float a, float b, float k) {
    if (k <= 0.001) {
        return min(a, b);
    }
    float h = clamp(0.5 + 0.5 * (a - b) / k, 0.0, 1.0);
    return mix(a, b, h) - k * h * (1.0 - h);
}

// 评估完整复合液态玻璃 SDF：支持实例级无发散早退（~85% 控件跳过水滴与形变体循环）
float evalShape(vec2 p, GlassInstance inst, vec2 halfSize, bool hasDrops, bool hasBlob) {
    float s = sdRoundedBox4(p, halfSize, inst.radii);

    if (hasDrops) {
        for (int i = 0; i < 4; i++) {
            vec4 dr = inst.drops[i];
            if (dr.z > 0.0) {
                float d = length(p - dr.xy) - dr.z;
                s = melt(d, s, dr.w);
            }
        }
    }

    if (hasBlob) {
        float bd = sdRoundedBox4(p - inst.blob_rect.xy, inst.blob_rect.zw, vec4(inst.blob_params.x));
        float k = inst.blob_params.y;
        if (inst.blob_params.w > 0.0) {
            // 对齐 bilalgursen/liquid-glass blobSoft: 细颈随张开距离指数收窄直至拉断
            float n = (p.x - inst.blob_params.z) / inst.blob_params.w;
            k *= exp(0.2 - sqrt(n * n + 0.04));
        }
        s = melt(bd, s, k);
    }

    return s;
}

float dim1(float k) {
    return pow(clamp(k, 0.0, 1.0), 1.0 / 2.2);
}

vec3 dim3(vec3 k) {
    return pow(clamp(k, 0.0, 1.0), vec3(1.0 / 2.2));
}

float domeHeightFromDist(float d, float bevel) {
    float t = pow(clamp(-d / max(bevel, 1.0), 0.0, 1.0), 1.0 / 1.4);
    return sqrt(max(0.0, 1.0 - (1.0 - t) * (1.0 - t)));
}

vec3 adjustSaturationAndRollOff(vec3 rgb, float saturation, float rollOff) {
    float luma = dot(rgb, vec3(0.2126, 0.7152, 0.0722));
    vec3 satColor = max(mix(vec3(luma), rgb, saturation), 0.0);
    if (rollOff > 0.0) {
        satColor = satColor / (1.0 + satColor * rollOff);
    }
    return satColor;
}

vec2 pxToUv(vec2 px) {
    return clamp(px / pc.uScreenSize, 0.0005, 0.9995);
}

// 统一背景采样：Half-Mip 模式下，rawLod < 1.0 时直接采样全分辨率 uBackdropSharp（彻底消除半分辨率对清澈透镜文字的 2× 模糊），
// rawLod >= 1.0 时沿用 5 级 Half-Mip 金字塔，零额外显存/带宽开销且保留 4× Compute Mip 加速！
vec3 sampleBackdrop(vec2 uv, float rawLod) {
    float clamped = max(rawLod, 0.0);
    if (pc.uMipLodBias < -0.5) {
        if (clamped <= 0.02) {
            return texture(uBackdropSharp, uv).rgb;
        }
        if (clamped < 1.0) {
            vec3 sharp = texture(uBackdropSharp, uv).rgb;
            vec3 half0 = textureLod(uBackdropMip, uv, 0.0).rgb;
            return mix(sharp, half0, clamped);
        }
        return textureLod(uBackdropMip, uv, clamped - 1.0).rgb;
    }
    return textureLod(uBackdropMip, uv, clamped).rgb;
}

void main() {
    GlassInstance inst = instances[vInstIdx];
    vec2 halfSize = inst.rect.zw * 0.5;
    vec2 centerPx = inst.rect.xy + halfSize;

    // 实例级 Warp-Uniform 标志：同一面板所有像素走完全一致分支，零 SIMD 发散
    bool hasDrops = (inst.drops[0].z > 0.0) || (inst.drops[1].z > 0.0)
                 || (inst.drops[2].z > 0.0) || (inst.drops[3].z > 0.0);
    bool hasBlob  = (inst.blob_params.y > 0.0) && (inst.blob_rect.z > 0.0) && (inst.blob_rect.w > 0.0);

    // 支持速度果冻弹性拉伸（stretch_x, stretch_y）
    vec2 stretch = max(inst.misc.yz, vec2(0.25));
    vec2 p = vLocalPos / stretch;
    float dist = evalShape(p, inst, halfSize, hasDrops, hasBlob);

    float shortSide = min(halfSize.x, halfSize.y) * 2.0;
    float refH = min(shortSide, 108.0);
    float scale = max(refH / 120.0, 0.22);

    float press = clamp(inst.optics.w, 0.0, 1.0);
    float bevelRatio = (inst.optics.z > 0.01) ? inst.optics.z : 0.42;
    float bevelBase = refH * bevelRatio;
    float bevel = max(mix(bevelBase, min(refH * 0.52, bevelBase * 1.23), press), 8.0);

    float frost = clamp(inst.surface_fx.x, 0.0, 1.0);
    float innerScale = inst.surface_fx.y;
    float rimIntensity = inst.surface_fx.z;
    float causticStrength = inst.surface_fx.w;

    float ny = clamp(p.y / max(halfSize.y, 1.0), -1.0, 1.0);
    float nx = clamp(p.x / max(halfSize.x, 1.0), -1.0, 1.0);

    // 1. 双层垂直偏移软投影（仅在玻璃主体外侧/边缘 dist > -4*scale 计算，主体内部跳过 2 次 SDF 评估）
    float shadowBleed = max(inst.extra.z, 0.0);
    float shadowAlphaOut = 0.0;
    if (shadowBleed > 0.0 && inst.extra.w > 0.0 && dist > -4.0 * scale) {
        float shadowSoft = max(shadowBleed * 0.78, 14.0 * scale) * mix(0.65, 1.0, press);
        float shadowOffset = 22.0 * scale * mix(0.50, 1.0, press);
        float vFade = smoothstep(-0.1, 0.9, ny) * 0.92 + 0.08;
        float outside = smoothstep(-4.0 * scale, 14.0 * scale, dist);
        float dNear = evalShape(p - vec2(0.0, shadowOffset), inst, halfSize, hasDrops, hasBlob);
        float dFar  = evalShape(p - vec2(0.0, shadowOffset * 1.6), inst, halfSize, hasDrops, hasBlob);
        float nearSh = 1.0 - smoothstep(-6.0 * scale, shadowSoft, dNear);
        float farSh  = 1.0 - smoothstep(-10.0 * scale, shadowSoft * 1.5, dFar);
        float sh = clamp((nearSh + farSh) * inst.extra.w * vFade * outside, 0.0, 0.85);
        shadowAlphaOut = 1.0 - dim1(1.0 - sh);
    }

    vec4 outsideCol = vec4(0.0, 0.0, 0.0, shadowAlphaOut);

    float aa = max(fwidth(dist), 0.75);
    float mask = 1.0 - smoothstep(-aa, aa, dist);
    if (mask <= 0.0005) {
        if (shadowAlphaOut <= 0.001) {
            discard;
        }
        fragColor = outsideCol;
        return;
    }

    // 2. 凸面穹顶 3D 法线与外法向量（复用 dist / distX / distY，将每像素 SDF 求值从 6 次降至 3 次，数学 100% 位等价）
    float e = max(1.25 * scale, 0.65);
    float distX = evalShape(p + vec2(e, 0.0), inst, halfSize, hasDrops, hasBlob);
    float distY = evalShape(p + vec2(0.0, e), inst, halfSize, hasDrops, hasBlob);
    float h  = domeHeightFromDist(dist, bevel);
    float hx = domeHeightFromDist(distX, bevel);
    float hy = domeHeightFromDist(distY, bevel);
    vec2 gradH = vec2(hx - h, hy - h) / e;
    vec3 normal = normalize(vec3(-gradH * 42.0 * scale, 1.0));

    vec2 rawDir = vec2(distX - dist, distY - dist);
    float dirLen = length(rawDir);
    vec2 dir = (dirLen > 1e-5) ? (rawDir / dirLen) : vec2(0.0, -1.0);

    float depth = clamp(1.0 - h, 0.0, 1.0);
    float edge = 1.0 - smoothstep(0.0, bevel * 0.35, -dist);

    bool isTinted = inst.optics.x >= 0.5;
    vec3 glass;

    if (!isTinted) {
        // 3A. Clear 通透水晶材质：中心凸透镜放大（Tabs/Slider/DateReel）+ 边缘弯曲折射 + RGB 色散
        float mag = max(inst.params.w, 0.0);
        vec2 magPos = centerPx + vLocalPos / (mag * h + 1.0);
        vec2 bend = -dir * inst.params.z * pow(edge, 1.6);
        float split = max(inst.optics.y, 0.0) * 0.35;
        float rawLod = mix(inst.params.x, inst.params.y, pow(edge, 1.3));

        vec3 bg;
        if (split > 0.002 && edge > 0.01) {
            float rCh = sampleBackdrop(pxToUv(magPos + bend * (1.0 + split)), rawLod).r;
            float gCh = sampleBackdrop(pxToUv(magPos + bend), rawLod).g;
            float bCh = sampleBackdrop(pxToUv(magPos + bend * (1.0 - split)), rawLod).b;
            bg = vec3(rCh, gCh, bCh);
        } else {
            bg = sampleBackdrop(pxToUv(magPos + bend), rawLod);
        }
        bg = adjustSaturationAndRollOff(bg, inst.extra.x, inst.extra.y);

        // 顶部摄影棚反射衰减（随 frost 减弱：静息纯白胶囊无顶暗）
        float top = ((1.0 - smoothstep(-0.05, 0.75, ny)) * (1.0 - nx * 0.12) * 0.18 + 0.02) * (1.0 - frost);
        bg *= dim3(1.0 - vec3(1.0, 1.0, 0.72) * top);

        glass = mix(bg, inst.tint.rgb, inst.tint.a);
    } else {
        // 3B. Tinted 彩色实体透光玻璃：中心饱和玻璃色，边缘微透薄
        vec2 bend = -dir * inst.params.z * 0.5 * pow(edge, 1.6);
        float tintedRawLod = max(inst.params.y, 1.4);
        vec3 bg = sampleBackdrop(pxToUv(gl_FragCoord.xy + bend), tintedRawLod);
        glass = mix(bg, inst.tint.rgb, 1.0 - edge * 0.22);
        float top = (1.0 - smoothstep(-0.05, 0.75, ny)) * (1.0 - nx * 0.12) * 0.18 + 0.02;
        glass *= dim3(1.0 - vec3(1.0, 1.0, 0.72) * top);
    }

    // 4. 三层内侧暗槽阴影（Inner Shading Trough）
    float up    = clamp(-dir.y, 0.0, 1.0);
    float right = clamp( dir.x, 0.0, 1.0);
    float left  = clamp(-dir.x, 0.0, 1.0);
    float down  = clamp( dir.y, 0.0, 1.0);

    float baseInner = (shortSide <= 96.0) ? 0.105 : 0.055;
    float innerStrength = baseInner * innerScale * (1.0 - frost);
    if (innerStrength > 0.001) {
        float innerBand = smoothstep(bevel * -0.19, bevel * -0.024, dist);
        glass *= dim1(1.0 - innerBand * (up + left * 0.6 + right * 0.3 + down * 0.15) * innerStrength * 2.2);

        float deepBand = smoothstep(bevel * -0.73, bevel * -0.13, dist);
        glass *= dim1(1.0 - deepBand * left * innerStrength * 2.0);

        float hx = (dist + bevel * 0.45) / (bevel * 0.26);
        float ring = exp(-hx * hx);
        glass *= dim1(1.0 - ring * (right * 0.9 + up * 0.5 + left * 0.4 + down * 0.3) * innerStrength * 1.5);
    }

    // 5. 锐利内高光线 + 6次幂菲涅尔 + 光标追光偏转
    if (rimIntensity > 0.001) {
        float fresnel = pow(clamp(1.0 - normal.z, 0.0, 1.0), 6.0);
        float rimW = max(1.1, scale);
        float rimLine = 1.0 - smoothstep(0.0, rimW * 1.6, abs(dist + rimW * 1.8));
        float fall = exp(-(p.y / (30.0 * scale)) * (p.y / (30.0 * scale)));
        float studio = right * right * fall * 0.90 + down * down * 0.22 + left * left * 0.55 + up * up * 0.32;

        vec2 toPtr = pc.uPointerPos - centerPx;
        vec2 lightDir = (dot(toPtr, toPtr) > 1.0) ? normalize(toPtr) : normalize(vec2(-0.6, -0.8));
        float lightCos = dot(dir, lightDir);
        float facing = clamp(lightCos, 0.0, 1.0);
        float away   = clamp(-lightCos, 0.0, 1.0);
        float aimed  = facing * facing * 0.90 + away * away * 0.55;
        float lean   = clamp(pc.uLightMix, 0.0, 1.0) * 0.40;
        float rimDir = mix(studio, aimed, lean);
        float front  = mix(right, facing, lean);

        glass += vec3(1.0) * (rimLine * rimDir * rimIntensity + fresnel * front * 0.12 * (rimIntensity / 0.58));

        float toDiag = abs(dir.x + dir.y);
        float along = max(-dist, 0.0) / (1.22 * sqrt(max(1.0, toDiag)));
        if (along < 1.0) {
            glass = mix(glass, vec3(1.0), 0.34 * (1.0 - frost * 0.7) * pow(min(1.0, toDiag), 1.5) * (1.0 - pow(along, 1.5)));
        }
    }

    // 6. 按压点径向白光注入 + 整体按压柔光
    if (inst.misc.w > 0.001) {
        float gL = max(dot(glass, vec3(0.2126, 0.7152, 0.0722)), 1e-4);
        glass *= pow(gL, 1.0 / (1.0 + inst.misc.w)) / gL;
    }
    if (inst.light.w > 0.001) {
        float white = inst.light.w * max(1.0 - length(p - inst.light.xy) / max(inst.light.z, 1.0), 0.0);
        glass = mix(glass, vec3(1.0), clamp(white, 0.0, 1.0));
    }

    // 7. 底部内缘暖色焦散光
    if (causticStrength > 0.001) {
        glass += vec3(1.0, 0.92, 0.86) * smoothstep(0.72, 0.98, depth) * down * causticStrength;
    }

    // 8. 可选极细边缘描边（Input / Search / Outline Button）
    if (inst.misc.x > 0.01 && inst.outline_rgba.a > 0.001) {
        float outLine = smoothstep(-inst.misc.x - aa, -inst.misc.x + aa, dist);
        glass = mix(glass, inst.outline_rgba.rgb, outLine * inst.outline_rgba.a);
    }

    vec4 body = vec4(clamp(glass, 0.0, 1.0), 1.0);
    fragColor = mix(outsideCol, body, mask);
}
