/**
 * Binary WebSocket client for renhe-im /ws endpoint.
 * - Authenticates via single-use 30s ticket (`POST /api/auth/ws-ticket`)
 * - Encodes/decodes frames using zero-protoc `proto.ts`
 * - Sends `PING` every 30s
 * - Reconnects with exponential backoff and handles visibility/online wakeups
 * - Correlates `SEND_MSG` -> `SEND_ACK` by `req_id`
 */

import { decodeFrame, encodeFrame, type Frame, type SendAckResp, type SendMsgReq } from './proto.ts';
import type { ConnectionStatus } from './types.ts';

export const WS_PING_INTERVAL_MS = 30_000;
const SEND_ACK_TIMEOUT_MS = 10_000;
const BACKOFF_STEPS_MS = [1000, 2000, 4000, 8000, 15_000, 30_000];

export function computeBackoffDelay(attempt: number, jitter = Math.random()): number {
  const idx = Math.min(Math.max(0, attempt), BACKOFF_STEPS_MS.length - 1);
  const base = BACKOFF_STEPS_MS[idx]!;
  return Math.round(base * (0.85 + jitter * 0.3));
}

export function buildWsUrl(baseUrl: string, ticket: string): string {
  const trimmed = baseUrl.trim().replace(/\/+$/, '');
  const origin =
    trimmed || (typeof window !== 'undefined' ? window.location.origin : 'http://127.0.0.1:8080');
  const wsOrigin = origin.replace(/^http:/i, 'ws:').replace(/^https:/i, 'wss:');
  return `${wsOrigin}/ws?ticket=${encodeURIComponent(ticket)}`;
}

export interface WsClientOptions {
  baseUrl?: string;
  getTicket: () => Promise<string>;
  onStatus: (status: ConnectionStatus) => void;
  onFrame: (frame: Frame) => void;
  onKick: (reason: string, message: string) => void;
  onConnected?: () => void;
}

interface PendingAck {
  resolve: (ack: SendAckResp) => void;
  reject: (err: Error) => void;
  timer: ReturnType<typeof setTimeout>;
}

export class RenheWsClient {
  private readonly opts: WsClientOptions;
  private socket: WebSocket | null = null;
  private status: ConnectionStatus = 'offline';
  private closed = false;
  private connecting = false;
  private attempt = 0;
  private nextReqId = 1;
  private pingTimer: ReturnType<typeof setInterval> | null = null;
  private reconnectTimer: ReturnType<typeof setTimeout> | null = null;
  private pendingAcks = new Map<number, PendingAck>();
  private cleanupListeners: Array<() => void> = [];

  constructor(opts: WsClientOptions) {
    this.opts = opts;
    this.bindLifecycleListeners();
  }

  private setStatus(next: ConnectionStatus): void {
    if (this.status === next) return;
    this.status = next;
    this.opts.onStatus(next);
  }

  get currentStatus(): ConnectionStatus {
    return this.status;
  }

  get isOpen(): boolean {
    return this.socket !== null && this.socket.readyState === WebSocket.OPEN;
  }

  start(): void {
    this.closed = false;
    void this.connect();
  }

  reconnectNow(): void {
    if (this.closed) return;
    this.attempt = 0;
    this.clearReconnectTimer();
    if (this.isOpen) return;
    if (this.connecting) return;
    void this.connect();
  }

  close(): void {
    this.closed = true;
    this.clearPingTimer();
    this.clearReconnectTimer();
    this.rejectAllPending(new Error('WebSocket closed'));
    for (const fn of this.cleanupListeners) fn();
    this.cleanupListeners = [];
    if (this.socket) {
      try {
        this.socket.onopen = null;
        this.socket.onmessage = null;
        this.socket.onclose = null;
        this.socket.onerror = null;
        this.socket.close();
      } catch {
        // Ignore close errors.
      }
      this.socket = null;
    }
    this.setStatus('offline');
  }

  private bindLifecycleListeners(): void {
    if (typeof window === 'undefined' || typeof document === 'undefined') return;

    const onOnline = () => {
      if (!this.closed && !this.isOpen) {
        this.reconnectNow();
      }
    };
    const onOffline = () => {
      if (!this.closed) {
        this.setStatus('offline');
      }
    };
    const onVisibility = () => {
      if (!this.closed && document.visibilityState === 'visible') {
        if (!this.isOpen) {
          this.reconnectNow();
        } else {
          this.sendRaw({ req_id: this.allocReqId(), payload: { kind: 'ping' } });
        }
      }
    };

    window.addEventListener('online', onOnline);
    window.addEventListener('offline', onOffline);
    document.addEventListener('visibilitychange', onVisibility);
    this.cleanupListeners.push(() => {
      window.removeEventListener('online', onOnline);
      window.removeEventListener('offline', onOffline);
      document.removeEventListener('visibilitychange', onVisibility);
    });
  }

  private allocReqId(): number {
    const id = this.nextReqId;
    this.nextReqId = (this.nextReqId + 1) & 0xffff_ffff;
    if (this.nextReqId === 0) this.nextReqId = 1;
    return id;
  }

  private clearPingTimer(): void {
    if (this.pingTimer !== null) {
      clearInterval(this.pingTimer);
      this.pingTimer = null;
    }
  }

  private clearReconnectTimer(): void {
    if (this.reconnectTimer !== null) {
      clearTimeout(this.reconnectTimer);
      this.reconnectTimer = null;
    }
  }

  private rejectAllPending(err: Error): void {
    for (const [id, entry] of this.pendingAcks.entries()) {
      clearTimeout(entry.timer);
      entry.reject(err);
      this.pendingAcks.delete(id);
    }
  }

  private scheduleReconnect(): void {
    if (this.closed) return;
    if (typeof navigator !== 'undefined' && navigator.onLine === false) {
      this.setStatus('offline');
      return;
    }
    this.setStatus('reconnecting');
    this.clearReconnectTimer();
    const delay = computeBackoffDelay(this.attempt);
    this.attempt += 1;
    this.reconnectTimer = setTimeout(() => {
      this.reconnectTimer = null;
      void this.connect();
    }, delay);
  }

  private async connect(): Promise<void> {
    if (this.closed || this.connecting || this.isOpen) return;
    this.connecting = true;
    this.setStatus(this.attempt === 0 ? 'connecting' : 'reconnecting');

    let ticket: string;
    try {
      ticket = await this.opts.getTicket();
    } catch {
      this.connecting = false;
      this.scheduleReconnect();
      return;
    }

    if (this.closed) {
      this.connecting = false;
      return;
    }

    const url = buildWsUrl(this.opts.baseUrl ?? '', ticket);
    let sock: WebSocket;
    try {
      sock = new WebSocket(url);
      sock.binaryType = 'arraybuffer';
    } catch {
      this.connecting = false;
      this.scheduleReconnect();
      return;
    }

    this.socket = sock;

    sock.onopen = () => {
      if (this.socket !== sock || this.closed) return;
      this.connecting = false;
      this.attempt = 0;
      this.setStatus('online');
      this.clearPingTimer();
      this.pingTimer = setInterval(() => {
        if (this.isOpen) {
          this.sendRaw({ req_id: this.allocReqId(), payload: { kind: 'ping' } });
        }
      }, WS_PING_INTERVAL_MS);
      this.opts.onConnected?.();
    };

    sock.onmessage = (event) => {
      if (this.socket !== sock || this.closed) return;
      if (!(event.data instanceof ArrayBuffer)) return;
      let frame: Frame;
      try {
        frame = decodeFrame(new Uint8Array(event.data));
      } catch {
        return;
      }

      if (frame.payload.kind === 'pong') return;

      if (frame.payload.kind === 'kick_or_reset') {
        const { reason, message } = frame.payload.data;
        this.opts.onKick(reason, message);
        if (reason === 'device_revoked') {
          this.close();
        }
        return;
      }

      if (frame.payload.kind === 'send_ack') {
        const pending = this.pendingAcks.get(frame.req_id);
        if (pending) {
          clearTimeout(pending.timer);
          this.pendingAcks.delete(frame.req_id);
          pending.resolve(frame.payload.data);
        }
      }

      this.opts.onFrame(frame);
    };

    sock.onerror = () => {
      // onclose will always fire next and drive reconnect.
    };

    sock.onclose = () => {
      if (this.socket !== sock) return;
      this.socket = null;
      this.connecting = false;
      this.clearPingTimer();
      this.rejectAllPending(new Error('connection lost'));
      if (!this.closed) {
        this.scheduleReconnect();
      }
    };
  }

  private sendRaw(frame: Frame): boolean {
    if (!this.isOpen || !this.socket) return false;
    try {
      const encoded = encodeFrame(frame);
      this.socket.send(encoded);
      return true;
    } catch {
      return false;
    }
  }

  sendMsg(req: SendMsgReq): Promise<SendAckResp> {
    if (!this.isOpen) {
      return Promise.reject(new Error('WebSocket is offline'));
    }
    const reqId = this.allocReqId();
    return new Promise<SendAckResp>((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pendingAcks.delete(reqId);
        reject(new Error('SEND_ACK timeout'));
      }, SEND_ACK_TIMEOUT_MS);

      this.pendingAcks.set(reqId, { resolve, reject, timer });
      const sent = this.sendRaw({
        req_id: reqId,
        payload: { kind: 'send_msg', data: req },
      });
      if (!sent) {
        clearTimeout(timer);
        this.pendingAcks.delete(reqId);
        reject(new Error('failed to send binary frame'));
      }
    });
  }

  sendReadReceipt(convId: string, lastReadSeq: number): boolean {
    return this.sendRaw({
      req_id: 0,
      payload: {
        kind: 'read_receipt',
        data: { conv_id: convId, user_id: '', last_read_seq: lastReadSeq },
      },
    });
  }

  sendTyping(convId: string, isTyping: boolean): boolean {
    return this.sendRaw({
      req_id: 0,
      payload: {
        kind: 'typing',
        data: { conv_id: convId, user_id: '', is_typing: isTyping },
      },
    });
  }
}
