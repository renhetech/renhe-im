# Domain Glossary

Canonical domain terms for **renhe-im**. Definitions capture product meaning only, not implementation details.

- **Account（账号）**: A registered identity uniquely identified by a handle, holding profile attributes (display name, avatar) and owning one or more Devices.
- **Device（设备）**: A signed-in client session belonging to an Account (e.g., Web/PWA browser, Android phone) that receives independent status updates and can be revoked individually.
- **Friendship（好友关系）**: A bilateral relationship between two Accounts supporting request, acceptance, optional per-peer remark, and removal.
- **Conversation（会话）**: An ordered message thread between participants, either **Direct (1v1 单聊)** or **Group (群聊)**.
- **Conversation Member（会话成员）**: An Account's membership in a Conversation, carrying its role (owner, admin, member), mute state, pin state, and read position.
- **Message（消息）**: An immutable, ordered entry inside a Conversation authored by a Member (text, emoji, image, file, voice, or system notice).
- **Client Message ID（客户端幂等键）**: A sender-generated unique key attached to an outbound Message attempt so retries never create duplicate Messages.
- **Conversation Sequence（会话序）**: A strictly monotonic counter scoped to a single Conversation that orders all Messages and anchors quotes, recalls, and read positions.
- **Sync Event（同步事件）**: A compact, user-scoped change record (new message, recall, read advance, friendship or membership change, pin/mute change) enabling any Device to catch up reliably after being offline.
- **User Sync Sequence（用户信箱序）**: A strictly monotonic counter scoped to a single Account across all of its Sync Events, used to detect gaps and trigger incremental catch-up.
- **Recall Tombstone（撤回墓碑）**: A soft-deleted state for a recalled Message that clears its original content while preserving the Conversation Sequence without creating numbering gaps.
- **Quote Snapshot（引用快照）**: A compact embedded copy of a referenced Message's author name and short preview stored alongside a reply so the reply remains understandable even if the original is unavailable or recalled.
- **Read Cursor（已读游标）**: The highest Conversation Sequence acknowledged as read by a Conversation Member, driving unread counts and cross-device badge clearing.
- **Media Object（媒体对象）**: A deduplicated binary asset (image, audio clip, or file attachment) referenced by Messages rather than embedded directly in the message payload.
- **Muted Unread Dot（免打扰红点）**: A quiet, count-free indicator shown on a muted Conversation that has unread Messages, minimizing notification noise.
- **Compact Density（紧凑密度）**: The default spatial rhythm optimized to display high information density per screen without sacrificing touch target ergonomics or visual clarity.
