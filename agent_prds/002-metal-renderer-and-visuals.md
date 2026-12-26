# PRD 002: Metal Renderer & Visuals

## 1. Overview

The renderer (`src/render/`) targets Apple Silicon Metal directly via `objc_msgSend` / C FFI against `Metal.framework`, `QuartzCore.framework`, `Foundation.framework`, and `CoreGraphics.framework`. Metal Shading Language (MSL) shaders are embedded as `&'static str` and compiled at startup via `newLibraryWithSource:options:error:`.

## 2. Core Pipeline Architecture

### 2.1 Reversed-Z HDR Framebuffer
- **Color Target**: `MTLPixelFormatRGBA16Float` (linear HDR scene buffer) at viewport resolution (`width × height`).
- **Depth Target**: `MTLPixelFormatDepth32Float` using **reversed-Z** (`near -> 1.0`, `far -> 0.0`, compare function `MTLCompareFunctionGreater`, clear depth `0.0`).
  - Rationale: Continuous space-to-ground rendering spans near plane `0.25 m` to orbital geometry `> 12,000 m` away (`Mat4::perspective_rev_z` infinite or very far plane `25,000 m`). Reversed-Z eliminates Z-fighting across planetary and orbital scales.

### 2.2 Directional Shadow Map
- Resolution: `2048 × 2048` `MTLPixelFormatDepth32Float` shadow texture.
- Orthographic cascade/frustum centered around the active combat focus (camera target biased toward sun-facing combat area; snaps to texel grid to prevent shadow swimming; expands smoothly at orbital altitude so capital cruisers cast self-shadows and hanger shadows).
- Sampling: `3×3` hardware/manual PCF (Percentage Closer Filtering) with slope-scaled normal bias to prevent shadow acne and peter-panning.

### 2.3 PBR Surface Shading & Procedural Micro-Detail
- **Cook-Torrance BRDF**: GGX normal distribution (`D`), Smith-Schlick geometry (`G`), Schlick Fresnel (`F`).
- **Material Parameters**: Passed per instance via `material = [metallic, roughness, emissive, detail_id]`.
- **Procedural Triplanar / World-Space Detail** (zero external textures required!):
  - `detail_id = 0`: Smooth composite / painted armor (subtle micro-grain).
  - `detail_id = 1`: Terrain rock/sand/snow stratification (triplanar slope-blended rocky strata, canyon dust in valleys, sunlit rock faces, concrete pad wear).
  - `detail_id = 2`: Starship hull plating (world/object-space recessed panel seams, riveted plating variation, subtle weathering).
  - `detail_id = 3`: Energy / Hologram / Shield (animated scanlines + Fresnel rim glow).
  - `detail_id = 4`: Volumetric cloud puff shading (soft view-aligned / spherical density falloff, Henyey-Greenstein forward sun scattering, ambient sky-blue undersides).
- **Dynamic Point Lights**: Up to `32` dynamic `PointLight`s per frame (blaster bolts, explosions, thruster flares, command post beacons, capital ship engine cores) evaluated analytically in the fragment shader.

### 2.4 Continuous Space-to-Ground Atmosphere & Sky
- Full-screen sky pass (drawn at depth `0.0` behind geometry) plus aerial perspective applied to all opaque geometry:
  - **Rayleigh + Mie Analytical Scattering**: Driven by camera altitude `altitude_m` (`0 m` to `5500 m`) and sun direction.
  - At ground (`0–800 m`): Rich blue zenith, warm golden horizon haze, sunlit Mie halo around the sun, crisp distance fog blending distant canyon rims into the atmosphere.
  - Transitioning through upper atmosphere (`1000–3200 m`): Sky darkens progressively to deep cobalt and indigo; horizon curves downward revealing a glowing turquoise/azure atmospheric limb.
  - In low orbit (`3200–5500 m`): Crisp starfield + subtle nebula dust band overhead, stark sunlight on cruisers, luminous curved planet horizon + atmospheric limb glow below.
- **Sunlit Cloud Deck (`900 m – 1700 m`)**:
  - Multi-layered instanced billowed cloud clusters (`MeshId::CloudPuff`) arranged in drifting banks around the battlefield ring and overhead.
  - Smooth alpha fade as the camera passes inside clouds (`altitude` proximity) to create a dramatic cloud-punch-through sensation without hard clipping planes.

### 2.5 Additive VFX, Bloom & ACES Post-Processing
- **Additive/Transparent Pass**: Blaster bolts, capital ship turbolaser beams, thruster plumes, explosion fireballs, command post holographic beacons, planetary shield domes, and re-entry plasma streaks rendered into the `RGBA16Float` HDR buffer with HDR emissive intensities (`> 1.5`).
- **HDR Bloom**:
  - Threshold + downsample (`1/2`, `1/4`, `1/8`) and separable Kawase/Gaussian blur passes, recombined additively before tonemapping so blaster fire, beacons, engines, and re-entry plasma visibly glow.
- **Tonemapping & Screen-Space Feedback**:
  - ACES Filmic tonemapping curve -> sRGB output.
  - **Re-entry plasma vignette**: Warm orange-amber atmospheric edge glow + subtle speed streaks driven by `SceneSnapshot::reentry_intensity`.
  - **Boost speed lines / FOV punch**: Subtle radial edge blur/streaks driven by `SceneSnapshot::speed_factor`.
  - **Damage vignette**: Red directional pulse driven by `SceneSnapshot::damage_flash`.

### 2.6 GPU-Instanced 2D HUD & Procedural Bitmap Font
- Single orthographic 2D pass rendered on top of tonemapped output using instanced colored quads (`rect`, `ring/reticle`, `triangle/chevron`, `line`) and a procedurally baked `8×8` (or `5×7`) crisp sci-fi ASCII bitmap font atlas stored as an `R8Unorm` Metal texture built at init in pure Rust.

## 3. Offscreen Readback & Pure-Rust PNG Verification
- In `--capture-dir` mode (or on demand), the renderer renders into an offscreen `BGRA8Unorm` texture (`MTLStorageModeShared` or blit to shared buffer), waits for command buffer completion, swizzles `BGRA -> RGBA`, and encodes a valid PNG file using a zero-dependency pure-Rust PNG encoder (uncompressed or stored/zlib deflate blocks + CRC32 + Adler32).
- Guarantees deterministic, repeatable visual regression images without requiring an interactive display server.

## 4. Performance Targets
- Single draw call per `MeshId` bucket via GPU instancing (`drawIndexedPrimitives:...instanceCount:`).
- Triple-buffered uniform/instance `MTLBuffer`s (`storageModeShared`) to avoid CPU-GPU stalls.
- Target GPU time `< 8 ms` at `1280×720` on M1 Pro with `1,500+` active instances and `2048×2048` shadows.
