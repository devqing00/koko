// Zero-lag WebAudio & Binary WebSocket engine for koko v2.3:
//  - BinaryLiveClient: raw 16kHz PCM16 ArrayBuffer -> ws://127.0.0.1:47821/live-ws (no Tauri IPC, no base64!)
//  - Adaptive SNR/ZCR VAD + echo-aware instant local barge-in (0ms speaker cut-off)
//  - LiveAudioPlayer: gapless 24kHz PCM16 playback (ArrayBuffer or base64 preview)
//  - FreeVoiceEngine: optional continuous duplex fallback for Antigravity CLI mode
// Note: "Hey koko" / "Stop koko" wake-word detection runs natively in pure Rust (WASAPI + Zipformer KWS).

export interface TranscriptOpts {
  interim?: boolean;
  full?: string;
  turnId?: number;
}

export interface LiveClientCallbacks {
  onState?: (state: string, detail?: string) => void;
  onTranscript?: (role: 'user' | 'model', text: string, opts?: TranscriptOpts) => void;
  onInterrupted?: (turnId?: number) => void;
  onTurnComplete?: (turnId?: number) => void;
  onError?: (message: string) => void;
  onMicLevel?: (level: number) => void;
  onSpeakerLevel?: (level: number) => void;
}

export function playWakeChime() {
  try {
    const AudioCtx = window.AudioContext || (window as unknown as { webkitAudioContext: typeof AudioContext }).webkitAudioContext;
    if (!AudioCtx) return;
    const ctx = new AudioCtx();
    const now = ctx.currentTime;
    const playTone = (freq: number, start: number, dur: number, peak: number) => {
      const osc = ctx.createOscillator();
      const gain = ctx.createGain();
      osc.type = 'sine';
      osc.frequency.setValueAtTime(freq, start);
      gain.gain.setValueAtTime(0.0001, start);
      gain.gain.exponentialRampToValueAtTime(peak, start + 0.012);
      gain.gain.exponentialRampToValueAtTime(0.0001, start + dur);
      osc.connect(gain);
      gain.connect(ctx.destination);
      osc.start(start);
      osc.stop(start + dur + 0.02);
    };
    playTone(523.25, now, 0.075, 0.09);
    playTone(659.25, now + 0.06, 0.11, 0.11);
    window.setTimeout(() => void ctx.close().catch(() => {}), 350);
  } catch {
    // ignore audio chime errors
  }
}

export class LiveAudioPlayer {
  private ctx: AudioContext | null = null;
  private nextTime = 0;
  private sources: AudioBufferSourceNode[] = [];
  private _lastLevel = 0;
  private _lastEnqueueAt = 0;

  get isPlaying(): boolean {
    return this.sources.length > 0;
  }

  get lastLevel(): number {
    if (this.sources.length === 0) return 0;
    const age = performance.now() - this._lastEnqueueAt;
    return age > 400 ? this._lastLevel * Math.max(0, 1 - (age - 400) / 500) : this._lastLevel;
  }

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

  enqueuePcm24kBuffer(buffer: ArrayBuffer, onLevel?: (rms: number) => void) {
    try {
      const byteLen = buffer.byteLength - (buffer.byteLength % 2);
      if (byteLen <= 0) return;
      const ctx = this.ensureContext();
      const i16 = new Int16Array(buffer, 0, byteLen / 2);
      const f32 = new Float32Array(i16.length);
      let sq = 0;
      for (let i = 0; i < i16.length; i++) {
        const s = i16[i] / 0x8000;
        f32[i] = s;
        sq += s * s;
      }
      const lvl = Math.min(1, Math.sqrt(sq / Math.max(1, i16.length)) * 4.2);
      this._lastLevel = lvl;
      this._lastEnqueueAt = performance.now();
      if (onLevel) {
        onLevel(lvl);
      }

      const audioBuf = ctx.createBuffer(1, f32.length, 24000);
      audioBuf.copyToChannel(f32, 0);
      const node = ctx.createBufferSource();
      node.buffer = audioBuf;
      node.connect(ctx.destination);

      const startAt = Math.max(ctx.currentTime + 0.015, this.nextTime);
      node.start(startAt);
      this.nextTime = startAt + audioBuf.duration;
      this.sources.push(node);
      node.onended = () => {
        this.sources = this.sources.filter((s) => s !== node);
        if (this.sources.length === 0) {
          this._lastLevel = 0;
          onLevel?.(0);
        }
      };
    } catch {
      // ignore malformed PCM chunk
    }
  }

  enqueuePcm24k(base64: string, onLevel?: (rms: number) => void) {
    try {
      const bin = atob(base64);
      const len = bin.length;
      const buf = new ArrayBuffer(len);
      const u8 = new Uint8Array(buf);
      for (let i = 0; i < len; i++) u8[i] = bin.charCodeAt(i);
      this.enqueuePcm24kBuffer(buf, onLevel);
    } catch {
      // ignore malformed base64 chunk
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
    this._lastLevel = 0;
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
 * Direct binary localhost WebSocket client for Gemini Live 1.
 * Raw PCM16 frames run entirely off the main JS thread inside `/pcm-worklet.js`,
 * bypass Tauri COM IPC completely, and stream directly to Rust's axum `/live-ws`.
 */
export class BinaryLiveClient {
  private ws: WebSocket | null = null;
  private ctx: AudioContext | null = null;
  private stream: MediaStream | null = null;
  private src: MediaStreamAudioSourceNode | null = null;
  private worklet: AudioWorkletNode | null = null;
  private player = new LiveAudioPlayer();
  private muted = false;
  private lastSpeechAt = 0;
  private inSpeech = false;
  private preRoll: ArrayBuffer[] = [];
  private bargeInFrames = 0;
  private suppressStaleAudioUntil = 0;
  private suppressedTurnId: number | null = null;
  private activeModelTurnId: number | null = null;
  private active = false;
  private hadError = false;
  private lastSilenceKeepaliveAt = 0;
  private callbacks: LiveClientCallbacks = {};

  get isActive(): boolean {
    return this.active;
  }

  setMuted(next: boolean) {
    this.muted = next;
    try {
      this.worklet?.port.postMessage({ muted: next });
    } catch {
      // ignore
    }
    if (next) {
      if (this.inSpeech && this.ws && this.ws.readyState === WebSocket.OPEN) {
        this.ws.send(JSON.stringify({ type: 'audio_stream_end' }));
      }
      this.inSpeech = false;
      this.bargeInFrames = 0;
      this.preRoll = [];
      this.callbacks.onMicLevel?.(0);
    }
  }

  async start(wsUrl: string, callbacks: LiveClientCallbacks, initialPrompt?: string): Promise<void> {
    this.stop();
    this.active = true;
    this.hadError = false;
    this.lastSilenceKeepaliveAt = 0;
    this.callbacks = callbacks;
    this.muted = false;
    this.inSpeech = false;
    this.bargeInFrames = 0;
    this.suppressStaleAudioUntil = 0;
    this.suppressedTurnId = null;
    this.activeModelTurnId = null;
    this.preRoll = [];
    this.lastSpeechAt = 0;
    callbacks.onState?.('connecting');

    const ws = new WebSocket(wsUrl);
    ws.binaryType = 'arraybuffer';
    this.ws = ws;

    ws.onmessage = (ev) => {
      if (!this.active) return;
      if (ev.data instanceof ArrayBuffer) {
        // Drop stray in-flight audio packets belonging to an interrupted turn
        if (performance.now() < this.suppressStaleAudioUntil) {
          return;
        }
        this.player.enqueuePcm24kBuffer(ev.data, this.callbacks.onSpeakerLevel);
        return;
      }
      if (typeof ev.data === 'string') {
        try {
          const msg = JSON.parse(ev.data) as {
            type?: string;
            phase?: string;
            state?: string;
            detail?: string;
            model?: string;
            role?: 'user' | 'model' | 'koko';
            text?: string;
            full?: string;
            interim?: boolean;
            turn_id?: number;
            message?: string;
          };
          const phase = msg.phase || msg.state;
          if (msg.type === 'state' && phase) {
            if (phase === 'speaking' && typeof msg.turn_id === 'number') {
              if (this.suppressedTurnId !== null && msg.turn_id !== this.suppressedTurnId) {
                this.suppressStaleAudioUntil = 0;
                this.suppressedTurnId = null;
              }
              this.activeModelTurnId = msg.turn_id;
            }
            this.callbacks.onState?.(phase, msg.detail || msg.model);
            if (phase === 'idle' || phase === 'closed' || phase === 'sleeping') {
              this.stop();
            }
          } else if (msg.type === 'transcript' && (msg.text || msg.full)) {
            const turnId = typeof msg.turn_id === 'number' ? msg.turn_id : undefined;
            if (msg.role !== 'user' && turnId !== undefined) {
              if (this.suppressedTurnId !== null && turnId !== this.suppressedTurnId) {
                this.suppressStaleAudioUntil = 0;
                this.suppressedTurnId = null;
              }
              this.activeModelTurnId = turnId;
            }
            this.callbacks.onTranscript?.(
              msg.role === 'user' ? 'user' : 'model',
              msg.text || msg.full || '',
              {
                interim: Boolean(msg.interim),
                full: msg.full || msg.text || '',
                turnId,
              }
            );
          } else if (msg.type === 'interrupted') {
            this.player.interrupt();
            this.suppressStaleAudioUntil = 0;
            this.suppressedTurnId = null;
            this.bargeInFrames = 0;
            this.callbacks.onSpeakerLevel?.(0);
            this.callbacks.onInterrupted?.(msg.turn_id);
          } else if (msg.type === 'turn_complete') {
            this.suppressStaleAudioUntil = 0;
            this.suppressedTurnId = null;
            this.callbacks.onTurnComplete?.(msg.turn_id);
          } else if (msg.type === 'error') {
            this.hadError = true;
            this.callbacks.onError?.(msg.message || 'Live voice error');
          }
        } catch {
          // ignore malformed control JSON
        }
      }
    };

    ws.onerror = () => {
      if (!this.active) return;
      this.hadError = true;
      this.callbacks.onError?.('Live WebSocket connection failed');
    };

    ws.onclose = () => {
      if (!this.active) return;
      this.active = false;
      this.teardownAudio();
      if (!this.hadError) {
        this.callbacks.onState?.('closed');
      }
    };

    // Wait briefly for socket open before starting microphone
    await new Promise<void>((resolve, reject) => {
      const timer = window.setTimeout(() => reject(new Error('Live bridge timed out')), 4500);
      ws.addEventListener(
        'open',
        () => {
          window.clearTimeout(timer);
          resolve();
        },
        { once: true }
      );
      ws.addEventListener(
        'error',
        () => {
          window.clearTimeout(timer);
          reject(new Error('Could not open Live audio bridge'));
        },
        { once: true }
      );
    });

    if (!this.active) return;

    if (initialPrompt?.trim()) {
      this.sendText(initialPrompt.trim());
    }

    // Start off-main-thread AudioWorklet microphone capture (NOT connected to ctx.destination!)
    const stream = await navigator.mediaDevices.getUserMedia({
      audio: {
        echoCancellation: true,
        noiseSuppression: true,
        autoGainControl: true,
      },
      video: false,
    });
    if (!this.active) {
      stream.getTracks().forEach((t) => t.stop());
      return;
    }

    const ctx = new AudioContext();
    await ctx.audioWorklet.addModule('/pcm-worklet.js');
    if (!this.active) {
      stream.getTracks().forEach((t) => t.stop());
      void ctx.close().catch(() => {});
      return;
    }

    const src = ctx.createMediaStreamSource(stream);
    const worklet = new AudioWorkletNode(ctx, 'koko-mic-processor', {
      numberOfInputs: 1,
      numberOfOutputs: 0,
    });

    worklet.port.onmessage = (ev) => {
      if (!this.active) return;
      const data = ev.data as {
        pcm?: ArrayBuffer;
        rms?: number;
        noiseFloor?: number;
        snr?: number;
        zcr?: number;
        level?: number;
      };
      const lvl = data.level ?? 0;
      this.callbacks.onMicLevel?.(lvl);
      if (this.muted || !data.pcm) return;

      const rms = data.rms ?? 0;
      const noiseFloor = data.noiseFloor ?? 0.008;
      const zcr = data.zcr ?? 0.1;
      const zcrOk = zcr >= 0.012 && zcr <= 0.42;
      const socketOpen = Boolean(this.ws && this.ws.readyState === WebSocket.OPEN);
      const now = performance.now();

      // Echo-aware instant local barge-in when Koko is speaking!
      if (this.player.isPlaying) {
        const bargeThresh = Math.max(0.030, noiseFloor * 3.6, 0.022 + this.player.lastLevel * 0.14);
        if (zcrOk && rms > bargeThresh) {
          this.bargeInFrames += 1;
          if (this.bargeInFrames >= 2) {
            this.bargeInFrames = 0;
            this.player.interrupt();
            this.suppressStaleAudioUntil = now + 900;
            this.suppressedTurnId = this.activeModelTurnId;
            this.callbacks.onSpeakerLevel?.(0);
            this.callbacks.onInterrupted?.(this.activeModelTurnId ?? undefined);
            this.inSpeech = true;
            this.lastSpeechAt = now;
            if (socketOpen && this.preRoll.length > 0) {
              for (const buf of this.preRoll) {
                this.ws!.send(buf);
              }
              this.preRoll = [];
            }
            if (socketOpen) {
              this.ws!.send(data.pcm);
            }
            return;
          }
        } else {
          this.bargeInFrames = 0;
        }
        // Keep short pre-roll so first syllable of barge-in is never lost
        this.preRoll.push(data.pcm);
        if (this.preRoll.length > 4) {
          this.preRoll.shift();
        }
        return;
      }

      this.bargeInFrames = 0;
      // Adaptive SNR VAD with hysteresis (rejects steady fan/AC/keyboard noise)
      const openThresh = Math.max(0.012, noiseFloor * 2.35);
      const holdThresh = Math.max(0.009, noiseFloor * 1.65);
      const speakingNow = this.inSpeech
        ? rms > holdThresh && zcr <= 0.48
        : zcrOk && rms > openThresh;

      if (speakingNow) {
        this.lastSpeechAt = now;
        if (!this.inSpeech) {
          this.inSpeech = true;
          if (socketOpen && this.preRoll.length > 0) {
            for (const buf of this.preRoll) {
              this.ws!.send(buf);
            }
            this.preRoll = [];
          }
        }
        if (socketOpen) {
          this.ws!.send(data.pcm);
        }
      } else if (this.inSpeech) {
        const sinceSpeech = now - this.lastSpeechAt;
        if (sinceSpeech <= 520) {
          if (socketOpen) {
            this.ws!.send(data.pcm);
          }
        } else if (sinceSpeech <= 1400) {
          // Send clean zeroed PCM so server-side VAD detects end-of-turn cleanly without room noise
          if (socketOpen) {
            this.ws!.send(new ArrayBuffer(data.pcm.byteLength));
          }
        } else {
          this.inSpeech = false;
          this.lastSilenceKeepaliveAt = now;
          this.preRoll = [];
        }
      } else {
        this.preRoll.push(data.pcm);
        if (this.preRoll.length > 4) {
          this.preRoll.shift();
        }
        // Keep upstream Live session warm with a silent frame every 2s
        if (socketOpen && now - this.lastSilenceKeepaliveAt >= 2000) {
          this.lastSilenceKeepaliveAt = now;
          this.ws!.send(new ArrayBuffer(data.pcm.byteLength));
        }
      }
    };

    src.connect(worklet);

    this.stream = stream;
    this.ctx = ctx;
    this.src = src;
    this.worklet = worklet;
  }

  sendText(text: string) {
    if (this.ws && this.ws.readyState === WebSocket.OPEN && text.trim()) {
      if (this.player.isPlaying) {
        this.player.interrupt();
        this.suppressStaleAudioUntil = performance.now() + 650;
        this.suppressedTurnId = this.activeModelTurnId;
        this.callbacks.onSpeakerLevel?.(0);
        this.callbacks.onInterrupted?.(this.activeModelTurnId ?? undefined);
      }
      this.inSpeech = false;
      this.preRoll = [];
      this.bargeInFrames = 0;
      this.ws.send(JSON.stringify({ type: 'text', text: text.trim() }));
    }
  }

  sendScreenNow(prompt?: string) {
    if (this.ws && this.ws.readyState === WebSocket.OPEN) {
      this.ws.send(JSON.stringify({ type: 'screen_now', prompt: prompt ?? '' }));
    }
  }

  private teardownAudio() {
    try {
      this.worklet?.disconnect();
      this.src?.disconnect();
      this.stream?.getTracks().forEach((t) => t.stop());
      void this.ctx?.close();
    } catch {
      // ignore teardown errors
    }
    this.worklet = null;
    this.src = null;
    this.stream = null;
    this.ctx = null;
    this.player.close();
  }

  stop() {
    if (!this.active && !this.ws) return;
    this.active = false;
    const ws = this.ws;
    this.ws = null;
    try {
      if (ws && ws.readyState === WebSocket.OPEN) {
        ws.send(JSON.stringify({ type: 'stop' }));
      }
      ws?.close();
    } catch {
      // ignore
    }
    this.teardownAudio();
    this.callbacks.onMicLevel?.(0);
    this.callbacks.onSpeakerLevel?.(0);
  }
}

/**
 * Optional continuous duplex voice fallback when user explicitly selects Antigravity CLI (`agy`)
 * without a Gemini API key.
 */
export class FreeVoiceEngine {
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  private rec: any = null;
  private active = false;
  private muted = false;
  private speaking = false;
  private lastSpokenNorm = '';
  private spokenEndedAt = 0;
  private pendingInterim = '';
  private lastCommittedNorm = '';
  private lastCommittedAt = 0;
  private endpointTimer: number | null = null;
  private pulseTimer: number | null = null;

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
    return words.filter((w) => spokenSet.has(w)).length / words.length >= 0.55;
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

  start(
    onInterim: (text: string) => void,
    onFinal: (text: string) => void,
    _onLevel: (lvl: number) => void,
    onError: (msg: string) => void,
    onBargeIn?: () => void
  ): boolean {
    const w = window as unknown as Record<string, unknown>;
    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    const Ctor = (w.SpeechRecognition || w.webkitSpeechRecognition) as any;
    if (!Ctor) {
      onError('Voice dictation unavailable — switch to Gemini API for Live 1');
      return false;
    }
    this.stop();
    this.active = true;

    const rec = new Ctor();
    rec.continuous = true;
    rec.interimResults = true;
    rec.lang = 'en-US';

    const commit = (raw: string) => {
      this.clearEndpointTimer();
      const cleaned = raw.trim();
      if (!cleaned || this.looksLikeSelfEcho(cleaned)) return;
      const norm = FreeVoiceEngine.normalize(cleaned);
      const now = performance.now();
      if (norm === this.lastCommittedNorm && now - this.lastCommittedAt < 2800) return;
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
        if (this.speaking && trimmedInterim.split(/\s+/).length >= 2) {
          this.interruptSpeech();
          onBargeIn?.();
        }
        this.pendingInterim = trimmedInterim;
        onInterim(trimmedInterim);
        this.clearEndpointTimer();
        this.endpointTimer = window.setTimeout(() => {
          if (this.active && !this.muted && this.pendingInterim) {
            commit(this.pendingInterim);
          }
        }, 850);
      }
      if (finalText.trim()) commit(finalText.trim());
    };

    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    rec.onerror = (ev: any) => {
      const code = String(ev?.error || 'mic-error');
      if (code === 'no-speech' || code === 'aborted' || code === 'network') return;
      onError(`Voice error: ${code}`);
    };

    rec.onend = () => {
      if (this.active && !this.muted) this.restartSoon();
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
