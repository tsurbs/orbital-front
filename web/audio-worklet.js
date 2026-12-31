// ORBITAL FRONT — MessagePort AudioWorkletProcessor (no COOP/COEP required)
// Receives zero-copy transferable interleaved stereo Float32Array chunks over MessagePort
// into a pre-allocated 16384-frame stereo ring buffer for pure static hosting.

const RING_FRAMES = 16384;
const RING_MASK = RING_FRAMES - 1;
const LOW_WATER_FRAMES = 3072;
const REQUEST_COOLDOWN_QUANTA = 4;

class OrbitalAudioProcessor extends AudioWorkletProcessor {
  constructor() {
    super();
    this.ringL = new Float32Array(RING_FRAMES);
    this.ringR = new Float32Array(RING_FRAMES);
    this.readIdx = 0;
    this.writeIdx = 0;
    this.available = 0;
    this.lastL = 0.0;
    this.lastR = 0.0;
    this.quantaSinceReq = REQUEST_COOLDOWN_QUANTA;

    this.port.onmessage = (ev) => {
      const data = ev.data;
      if (!(data instanceof Float32Array)) return;
      const frames = data.length >> 1;
      if (frames <= 0) return;

      // Drop oldest frames if incoming chunk exceeds remaining capacity so latency never drifts.
      const overflow = this.available + frames - RING_FRAMES;
      if (overflow > 0) {
        this.readIdx = (this.readIdx + overflow) & RING_MASK;
        this.available = Math.max(0, this.available - overflow);
      }

      let wi = this.writeIdx;
      for (let i = 0; i < frames; ++i) {
        this.ringL[wi] = data[i * 2];
        this.ringR[wi] = data[i * 2 + 1];
        wi = (wi + 1) & RING_MASK;
      }
      this.writeIdx = wi;
      this.available += frames;
    };
  }

  process(_inputs, outputs) {
    const out = outputs[0];
    if (!out || out.length === 0) return true;
    const outL = out[0];
    const outR = out.length > 1 ? out[1] : null;
    const n = outL.length;

    let avail = this.available;
    let ri = this.readIdx;
    let l = this.lastL;
    let r = this.lastR;

    const toCopy = avail < n ? avail : n;
    for (let i = 0; i < toCopy; ++i) {
      l = this.ringL[ri];
      r = this.ringR[ri];
      outL[i] = l;
      if (outR) outR[i] = r;
      ri = (ri + 1) & RING_MASK;
    }

    // Smooth click-free decay toward silence on temporary underrun.
    for (let i = toCopy; i < n; ++i) {
      l *= 0.90;
      r *= 0.90;
      outL[i] = l;
      if (outR) outR[i] = r;
    }

    this.readIdx = ri;
    this.available = avail - toCopy;
    this.lastL = Math.abs(l) < 1e-6 ? 0.0 : l;
    this.lastR = Math.abs(r) < 1e-6 ? 0.0 : r;

    this.quantaSinceReq += 1;
    if (this.available < LOW_WATER_FRAMES && this.quantaSinceReq >= REQUEST_COOLDOWN_QUANTA) {
      this.quantaSinceReq = 0;
      this.port.postMessage(this.available);
    }

    return true;
  }
}

registerProcessor('orbital-audio-processor', OrbitalAudioProcessor);
