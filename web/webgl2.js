// ORBITAL FRONT — Pure Static WebGL2 HDR Renderer (GLSL ES 3.00)
// Compiles canonical GLSL ES 3.00 shaders exported directly from WASM (src/render/glsl_es3.rs),
// guaranteeing 1:1 shader parity with native Android GLES3.
// Zero dependencies, zero per-frame JS allocations (auto-invalidated WASM view cache).

const SHADOW_SIZE_HIGH = 2048;
const SHADOW_SIZE_PERF = 1024;
const VERTEX_STRIDE = 48;    // 12 f32: pos3, norm3, uv2, col4
const INSTANCE_STRIDE = 96;  // 24 f32: mat4 model (16) + color (4) + material (4)
const HUD_QUAD_STRIDE = 64;  // 16 f32: rect (4) + uv_rect (4) + color (4) + params (4)
const UNIFORMS_BYTES = 416;  // 104 f32 (std140 FrameUniforms)
const LIGHTS_BYTES = 1024;   // 32 * 32 bytes (std140 PointLights)

const PASS_SHADOW = 0;
const PASS_OPAQUE = 1;
const PASS_ADDITIVE = 2;
const PASS_GRASS = 3;
const PASS_TRANSPARENT = 4;

// Canonical GLSL ES 3.00 stage indices matching `src/render/glsl_es3.rs::ShaderStage`.
const STAGE_VS_SHADOW = 0;
const STAGE_VS_FULLSCREEN = 1;
const STAGE_VS_SKY = 2;
const STAGE_VS_SCENE = 3;
const STAGE_VS_HUD = 4;
const STAGE_FS_SHADOW = 5;
const STAGE_FS_SKY = 6;
const STAGE_FS_OPAQUE = 7;
const STAGE_FS_GRASS = 8;
const STAGE_FS_TRANSPARENT = 9;
const STAGE_FS_ADDITIVE = 10;
const STAGE_FS_BLOOM_EXTRACT = 11;
const STAGE_FS_BLOOM_DOWN = 12;
const STAGE_FS_BLOOM_UP = 13;
const STAGE_FS_COMPOSITE = 14;
const STAGE_FS_HUD = 15;
const EXPECTED_SHADER_STAGES = 16;

// Declarative pipeline specs for all 11 WebGL2 programs (compiled from WASM shader exports).
const PROGRAM_SPECS = [
  { key: 'shadow', label: 'shadow', vs: STAGE_VS_SHADOW, fs: STAGE_FS_SHADOW, ubo0: true },
  {
    key: 'sky', label: 'sky', vs: STAGE_VS_SKY, fs: STAGE_FS_SKY, ubo0: true,
    samplers: [['u_noise_tex', 0], ['u_detail_tex', 1]],
  },
  {
    key: 'opaque', label: 'opaque', vs: STAGE_VS_SCENE, fs: STAGE_FS_OPAQUE, ubo0: true, ubo1: true, perf: true,
    samplers: [['u_shadow_tex', 0], ['u_noise_tex', 1], ['u_detail_tex', 2], ['u_ground_tex', 3]],
  },
  {
    key: 'grass', label: 'grass', vs: STAGE_VS_SCENE, fs: STAGE_FS_GRASS, ubo0: true, ubo1: true, perf: true,
    samplers: [['u_shadow_tex', 0], ['u_noise_tex', 1], ['u_ground_tex', 3]],
  },
  {
    key: 'transparent', label: 'transparent', vs: STAGE_VS_SCENE, fs: STAGE_FS_TRANSPARENT, ubo0: true, perf: true,
    samplers: [['u_noise_tex', 0]],
  },
  { key: 'additive', label: 'additive', vs: STAGE_VS_SCENE, fs: STAGE_FS_ADDITIVE, ubo0: true, perf: true },
  {
    key: 'bloomExtract', label: 'bloom_extract', vs: STAGE_VS_FULLSCREEN, fs: STAGE_FS_BLOOM_EXTRACT,
    samplers: [['u_src_tex', 0]],
  },
  {
    key: 'bloomDown', label: 'bloom_down', vs: STAGE_VS_FULLSCREEN, fs: STAGE_FS_BLOOM_DOWN,
    samplers: [['u_src_tex', 0]],
  },
  {
    key: 'bloomUp', label: 'bloom_up', vs: STAGE_VS_FULLSCREEN, fs: STAGE_FS_BLOOM_UP,
    samplers: [['u_src_tex', 0]],
  },
  {
    key: 'composite', label: 'composite', vs: STAGE_VS_FULLSCREEN, fs: STAGE_FS_COMPOSITE, ubo0: true, perf: true,
    samplers: [['u_hdr_tex', 0], ['u_bloom_tex', 1]],
  },
  {
    key: 'hud', label: 'hud', vs: STAGE_VS_HUD, fs: STAGE_FS_HUD, ubo0: true,
    samplers: [['u_font_tex', 0]],
  },
];

// Strictly verified watertight CCW solid meshes safe for GL_CULL_FACE (matches frame_pack.rs).
const CULL_MASK_LO = (1 << 3) | (1 << 11) | (1 << 14) | (1 << 18) | (1 << 19) | (1 << 20) | (1 << 23);
const CULL_MASK_HI = (1 << (32 - 32)) | (1 << (34 - 32)) | (1 << (35 - 32)) | (1 << (40 - 32)) | (1 << (43 - 32))
  | (1 << (44 - 32)) | (1 << (45 - 32)) | (1 << (46 - 32)) | (1 << (47 - 32)) | (1 << (48 - 32));
function isMeshBackfaceCullable(meshId) {
  if (meshId < 32) return ((CULL_MASK_LO >>> meshId) & 1) !== 0;
  if (meshId < 64) return ((CULL_MASK_HI >>> (meshId - 32)) & 1) !== 0;
  return false;
}

function annotateShaderSource(src) {
  return src
    .split('\n')
    .map((line, idx) => `${String(idx + 1).padStart(3, ' ')}: ${line}`)
    .join('\n');
}

function compileShader(gl, type, source, label) {
  const shader = gl.createShader(type);
  if (!shader) throw new Error(`WebGL2 createShader failed for ${label}`);
  gl.shaderSource(shader, source);
  gl.compileShader(shader);
  if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) {
    const info = gl.getShaderInfoLog(shader) || 'unknown compile error';
    gl.deleteShader(shader);
    throw new Error(`WebGL2 shader compile error (${label}):\n${info}\n--- Source ---\n${annotateShaderSource(source)}`);
  }
  return shader;
}

function linkProgram(gl, vsSrc, fsSrc, label) {
  const vs = compileShader(gl, gl.VERTEX_SHADER, vsSrc, `${label}.vert`);
  const fs = compileShader(gl, gl.FRAGMENT_SHADER, fsSrc, `${label}.frag`);
  const prog = gl.createProgram();
  if (!prog) throw new Error(`WebGL2 createProgram failed for ${label}`);
  gl.attachShader(prog, vs);
  gl.attachShader(prog, fs);
  gl.linkProgram(prog);
  gl.deleteShader(vs);
  gl.deleteShader(fs);
  if (!gl.getProgramParameter(prog, gl.LINK_STATUS)) {
    const info = gl.getProgramInfoLog(prog) || 'unknown link error';
    gl.deleteProgram(prog);
    throw new Error(`WebGL2 program link error (${label}):\n${info}`);
  }
  return prog;
}

function bindUniformBlock(gl, prog, name, binding) {
  const idx = gl.getUniformBlockIndex(prog, name);
  if (idx !== gl.INVALID_INDEX) {
    gl.uniformBlockBinding(prog, idx, binding);
  }
}

export class WebGL2Renderer {
  constructor(canvas, options = {}) {
    const gl = canvas.getContext('webgl2', {
      alpha: false,
      antialias: false,
      depth: false,
      stencil: false,
      powerPreference: 'high-performance',
      preserveDrawingBuffer: false,
    });
    if (!gl) {
      throw new Error('WebGL2 is not supported by this browser or GPU.');
    }

    this.canvas = canvas;
    this.gl = gl;
    this.width = Math.max(1, canvas.width | 0);
    this.height = Math.max(1, canvas.height | 0);
    this.perfMode = Boolean(options && options.perfMode);
    this.shadowSize = this.perfMode ? SHADOW_SIZE_PERF : SHADOW_SIZE_HIGH;

    // Feature probes
    this.extFloatBuf =
      gl.getExtension('EXT_color_buffer_float') ||
      gl.getExtension('EXT_color_buffer_half_float');
    this.extAniso =
      gl.getExtension('EXT_texture_filter_anisotropic') ||
      gl.getExtension('WEBKIT_EXT_texture_filter_anisotropic') ||
      gl.getExtension('MOZ_EXT_texture_filter_anisotropic');
    this.maxAniso = this.extAniso
      ? Math.min(8, gl.getParameter(this.extAniso.MAX_TEXTURE_MAX_ANISOTROPY_EXT) || 1)
      : 1;
    this.hdrFloatSupported = false;

    // Shader programs (populated via initPrograms from WASM exports)
    this.perfModeLocs = [];
    this.programs = null;
    if (options && options.exports && options.memory) {
      this.initPrograms(options.exports, options.memory);
    }

    // Shared UBOs (STREAM_DRAW for zero-stall per-frame buffer orphaning)
    this.uniformUbo = this._createStreamUbo(UNIFORMS_BYTES, 0);
    this.lightsUbo = this._createStreamUbo(LIGHTS_BYTES, 1);
    gl.bindBuffer(gl.UNIFORM_BUFFER, null);

    // Zero-GC per-frame reusable caches (WASM view auto-invalidates when memory.buffer grows)
    this._wasmBuffer = null;
    this._wasmF32 = null;
    this._depthAttachments = [gl.DEPTH_ATTACHMENT];
    this._colorAttachments = [gl.COLOR_ATTACHMENT0];
    this._stats = { drawCalls: 0, instances: 0, hudQuads: 0, lightCount: 0 };

    // Fullscreen triangle VAO/VBO (3 vertices covering clip space)
    this.fsVao = gl.createVertexArray();
    this.fsVbo = gl.createBuffer();
    gl.bindVertexArray(this.fsVao);
    gl.bindBuffer(gl.ARRAY_BUFFER, this.fsVbo);
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 3, -1, -1, 3]), gl.STATIC_DRAW);
    gl.enableVertexAttribArray(0);
    gl.vertexAttribPointer(0, 2, gl.FLOAT, false, 8, 0);

    // HUD instanced quad VAO + static corner VBO + dynamic HudQuad instance VBO
    this.hudVao = gl.createVertexArray();
    this.hudCornerVbo = gl.createBuffer();
    this.hudInstVbo = gl.createBuffer();
    this.hudInstCap = 2048 * HUD_QUAD_STRIDE;
    gl.bindVertexArray(this.hudVao);
    gl.bindBuffer(gl.ARRAY_BUFFER, this.hudCornerVbo);
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([0, 0, 0, 1, 1, 0, 1, 0, 0, 1, 1, 1]), gl.STATIC_DRAW);
    gl.enableVertexAttribArray(0);
    gl.vertexAttribPointer(0, 2, gl.FLOAT, false, 8, 0);
    gl.vertexAttribDivisor(0, 0);

    gl.bindBuffer(gl.ARRAY_BUFFER, this.hudInstVbo);
    gl.bufferData(gl.ARRAY_BUFFER, this.hudInstCap, gl.STREAM_DRAW);
    for (let i = 0; i < 4; ++i) {
      const loc = 1 + i;
      gl.enableVertexAttribArray(loc);
      gl.vertexAttribPointer(loc, 4, gl.FLOAT, false, HUD_QUAD_STRIDE, i * 16);
      gl.vertexAttribDivisor(loc, 1);
    }
    gl.bindVertexArray(null);
    gl.bindBuffer(gl.ARRAY_BUFFER, null);

    // Per-pass dynamic GpuInstance VBOs (avoids intra-frame GPU stalls across passes)
    this.passVbos = Array.from({ length: 5 }, () => gl.createBuffer());
    this.passCaps = new Array(5).fill(0);

    // Mesh cache (0..48) & procedural textures
    this.meshes = [];
    this.noiseTex = null;
    this.detailTex = null;
    this.groundTex = null;
    this.fontTex = null;

    // Shadow FBO + size-dependent HDR & 3-level Kawase bloom targets
    this.shadowTex = null;
    this.shadowFbo = null;
    this._createShadowTarget(this.shadowSize);

    this.hdrTex = null;
    this.depthRb = null;
    this.hdrFbo = null;
    this.bloomTex = [null, null, null];
    this.bloomFbo = [null, null, null];
    this.bloomSizes = [[1, 1], [1, 1], [1, 1]];
    this._createSizeDependentTargets(this.width, this.height);

    // Constant base GL state matching Metal / GLES3
    gl.frontFace(gl.CCW);
    gl.cullFace(gl.BACK);
    gl.disable(gl.CULL_FACE);
    gl.clearDepth(1.0);
    gl.clearColor(0.0, 0.0, 0.0, 1.0);
  }

  _createStreamUbo(bytes, binding) {
    const gl = this.gl;
    const buf = gl.createBuffer();
    gl.bindBuffer(gl.UNIFORM_BUFFER, buf);
    gl.bufferData(gl.UNIFORM_BUFFER, bytes, gl.STREAM_DRAW);
    gl.bindBufferBase(gl.UNIFORM_BUFFER, binding, buf);
    return buf;
  }

  _setTexParams(wrap, minF, magF) {
    const gl = this.gl;
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, wrap);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, wrap);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, minF);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, magF);
  }

  _f32View(memory) {
    const buf = memory.buffer;
    if (this._wasmBuffer !== buf) {
      this._wasmBuffer = buf;
      this._wasmF32 = new Float32Array(buf);
    }
    return this._wasmF32;
  }

  initPrograms(exports, memory) {
    if (this.programs) return this.programs;
    const gl = this.gl;
    const count = exports.of_shader_count();
    if (count < EXPECTED_SHADER_STAGES) {
      throw new Error(`WASM exported ${count} GLSL stages (expected ${EXPECTED_SHADER_STAGES}).`);
    }

    const decoder = new TextDecoder();
    const stages = new Array(EXPECTED_SHADER_STAGES);
    for (let id = 0; id < EXPECTED_SHADER_STAGES; ++id) {
      const ptr = exports.of_shader_src_ptr(id);
      const len = exports.of_shader_src_len(id);
      if (!ptr || !len) {
        throw new Error(`WASM returned empty GLSL source for stage ${id}.`);
      }
      stages[id] = decoder.decode(new Uint8Array(memory.buffer, ptr, len));
    }

    const progs = {};
    const perfLocs = [];
    for (const spec of PROGRAM_SPECS) {
      const prog = linkProgram(gl, stages[spec.vs], stages[spec.fs], spec.label);
      progs[spec.key] = prog;
      if (spec.ubo0) bindUniformBlock(gl, prog, 'FrameUniforms', 0);
      if (spec.ubo1) bindUniformBlock(gl, prog, 'PointLights', 1);
      if (spec.samplers) {
        gl.useProgram(prog);
        for (const [name, unit] of spec.samplers) {
          gl.uniform1i(gl.getUniformLocation(prog, name), unit);
        }
      }
      if (spec.perf) {
        perfLocs.push([prog, gl.getUniformLocation(prog, 'u_perf_mode')]);
      }
    }
    gl.useProgram(null);

    this.programs = progs;
    this.perfModeLocs = perfLocs;
    this._syncPerfModeUniforms();
    return progs;
  }

  _syncPerfModeUniforms() {
    if (!this.programs) return;
    const gl = this.gl;
    const val = this.perfMode ? 1.0 : 0.0;
    for (const [prog, loc] of this.perfModeLocs) {
      if (loc !== null && loc !== undefined) {
        gl.useProgram(prog);
        gl.uniform1f(loc, val);
      }
    }
    gl.useProgram(null);
  }

  _destroyShadowTarget() {
    const gl = this.gl;
    if (this.shadowFbo) gl.deleteFramebuffer(this.shadowFbo);
    if (this.shadowTex) gl.deleteTexture(this.shadowTex);
    this.shadowFbo = null;
    this.shadowTex = null;
  }

  _createShadowTarget(size = SHADOW_SIZE_HIGH) {
    const gl = this.gl;
    this._destroyShadowTarget();
    const tex = gl.createTexture();
    gl.bindTexture(gl.TEXTURE_2D, tex);
    gl.texImage2D(
      gl.TEXTURE_2D, 0, gl.DEPTH_COMPONENT24, size, size, 0,
      gl.DEPTH_COMPONENT, gl.UNSIGNED_INT, null
    );
    this._setTexParams(gl.CLAMP_TO_EDGE, gl.LINEAR, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_COMPARE_MODE, gl.COMPARE_REF_TO_TEXTURE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_COMPARE_FUNC, gl.LEQUAL);
    gl.bindTexture(gl.TEXTURE_2D, null);

    const fbo = gl.createFramebuffer();
    gl.bindFramebuffer(gl.FRAMEBUFFER, fbo);
    gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.DEPTH_ATTACHMENT, gl.TEXTURE_2D, tex, 0);
    gl.drawBuffers([gl.NONE]);
    gl.readBuffer(gl.NONE);
    const status = gl.checkFramebufferStatus(gl.FRAMEBUFFER);
    if (status !== gl.FRAMEBUFFER_COMPLETE) {
      gl.bindFramebuffer(gl.FRAMEBUFFER, null);
      gl.deleteFramebuffer(fbo);
      gl.deleteTexture(tex);
      throw new Error(`WebGL2 shadow FBO incomplete: 0x${status.toString(16)}`);
    }
    gl.clearDepth(1.0);
    gl.clear(gl.DEPTH_BUFFER_BIT);
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);

    this.shadowTex = tex;
    this.shadowFbo = fbo;
    this.shadowSize = size;
  }

  setPerfMode(enabled) {
    const next = Boolean(enabled);
    const nextShadowSize = next ? SHADOW_SIZE_PERF : SHADOW_SIZE_HIGH;
    if (next === this.perfMode && this.shadowSize === nextShadowSize) return;
    this.perfMode = next;
    this._syncPerfModeUniforms();
    if (this.shadowSize !== nextShadowSize) {
      this._unbindSamplerUnits();
      this._createShadowTarget(nextShadowSize);
    }
  }

  _destroySizeDependentTargets() {
    const gl = this.gl;
    if (this.hdrFbo) gl.deleteFramebuffer(this.hdrFbo);
    if (this.hdrTex) gl.deleteTexture(this.hdrTex);
    if (this.depthRb) gl.deleteRenderbuffer(this.depthRb);
    for (let i = 0; i < 3; ++i) {
      if (this.bloomFbo[i]) gl.deleteFramebuffer(this.bloomFbo[i]);
      if (this.bloomTex[i]) gl.deleteTexture(this.bloomTex[i]);
      this.bloomFbo[i] = null;
      this.bloomTex[i] = null;
    }
    this.hdrFbo = null;
    this.hdrTex = null;
    this.depthRb = null;
  }

  _createColorTex(w, h, useFloat) {
    const gl = this.gl;
    const tex = gl.createTexture();
    gl.bindTexture(gl.TEXTURE_2D, tex);
    gl.texImage2D(
      gl.TEXTURE_2D, 0, useFloat ? gl.RGBA16F : gl.RGBA8, w, h, 0,
      gl.RGBA, useFloat ? gl.HALF_FLOAT : gl.UNSIGNED_BYTE, null
    );
    this._setTexParams(gl.CLAMP_TO_EDGE, gl.LINEAR, gl.LINEAR);
    gl.bindTexture(gl.TEXTURE_2D, null);
    return tex;
  }

  _createSizeDependentTargets(width, height) {
    const gl = this.gl;
    this._destroySizeDependentTargets();
    const w = Math.max(1, width | 0);
    const h = Math.max(1, height | 0);
    this.width = w;
    this.height = h;

    const tryBuild = (useFloat) => {
      const hdrTex = this._createColorTex(w, h, useFloat);
      const depthRb = gl.createRenderbuffer();
      gl.bindRenderbuffer(gl.RENDERBUFFER, depthRb);
      gl.renderbufferStorage(gl.RENDERBUFFER, gl.DEPTH_COMPONENT24, w, h);
      gl.bindRenderbuffer(gl.RENDERBUFFER, null);

      const hdrFbo = gl.createFramebuffer();
      gl.bindFramebuffer(gl.FRAMEBUFFER, hdrFbo);
      gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, hdrTex, 0);
      gl.framebufferRenderbuffer(gl.FRAMEBUFFER, gl.DEPTH_ATTACHMENT, gl.RENDERBUFFER, depthRb);
      const status = gl.checkFramebufferStatus(gl.FRAMEBUFFER);
      gl.bindFramebuffer(gl.FRAMEBUFFER, null);
      if (status !== gl.FRAMEBUFFER_COMPLETE) {
        gl.deleteFramebuffer(hdrFbo);
        gl.deleteTexture(hdrTex);
        gl.deleteRenderbuffer(depthRb);
        return false;
      }

      const bTex = [null, null, null];
      const bFbo = [null, null, null];
      const bSz = [
        [Math.max(1, w >> 1), Math.max(1, h >> 1)],
        [Math.max(1, w >> 2), Math.max(1, h >> 2)],
        [Math.max(1, w >> 3), Math.max(1, h >> 3)],
      ];
      for (let i = 0; i < 3; ++i) {
        bTex[i] = this._createColorTex(bSz[i][0], bSz[i][1], useFloat);
        bFbo[i] = gl.createFramebuffer();
        gl.bindFramebuffer(gl.FRAMEBUFFER, bFbo[i]);
        gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, bTex[i], 0);
        const st = gl.checkFramebufferStatus(gl.FRAMEBUFFER);
        gl.bindFramebuffer(gl.FRAMEBUFFER, null);
        if (st !== gl.FRAMEBUFFER_COMPLETE) {
          gl.deleteFramebuffer(hdrFbo);
          gl.deleteTexture(hdrTex);
          gl.deleteRenderbuffer(depthRb);
          for (let j = 0; j <= i; ++j) {
            if (bFbo[j]) gl.deleteFramebuffer(bFbo[j]);
            if (bTex[j]) gl.deleteTexture(bTex[j]);
          }
          return false;
        }
      }

      this.hdrTex = hdrTex;
      this.depthRb = depthRb;
      this.hdrFbo = hdrFbo;
      this.bloomTex = bTex;
      this.bloomFbo = bFbo;
      this.bloomSizes = bSz;
      this.hdrFloatSupported = useFloat;
      return true;
    };

    if (!(this.extFloatBuf && tryBuild(true)) && !tryBuild(false)) {
      throw new Error('WebGL2 failed to create offscreen HDR/RGBA8 render targets.');
    }
  }

  resize(width, height) {
    const w = Math.max(1, width | 0);
    const h = Math.max(1, height | 0);
    if (w === this.width && h === this.height) return;
    this._createSizeDependentTargets(w, h);
  }

  uploadTextures(exports, memory) {
    const gl = this.gl;
    exports.of_bake_textures();

    const dim = exports.of_tex_dim();
    const byteLen = dim * dim * 4;

    gl.pixelStorei(gl.UNPACK_FLIP_Y_WEBGL, 0);
    gl.pixelStorei(gl.UNPACK_PREMULTIPLY_ALPHA_WEBGL, 0);

    const uploadRgba = (ptr) => {
      const tex = gl.createTexture();
      gl.bindTexture(gl.TEXTURE_2D, tex);
      gl.pixelStorei(gl.UNPACK_ALIGNMENT, 4);
      gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, dim, dim, 0, gl.RGBA, gl.UNSIGNED_BYTE, new Uint8Array(memory.buffer, ptr, byteLen));
      gl.generateMipmap(gl.TEXTURE_2D);
      this._setTexParams(gl.REPEAT, gl.LINEAR_MIPMAP_LINEAR, gl.LINEAR);
      if (this.extAniso && this.maxAniso > 1) {
        gl.texParameterf(gl.TEXTURE_2D, this.extAniso.TEXTURE_MAX_ANISOTROPY_EXT, this.maxAniso);
      }
      return tex;
    };

    this.noiseTex = uploadRgba(exports.of_noise_tex_ptr());
    this.detailTex = uploadRgba(exports.of_detail_tex_ptr());
    this.groundTex = uploadRgba(exports.of_ground_tex_ptr());

    // 128x48 R8 font atlas (UNPACK_ALIGNMENT = 1, UNPACK_FLIP_Y_WEBGL = false, NEAREST)
    const fw = exports.of_font_tex_width();
    const fh = exports.of_font_tex_height();
    const fptr = exports.of_font_tex_ptr();
    const fontTex = gl.createTexture();
    gl.bindTexture(gl.TEXTURE_2D, fontTex);
    gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.R8, fw, fh, 0, gl.RED, gl.UNSIGNED_BYTE, new Uint8Array(memory.buffer, fptr, fw * fh));
    this._setTexParams(gl.CLAMP_TO_EDGE, gl.NEAREST, gl.NEAREST);
    gl.pixelStorei(gl.UNPACK_ALIGNMENT, 4);
    gl.bindTexture(gl.TEXTURE_2D, null);
    this.fontTex = fontTex;

    // Free ~3 MiB CPU-side texture copies & assembled shader staging buffer in WASM linear memory
    exports.of_release_textures();
  }

  uploadAllMeshes(exports, memory) {
    const count = exports.of_mesh_count();
    this.meshes = new Array(count).fill(null);
    for (let id = 0; id < count; ++id) {
      this.uploadMesh(id, exports, memory);
    }
  }

  uploadMesh(id, exports, memory) {
    const gl = this.gl;
    const prev = this.meshes[id];
    if (prev) {
      gl.deleteVertexArray(prev.vao);
      gl.deleteBuffer(prev.vbo);
      gl.deleteBuffer(prev.ibo);
      this.meshes[id] = null;
    }

    const vLen = exports.of_mesh_verts_len(id);
    const iLen = exports.of_mesh_indices_len(id);
    if (vLen === 0 || iLen === 0) return;

    const vPtr = exports.of_mesh_verts_ptr(id);
    const iPtr = exports.of_mesh_indices_ptr(id);
    const vao = gl.createVertexArray();
    const vbo = gl.createBuffer();
    const ibo = gl.createBuffer();

    gl.bindVertexArray(vao);
    gl.bindBuffer(gl.ARRAY_BUFFER, vbo);
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array(memory.buffer, vPtr, vLen), gl.STATIC_DRAW);

    gl.enableVertexAttribArray(0);
    gl.vertexAttribPointer(0, 3, gl.FLOAT, false, VERTEX_STRIDE, 0);
    gl.enableVertexAttribArray(1);
    gl.vertexAttribPointer(1, 3, gl.FLOAT, false, VERTEX_STRIDE, 12);
    gl.enableVertexAttribArray(2);
    gl.vertexAttribPointer(2, 2, gl.FLOAT, false, VERTEX_STRIDE, 24);
    gl.enableVertexAttribArray(3);
    gl.vertexAttribPointer(3, 4, gl.FLOAT, false, VERTEX_STRIDE, 32);

    // Enable instanced attribute slots (locations 4..9); buffer & byte offset are bound per batch
    for (let loc = 4; loc <= 9; ++loc) {
      gl.enableVertexAttribArray(loc);
      gl.vertexAttribDivisor(loc, 1);
    }

    gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER, ibo);
    gl.bufferData(gl.ELEMENT_ARRAY_BUFFER, new Uint32Array(memory.buffer, iPtr, iLen), gl.STATIC_DRAW);

    gl.bindVertexArray(null);
    gl.bindBuffer(gl.ARRAY_BUFFER, null);
    gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER, null);
    this.meshes[id] = { vao, vbo, ibo, indexCount: iLen };
  }

  _uploadPassInstances(pass, exports, f32) {
    const count = exports.of_instances_count(pass);
    if (count === 0) return 0;
    const gl = this.gl;
    const ptr = exports.of_instances_ptr(pass);
    const bytes = count * INSTANCE_STRIDE;
    gl.bindBuffer(gl.ARRAY_BUFFER, this.passVbos[pass]);
    if (bytes > this.passCaps[pass]) {
      this.passCaps[pass] = Math.max(bytes, 4096 * INSTANCE_STRIDE);
    }
    // Orphan dynamic instance VBO before writing to eliminate implicit GPU sync stalls.
    gl.bufferData(gl.ARRAY_BUFFER, this.passCaps[pass], gl.STREAM_DRAW);
    gl.bufferSubData(gl.ARRAY_BUFFER, 0, f32, ptr >>> 2, count * 24);
    return count;
  }

  _drawPassBatches(pass, exports, enableBackfaceCull) {
    const gl = this.gl;
    const batchCount = exports.of_batch_count(pass);
    if (batchCount === 0) return 0;
    gl.bindBuffer(gl.ARRAY_BUFFER, this.passVbos[pass]);
    let draws = 0;
    let cullEnabled = false;
    for (let b = 0; b < batchCount; ++b) {
      const meshId = exports.of_batch_mesh_id(pass, b);
      const count = exports.of_batch_count_inst(pass, b);
      if (count === 0) continue;
      const mesh = this.meshes[meshId];
      if (!mesh || mesh.indexCount === 0) continue;

      const wantCull = enableBackfaceCull && isMeshBackfaceCullable(meshId);
      if (wantCull !== cullEnabled) {
        if (wantCull) gl.enable(gl.CULL_FACE);
        else gl.disable(gl.CULL_FACE);
        cullEnabled = wantCull;
      }

      const baseByte = exports.of_batch_first(pass, b) * INSTANCE_STRIDE;
      gl.bindVertexArray(mesh.vao);
      for (let i = 0; i < 6; ++i) {
        gl.vertexAttribPointer(4 + i, 4, gl.FLOAT, false, INSTANCE_STRIDE, baseByte + i * 16);
      }
      gl.drawElementsInstanced(gl.TRIANGLES, mesh.indexCount, gl.UNSIGNED_INT, 0, count);
      draws += 1;
    }
    if (cullEnabled) gl.disable(gl.CULL_FACE);
    gl.bindVertexArray(null);
    gl.bindBuffer(gl.ARRAY_BUFFER, null);
    return draws;
  }

  _drawFullscreen(fbo, w, h, prog, tex0, tex1) {
    const gl = this.gl;
    gl.bindFramebuffer(gl.FRAMEBUFFER, fbo);
    gl.viewport(0, 0, w, h);
    gl.useProgram(prog);
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, tex0);
    if (tex1 !== undefined) {
      gl.activeTexture(gl.TEXTURE1);
      gl.bindTexture(gl.TEXTURE_2D, tex1);
    }
    gl.drawArrays(gl.TRIANGLES, 0, 3);
  }

  _unbindSamplerUnits() {
    const gl = this.gl;
    for (let u = 0; u < 4; ++u) {
      gl.activeTexture(gl.TEXTURE0 + u);
      gl.bindTexture(gl.TEXTURE_2D, null);
    }
  }

  render(exports, memory) {
    if (!this.programs) {
      this.initPrograms(exports, memory);
    }
    const gl = this.gl;
    const f32 = this._f32View(memory);
    let drawCalls = 0;

    // 0. Orphan & upload FrameUniforms UBO + PointLights UBO (zero JS allocations)
    const uPtr = exports.of_uniforms_ptr();
    const uLen = exports.of_uniforms_f32_len();
    const uOff = uPtr >>> 2;
    const shadowFade = f32[uOff + 51]; // sun_dir.w at float index 48 + 3

    gl.bindBuffer(gl.UNIFORM_BUFFER, this.uniformUbo);
    gl.bufferData(gl.UNIFORM_BUFFER, UNIFORMS_BYTES, gl.STREAM_DRAW);
    gl.bufferSubData(gl.UNIFORM_BUFFER, 0, f32, uOff, uLen);

    const lightCount = exports.of_lights_count();
    if (lightCount > 0) {
      gl.bindBuffer(gl.UNIFORM_BUFFER, this.lightsUbo);
      gl.bufferData(gl.UNIFORM_BUFFER, LIGHTS_BYTES, gl.STREAM_DRAW);
      gl.bufferSubData(gl.UNIFORM_BUFFER, 0, f32, exports.of_lights_ptr() >>> 2, lightCount * 8);
    }
    gl.bindBuffer(gl.UNIFORM_BUFFER, null);

    // Upload per-pass instance arrays up front
    const shadowCount = shadowFade > 0.01 ? this._uploadPassInstances(PASS_SHADOW, exports, f32) : 0;
    const opaqueCount = this._uploadPassInstances(PASS_OPAQUE, exports, f32);
    const grassCount = this._uploadPassInstances(PASS_GRASS, exports, f32);
    const transparentCount = this._uploadPassInstances(PASS_TRANSPARENT, exports, f32);
    const additiveCount = this._uploadPassInstances(PASS_ADDITIVE, exports, f32);
    const totalInstances = opaqueCount + grassCount + transparentCount + additiveCount;

    // Prevent texture/FBO feedback hazards before shadow pass
    this._unbindSamplerUnits();

    // Pass 1: Directional Shadow Map (2048 HIGH / 1024 PERF DEPTH_COMPONENT24)
    if (shadowFade > 0.01) {
      gl.bindFramebuffer(gl.FRAMEBUFFER, this.shadowFbo);
      gl.viewport(0, 0, this.shadowSize, this.shadowSize);
      gl.colorMask(false, false, false, false);
      gl.enable(gl.DEPTH_TEST);
      gl.depthFunc(gl.LEQUAL);
      gl.depthMask(true);
      gl.disable(gl.BLEND);
      gl.disable(gl.CULL_FACE);
      gl.clear(gl.DEPTH_BUFFER_BIT);

      if (shadowCount > 0) {
        gl.enable(gl.POLYGON_OFFSET_FILL);
        gl.polygonOffset(2.5, 2.0);
        gl.useProgram(this.programs.shadow);
        drawCalls += this._drawPassBatches(PASS_SHADOW, exports, true);
        gl.disable(gl.POLYGON_OFFSET_FILL);
      }
      gl.colorMask(true, true, true, true);
    }

    // Pass 2: Main HDR Offscreen Scene (Opaque -> Grass -> Sky @ z=1.0 -> Transparent -> Additive)
    gl.bindFramebuffer(gl.FRAMEBUFFER, this.hdrFbo);
    gl.viewport(0, 0, this.width, this.height);
    gl.depthMask(true);
    gl.disable(gl.BLEND);
    gl.disable(gl.CULL_FACE);
    gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);

    // 2a. Opaque PBR (discard-free -> full Hardware Early-Z!) + 2b. Dedicated Lean Grass
    if (opaqueCount > 0 || grassCount > 0) {
      gl.enable(gl.DEPTH_TEST);
      gl.depthFunc(gl.LEQUAL);
      gl.depthMask(true);
      gl.disable(gl.BLEND);
      gl.disable(gl.CULL_FACE);
      gl.activeTexture(gl.TEXTURE0);
      gl.bindTexture(gl.TEXTURE_2D, this.shadowTex);
      gl.activeTexture(gl.TEXTURE1);
      gl.bindTexture(gl.TEXTURE_2D, this.noiseTex);
      gl.activeTexture(gl.TEXTURE2);
      gl.bindTexture(gl.TEXTURE_2D, this.detailTex);
      gl.activeTexture(gl.TEXTURE3);
      gl.bindTexture(gl.TEXTURE_2D, this.groundTex);

      if (opaqueCount > 0) {
        gl.useProgram(this.programs.opaque);
        drawCalls += this._drawPassBatches(PASS_OPAQUE, exports, true);
      }
      if (grassCount > 0) {
        gl.disable(gl.CULL_FACE);
        gl.useProgram(this.programs.grass);
        drawCalls += this._drawPassBatches(PASS_GRASS, exports, false);
      }
    }

    // 2c. Sky Dome LAST at NDC z = +1.0 (depth = 1.0, LEQUAL -> Early-Z skips ~70% occluded pixels)
    gl.enable(gl.DEPTH_TEST);
    gl.depthFunc(gl.LEQUAL);
    gl.depthMask(false);
    gl.disable(gl.BLEND);
    gl.disable(gl.CULL_FACE);
    gl.useProgram(this.programs.sky);
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, this.noiseTex);
    gl.activeTexture(gl.TEXTURE1);
    gl.bindTexture(gl.TEXTURE_2D, this.detailTex);
    gl.bindVertexArray(this.fsVao);
    gl.drawArrays(gl.TRIANGLES, 0, 3);
    gl.bindVertexArray(null);
    drawCalls += 1;

    // 2d. Back-to-Front Sorted Transparent Pass (Clouds, Shield Domes, Weather)
    if (transparentCount > 0) {
      gl.enable(gl.DEPTH_TEST);
      gl.depthFunc(gl.LEQUAL);
      gl.depthMask(false);
      gl.enable(gl.BLEND);
      gl.blendEquation(gl.FUNC_ADD);
      gl.blendFuncSeparate(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA, gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
      gl.disable(gl.CULL_FACE);
      gl.useProgram(this.programs.transparent);
      gl.activeTexture(gl.TEXTURE0);
      gl.bindTexture(gl.TEXTURE_2D, this.noiseTex);
      drawCalls += this._drawPassBatches(PASS_TRANSPARENT, exports, false);
    }

    // 2e. Additive HDR Glow Pass (Blaster Bolts, Plumes, Beacons, Explosions)
    if (additiveCount > 0) {
      gl.enable(gl.DEPTH_TEST);
      gl.depthFunc(gl.LEQUAL);
      gl.depthMask(false);
      gl.enable(gl.BLEND);
      gl.blendEquation(gl.FUNC_ADD);
      gl.blendFuncSeparate(gl.SRC_ALPHA, gl.ONE, gl.ZERO, gl.ONE);
      gl.disable(gl.CULL_FACE);
      gl.useProgram(this.programs.additive);
      drawCalls += this._drawPassBatches(PASS_ADDITIVE, exports, false);
    }

    // TBDR optimization: discard hdrFbo depth attachment (never read after Pass 2)
    gl.invalidateFramebuffer(gl.FRAMEBUFFER, this._depthAttachments);

    // Passes 3..7: 3-Level Kawase HDR Bloom Pyramid (bypassed in PERF mode)
    this._unbindSamplerUnits();
    gl.disable(gl.DEPTH_TEST);
    gl.depthMask(false);
    gl.bindVertexArray(this.fsVao);

    if (!this.perfMode) {
      gl.disable(gl.BLEND);
      this._drawFullscreen(this.bloomFbo[0], this.bloomSizes[0][0], this.bloomSizes[0][1], this.programs.bloomExtract, this.hdrTex);
      this._drawFullscreen(this.bloomFbo[1], this.bloomSizes[1][0], this.bloomSizes[1][1], this.programs.bloomDown, this.bloomTex[0]);
      this._drawFullscreen(this.bloomFbo[2], this.bloomSizes[2][0], this.bloomSizes[2][1], this.programs.bloomDown, this.bloomTex[1]);

      gl.enable(gl.BLEND);
      gl.blendEquation(gl.FUNC_ADD);
      gl.blendFuncSeparate(gl.ONE, gl.ONE, gl.ONE, gl.ONE);
      this._drawFullscreen(this.bloomFbo[1], this.bloomSizes[1][0], this.bloomSizes[1][1], this.programs.bloomUp, this.bloomTex[2]);
      this._drawFullscreen(this.bloomFbo[0], this.bloomSizes[0][0], this.bloomSizes[0][1], this.programs.bloomUp, this.bloomTex[1]);
      drawCalls += 5;
    }

    // Pass 8: ACES Filmic Composite + Single-Draw-Call Instanced 2D GPU HUD (unbroken FBO 0 TBDR pass)
    gl.disable(gl.BLEND);
    this._drawFullscreen(null, this.width, this.height, this.programs.composite, this.hdrTex, this.bloomTex[0]);
    gl.bindVertexArray(null);
    drawCalls += 1;

    const hudCount = exports.of_hud_quads_count();
    if (hudCount > 0) {
      const hudBytes = hudCount * HUD_QUAD_STRIDE;
      gl.bindBuffer(gl.ARRAY_BUFFER, this.hudInstVbo);
      if (hudBytes > this.hudInstCap) {
        this.hudInstCap = Math.max(hudBytes, 2048 * HUD_QUAD_STRIDE);
      }
      gl.bufferData(gl.ARRAY_BUFFER, this.hudInstCap, gl.STREAM_DRAW);
      gl.bufferSubData(gl.ARRAY_BUFFER, 0, f32, exports.of_hud_quads_ptr() >>> 2, hudCount * 16);
      gl.bindBuffer(gl.ARRAY_BUFFER, null);

      gl.enable(gl.BLEND);
      gl.blendEquation(gl.FUNC_ADD);
      gl.blendFuncSeparate(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA, gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
      gl.useProgram(this.programs.hud);
      gl.activeTexture(gl.TEXTURE0);
      gl.bindTexture(gl.TEXTURE_2D, this.fontTex);
      gl.bindVertexArray(this.hudVao);
      gl.drawArraysInstanced(gl.TRIANGLES, 0, 6, hudCount);
      gl.bindVertexArray(null);
      drawCalls += 1;
    }

    // TBDR optimization: invalidate dead HDR & bloom color targets AFTER Composite + HUD
    // finish on FBO 0 so the default render pass is never split (never touch shadowFbo or null!).
    this._unbindSamplerUnits();
    gl.bindFramebuffer(gl.FRAMEBUFFER, this.hdrFbo);
    gl.invalidateFramebuffer(gl.FRAMEBUFFER, this._colorAttachments);
    if (!this.perfMode) {
      for (let i = 0; i < 3; ++i) {
        gl.bindFramebuffer(gl.FRAMEBUFFER, this.bloomFbo[i]);
        gl.invalidateFramebuffer(gl.FRAMEBUFFER, this._colorAttachments);
      }
    }
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
    gl.useProgram(null);

    const stats = this._stats;
    stats.drawCalls = drawCalls;
    stats.instances = totalInstances;
    stats.hudQuads = hudCount;
    stats.lightCount = lightCount;
    return stats;
  }
}
