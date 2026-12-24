# Changelog

## 0.1.0 (unreleased)

First release.

- Client for Meta's WhatsApp Business Cloud API (Graph v27.0): every message type, replies,
  read receipts and typing indicators, with Meta's limits checked before sending.
- Media upload, info, download and delete. Template list, create and delete.
- Webhooks: handshake, `X-Hub-Signature-256` over the raw body, secret rotation, typed events.
- Duplicate-event guard, rate-limited outbox with broadcast, retries with backoff.
- Inbox with the 24-hour window, several numbers, shop helpers, fake client.
- `laravel` feature: config, service provider, `WhatsApp` notification channel with template
  fallback, webhook routes and events, `waba:test`.
