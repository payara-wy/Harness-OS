#version 450

// GlassSweep & GlassGather — Vulkan 1.3 单 Pass 全屏四色液态折射波 + 页面引力倾斜/涟漪着色器
// 复用共享 13-Tap BackdropMipPyramid；灵感参考 Jakub Antalik Distortion Waves / glimm / bilalgursen/liquid-glass (MIT)

layout(set = 0, binding = 0) uniform sampler2D uBackdropMip;

layout(push_constant) uniform WavePush {
    vec2 uScreenSize;
    vec2 uOriginPx;
    float uProgress;     // [0..1] 波峰推进进度（mode=5 时为外扩涟漪半径进度）
    float uLean;         // [0..1] 页面向起点的引力倾斜强度（Gather / pullPage）
    uint uOriginMode;    // 0=top, 1=bottom, 2=left, 3=right, 4=center(radial ring), 5=gather(page lean + ripple)
    float uMipLodBias;   // Full-Mip=0.0, Half-Mip=-1.0（保持物理模糊半径完全一致）
    vec4 uColor0;        // deep (波尾深色；alpha 用作可选 dusk 暗化强度)
    vec4 uColor1;        // vivid (波腹高饱和)
    vec4 uColor2;        // light (波前亮色)
    vec4 uColor3;        // pale (波缘晶体高光)
} pc;

layout(location = 0) in vec2 vUv;
layout(location = 0) out vec4 fragColor;

float hash21(vec2 p) {
    p = fract(p * vec2(123.34, 456.21));
    p += dot(p, p + 45.32);
    return fract(p.x * p.y);
}

void main() {
    vec2 px = vUv * pc.uScreenSize;
    vec2 norm = vUv;
    float prog = clamp(pc.uProgress, 0.0, 1.0);
    float lean = clamp(pc.uLean, 0.0, 2.0);
    float dusk = clamp(pc.uColor0.a, 0.0, 0.35);

    // Mode 5: Page Gather / Lean-in + Radial Ring Blur + Outward Ripple Crest (Toast arrive / Sweep gather / pullPage)
    if (pc.uOriginMode == 5u) {
        vec2 d = px - pc.uOriginPx;
        float dist = length(d);
        vec2 dir = (dist > 1.0) ? (d / dist) : vec2(0.0, 1.0);
        float span = min(pc.uScreenSize.x, pc.uScreenSize.y) * 0.78;
        float rNorm = dist / max(span, 1.0);

        // 引力内收场：围绕起点向内轻柔牵拉页面并产生柔和环形折射光圈（无厚重白雾）
        float gatherEnv = smoothstep(0.92, 0.06, rNorm) * smoothstep(0.0, 0.14, rNorm);
        float gatherPull = gatherEnv * lean * 18.0;
        float ringBlur = exp(-pow((rNorm - 0.30) / 0.20, 2.0)) * lean * 2.2;

        // 释放外扩薄涟漪（锐利窄波峰 + 轻微波谷）
        float rippleFade = (prog > 0.001) ? (1.0 - smoothstep(0.68, 1.0, prog)) * smoothstep(0.0, 0.06, prog) : 0.0;
        float rippleR = mix(0.08, 1.18, prog);
        float rs = (rNorm - rippleR) / 0.048;
        float crest = exp(-rs * rs * 3.2) * rippleFade;
        float trough = -0.35 * exp(-pow(rs + 1.1, 2.0) * 2.6) * rippleFade;
        float rippleShift = (crest + trough) * 16.0;

        float outAlpha = clamp(crest * 0.44 + abs(trough) * 0.16 + gatherEnv * lean * 0.16, 0.0, 0.48);
        if (outAlpha <= 0.004) {
            discard;
        }

        // 向内收缩采样更外侧像素（+dir），波峰涟漪沿径向折弯并带精致 RGB 棱镜色散
        vec2 warpedPx = px + dir * (gatherPull - rippleShift);
        float blurLod = max(clamp(ringBlur + crest * 1.15, 0.0, 3.2) + pc.uMipLodBias, 0.0);
        vec2 disp = dir * (crest * 6.0 + gatherEnv * lean * 1.4);

        vec3 refracted = vec3(
            textureLod(uBackdropMip, clamp((warpedPx + disp) / pc.uScreenSize, 0.001, 0.999), blurLod).r,
            textureLod(uBackdropMip, clamp(warpedPx / pc.uScreenSize, 0.001, 0.999), blurLod).g,
            textureLod(uBackdropMip, clamp((warpedPx - disp) / pc.uScreenSize, 0.001, 0.999), blurLod).b
        );
        // 细微暗化与晶透微蓝涟漪边缘高光
        refracted *= (1.0 - dusk * gatherEnv * lean);
        refracted = mix(refracted, vec3(0.76, 0.90, 1.0), crest * 0.24);
        refracted += vec3(0.88, 0.95, 1.0) * (crest * 0.10);

        fragColor = vec4(clamp(refracted, 0.0, 1.0) * outAlpha, outAlpha);
        return;
    }

    // 1. 计算有机的多瓣波前有向距离 s（s = 0 为波峰中心，s < 0 为波后新态，s > 0 为波前旧态）
    float s;
    vec2 waveDir;

    if (pc.uOriginMode == 4u) {
        // 中心环形水波（Center Ring Sweep）
        vec2 d = px - pc.uOriginPx;
        float maxR = length(pc.uScreenSize) * 0.95;
        float ang = atan(d.y, d.x);
        float organic = (sin(ang * 3.0 + prog * 4.0) * 0.03 + cos(ang * 5.0 - prog * 3.0) * 0.018) * maxR;
        float targetR = mix(-0.08 * maxR, maxR * 1.15, prog);
        s = (length(d) - targetR + organic) / max(maxR * 0.24, 1.0);
        waveDir = (length(d) > 1.0) ? normalize(d) : vec2(0.0, 1.0);
    } else {
        float axis;
        float ortho;
        if (pc.uOriginMode == 0u) {
            axis = norm.y; ortho = norm.x; waveDir = vec2(0.0, 1.0);
        } else if (pc.uOriginMode == 1u) {
            axis = 1.0 - norm.y; ortho = norm.x; waveDir = vec2(0.0, -1.0);
        } else if (pc.uOriginMode == 2u) {
            axis = norm.x; ortho = norm.y; waveDir = vec2(1.0, 0.0);
        } else {
            axis = 1.0 - norm.x; ortho = norm.y; waveDir = vec2(-1.0, 0.0);
        }
        // 多频自然水波隆起（避免死板直线推进）
        float lump = 0.055 * sin(ortho * 5.4 + prog * 3.2)
                   + 0.032 * cos(ortho * 11.2 - prog * 4.6)
                   + 0.018 * sin(ortho * 18.0 + prog * 2.1);
        float front = mix(-0.18, 1.22, prog) + lump;
        s = (axis - front) / 0.20;
    }

    // 2. 波峰透镜区（-1.4 < s < 1.4）— 先判定可见性再早退，波峰外零纹理采样！
    float ridge = exp(-s * s * 1.75);
    float frontRim = exp(-(s - 0.42) * (s - 0.42) * 10.0);
    float trail = smoothstep(0.65, -0.55, s) * smoothstep(-2.4, -0.35, s);
    float colorAlpha = clamp(ridge * 0.76 + trail * 0.28 + frontRim * 0.42, 0.0, 0.92);
    float outAlpha = clamp(max(colorAlpha, ridge * 0.95), 0.0, 1.0) * (1.0 - smoothstep(0.95, 1.0, prog));
    if (outAlpha <= 0.002) {
        discard;
    }

    // 渐进折射畸变 + 渐进 Mip 模糊 + RGB 棱镜色散
    float warpPx = (ridge * 46.0 + lean * 16.0) * (1.0 - smoothstep(0.92, 1.0, prog));
    vec2 warpedPx = px - waveDir * warpPx;
    float blurLod = max(clamp(ridge * 3.4 + trail * 1.2, 0.0, 4.5) + pc.uMipLodBias, 0.0);
    vec2 disp = waveDir * (ridge * 9.0);

    vec3 refracted = vec3(
        textureLod(uBackdropMip, clamp((warpedPx + disp) / pc.uScreenSize, 0.001, 0.999), blurLod).r,
        textureLod(uBackdropMip, clamp(warpedPx / pc.uScreenSize, 0.001, 0.999), blurLod).g,
        textureLod(uBackdropMip, clamp((warpedPx - disp) / pc.uScreenSize, 0.001, 0.999), blurLod).b
    );

    // 3. 四色渐变液态色带（deep -> vivid -> light -> pale）
    float tBand = clamp((s + 1.15) / 2.0, 0.0, 1.0);
    vec3 waveCol;
    if (tBand < 0.35) {
        waveCol = mix(pc.uColor0.rgb, pc.uColor1.rgb, tBand / 0.35);
    } else if (tBand < 0.72) {
        waveCol = mix(pc.uColor1.rgb, pc.uColor2.rgb, (tBand - 0.35) / 0.37);
    } else {
        waveCol = mix(pc.uColor2.rgb, pc.uColor3.rgb, (tBand - 0.72) / 0.28);
    }

    // 4. 有机抖动折射晶粒微光（Jittered Caustic Sparkles，避免规则网格感）
    vec2 cell = floor(px / 28.0);
    float rnd = hash21(cell);
    vec2 jitter = vec2(hash21(cell + vec2(17.3, 3.1)), hash21(cell + vec2(5.7, 29.4))) - 0.5;
    vec2 f = fract(px / 28.0) - 0.5 - jitter * 0.62;
    float spark = step(0.82, rnd) * smoothstep(0.16, 0.0, length(f)) * ridge * 0.42;

    // 5. 合成（波峰以外完全透明，不影响屏幕其余锐利像素！）
    vec3 blended = mix(refracted, waveCol, clamp(ridge * 0.72 + frontRim * 0.55, 0.0, 0.88));
    blended *= (1.0 - dusk * trail * 0.5);
    blended += pc.uColor3.rgb * (frontRim * 0.48 + spark);

    fragColor = vec4(clamp(blended, 0.0, 1.0) * outAlpha, outAlpha);
}
