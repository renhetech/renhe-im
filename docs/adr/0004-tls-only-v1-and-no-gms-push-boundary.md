# v1 Security, TLS-Only Scope, and Non-GMS Push Boundaries

Status: accepted

v1 provides transport-layer encryption (TLS 1.3) rather than end-to-end encryption—explicitly labeled for users—while reserving `messages.cipher_suite` (`0 = TLS_ONLY`) for optional v2 `OpenMLS` (`MIT`) support and banning AGPL `libsignal`. WebSocket connections authenticate via single-use 30-second WS tickets (`POST /api/auth/ws-ticket`) so access tokens never leak into proxy logs, and non-media / SVG uploads are forced to download inside a sandboxed attachment header. For China-market `RMX3708` (ColorOS, no GMS), v1 promises fast in-app WSS + resume gap-sync (`< 300ms`) with an optional `ntfy`/UnifiedPush adapter behind `PushProvider`, deferring vendor push SDKs until enterprise store onboarding exists.

## Considered Options
- **Ship E2EE (`libsignal` or `OpenMLS`) in v1**: `libsignal` violates MIT licensing; implementing `OpenMLS` in v1 breaks `FTS5` server search and multi-device history onboarding while blowing up delivery scope.
- **Rely on Chrome Web Push / FCM**: unreachable on mainland China devices without GMS.

## Consequences
- Fail-closed production startup rejects missing `RENHE_JWT_SECRET` or `RENHE_MEDIA_SIGN_KEY`.
- Password storage uses Argon2id; refresh tokens are per-device CSPRNG tokens stored only as `HMAC-SHA256` hashes.
- Documentation and UI must be transparent about TLS-only encryption and killed-process push limitations on non-GMS Android.
