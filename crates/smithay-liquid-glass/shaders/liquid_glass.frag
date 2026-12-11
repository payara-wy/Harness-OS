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
    float uSharpBicubic;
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

// 5-tap 优化 Catmull-Rom 双三次锐利采样（全分辨率 uBackdropSharp）：
// - 像素中心对齐时（f=0）100% 位等价直采；
// - 凸透镜放大（Tabs/Slider/Switch）与弧缘折射（Badge/DateReel/Checkbox）时通过负瓣抵消双线性糊化，保持清晰笔画！
vec3 sampleSharpBicubic(vec2 uv) {
    vec2 texSize = vec2(textureSize(uBackdropSharp, 0));
    vec2 invTexSize = 1.0 / texSize;
    vec2 pos = uv * texSize - 0.5;
    vec2 base = floor(pos);
    vec2 f = pos - base;

    // 稍强锐度张力 C = 0.65，消除 1x 分辨率透镜轻度放大时的软边
    const float C = 0.65;
    vec2 f2 = f * f;
    vec2 f3 = f2 * f;
    vec2 w0 = C * (-f + 2.0 * f2 - f3);
    vec2 w1 = 1.0 + (C - 3.0) * f2 + (2.0 - C) * f3;
    vec2 w2 = C * f + (3.0 - 2.0 * C) * f2 + (C - 2.0) * f3;
    vec2 w3 = C * (-f2 + f3);

    vec2 w12 = w1 + w2;
    vec2 o12 = w2 / max(w12, vec2(1e-5));

    vec2 minUv = invTexSize * 0.5;
    vec2 maxUv = 1.0 - minUv;
    vec2 tc0  = clamp((base - 0.5) * invTexSize, minUv, maxUv);
    vec2 tc12 = clamp((base + 0.5 + o12) * invTexSize, minUv, maxUv);
    vec2 tc3  = clamp((base + 2.5) * invTexSize, minUv, maxUv);

    vec3 c = vec3(0.0);
    c += texture(uBackdropSharp, vec2(tc12.x, tc0.y)).rgb  * (w12.x * w0.y);
    c += texture(uBackdropSharp, vec2(tc0.x,  tc12.y)).rgb * (w0.x  * w12.y);
    c += texture(uBackdropSharp, vec2(tc12.x, tc12.y)).rgb * (w12.x * w12.y);
    c += texture(uBackdropSharp, vec2(tc3.x,  tc12.y)).rgb * (w3.x  * w12.y);
    c += texture(uBackdropSharp, vec2(tc12.x, tc3.y)).rgb  * (w12.x * w3.y);
    float wSum = w12.x * w0.y + w0.x * w12.y + w12.x * w12.y + w3.x * w12.y + w12.x * w3.y;
    return clamp(c / max(wSum, 1e-5), 0.0, 1.0);
}

// 单次双线性快速采样（用于低功耗/ARM 核显档位 uSharpBicubic < 0.5，以及外缘 RGB 色散 3-tap 降带宽路径）
vec3 sampleBackdropFast(vec2 uv, float rawLod) {
    float clamped = max(rawLod, 0.0);
    if (clamped <= 0.02) {
        return texture(uBackdropSharp, uv).rgb;
    }
    if (pc.uMipLodBias < -0.5) {
        if (clamped < 1.0) {
            return mix(texture(uBackdropSharp, uv).rgb, textureLod(uBackdropMip, uv, 0.0).rgb, clamped);
        }
        return textureLod(uBackdropMip, uv, clamped - 1.0).rgb;
    }
    return textureLod(uBackdropMip, uv, clamped).rgb;
}

// 统一背景采样：由 PushConstant uSharpBicubic 动态控制 5-tap Catmull-Rom 锐化 vs 1-tap 硬件双线性；
// rawLod >= 1.0 沿用 13-Tap Mip 金字塔，兼顾极致清晰度与 ARM/低功耗带宽上限！
vec3 sampleBackdrop(vec2 uv, float rawLod) {
    if (pc.uSharpBicubic < 0.5) {
        return sampleBackdropFast(uv, rawLod);
    }
    float clamped = max(rawLod, 0.0);
    if (clamped <= 0.02) {
        return sampleSharpBicubic(uv);
    }
    if (pc.uMipLodBias < -0.5) {
        if (clamped < 1.0) {
            vec3 sharp = sampleSharpBicubic(uv);
            vec3 half0 = textureLod(uBackdropMip, uv, 0.0).rgb;
            return mix(sharp, half0, clamped);
        }
        return textureLod(uBackdropMip, uv, clamped - 1.0).rgb;
    }
    if (clamped < 1.0) {
        vec3 sharp = sampleSharpBicubic(uv);
        vec3 mip1 = textureLod(uBackdropMip, uv, 1.0).rgb;
        return mix(sharp, mip1, clamped);
    }
    return textureLod(uBackdropMip, uv, clamped).rgb;
}

void main() {
    GlassInstance inst = instances[vInstIdx];
    if (inst.rect.z <= 0.0 || inst.rect.w <= 0.0) {
        discard;
    }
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

    float shortSide = max(min(halfSize.x, halfSize.y) * 2.0, 1.0);
    float refH = clamp(shortSide, 1.0, 108.0);
    float scale = max(refH / 120.0, 0.22);

    float press = clamp(inst.optics.w, 0.0, 1.0);
    float bevelRatio = (inst.optics.z > 0.01) ? inst.optics.z : 0.42;
    float bevelBase = refH * bevelRatio;
    float minBevel = min(refH * 0.36, 6.0);
    float bevel = max(max(mix(bevelBase, min(refH * 0.52, bevelBase * 1.23), press), minBevel), 1.0);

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

    // 2. 凸面穹顶 3D 法线与对称外法向量（中心差分彻底消除 18–28px 小控件单侧偏移导致的圆角光影不对称）
    float e = clamp(0.75 * scale, 0.35, 0.85);
    float distXp = evalShape(p + vec2(e, 0.0), inst, halfSize, hasDrops, hasBlob);
    float distXm = evalShape(p - vec2(e, 0.0), inst, halfSize, hasDrops, hasBlob);
    float distYp = evalShape(p + vec2(0.0, e), inst, halfSize, hasDrops, hasBlob);
    float distYm = evalShape(p - vec2(0.0, e), inst, halfSize, hasDrops, hasBlob);
    float h   = domeHeightFromDist(dist, bevel);
    float hXp = domeHeightFromDist(distXp, bevel);
    float hXm = domeHeightFromDist(distXm, bevel);
    float hYp = domeHeightFromDist(distYp, bevel);
    float hYm = domeHeightFromDist(distYm, bevel);
    vec2 gradH = vec2(hXp - hXm, hYp - hYm) / (2.0 * e);
    vec3 normal = normalize(vec3(-gradH * 42.0 * scale, 1.0));

    vec2 rawDir = vec2(distXp - distXm, distYp - distYm);
    float dirLen = length(rawDir);
    vec2 dir = (dirLen > 1e-5) ? (rawDir / dirLen) : vec2(0.0, -1.0);

    float depth = clamp(1.0 - h, 0.0, 1.0);
    float edge = 1.0 - smoothstep(0.0, bevel * 0.42, -dist);

    bool isTinted = inst.optics.x >= 0.5;
    vec3 glass;

    if (!isTinted) {
        // 3A. Clear 通透水晶材质：中心凸透镜放大（Tabs/Slider/DateReel）+ 物理限幅边缘弯曲折射 + RGB 色散
        // 限幅 effRefract <= 0.44 * shortSide，防止大折射率小胶囊光线越过中轴线折叠产生反向重影与 1px 锯齿压缩
        float mag = max(inst.params.w, 0.0);
        vec2 magPos = centerPx + vLocalPos / (mag * h + 1.0);
        float effRefract = min(inst.params.z, shortSide * 0.44);
        vec2 bend = -dir * effRefract * pow(edge, 1.45);
        float split = max(inst.optics.y, 0.0) * 0.35;
        float rawLod = mix(inst.params.x, inst.params.y, pow(edge, 1.3));

        vec3 bg;
        if (split > 0.002 && edge > 0.01) {
            // 外缘色散带使用 3×1-tap 快速采样（代替 3×5-tap=15-tap），透镜中心文字区仍享 5-tap Catmull-Rom 锐化！
            float rCh = sampleBackdropFast(pxToUv(magPos + bend * (1.0 + split)), rawLod).r;
            float gCh = sampleBackdropFast(pxToUv(magPos + bend), rawLod).g;
            float bCh = sampleBackdropFast(pxToUv(magPos + bend * (1.0 - split)), rawLod).b;
            bg = vec3(rCh, gCh, bCh);
        } else {
            bg = sampleBackdrop(pxToUv(magPos + bend), rawLod);
        }
        bg = adjustSaturationAndRollOff(bg, inst.extra.x, inst.extra.y);

        // 顶部摄影棚反射衰减（随 frost 减弱：静息纯白胶囊无顶暗；清澈小控件按比例收敛防顶灰）
        float topScale = smoothstep(14.0, 44.0, shortSide);
        float top = ((1.0 - smoothstep(-0.05, 0.75, ny)) * (1.0 - nx * 0.12) * (0.09 + 0.09 * topScale) + 0.015) * (1.0 - frost);
        bg *= dim3(1.0 - vec3(1.0, 1.0, 0.72) * top);

        glass = mix(bg, inst.tint.rgb, inst.tint.a);
    } else {
        // 3B. Tinted 彩色实体透光玻璃：使用逻辑坐标 centerPx + vLocalPos，兼容 Swapchain 缩放与视口重映射
        vec2 bend = -dir * min(inst.params.z * 0.5, shortSide * 0.25) * pow(edge, 1.5);
        float tintedRawLod = max(inst.params.y, 1.4);
        vec3 bg = sampleBackdropFast(pxToUv((centerPx + vLocalPos) + bend), tintedRawLod);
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

        float hx = (dist + bevel * 0.45) / max(bevel * 0.26, 1e-3);
        float ring = exp(-hx * hx);
        glass *= dim1(1.0 - ring * (right * 0.9 + up * 0.5 + left * 0.4 + down * 0.3) * innerStrength * 1.5);
    }

    // 5. 锐利内高光线 + 6次幂菲涅尔 + 光标追光偏转（小控件按短边比例缩放线宽，保持宝石级平滑高光）
    if (rimIntensity > 0.001) {
        float fresnel = pow(clamp(1.0 - normal.z, 0.0, 1.0), 6.0);
        float rimW = clamp(shortSide * 0.042, 0.68, 1.25);
        float rimLine = 1.0 - smoothstep(0.0, rimW * 1.45, abs(dist + rimW * 1.35));
        float fall = exp(-(p.y / max(30.0 * scale, 8.0)) * (p.y / max(30.0 * scale, 8.0)));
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
        float diagWidth = clamp(shortSide * 0.045, 0.72, 1.22);
        float along = max(-dist, 0.0) / (diagWidth * sqrt(max(1.0, toDiag)));
        if (along < 1.0) {
            float diagStrength = 0.26 * smoothstep(14.0, 36.0, shortSide) + 0.08;
            glass = mix(glass, vec3(1.0), diagStrength * (1.0 - frost * 0.7) * pow(min(1.0, toDiag), 1.5) * (1.0 - pow(along, 1.5)));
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
