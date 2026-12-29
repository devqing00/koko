/**
 * Off-main-thread AudioWorklet processor for koko v2.3 Live Voice.
 * - 2nd-order Butterworth high-pass filter (~115 Hz) strips AC/fan hum & desk vibration
 * - Box-averages hardware sample rate (e.g. 48kHz / 44.1kHz) to exact 16kHz mono PCM16
 * - Computes adaptive noise floor, SNR, and zero-crossing rate (ZCR) per 64ms chunk
 * - Posts zero-copy Transferable ArrayBuffer packets (1,024 samples / 2,048 bytes)
 */
class KokoMicProcessor extends AudioWorkletProcessor {
  constructor() {
    super();
    this.ratio = sampleRate / 16000;
    this.targetChunkSamples = 1024; // ~64ms @ 16kHz for snappy barge-in
    this.outBuf = new Int16Array(this.targetChunkSamples);
    this.outPos = 0;
    this.accSum = 0;
    this.accCount = 0;
    this.phase = 0;
    this.rmsSq = 0;
    this.rmsCount = 0;
    this.prev16k = 0;
    this.zeroCrossings = 0;
    this.noiseFloor = 0.008;
    this.muted = false;

    // 2nd-order Butterworth HPF at 115 Hz (Q = 0.7071) computed at hardware sampleRate
    const fc = 115;
    const w0 = (2 * Math.PI * fc) / sampleRate;
    const cosw0 = Math.cos(w0);
    const alpha = Math.sin(w0) / (2 * Math.SQRT1_2);
    const a0 = 1 + alpha;
    this.b0 = ((1 + cosw0) / 2) / a0;
    this.b1 = (-(1 + cosw0)) / a0;
    this.b2 = ((1 + cosw0) / 2) / a0;
    this.a1 = (-2 * cosw0) / a0;
    this.a2 = (1 - alpha) / a0;
    this.x1 = 0;
    this.x2 = 0;
    this.y1 = 0;
    this.y2 = 0;

    this.port.onmessage = (ev) => {
      if (ev.data && typeof ev.data.muted === 'boolean') {
        this.muted = ev.data.muted;
      }
    };
  }

  process(inputs) {
    const input = inputs[0];
    if (!input || !input[0] || input[0].length === 0) {
      return true;
    }
    const ch = input[0];

    if (this.muted) {
      this.outPos = 0;
      this.accSum = 0;
      this.accCount = 0;
      this.phase = 0;
      this.rmsSq = 0;
      this.rmsCount = 0;
      this.zeroCrossings = 0;
      this.port.postMessage({ level: 0, rms: 0, noiseFloor: this.noiseFloor, snr: 0, zcr: 0 });
      return true;
    }

    for (let i = 0; i < ch.length; i++) {
      // High-pass filter every input sample before downsampling & energy estimation
      const x = ch[i];
      const y = this.b0 * x + this.b1 * this.x1 + this.b2 * this.x2 - this.a1 * this.y1 - this.a2 * this.y2;
      this.x2 = this.x1;
      this.x1 = x;
      this.y2 = this.y1;
      this.y1 = y;

      this.rmsSq += y * y;
      this.rmsCount++;

      this.accSum += y;
      this.accCount++;
      this.phase += 1;

      if (this.phase >= this.ratio) {
        this.phase -= this.ratio;
        const avg = this.accCount > 0 ? this.accSum / this.accCount : y;
        this.accSum = 0;
        this.accCount = 0;
        if ((avg >= 0 && this.prev16k < 0) || (avg < 0 && this.prev16k >= 0)) {
          this.zeroCrossings++;
        }
        this.prev16k = avg;

        const clamped = avg > 1 ? 1 : avg < -1 ? -1 : avg;
        this.outBuf[this.outPos++] = clamped < 0 ? clamped * 0x8000 : clamped * 0x7fff;

        if (this.outPos >= this.targetChunkSamples) {
          const rms = Math.sqrt(this.rmsSq / (this.rmsCount || 1));
          const zcr = this.zeroCrossings / this.targetChunkSamples;

          // Adaptive ambient noise floor: drops quickly in quiet gaps, creeps slowly upward during steady hum
          if (rms < this.noiseFloor) {
            this.noiseFloor += (rms - this.noiseFloor) * 0.2;
          } else if (rms < this.noiseFloor * 1.9) {
            this.noiseFloor += (rms - this.noiseFloor) * 0.015;
          }
          if (this.noiseFloor < 0.002) this.noiseFloor = 0.002;
          if (this.noiseFloor > 0.06) this.noiseFloor = 0.06;

          const snr = rms / Math.max(this.noiseFloor, 0.0035);
          const packet = new Int16Array(this.outBuf);
          this.outPos = 0;
          this.rmsSq = 0;
          this.rmsCount = 0;
          this.zeroCrossings = 0;

          this.port.postMessage(
            {
              pcm: packet.buffer,
              rms,
              noiseFloor: this.noiseFloor,
              snr,
              zcr,
              level: Math.min(1, rms * 10),
            },
            [packet.buffer]
          );
        }
      }
    }
    return true;
  }
}

registerProcessor('koko-mic-processor', KokoMicProcessor);
