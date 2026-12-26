// Zero-dependency WebAudio engine for Gemini Live 1 (16kHz PCM16 mic in with local VAD, 24kHz PCM16 out).

function floatToInt16Base64(samples: Float32Array): string {
  const bytes = new Uint8Array(samples.length * 2);
  const view = new DataView(bytes.buffer);
  for (let i = 0; i < samples.length; i++) {
    const s = Math.max(-1, Math.min(1, samples[i]));
    view.setInt16(i * 2, s < 0 ? s * 0x8000 : s * 0x7fff, true);
  }
  let bin = '';
  for (let i = 0; i < bytes.length; i += 0x8000) {
    bin += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  }
  return btoa(bin);
}

function downsampleTo16k(input: Float32Array, srcRate: number): Float32Array {
  if (srcRate === 16000) return input;
  const ratio = srcRate / 16000;
  const outLen = Math.max(1, Math.floor(input.length / ratio));
  const out = new Float32Array(outLen);
  for (let i = 0; i < outLen; i++) {
    const start = Math.floor(i * ratio);
    const end = Math.min(input.length, Math.floor((i + 1) * ratio));
    let sum = 0;
    let count = 0;
    for (let j = start; j < end; j++) {
      sum += input[j];
      count++;
    }
    out[i] = count > 0 ? sum / count : input[start] ?? 0;
  }
  return out;
}

export class LiveMicCapture {
  private ctx: AudioContext | null = null;
  private stream: MediaStream | null = null;
  private proc: ScriptProcessorNode | null = null;
  private src: MediaStreamAudioSourceNode | null = null;
  private muted = false;
  private lastSpeechAt = 0;

  setMuted(next: boolean) {
    this.muted = next;
  }

  async start(
    onChunk: (pcm16Base64: string, rms: number) => void,
    onLevel: (rms: number) => void
  ): Promise<void> {
    this.stop();
    const stream = await navigator.mediaDevices.getUserMedia({
      audio: {
        echoCancellation: true,
        noiseSuppression: true,
        autoGainControl: true,
      },
      video: false,
    });
    const ctx = new AudioContext();
    const src = ctx.createMediaStreamSource(stream);
    const proc = ctx.createScriptProcessor(4096, 1, 1);

    proc.onaudioprocess = (ev) => {
      if (this.muted) {
        onLevel(0);
        return;
      }
      const ch = ev.inputBuffer.getChannelData(0);
      let sq = 0;
      for (let i = 0; i < ch.length; i++) sq += ch[i] * ch[i];
      const rms = Math.sqrt(sq / Math.max(1, ch.length));
      const normLevel = Math.min(1, rms * 10);
      onLevel(normLevel);

      // Local VAD gating + 650ms hangover tail so silence sends ZERO paid audio tokens!
      const now = performance.now();
      if (rms > 0.012) {
        this.lastSpeechAt = now;
      }
      if (now - this.lastSpeechAt <= 650) {
        const resampled = downsampleTo16k(ch, ctx.sampleRate);
        onChunk(floatToInt16Base64(resampled), rms);
      }
    };

    src.connect(proc);
    proc.connect(ctx.destination);

    this.stream = stream;
    this.ctx = ctx;
    this.src = src;
    this.proc = proc;
  }

  stop() {
    try {
      this.proc?.disconnect();
      this.src?.disconnect();
      this.stream?.getTracks().forEach((t) => t.stop());
      void this.ctx?.close();
    } catch {
      // ignore teardown errors
    }
    this.proc = null;
    this.src = null;
    this.stream = null;
    this.ctx = null;
  }
}

export class LiveAudioPlayer {
  private ctx: AudioContext | null = null;
  private nextTime = 0;
  private sources: AudioBufferSourceNode[] = [];

  private ensureContext(): AudioContext {
    if (!this.ctx || this.ctx.state === 'closed') {
      this.ctx = new AudioContext({ sampleRate: 24000 });
      this.nextTime = this.ctx.currentTime;
    }
    if (this.ctx.state === 'suspended') {
      void this.ctx.resume();
    }
    return this.ctx;
  }

  enqueuePcm24k(base64: string, onLevel?: (rms: number) => void) {
    try {
      const ctx = this.ensureContext();
      const bin = atob(base64);
      const len = bin.length;
      const buf = new ArrayBuffer(len);
      const u8 = new Uint8Array(buf);
      for (let i = 0; i < len; i++) u8[i] = bin.charCodeAt(i);
      const i16 = new Int16Array(buf);
      const f32 = new Float32Array(i16.length);
      let sq = 0;
      for (let i = 0; i < i16.length; i++) {
        const s = i16[i] / 0x8000;
        f32[i] = s;
        sq += s * s;
      }
      if (onLevel) {
        onLevel(Math.min(1, Math.sqrt(sq / Math.max(1, i16.length)) * 4.2));
      }

      const audioBuf = ctx.createBuffer(1, f32.length, 24000);
      audioBuf.copyToChannel(f32, 0);
      const node = ctx.createBufferSource();
      node.buffer = audioBuf;
      node.connect(ctx.destination);

      const startAt = Math.max(ctx.currentTime + 0.02, this.nextTime);
      node.start(startAt);
      this.nextTime = startAt + audioBuf.duration;
      this.sources.push(node);
      node.onended = () => {
        this.sources = this.sources.filter((s) => s !== node);
      };
    } catch {
      // ignore malformed chunk
    }
  }

  interrupt() {
    for (const s of this.sources) {
      try {
        s.stop();
      } catch {
        // already stopped
      }
    }
    this.sources = [];
    if (this.ctx) this.nextTime = this.ctx.currentTime;
  }

  close() {
    this.interrupt();
    try {
      void this.ctx?.close();
    } catch {
      // ignore
    }
    this.ctx = null;
  }
}

/**
 * Smart continuous duplex voice engine (WebView2 SpeechRecognition + live WebAudio RMS + Windows/Edge TTS)
 * used automatically when running on Antigravity Quota (`agy`) with no Gemini API key.
 *
 * Key upgrades:
 *  - Smart 850ms silence auto-endpointing (auto-runs commands immediately after natural speech pause)
 *  - Echo-guard: filters out Koko's own TTS speaker output so it never replies to itself
 *  - Instant barge-in: speaking over Koko cuts off TTS immediately and fires your new command
 *  - Live WebAudio mic RMS stream so eyes & waveform react smoothly to your real voice
 */
export class FreeVoiceEngine {
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  private rec: any = null;
  private active = false;
  private muted = false;
  private speaking = false;
  private lastSpokenNorm = '';
  private spokenEndedAt = 0;

  // Smart endpointing state
  private pendingInterim = '';
  private lastCommittedNorm = '';
  private lastCommittedAt = 0;
  private endpointTimer: number | null = null;
  private pulseTimer: number | null = null;

  // Optional live mic RMS meter (purely visual, never sends audio)
  private micCtx: AudioContext | null = null;
  private micStream: MediaStream | null = null;
  private micRaf: number | null = null;

  static isSupported(): boolean {
    if (typeof window === 'undefined') return false;
    const w = window as unknown as Record<string, unknown>;
    return Boolean(w.SpeechRecognition || w.webkitSpeechRecognition);
  }

  private static normalize(s: string): string {
    return s.toLowerCase().replace(/[^a-z0-9\s]/g, ' ').replace(/\s+/g, ' ').trim();
  }

  private looksLikeSelfEcho(candidate: string): boolean {
    if (!this.lastSpokenNorm) return false;
    if (!this.speaking && performance.now() - this.spokenEndedAt > 900) return false;
    const norm = FreeVoiceEngine.normalize(candidate);
    if (!norm) return true;
    if (this.lastSpokenNorm.includes(norm)) return true;
    const words = norm.split(' ').filter((w) => w.length > 2);
    if (words.length === 0) return true;
    const spokenSet = new Set(this.lastSpokenNorm.split(' '));
    const overlap = words.filter((w) => spokenSet.has(w)).length / words.length;
    return overlap >= 0.55;
  }

  setMuted(next: boolean) {
    this.muted = next;
    this.clearEndpointTimer();
    if (next) {
      try {
        this.rec?.stop();
      } catch {
        // ignore
      }
    } else if (this.active) {
      this.restartSoon();
    }
  }

  interruptSpeech() {
    this.speaking = false;
    this.spokenEndedAt = performance.now();
    if (this.pulseTimer) {
      window.clearInterval(this.pulseTimer);
      this.pulseTimer = null;
    }
    try {
      window.speechSynthesis?.cancel();
    } catch {
      // ignore
    }
  }

  private clearEndpointTimer() {
    if (this.endpointTimer !== null) {
      window.clearTimeout(this.endpointTimer);
      this.endpointTimer = null;
    }
  }

  private startMicMeter(onLevel: (lvl: number) => void) {
    if (!navigator.mediaDevices?.getUserMedia) return;
    navigator.mediaDevices
      .getUserMedia({ audio: { echoCancellation: true, noiseSuppression: true, autoGainControl: true }, video: false })
      .then((stream) => {
        if (!this.active) {
          stream.getTracks().forEach((t) => t.stop());
          return;
        }
        const ctx = new AudioContext();
        const src = ctx.createMediaStreamSource(stream);
        const analyser = ctx.createAnalyser();
        analyser.fftSize = 256;
        src.connect(analyser);
        const buf = new Uint8Array(analyser.frequencyBinCount);
        this.micStream = stream;
        this.micCtx = ctx;

        const sample = () => {
          if (!this.active) return;
          if (!this.muted && !this.speaking) {
            analyser.getByteTimeDomainData(buf);
            let sq = 0;
            for (let i = 0; i < buf.length; i++) {
              const v = (buf[i] - 128) / 128;
              sq += v * v;
            }
            const rms = Math.sqrt(sq / buf.length);
            onLevel(Math.min(1, rms * 6.5));
          }
          this.micRaf = requestAnimationFrame(sample);
        };
        this.micRaf = requestAnimationFrame(sample);
      })
      .catch(() => {
        // Mic visualizer is optional; SpeechRecognition still works without it
      });
  }

  start(
    onInterim: (text: string) => void,
    onFinal: (text: string) => void,
    onLevel: (lvl: number) => void,
    onError: (msg: string) => void,
    onBargeIn?: () => void
  ): boolean {
    const w = window as unknown as Record<string, unknown>;
    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    const Ctor = (w.SpeechRecognition || w.webkitSpeechRecognition) as any;
    if (!Ctor) {
      onError('Voice dictation unavailable here — type in the bar or paste a Gemini key for Live 1');
      return false;
    }
    this.stop();
    this.active = true;
    this.startMicMeter(onLevel);

    const rec = new Ctor();
    rec.continuous = true;
    rec.interimResults = true;
    rec.lang = 'en-US';

    const commit = (raw: string) => {
      this.clearEndpointTimer();
      const cleaned = raw.trim();
      if (!cleaned) return;
      if (this.looksLikeSelfEcho(cleaned)) return;

      const norm = FreeVoiceEngine.normalize(cleaned);
      const now = performance.now();
      // Prevent duplicate dispatch when SpeechRecognition emits isFinal right after our 850ms auto-commit
      if (norm === this.lastCommittedNorm && now - this.lastCommittedAt < 2800) {
        return;
      }
      this.lastCommittedNorm = norm;
      this.lastCommittedAt = now;
      this.pendingInterim = '';

      if (this.speaking) {
        this.interruptSpeech();
        onBargeIn?.();
      }
      onFinal(cleaned);
    };

    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    rec.onresult = (ev: any) => {
      if (this.muted) return;
      let interim = '';
      let finalText = '';
      for (let i = ev.resultIndex; i < ev.results.length; i++) {
        const res = ev.results[i];
        const t = res[0]?.transcript ?? '';
        if (res.isFinal) finalText += t;
        else interim += t;
      }

      const trimmedInterim = interim.trim();
      if (trimmedInterim) {
        if (this.looksLikeSelfEcho(trimmedInterim)) return;
        // Genuine user speech while Koko is speaking -> instant barge-in!
        if (this.speaking && trimmedInterim.split(/\s+/).length >= 2) {
          this.interruptSpeech();
          onBargeIn?.();
        }
        this.pendingInterim = trimmedInterim;
        onInterim(trimmedInterim);

        // Smart 850ms silence auto-endpointing: run immediately without waiting 4s for browser isFinal!
        this.clearEndpointTimer();
        this.endpointTimer = window.setTimeout(() => {
          if (this.active && !this.muted && this.pendingInterim) {
            commit(this.pendingInterim);
          }
        }, 850);
      }

      if (finalText.trim()) {
        commit(finalText.trim());
      }
    };

    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    rec.onerror = (ev: any) => {
      const code = String(ev?.error || 'mic-error');
      if (code === 'no-speech' || code === 'aborted' || code === 'network') return;
      onError(`Voice error: ${code}`);
    };

    rec.onend = () => {
      if (this.active && !this.muted) {
        this.restartSoon();
      }
    };

    this.rec = rec;
    try {
      rec.start();
    } catch {
      onError('Could not start microphone dictation');
      return false;
    }
    return true;
  }

  private restartSoon() {
    window.setTimeout(() => {
      if (this.active && !this.muted) {
        try {
          this.rec?.start();
        } catch {
          // already running
        }
      }
    }, 180);
  }

  speak(text: string, onLevel: (lvl: number) => void, onDone?: () => void) {
    if (typeof window === 'undefined' || !('speechSynthesis' in window) || !text.trim()) {
      onDone?.();
      return;
    }
    try {
      window.speechSynthesis.cancel();
      this.speaking = true;
      this.lastSpokenNorm = FreeVoiceEngine.normalize(text);

      const utt = new SpeechSynthesisUtterance(text);
      const voices = window.speechSynthesis.getVoices();
      const natural =
        voices.find((v) => /natural|aria|jenny|guy|google us/i.test(v.name) && v.lang.startsWith('en')) ||
        voices.find((v) => v.lang.startsWith('en'));
      if (natural) utt.voice = natural;
      utt.rate = 1.08;

      if (this.pulseTimer) window.clearInterval(this.pulseTimer);
      let step = 0;
      this.pulseTimer = window.setInterval(() => {
        step++;
        onLevel(0.25 + 0.55 * Math.abs(Math.sin(step * 0.8)));
      }, 90);

      const finish = () => {
        this.speaking = false;
        this.spokenEndedAt = performance.now();
        if (this.pulseTimer) {
          window.clearInterval(this.pulseTimer);
          this.pulseTimer = null;
        }
        onLevel(0);
        onDone?.();
      };
      utt.onend = finish;
      utt.onerror = finish;
      window.speechSynthesis.speak(utt);
    } catch {
      this.speaking = false;
      onDone?.();
    }
  }

  stop() {
    this.active = false;
    this.speaking = false;
    this.clearEndpointTimer();
    if (this.pulseTimer) {
      window.clearInterval(this.pulseTimer);
      this.pulseTimer = null;
    }
    if (this.micRaf !== null) {
      cancelAnimationFrame(this.micRaf);
      this.micRaf = null;
    }
    try {
      this.micStream?.getTracks().forEach((t) => t.stop());
      void this.micCtx?.close();
    } catch {
      // ignore
    }
    this.micStream = null;
    this.micCtx = null;
    try {
      this.rec?.stop();
    } catch {
      // ignore
    }
    this.rec = null;
    try {
      window.speechSynthesis?.cancel();
    } catch {
      // ignore
    }
  }
}
