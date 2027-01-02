//! Thin `cdylib` crate re-exporting ORBITAL FRONT's zero-copy WASM C-ABI entrypoints.
//!
//! Built strictly for `wasm32-unknown-unknown` with zero external browser binding crates.

#[cfg(target_arch = "wasm32")]
pub use orbital_front::net::ws_wasm::{
    of_net_http_done, of_net_ws_close, of_net_ws_error, of_net_ws_message, of_net_ws_open,
};
#[cfg(target_arch = "wasm32")]
pub use orbital_front::web::{
    of_alloc, of_audio_render, of_audio_sample_rate, of_audio_set_sample_rate, of_backspace,
    of_bake_textures, of_batch_count, of_batch_count_inst, of_batch_first, of_batch_mesh_id,
    of_campaign_export, of_campaign_import, of_clear_inputs, of_configure_mp, of_controls_export,
    of_controls_import, of_detail_tex_ptr, of_font_tex_height, of_font_tex_ptr, of_font_tex_width,
    of_frame, of_free, of_gamepad, of_ground_tex_ptr, of_haptics_take, of_hud_quads_count,
    of_hud_quads_ptr, of_init, of_instances_count, of_instances_ptr, of_key, of_lights_count,
    of_lights_ptr, of_mesh_count, of_mesh_indices_len, of_mesh_indices_ptr, of_mesh_verts_len,
    of_mesh_verts_ptr, of_mouse_button, of_mouse_move, of_noise_tex_ptr, of_rebuild_map_meshes,
    of_release_textures, of_resize, of_set_cursor_locked, of_set_hardware_keyboard,
    of_set_server_url, of_shader_count, of_shader_src_len, of_shader_src_ptr, of_tex_dim,
    of_text_char, of_touch_mode, of_touch_move, of_uniforms_f32_len, of_uniforms_ptr, of_wheel,
};
