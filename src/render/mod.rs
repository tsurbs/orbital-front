use std::path::Path;
use std::time::Instant;

use crate::types::{MeshData, MeshId, SceneSnapshot};

#[derive(Debug, Clone, Copy, Default)]
pub struct RenderStats {
    pub draw_calls: u32,
    pub instances: u32,
    pub render_ms: f32,
}

/// Native Metal HDR renderer stub (implemented in Phase 1 by renderer worker).
pub struct Renderer {
    width: u32,
    height: u32,
    headless: bool,
    uploaded_mesh_count: usize,
}

impl Renderer {
    pub fn new(width: u32, height: u32, headless: bool) -> Result<Self, String> {
        Ok(Self {
            width,
            height,
            headless,
            uploaded_mesh_count: 0,
        })
    }

    pub fn upload_meshes(&mut self, meshes: &[(MeshId, MeshData)]) {
        self.uploaded_mesh_count = meshes.len();
    }

    pub fn attach_metal_layer(&mut self, _layer: *mut core::ffi::c_void) {}

    pub fn resize(&mut self, width: u32, height: u32) {
        self.width = width.max(1);
        self.height = height.max(1);
    }

    pub fn render_frame(&mut self, snapshot: &SceneSnapshot) -> RenderStats {
        let start = Instant::now();
        let instances = (snapshot.opaque.len() + snapshot.additive.len()) as u32;
        let draw_calls = if instances > 0 {
            self.uploaded_mesh_count.min(instances as usize) as u32
        } else {
            0
        };
        RenderStats {
            draw_calls,
            instances,
            render_ms: start.elapsed().as_secs_f32() * 1000.0,
        }
    }

    pub fn render_to_png(
        &mut self,
        snapshot: &SceneSnapshot,
        path: &Path,
    ) -> Result<RenderStats, String> {
        let stats = self.render_frame(snapshot);
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create capture dir: {e}"))?;
        }
        let _ = (self.width, self.height, self.headless);
        Ok(stats)
    }
}
