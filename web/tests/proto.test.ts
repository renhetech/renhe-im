import { describe, it } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import {
  CommandId,
  MAX_FRAME_SIZE,
  ProtoError,
  bytesToHex,
  decodeFrame,
  encodeFrame,
  hexToBytes,
  type Frame,
} from '../src/lib/proto.ts';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const FIXTURES_DIR = path.resolve(__dirname, '../../proto/fixtures');

interface ManifestEntry {
  name: string;
  cmd_id: number;
  req_id: number;
  file: string;
  hex: string;
}

function sampleFrames(): Record<string, Frame> {
  return {
    ping: { req_id: 1, payload: { kind: 'ping' } },
    pong: { req_id: 1, payload: { kind: 'pong' } },
    send_msg: {
      req_id: 42,
      payload: {
        kind: 'send_msg',
        data: {
          conv_id: 'conv_01',
          client_msg_id: 'cmid_001',
          msg_type: 'text',
          content: '你好，renhe-im!',
          media_sha256: '',
          media_meta_json: '',
          reply_to_id: 'msg_00',
        },
      },
    },
    send_ack: {
      req_id: 42,
      payload: {
        kind: 'send_ack',
        data: {
          client_msg_id: 'cmid_001',
          msg_id: 'msg_01',
          conv_id: 'conv_01',
          conv_seq: 17,
          user_sync_seq: 105,
          created_at: 1_767_081_600_000,
          duplicate: false,
          error_code: '',
          error_message: '',
        },
      },
    },
    sync_event: {
      req_id: 0,
      payload: {
        kind: 'sync_event',
        data: {
          user_sync_seq: 106,
          event_type: 'message_new',
          conv_id: 'conv_01',
          msg: {
            id: 'msg_01',
            conv_id: 'conv_01',
            conv_seq: 17,
            sender_id: 'usr_alice',
            client_msg_id: 'cmid_001',
            msg_type: 'text',
            content: '你好，renhe-im!',
            media_sha256: '',
            media_meta_json: '',
            reply_to_id: 'msg_00',
            reply_snapshot_json: '{"sender":"Bob","preview":"hi","msg_type":"text"}',
            cipher_suite: 0,
            recalled_at: 0,
            recalled_by: '',
            created_at: 1_767_081_600_000,
          },
          payload_json: '',
          created_at: 1_767_081_600_000,
        },
      },
    },
    read_receipt: {
      req_id: 7,
      payload: {
        kind: 'read_receipt',
        data: {
          conv_id: 'conv_01',
          user_id: 'usr_bob',
          last_read_seq: 17,
        },
      },
    },
    typing: {
      req_id: 8,
      payload: {
        kind: 'typing',
        data: {
          conv_id: 'conv_01',
          user_id: 'usr_alice',
          is_typing: true,
        },
      },
    },
    presence: {
      req_id: 9,
      payload: {
        kind: 'presence',
        data: {
          user_id: 'usr_alice',
          online: true,
          last_seen_at: 1_767_081_600_500,
        },
      },
    },
    recall_notify: {
      req_id: 10,
      payload: {
        kind: 'recall_notify',
        data: {
          conv_id: 'conv_01',
          msg_id: 'msg_01',
          conv_seq: 17,
          recalled_by: 'usr_alice',
          recalled_at: 1_767_081_610_000,
        },
      },
    },
    kick_or_reset: {
      req_id: 11,
      payload: {
        kind: 'kick_or_reset',
        data: {
          reason: 'device_revoked',
          message: 'Session revoked by owner',
        },
      },
    },
  };
}

describe('proto codec golden fixtures', () => {
  it('matches every checked-in binary fixture and manifest byte-for-byte', () => {
    const manifestPath = path.join(FIXTURES_DIR, 'manifest.json');
    const manifest = JSON.parse(fs.readFileSync(manifestPath, 'utf8')) as ManifestEntry[];
    const frames = sampleFrames();

    assert.equal(manifest.length, Object.keys(frames).length, 'manifest entry count must match sample frames');

    for (const entry of manifest) {
      const fixtureFrame = frames[entry.name];
      assert.ok(fixtureFrame, `missing sample frame for ${entry.name}`);

      const expectedBytes = new Uint8Array(fs.readFileSync(path.join(FIXTURES_DIR, entry.file)));
      assert.equal(bytesToHex(expectedBytes), entry.hex, `manifest hex mismatch for ${entry.file}`);

      // Encode parity
      const encoded = encodeFrame(fixtureFrame);
      assert.deepEqual(
        encoded,
        expectedBytes,
        `encoded bytes mismatch for ${entry.file}\n  got:      ${bytesToHex(encoded)}\n  expected: ${entry.hex}`,
      );

      // Decode parity
      const decoded = decodeFrame(expectedBytes);
      assert.deepEqual(decoded, fixtureFrame, `decoded frame mismatch for ${entry.file}`);
    }
  });

  it('skips unknown protobuf fields cleanly for forward compatibility', () => {
    // Append unknown varint field #99 (tag = (99 << 3) | 0 = 792 = 0x98 0x06, val = 1)
    const base = encodeFrame({
      req_id: 5,
      payload: {
        kind: 'typing',
        data: { conv_id: 'c1', user_id: 'u1', is_typing: true },
      },
    });
    const extended = new Uint8Array(base.length + 3);
    extended.set(base);
    extended.set([0x98, 0x06, 0x01], base.length);
    const decoded = decodeFrame(extended);
    assert.deepEqual(decoded, {
      req_id: 5,
      payload: {
        kind: 'typing',
        data: { conv_id: 'c1', user_id: 'u1', is_typing: true },
      },
    });
  });

  it('handles negative int64 and hex helpers', () => {
    const frame: Frame = {
      req_id: 99,
      payload: {
        kind: 'presence',
        data: { user_id: 'u', online: false, last_seen_at: -42 },
      },
    };
    const encoded = encodeFrame(frame);
    assert.deepEqual(hexToBytes(bytesToHex(encoded)), encoded);
    assert.deepEqual(decodeFrame(encoded), frame);
  });

  it('rejects invalid envelopes and oversized frames', () => {
    assert.throws(
      () => decodeFrame(new Uint8Array([0x01, CommandId.Ping, 0x00])),
      (err: unknown) => err instanceof ProtoError && err.code === 'frame_too_short',
    );
    assert.throws(
      () => decodeFrame(new Uint8Array([0x99, CommandId.Ping, 0, 0, 0, 1])),
      (err: unknown) => err instanceof ProtoError && err.code === 'unsupported_version',
    );
    assert.throws(
      () => decodeFrame(new Uint8Array([0x01, 0xfe, 0, 0, 0, 1])),
      (err: unknown) => err instanceof ProtoError && err.code === 'unknown_command',
    );
    assert.throws(
      () => decodeFrame(new Uint8Array([0x01, CommandId.Ping, 0, 0, 0, 1, 0xaa])),
      (err: unknown) => err instanceof ProtoError && err.code === 'unexpected_payload',
    );
    assert.throws(
      () => decodeFrame(new Uint8Array(MAX_FRAME_SIZE + 1)),
      (err: unknown) => err instanceof ProtoError && err.code === 'frame_too_large',
    );
    assert.throws(
      () =>
        encodeFrame({
          req_id: 1,
          payload: {
            kind: 'send_msg',
            data: {
              conv_id: 'c',
              client_msg_id: 'm',
              msg_type: 'text',
              content: 'a'.repeat(MAX_FRAME_SIZE),
              media_sha256: '',
              media_meta_json: '',
              reply_to_id: '',
            },
          },
        }),
      (err: unknown) => err instanceof ProtoError && err.code === 'frame_too_large',
    );
  });
});
