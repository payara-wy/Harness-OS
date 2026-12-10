# Third-Party Notices

This crate incorporates architectural concepts and optical shader formulations inspired by the following open-source projects:

1. **Zennmn/AM-plus-plus** & **Kyant0/AndroidLiquidGlass** (Apache License 2.0)
   - Shared single-backdrop 13-Tap Compute Mip Pyramid architecture and luminance roll-off tone mapping.

2. **bilalgursen/liquid-glass** (MIT License, https://github.com/bilalgursen/liquid-glass)
   - Physical crystal liquid glass optical shading model: convex dome height field (`height`), RGB chromatic dispersion (`bent`), three-layer sRGB inner shading trough (`innerBand`, `deepBand`, `ring`), directional rim specular & Fresnel, warm bottom caustic, dual-layer offset SDF drop shadow, pointer press light injection, metaball droplet/neck melt SDF, `pressedLens` frost-to-crystal morph, and closed-form underdamped spring dynamics.

3. **Jakub Antalik — Distortion Waves / Libraries.dev** (MIT License)
   - Full-screen four-color progressive refractive distortion wave concept adapted to a Vulkan 1.3 single-pass dynamic rendering shader (`wave_sweep.frag`) reusing `BackdropMipPyramid`.
