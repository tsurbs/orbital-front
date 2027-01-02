pub mod font;
pub mod frame_pack;
#[cfg(any(target_os = "android", test))]
pub mod gles3;
#[cfg(any(target_os = "android", target_arch = "wasm32", test))]
pub mod glsl_es3;
pub mod grass;
pub mod hud;
#[cfg(all(test, target_os = "macos"))]
mod lookdev;
#[cfg(target_os = "macos")]
mod metal;
#[cfg(target_os = "macos")]
pub mod png;
#[cfg(target_os = "macos")]
pub mod shaders;
pub mod textures;

#[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
use std::path::Path;

use crate::types::{MeshData, MeshId, SceneSnapshot};

#[derive(Debug, Clone, Copy, Default)]
pub struct RenderStats {
    pub draw_calls: u32,
    pub instances: u32,
    pub render_ms: f32,
}

/// Native macOS Metal reversed-Z HDR renderer with directional shadows,
/// space-to-ground procedural sky, volumetric clouds, bloom, ACES tonemapping,
/// GPU-instanced 2D HUD, and offscreen PNG readback.
pub struct Renderer {
    #[cfg(target_os = "macos")]
    inner: metal::MetalRenderer,
    #[cfg(not(target_os = "macos"))]
    width: u32,
    #[cfg(not(target_os = "macos"))]
    height: u32,
}

impl Renderer {
    pub fn new(width: u32, height: u32, headless: bool) -> Result<Self, String> {
        #[cfg(target_os = "macos")]
        {
            Ok(Self {
                inner: metal::MetalRenderer::new(width, height, headless)?,
            })
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = headless;
            Ok(Self {
                width: width.max(1),
                height: height.max(1),
            })
        }
    }

    pub fn upload_meshes(&mut self, meshes: &[(MeshId, MeshData)]) {
        #[cfg(target_os = "macos")]
        self.inner.upload_meshes(meshes);
        #[cfg(not(target_os = "macos"))]
        let _ = meshes;
    }

    /// Synchronizes the camera-centered outdoor grass chunk ring with `world`.
    /// Rebuilds chunks only when crossing a chunk boundary; zero per-frame allocations.
    pub fn update_grass(
        &mut self,
        world: &crate::world::World,
        camera_eye: crate::math::Vec3,
        camera_altitude: f32,
    ) {
        #[cfg(target_os = "macos")]
        self.inner.update_grass(world, camera_eye, camera_altitude);
        #[cfg(not(target_os = "macos"))]
        let _ = (world, camera_eye, camera_altitude);
    }

    #[cfg(target_os = "macos")]
    pub fn attach_metal_layer(
        &mut self,
        layer: objc2::rc::Retained<objc2_quartz_core::CAMetalLayer>,
    ) {
        self.inner.attach_metal_layer(layer);
    }

    #[cfg(not(target_os = "macos"))]
    pub fn attach_metal_layer(&mut self, layer: *mut core::ffi::c_void) {
        let _ = layer;
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        #[cfg(target_os = "macos")]
        self.inner.resize(width, height);
        #[cfg(not(target_os = "macos"))]
        {
            self.width = width.max(1);
            self.height = height.max(1);
        }
    }

    pub fn render_frame(&mut self, snapshot: &SceneSnapshot) -> RenderStats {
        #[cfg(target_os = "macos")]
        {
            self.inner.render_frame(snapshot)
        }
        #[cfg(not(target_os = "macos"))]
        {
            RenderStats {
                draw_calls: 0,
                instances: (snapshot.opaque.len() + snapshot.additive.len()) as u32,
                render_ms: 0.0,
            }
        }
    }

    #[cfg(not(any(target_arch = "wasm32", target_os = "android")))]
    pub fn render_to_png(
        &mut self,
        snapshot: &SceneSnapshot,
        path: &Path,
    ) -> Result<RenderStats, String> {
        #[cfg(target_os = "macos")]
        {
            self.inner.render_to_png(snapshot, path)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (snapshot, path, self.width, self.height);
            Err("Offscreen Metal rendering requires macOS".to_string())
        }
    }
}
