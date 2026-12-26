import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

export interface BridgeConfig {
  url: string;
  token: string;
  tokenPath: string;
}

export function defaultTokenPath(): string {
  if (process.platform === 'win32') {
    const localAppData = process.env.LOCALAPPDATA || path.join(os.homedir(), 'AppData', 'Local');
    return path.join(localAppData, 'koko', 'bridge.token');
  }
  const xdg = process.env.XDG_DATA_HOME || path.join(os.homedir(), '.local', 'share');
  return path.join(xdg, 'koko', 'bridge.token');
}

export function loadBridgeConfig(): BridgeConfig {
  const url = (process.env.KOKO_BRIDGE_URL || 'http://127.0.0.1:47821').replace(/\/+$/, '');
  const tokenPath = process.env.KOKO_BRIDGE_TOKEN_FILE || defaultTokenPath();
  let token = (process.env.KOKO_BRIDGE_TOKEN || '').trim();
  if (!token && fs.existsSync(tokenPath)) {
    token = fs.readFileSync(tokenPath, 'utf8').trim();
  }
  return { url, token, tokenPath };
}

export class KokoBridgeError extends Error {
  constructor(message: string, public readonly status?: number) {
    super(message);
    this.name = 'KokoBridgeError';
  }
}

export class KokoClient {
  private readonly cfg: BridgeConfig;

  constructor(cfg?: BridgeConfig) {
    this.cfg = cfg ?? loadBridgeConfig();
  }

  private resolveToken(): string {
    if (this.cfg.token) return this.cfg.token;
    if (fs.existsSync(this.cfg.tokenPath)) {
      const fresh = fs.readFileSync(this.cfg.tokenPath, 'utf8').trim();
      if (fresh) {
        this.cfg.token = fresh;
        return fresh;
      }
    }
    throw new KokoBridgeError(
      `Koko bridge token not found at ${this.cfg.tokenPath}. Launch koko.exe first or set KOKO_BRIDGE_TOKEN.`
    );
  }

  async request<T = Record<string, unknown>>(
    method: 'GET' | 'POST',
    route: string,
    body?: unknown
  ): Promise<T> {
    const token = this.resolveToken();
    let res: Response;
    try {
      res = await fetch(`${this.cfg.url}${route}`, {
        method,
        headers: {
          Authorization: `Bearer ${token}`,
          ...(body !== undefined ? { 'Content-Type': 'application/json' } : {}),
        },
        body: body !== undefined ? JSON.stringify(body) : undefined,
        signal: AbortSignal.timeout(15_000),
      });
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      throw new KokoBridgeError(
        `Cannot reach Koko desktop bridge at ${this.cfg.url}. Is koko.exe running? (${msg})`
      );
    }

    const text = await res.text();
    let data: Record<string, unknown> = {};
    if (text) {
      try {
        data = JSON.parse(text) as Record<string, unknown>;
      } catch {
        data = { raw: text.slice(0, 300) };
      }
    }

    if (!res.ok) {
      const reason = typeof data.error === 'string' ? data.error : `HTTP ${res.status}`;
      if (res.status === 401) {
        throw new KokoBridgeError(`Bridge auth failed (401): ${reason}`, 401);
      }
      if (res.status === 403) {
        throw new KokoBridgeError(`Blocked by Koko safety lock (403): ${reason}`, 403);
      }
      throw new KokoBridgeError(reason, res.status);
    }

    return data as T;
  }
}
