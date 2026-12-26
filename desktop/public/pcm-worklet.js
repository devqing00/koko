/**
 * Off-main-thread AudioWorklet processor for koko v4 Live Voice.
 * Box-averages hardware sample rate (e.g. 48kHz / 44.1kHz) to exact 16kHz mono PCM16
 * and posts 100ms chunks (1,600 samples / 3,200 bytes) via zero-copy Transferable ArrayBuffer.
 */
class KokoMicProcessor extends AudioWorkletProcessor {
  constructor() {
    super();
    this.ratio = sampleRate / 16000;
    this.targetChunkSamples = 1600; // 100ms @ 16kHz
    this.outBuf = new Int16Array(this.targetChunkSamples);
    this.outPos = 0;
    this.accSum = 0;
    this.accCount = 0;
    this.phase = 0;
    this.rmsSq = 0;
    this.rmsCount = 0;
    this.muted = false;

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
      this.port.postMessage({ level: 0, rms: 0 });
      return true;
    }

    for (let i = 0; i < ch.length; i++) {
      const s = ch[i];
      this.rmsSq += s * s;
      this.rmsCount++;

      this.accSum += s;
      this.accCount++;
      this.phase += 1;

      if (this.phase >= this.ratio) {
        this.phase -= this.ratio;
        const avg = this.accCount > 0 ? this.accSum / this.accCount : s;
        this.accSum = 0;
        this.accCount = 0;
        const clamped = avg > 1 ? 1 : avg < -1 ? -1 : avg;
        this.outBuf[this.outPos++] = clamped < 0 ? clamped * 0x8000 : clamped * 0x7fff;

        if (this.outPos >= this.targetChunkSamples) {
          const rms = Math.sqrt(this.rmsSq / (this.rmsCount || 1));
          const packet = new Int16Array(this.outBuf);
          this.outPos = 0;
          this.rmsSq = 0;
          this.rmsCount = 0;
          this.port.postMessage(
            { pcm: packet.buffer, rms, level: Math.min(1, rms * 10) },
            [packet.buffer]
          );
        }
      }
    }
    return true;
  }
}

registerProcessor('koko-mic-processor', KokoMicProcessor);
