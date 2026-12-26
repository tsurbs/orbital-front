use crate::types::{MeshData, MeshId, Vertex};

pub use crate::terrain_math::{terrain_height, terrain_normal};

/// Builds a placeholder unit cube mesh until the full procedural geometry generator lands.
fn make_placeholder_cube() -> MeshData {
    let faces: [([f32; 3], [[f32; 3]; 4]); 6] = [
        (
            [0.0, 0.0, 1.0],
            [
                [-0.5, -0.5, 0.5],
                [0.5, -0.5, 0.5],
                [0.5, 0.5, 0.5],
                [-0.5, 0.5, 0.5],
            ],
        ),
        (
            [0.0, 0.0, -1.0],
            [
                [0.5, -0.5, -0.5],
                [-0.5, -0.5, -0.5],
                [-0.5, 0.5, -0.5],
                [0.5, 0.5, -0.5],
            ],
        ),
        (
            [1.0, 0.0, 0.0],
            [
                [0.5, -0.5, 0.5],
                [0.5, -0.5, -0.5],
                [0.5, 0.5, -0.5],
                [0.5, 0.5, 0.5],
            ],
        ),
        (
            [-1.0, 0.0, 0.0],
            [
                [-0.5, -0.5, -0.5],
                [-0.5, -0.5, 0.5],
                [-0.5, 0.5, 0.5],
                [-0.5, 0.5, -0.5],
            ],
        ),
        (
            [0.0, 1.0, 0.0],
            [
                [-0.5, 0.5, 0.5],
                [0.5, 0.5, 0.5],
                [0.5, 0.5, -0.5],
                [-0.5, 0.5, -0.5],
            ],
        ),
        (
            [0.0, -1.0, 0.0],
            [
                [-0.5, -0.5, -0.5],
                [0.5, -0.5, -0.5],
                [0.5, -0.5, 0.5],
                [-0.5, -0.5, 0.5],
            ],
        ),
    ];

    let uvs = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
    let mut vertices = Vec::with_capacity(24);
    let mut indices = Vec::with_capacity(36);

    for (normal, corners) in faces {
        let base = vertices.len() as u32;
        for (corner, uv) in corners.into_iter().zip(uvs) {
            vertices.push(Vertex::new(corner, normal, uv, [1.0, 1.0, 1.0, 1.0]));
        }
        indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }

    MeshData { vertices, indices }
}

/// Builds every procedural mesh referenced by `MeshId`.
///
/// Phase 1 `procgen` worker replaces the placeholder meshes with full Battlefront geometry.
pub fn build_all_meshes(terrain_seed: u64) -> Vec<(MeshId, MeshData)> {
    let _ = terrain_seed;
    let template = make_placeholder_cube();
    MeshId::ALL
        .into_iter()
        .map(|id| (id, template.clone()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_all_meshes_covers_every_mesh_id() {
        let meshes = build_all_meshes(42);
        assert_eq!(meshes.len(), MeshId::COUNT);
        for (id, data) in meshes {
            assert!(!data.vertices.is_empty(), "empty vertices for {id:?}");
            assert!(!data.indices.is_empty(), "empty indices for {id:?}");
        }
    }
}
