/**
 * Zero-protoc binary frame & Protobuf v3 wire codec for renhe-im v1.
 * Mirrors proto/renhe.proto and crates/renhe-proto/src/lib.rs byte-for-byte.
 *
 * Frame envelope: [1B version=0x01][1B cmd_id][4B req_id big-endian][protobuf payload]
 */

export const PROTOCOL_VERSION = 0x01;
export const FRAME_HEADER_LEN = 6;
export const MAX_FRAME_SIZE = 64 * 1024;

export const CommandId = {
  Ping: 0x00,
  Pong: 0x01,
  SendMsg: 0x10,
  SendAck: 0x11,
  SyncEvent: 0x20,
  ReadReceipt: 0x21,
  Typing: 0x22,
  Presence: 0x23,
  RecallNotify: 0x30,
  KickOrReset: 0x31,
} as const;

export type CommandIdValue = (typeof CommandId)[keyof typeof CommandId];

export const CommandName: Record<CommandIdValue, string> = {
  [CommandId.Ping]: 'PING',
  [CommandId.Pong]: 'PONG',
  [CommandId.SendMsg]: 'SEND_MSG',
  [CommandId.SendAck]: 'SEND_ACK',
  [CommandId.SyncEvent]: 'SYNC_EVENT',
  [CommandId.ReadReceipt]: 'READ_RECEIPT',
  [CommandId.Typing]: 'TYPING',
  [CommandId.Presence]: 'PRESENCE',
  [CommandId.RecallNotify]: 'RECALL_NOTIFY',
  [CommandId.KickOrReset]: 'KICK_OR_RESET',
};

const VALID_CMD_IDS = new Set<number>(Object.values(CommandId));

export class ProtoError extends Error {
  readonly code: string;

  constructor(code: string, message: string) {
    super(message);
    this.name = 'ProtoError';
    this.code = code;
  }
}

// ---------------------------------------------------------------------------
// Canonical message interfaces
// ---------------------------------------------------------------------------

export interface MessageProto {
  id: string;
  conv_id: string;
  conv_seq: number;
  sender_id: string;
  client_msg_id: string;
  msg_type: string;
  content: string;
  media_sha256: string;
  media_meta_json: string;
  reply_to_id: string;
  reply_snapshot_json: string;
  cipher_suite: number;
  recalled_at: number;
  recalled_by: string;
  created_at: number;
}

export interface SendMsgReq {
  conv_id: string;
  client_msg_id: string;
  msg_type: string;
  content: string;
  media_sha256: string;
  media_meta_json: string;
  reply_to_id: string;
}

export interface SendAckResp {
  client_msg_id: string;
  msg_id: string;
  conv_id: string;
  conv_seq: number;
  user_sync_seq: number;
  created_at: number;
  duplicate: boolean;
  error_code: string;
  error_message: string;
}

export interface SyncEventPush {
  user_sync_seq: number;
  event_type: string;
  conv_id: string;
  msg?: MessageProto;
  payload_json: string;
  created_at: number;
}

export interface ReadReceiptFrame {
  conv_id: string;
  user_id: string;
  last_read_seq: number;
}

export interface TypingFrame {
  conv_id: string;
  user_id: string;
  is_typing: boolean;
}

export interface PresenceFrame {
  user_id: string;
  online: boolean;
  last_seen_at: number;
}

export interface RecallNotifyFrame {
  conv_id: string;
  msg_id: string;
  conv_seq: number;
  recalled_by: string;
  recalled_at: number;
}

export interface KickOrResetFrame {
  reason: string;
  message: string;
}

export type FramePayload =
  | { kind: 'ping' }
  | { kind: 'pong' }
  | { kind: 'send_msg'; data: SendMsgReq }
  | { kind: 'send_ack'; data: SendAckResp }
  | { kind: 'sync_event'; data: SyncEventPush }
  | { kind: 'read_receipt'; data: ReadReceiptFrame }
  | { kind: 'typing'; data: TypingFrame }
  | { kind: 'presence'; data: PresenceFrame }
  | { kind: 'recall_notify'; data: RecallNotifyFrame }
  | { kind: 'kick_or_reset'; data: KickOrResetFrame };

export interface Frame {
  req_id: number;
  payload: FramePayload;
}

// ---------------------------------------------------------------------------
// Minimal Protobuf v3 wire writer / reader
// ---------------------------------------------------------------------------

const textEncoder = new TextEncoder();
const textDecoder = new TextDecoder('utf-8', { fatal: true });

const WIRE_VARINT = 0;
const WIRE_FIXED64 = 1;
const WIRE_BYTES = 2;
const WIRE_FIXED32 = 5;

const MASK_64 = (1n << 64n) - 1n;

class WireWriter {
  private bytes: number[] = [];

  writeVarint(value: bigint): void {
    let v = value & MASK_64;
    while (v >= 0x80n) {
      this.bytes.push(Number((v & 0x7fn) | 0x80n));
      v >>= 7n;
    }
    this.bytes.push(Number(v));
  }

  writeTag(fieldNo: number, wireType: number): void {
    this.writeVarint(BigInt((fieldNo << 3) | wireType));
  }

  writeString(fieldNo: number, value: string): void {
    if (!value) return;
    const encoded = textEncoder.encode(value);
    this.writeTag(fieldNo, WIRE_BYTES);
    this.writeVarint(BigInt(encoded.length));
    for (let i = 0; i < encoded.length; i += 1) {
      this.bytes.push(encoded[i]!);
    }
  }

  writeUint64(fieldNo: number, value: number): void {
    if (value === 0) return;
    if (!Number.isInteger(value) || value < 0) {
      throw new ProtoError('encode_error', `invalid uint64 value for field ${fieldNo}: ${value}`);
    }
    this.writeTag(fieldNo, WIRE_VARINT);
    this.writeVarint(BigInt(value));
  }

  writeInt64(fieldNo: number, value: number): void {
    if (value === 0) return;
    if (!Number.isInteger(value)) {
      throw new ProtoError('encode_error', `invalid int64 value for field ${fieldNo}: ${value}`);
    }
    this.writeTag(fieldNo, WIRE_VARINT);
    this.writeVarint(BigInt(value));
  }

  writeUint32(fieldNo: number, value: number): void {
    if (value === 0) return;
    if (!Number.isInteger(value) || value < 0 || value > 0xffff_ffff) {
      throw new ProtoError('encode_error', `invalid uint32 value for field ${fieldNo}: ${value}`);
    }
    this.writeTag(fieldNo, WIRE_VARINT);
    this.writeVarint(BigInt(value));
  }

  writeBool(fieldNo: number, value: boolean): void {
    if (!value) return;
    this.writeTag(fieldNo, WIRE_VARINT);
    this.bytes.push(1);
  }

  writeMessage(fieldNo: number, encodeFn: (w: WireWriter) => void): void {
    const sub = new WireWriter();
    encodeFn(sub);
    const subBytes = sub.finish();
    this.writeTag(fieldNo, WIRE_BYTES);
    this.writeVarint(BigInt(subBytes.length));
    for (let i = 0; i < subBytes.length; i += 1) {
      this.bytes.push(subBytes[i]!);
    }
  }

  finish(): Uint8Array {
    return Uint8Array.from(this.bytes);
  }
}

class WireReader {
  private readonly buf: Uint8Array;
  private readonly end: number;
  private pos: number;

  constructor(buf: Uint8Array, start = 0, end = buf.length) {
    this.buf = buf;
    this.pos = start;
    this.end = end;
  }

  get done(): boolean {
    return this.pos >= this.end;
  }

  readVarint(): bigint {
    let result = 0n;
    let shift = 0n;
    while (this.pos < this.end) {
      if (shift >= 70n) {
        throw new ProtoError('decode_error', 'varint overflow');
      }
      const byte = BigInt(this.buf[this.pos]!);
      this.pos += 1;
      result |= (byte & 0x7fn) << shift;
      if ((byte & 0x80n) === 0n) {
        return result & MASK_64;
      }
      shift += 7n;
    }
    throw new ProtoError('decode_error', 'truncated varint');
  }

  readTag(): { fieldNo: number; wireType: number } {
    const tag = this.readVarint();
    const fieldNo = Number(tag >> 3n);
    const wireType = Number(tag & 0x7n);
    if (fieldNo <= 0) {
      throw new ProtoError('decode_error', `invalid field number: ${fieldNo}`);
    }
    return { fieldNo, wireType };
  }

  readBytes(): Uint8Array {
    const len = Number(this.readVarint());
    if (!Number.isSafeInteger(len) || len < 0 || this.pos + len > this.end) {
      throw new ProtoError('decode_error', 'truncated length-delimited field');
    }
    const slice = this.buf.subarray(this.pos, this.pos + len);
    this.pos += len;
    return slice;
  }

  readString(wireType: number): string {
    this.expectWireType(wireType, WIRE_BYTES);
    const bytes = this.readBytes();
    try {
      return textDecoder.decode(bytes);
    } catch {
      throw new ProtoError('decode_error', 'invalid UTF-8 in string field');
    }
  }

  readUint64(wireType: number): number {
    this.expectWireType(wireType, WIRE_VARINT);
    const val = this.readVarint();
    if (val > BigInt(Number.MAX_SAFE_INTEGER)) {
      throw new ProtoError('decode_error', `uint64 exceeds safe JS integer: ${val}`);
    }
    return Number(val);
  }

  readInt64(wireType: number): number {
    this.expectWireType(wireType, WIRE_VARINT);
    const raw = this.readVarint();
    const signed = BigInt.asIntN(64, raw);
    if (signed > BigInt(Number.MAX_SAFE_INTEGER) || signed < BigInt(Number.MIN_SAFE_INTEGER)) {
      throw new ProtoError('decode_error', `int64 exceeds safe JS integer: ${signed}`);
    }
    return Number(signed);
  }

  readUint32(wireType: number): number {
    this.expectWireType(wireType, WIRE_VARINT);
    const val = this.readVarint();
    if (val > 0xffff_ffffn) {
      throw new ProtoError('decode_error', `uint32 overflow: ${val}`);
    }
    return Number(val);
  }

  readBool(wireType: number): boolean {
    this.expectWireType(wireType, WIRE_VARINT);
    return this.readVarint() !== 0n;
  }

  skipField(wireType: number): void {
    switch (wireType) {
      case WIRE_VARINT:
        this.readVarint();
        return;
      case WIRE_FIXED64:
        if (this.pos + 8 > this.end) {
          throw new ProtoError('decode_error', 'truncated fixed64');
        }
        this.pos += 8;
        return;
      case WIRE_BYTES:
        this.readBytes();
        return;
      case WIRE_FIXED32:
        if (this.pos + 4 > this.end) {
          throw new ProtoError('decode_error', 'truncated fixed32');
        }
        this.pos += 4;
        return;
      default:
        throw new ProtoError('decode_error', `unsupported wire type: ${wireType}`);
    }
  }

  private expectWireType(actual: number, expected: number): void {
    if (actual !== expected) {
      throw new ProtoError('decode_error', `wire type mismatch: expected ${expected}, got ${actual}`);
    }
  }
}

// ---------------------------------------------------------------------------
// Per-message encoders & decoders
// ---------------------------------------------------------------------------

function encodeMessageProto(w: WireWriter, m: MessageProto): void {
  w.writeString(1, m.id);
  w.writeString(2, m.conv_id);
  w.writeUint64(3, m.conv_seq);
  w.writeString(4, m.sender_id);
  w.writeString(5, m.client_msg_id);
  w.writeString(6, m.msg_type);
  w.writeString(7, m.content);
  w.writeString(8, m.media_sha256);
  w.writeString(9, m.media_meta_json);
  w.writeString(10, m.reply_to_id);
  w.writeString(11, m.reply_snapshot_json);
  w.writeUint32(12, m.cipher_suite);
  w.writeInt64(13, m.recalled_at);
  w.writeString(14, m.recalled_by);
  w.writeInt64(15, m.created_at);
}

function decodeMessageProto(buf: Uint8Array): MessageProto {
  const r = new WireReader(buf);
  const out: MessageProto = {
    id: '',
    conv_id: '',
    conv_seq: 0,
    sender_id: '',
    client_msg_id: '',
    msg_type: '',
    content: '',
    media_sha256: '',
    media_meta_json: '',
    reply_to_id: '',
    reply_snapshot_json: '',
    cipher_suite: 0,
    recalled_at: 0,
    recalled_by: '',
    created_at: 0,
  };
  while (!r.done) {
    const { fieldNo, wireType } = r.readTag();
    switch (fieldNo) {
      case 1: out.id = r.readString(wireType); break;
      case 2: out.conv_id = r.readString(wireType); break;
      case 3: out.conv_seq = r.readUint64(wireType); break;
      case 4: out.sender_id = r.readString(wireType); break;
      case 5: out.client_msg_id = r.readString(wireType); break;
      case 6: out.msg_type = r.readString(wireType); break;
      case 7: out.content = r.readString(wireType); break;
      case 8: out.media_sha256 = r.readString(wireType); break;
      case 9: out.media_meta_json = r.readString(wireType); break;
      case 10: out.reply_to_id = r.readString(wireType); break;
      case 11: out.reply_snapshot_json = r.readString(wireType); break;
      case 12: out.cipher_suite = r.readUint32(wireType); break;
      case 13: out.recalled_at = r.readInt64(wireType); break;
      case 14: out.recalled_by = r.readString(wireType); break;
      case 15: out.created_at = r.readInt64(wireType); break;
      default: r.skipField(wireType);
    }
  }
  return out;
}

function encodeSendMsgReq(w: WireWriter, m: SendMsgReq): void {
  w.writeString(1, m.conv_id);
  w.writeString(2, m.client_msg_id);
  w.writeString(3, m.msg_type);
  w.writeString(4, m.content);
  w.writeString(5, m.media_sha256);
  w.writeString(6, m.media_meta_json);
  w.writeString(7, m.reply_to_id);
}

function decodeSendMsgReq(buf: Uint8Array): SendMsgReq {
  const r = new WireReader(buf);
  const out: SendMsgReq = {
    conv_id: '',
    client_msg_id: '',
    msg_type: '',
    content: '',
    media_sha256: '',
    media_meta_json: '',
    reply_to_id: '',
  };
  while (!r.done) {
    const { fieldNo, wireType } = r.readTag();
    switch (fieldNo) {
      case 1: out.conv_id = r.readString(wireType); break;
      case 2: out.client_msg_id = r.readString(wireType); break;
      case 3: out.msg_type = r.readString(wireType); break;
      case 4: out.content = r.readString(wireType); break;
      case 5: out.media_sha256 = r.readString(wireType); break;
      case 6: out.media_meta_json = r.readString(wireType); break;
      case 7: out.reply_to_id = r.readString(wireType); break;
      default: r.skipField(wireType);
    }
  }
  return out;
}

function encodeSendAckResp(w: WireWriter, m: SendAckResp): void {
  w.writeString(1, m.client_msg_id);
  w.writeString(2, m.msg_id);
  w.writeString(3, m.conv_id);
  w.writeUint64(4, m.conv_seq);
  w.writeUint64(5, m.user_sync_seq);
  w.writeInt64(6, m.created_at);
  w.writeBool(7, m.duplicate);
  w.writeString(8, m.error_code);
  w.writeString(9, m.error_message);
}

function decodeSendAckResp(buf: Uint8Array): SendAckResp {
  const r = new WireReader(buf);
  const out: SendAckResp = {
    client_msg_id: '',
    msg_id: '',
    conv_id: '',
    conv_seq: 0,
    user_sync_seq: 0,
    created_at: 0,
    duplicate: false,
    error_code: '',
    error_message: '',
  };
  while (!r.done) {
    const { fieldNo, wireType } = r.readTag();
    switch (fieldNo) {
      case 1: out.client_msg_id = r.readString(wireType); break;
      case 2: out.msg_id = r.readString(wireType); break;
      case 3: out.conv_id = r.readString(wireType); break;
      case 4: out.conv_seq = r.readUint64(wireType); break;
      case 5: out.user_sync_seq = r.readUint64(wireType); break;
      case 6: out.created_at = r.readInt64(wireType); break;
      case 7: out.duplicate = r.readBool(wireType); break;
      case 8: out.error_code = r.readString(wireType); break;
      case 9: out.error_message = r.readString(wireType); break;
      default: r.skipField(wireType);
    }
  }
  return out;
}

function encodeSyncEventPush(w: WireWriter, m: SyncEventPush): void {
  w.writeUint64(1, m.user_sync_seq);
  w.writeString(2, m.event_type);
  w.writeString(3, m.conv_id);
  if (m.msg !== undefined) {
    w.writeMessage(4, (sub) => encodeMessageProto(sub, m.msg!));
  }
  w.writeString(5, m.payload_json);
  w.writeInt64(6, m.created_at);
}

function decodeSyncEventPush(buf: Uint8Array): SyncEventPush {
  const r = new WireReader(buf);
  const out: SyncEventPush = {
    user_sync_seq: 0,
    event_type: '',
    conv_id: '',
    payload_json: '',
    created_at: 0,
  };
  while (!r.done) {
    const { fieldNo, wireType } = r.readTag();
    switch (fieldNo) {
      case 1: out.user_sync_seq = r.readUint64(wireType); break;
      case 2: out.event_type = r.readString(wireType); break;
      case 3: out.conv_id = r.readString(wireType); break;
      case 4: {
        if (wireType !== WIRE_BYTES) {
          throw new ProtoError('decode_error', `expected bytes for msg field, got ${wireType}`);
        }
        out.msg = decodeMessageProto(r.readBytes());
        break;
      }
      case 5: out.payload_json = r.readString(wireType); break;
      case 6: out.created_at = r.readInt64(wireType); break;
      default: r.skipField(wireType);
    }
  }
  return out;
}

function encodeReadReceiptFrame(w: WireWriter, m: ReadReceiptFrame): void {
  w.writeString(1, m.conv_id);
  w.writeString(2, m.user_id);
  w.writeUint64(3, m.last_read_seq);
}

function decodeReadReceiptFrame(buf: Uint8Array): ReadReceiptFrame {
  const r = new WireReader(buf);
  const out: ReadReceiptFrame = {
    conv_id: '',
    user_id: '',
    last_read_seq: 0,
  };
  while (!r.done) {
    const { fieldNo, wireType } = r.readTag();
    switch (fieldNo) {
      case 1: out.conv_id = r.readString(wireType); break;
      case 2: out.user_id = r.readString(wireType); break;
      case 3: out.last_read_seq = r.readUint64(wireType); break;
      default: r.skipField(wireType);
    }
  }
  return out;
}

function encodeTypingFrame(w: WireWriter, m: TypingFrame): void {
  w.writeString(1, m.conv_id);
  w.writeString(2, m.user_id);
  w.writeBool(3, m.is_typing);
}

function decodeTypingFrame(buf: Uint8Array): TypingFrame {
  const r = new WireReader(buf);
  const out: TypingFrame = {
    conv_id: '',
    user_id: '',
    is_typing: false,
  };
  while (!r.done) {
    const { fieldNo, wireType } = r.readTag();
    switch (fieldNo) {
      case 1: out.conv_id = r.readString(wireType); break;
      case 2: out.user_id = r.readString(wireType); break;
      case 3: out.is_typing = r.readBool(wireType); break;
      default: r.skipField(wireType);
    }
  }
  return out;
}

function encodePresenceFrame(w: WireWriter, m: PresenceFrame): void {
  w.writeString(1, m.user_id);
  w.writeBool(2, m.online);
  w.writeInt64(3, m.last_seen_at);
}

function decodePresenceFrame(buf: Uint8Array): PresenceFrame {
  const r = new WireReader(buf);
  const out: PresenceFrame = {
    user_id: '',
    online: false,
    last_seen_at: 0,
  };
  while (!r.done) {
    const { fieldNo, wireType } = r.readTag();
    switch (fieldNo) {
      case 1: out.user_id = r.readString(wireType); break;
      case 2: out.online = r.readBool(wireType); break;
      case 3: out.last_seen_at = r.readInt64(wireType); break;
      default: r.skipField(wireType);
    }
  }
  return out;
}

function encodeRecallNotifyFrame(w: WireWriter, m: RecallNotifyFrame): void {
  w.writeString(1, m.conv_id);
  w.writeString(2, m.msg_id);
  w.writeUint64(3, m.conv_seq);
  w.writeString(4, m.recalled_by);
  w.writeInt64(5, m.recalled_at);
}

function decodeRecallNotifyFrame(buf: Uint8Array): RecallNotifyFrame {
  const r = new WireReader(buf);
  const out: RecallNotifyFrame = {
    conv_id: '',
    msg_id: '',
    conv_seq: 0,
    recalled_by: '',
    recalled_at: 0,
  };
  while (!r.done) {
    const { fieldNo, wireType } = r.readTag();
    switch (fieldNo) {
      case 1: out.conv_id = r.readString(wireType); break;
      case 2: out.msg_id = r.readString(wireType); break;
      case 3: out.conv_seq = r.readUint64(wireType); break;
      case 4: out.recalled_by = r.readString(wireType); break;
      case 5: out.recalled_at = r.readInt64(wireType); break;
      default: r.skipField(wireType);
    }
  }
  return out;
}

function encodeKickOrResetFrame(w: WireWriter, m: KickOrResetFrame): void {
  w.writeString(1, m.reason);
  w.writeString(2, m.message);
}

function decodeKickOrResetFrame(buf: Uint8Array): KickOrResetFrame {
  const r = new WireReader(buf);
  const out: KickOrResetFrame = {
    reason: '',
    message: '',
  };
  while (!r.done) {
    const { fieldNo, wireType } = r.readTag();
    switch (fieldNo) {
      case 1: out.reason = r.readString(wireType); break;
      case 2: out.message = r.readString(wireType); break;
      default: r.skipField(wireType);
    }
  }
  return out;
}

// ---------------------------------------------------------------------------
// Frame envelope encode / decode
// ---------------------------------------------------------------------------

export function payloadCommandId(payload: FramePayload): CommandIdValue {
  switch (payload.kind) {
    case 'ping': return CommandId.Ping;
    case 'pong': return CommandId.Pong;
    case 'send_msg': return CommandId.SendMsg;
    case 'send_ack': return CommandId.SendAck;
    case 'sync_event': return CommandId.SyncEvent;
    case 'read_receipt': return CommandId.ReadReceipt;
    case 'typing': return CommandId.Typing;
    case 'presence': return CommandId.Presence;
    case 'recall_notify': return CommandId.RecallNotify;
    case 'kick_or_reset': return CommandId.KickOrReset;
  }
}

export function encodeFrame(frame: Frame): Uint8Array {
  const cmdId = payloadCommandId(frame.payload);
  const w = new WireWriter();
  switch (frame.payload.kind) {
    case 'ping':
    case 'pong':
      break;
    case 'send_msg':
      encodeSendMsgReq(w, frame.payload.data);
      break;
    case 'send_ack':
      encodeSendAckResp(w, frame.payload.data);
      break;
    case 'sync_event':
      encodeSyncEventPush(w, frame.payload.data);
      break;
    case 'read_receipt':
      encodeReadReceiptFrame(w, frame.payload.data);
      break;
    case 'typing':
      encodeTypingFrame(w, frame.payload.data);
      break;
    case 'presence':
      encodePresenceFrame(w, frame.payload.data);
      break;
    case 'recall_notify':
      encodeRecallNotifyFrame(w, frame.payload.data);
      break;
    case 'kick_or_reset':
      encodeKickOrResetFrame(w, frame.payload.data);
      break;
  }
  const body = w.finish();
  const total = FRAME_HEADER_LEN + body.length;
  if (total > MAX_FRAME_SIZE) {
    throw new ProtoError('frame_too_large', `frame too large: ${total} bytes (max ${MAX_FRAME_SIZE})`);
  }

  const out = new Uint8Array(total);
  const view = new DataView(out.buffer);
  out[0] = PROTOCOL_VERSION;
  out[1] = cmdId;
  view.setUint32(2, frame.req_id >>> 0, false);
  out.set(body, FRAME_HEADER_LEN);
  return out;
}

export function decodeFrame(raw: Uint8Array): Frame {
  if (raw.byteLength > MAX_FRAME_SIZE) {
    throw new ProtoError(
      'frame_too_large',
      `frame too large: ${raw.byteLength} bytes (max ${MAX_FRAME_SIZE})`,
    );
  }
  if (raw.byteLength < FRAME_HEADER_LEN) {
    throw new ProtoError(
      'frame_too_short',
      `frame too short: ${raw.byteLength} bytes (min ${FRAME_HEADER_LEN})`,
    );
  }

  const version = raw[0]!;
  if (version !== PROTOCOL_VERSION) {
    throw new ProtoError('unsupported_version', `unsupported protocol version: 0x${version.toString(16).padStart(2, '0')}`);
  }
  const cmdByte = raw[1]!;
  if (!VALID_CMD_IDS.has(cmdByte)) {
    throw new ProtoError('unknown_command', `unknown command id: 0x${cmdByte.toString(16).padStart(2, '0')}`);
  }
  const cmdId = cmdByte as CommandIdValue;
  const view = new DataView(raw.buffer, raw.byteOffset, raw.byteLength);
  const reqId = view.getUint32(2, false);
  const body = raw.subarray(FRAME_HEADER_LEN);

  let payload: FramePayload;
  switch (cmdId) {
    case CommandId.Ping:
      if (body.length !== 0) {
        throw new ProtoError('unexpected_payload', `expected empty payload for PING, got ${body.length} bytes`);
      }
      payload = { kind: 'ping' };
      break;
    case CommandId.Pong:
      if (body.length !== 0) {
        throw new ProtoError('unexpected_payload', `expected empty payload for PONG, got ${body.length} bytes`);
      }
      payload = { kind: 'pong' };
      break;
    case CommandId.SendMsg:
      payload = { kind: 'send_msg', data: decodeSendMsgReq(body) };
      break;
    case CommandId.SendAck:
      payload = { kind: 'send_ack', data: decodeSendAckResp(body) };
      break;
    case CommandId.SyncEvent:
      payload = { kind: 'sync_event', data: decodeSyncEventPush(body) };
      break;
    case CommandId.ReadReceipt:
      payload = { kind: 'read_receipt', data: decodeReadReceiptFrame(body) };
      break;
    case CommandId.Typing:
      payload = { kind: 'typing', data: decodeTypingFrame(body) };
      break;
    case CommandId.Presence:
      payload = { kind: 'presence', data: decodePresenceFrame(body) };
      break;
    case CommandId.RecallNotify:
      payload = { kind: 'recall_notify', data: decodeRecallNotifyFrame(body) };
      break;
    case CommandId.KickOrReset:
      payload = { kind: 'kick_or_reset', data: decodeKickOrResetFrame(body) };
      break;
  }

  return { req_id: reqId, payload };
}

export function bytesToHex(bytes: Uint8Array): string {
  let hex = '';
  for (let i = 0; i < bytes.length; i += 1) {
    hex += bytes[i]!.toString(16).padStart(2, '0');
  }
  return hex;
}

export function hexToBytes(hex: string): Uint8Array {
  const clean = hex.trim();
  if (clean.length % 2 !== 0) {
    throw new ProtoError('decode_error', 'hex string must have even length');
  }
  const out = new Uint8Array(clean.length / 2);
  for (let i = 0; i < out.length; i += 1) {
    const byte = Number.parseInt(clean.slice(i * 2, i * 2 + 2), 16);
    if (Number.isNaN(byte)) {
      throw new ProtoError('decode_error', `invalid hex at offset ${i * 2}`);
    }
    out[i] = byte;
  }
  return out;
}
