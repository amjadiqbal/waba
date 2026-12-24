# Changelog

## 0.2.0 (2026-12-24)

Everything from 0.1 still works; this release adds.

### Added

- **Campaigns** (`campaign`): send a template to a list or CSV. Validates every message before the first send, drops duplicate numbers, skips opted-out customers, checkpoints each send so a re-run resumes, recognises frequency caps (131049, 131066) and opt-outs (131050), dry run, CSV/JSON reports.
- **Opt-outs** (`optout`): STOP/START keywords, Meta's `user_preferences` ("Stop promotions") webhook and error 131050.
- **Marketing Messages API**: `client.send_marketing(to, template, strict)`.
- **Chatbot router** (`router`): filters and combinators, per-customer state, `ask` / `wait_for_reply`, remembered values, fallback, `spawn` that keeps each customer's messages in order.
- **Shared stores** (`store`): `Store` trait, `MemoryStore`, `RedisStore` (feature `redis`), `SqlStore` for SQLite and PostgreSQL (features `sqlite`, `postgres`), and `StoreDedupe`.
- **Flows** (`flows`): typed Flow JSON builder with validation; create, upload, publish, deprecate, delete; encrypted data endpoint with health checks and error acknowledgements, key generation, public-key upload (feature `flows`).
- **Business management** (`client.business()`): profile, phone numbers, register/deregister, PIN, verification codes, QR codes, block/unblock, app subscription and webhook overrides, commerce settings.
- **Analytics** (`client.analytics()`): pricing and template analytics, template comparison, insights; `CostMeter` totals billable messages from status webhooks.
- **Embedded Signup** (`signup`): code exchange, token debug, `onboard`.
- **Templates**: get, edit, library, create from library, copy to another account; carousel, limited-time offer, copy-code, URL, phone and push buttons; `lint()` for Meta's review rules; typed template status/quality/category/components webhooks (`Event::Template`).
- **Commerce**: catalog, product and product-list messages; typed `shop::Order` with totals.
- **Pay links** (`paylink`): signed, expiring links; JazzCash and Easypaisa checkout forms through `pk-payments` (feature `pk-payments`).
- **Calling** and **Groups** wrappers (features `calling`, `groups`).
- `client.with_credentials` and `client.for_number` for multi-tenant apps.
- **CLI** (feature `cli`): `waba send`, `templates`, `media`, `numbers`, `profile`, `qr`, `campaign`, `webhook`, `flows`.
- **Laravel Rust**: `WABA_STORE` / `WABA_STORE_URL` pick the shared store; provider singletons for `Arc<dyn Store>`, `Arc<dyn Dedupe>`, `OptOuts` and `CostMeter`; the webhook records opt-outs and costs, routes to a registered `Router`, and dispatches `WabaTemplateUpdated` and `WabaOptOutChanged`; routes `flows_endpoint`, `signup_callback` and `pay_page`; commands `waba:templates` and `waba:campaign`.

### Changed

- Template status webhooks are now `Event::Template` instead of `Event::Other`.
- The Laravel webhook dedupe is the `Arc<dyn Dedupe>` singleton (memory by default) instead of `Arc<MemoryDedupe>`.
- `ApiError::is_frequency_capped` also matches 131066.

## 0.1.0 (2026-12-24)

First release.

- Client for Meta's WhatsApp Business Cloud API (Graph v27.0): every message type, replies,
  read receipts and typing indicators, with Meta's limits checked before sending.
- Media upload, info, download and delete. Template list, create and delete.
- Webhooks: handshake, `X-Hub-Signature-256` over the raw body, secret rotation, typed events.
- Duplicate-event guard, rate-limited outbox with broadcast, retries with backoff.
- Inbox with the 24-hour window, several numbers, shop helpers, fake client.
- `laravel` feature: config, service provider, `WhatsApp` notification channel with template
  fallback, webhook routes and events, `waba:test`.
