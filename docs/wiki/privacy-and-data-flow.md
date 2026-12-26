# Privacy, Local Storage & Outbound Data Flow Disclosure

> **Purpose**: Transparent, verifiable disclosure of what Bob stores locally, every external destination it may contact, and how to disable or permanently delete every store. No absolute marketing slogans—every network path is listed below.

---

## 1. What Stays on Your Own Device / Self-Hosted Node

| Data Category | Storage Location | Encryption / Isolation | How to Export or Delete |
|---|---|---|---|
| **Conversations, Projects, Todos, Notes, Spark Inbox** | `<data_dir>/bob.db` (SQLite) | Local filesystem (`0700` data dir) | Export via `app_local_archive_export` (zero-secret JSON) or delete `bob.db` |
| **API Keys & Remote Node Tokens** | OS Keychain / Keystore (Desktop/Android) or `<data_dir>/secrets.vault` (Linux headless `0600`) | AEAD encrypted / OS secure storage; frontend APIs only receive `hasKey: true` | Clear per provider in **Settings → Model Center → API Keys**, or delete `secrets.vault` |
| **Project HTML Review Rules** | `<data_dir>/review_rules/<project>.json` | Local JSON file; default `task` scope unless explicitly promoted | Export anytime via **HTML Review Guard → Export JSON / Markdown**, or delete per rule/file |
| **Local Execution Growth / Activity Logs** | `<data_dir>/growth/` & `<data_dir>/logs/` | Local-only execution telemetry (never uploaded to any third-party analytics server) | Inspect or delete `<data_dir>/growth/` and `<data_dir>/logs/` |
| **Headless Browser Profile (Optional)** | `<data_dir>/browser_profile` (`0700`) | Private directory; blocked from file download APIs | Clear per site in **Settings → Site Sessions** or delete `browser_profile/` |
| **Google Drive Thumbnail Cache (Optional)** | `<data_dir>/thumb-cache/` (500 MB LRU) | Read-only service account file (`0600`), disabled unless explicitly configured | Delete `thumb-cache/` and remove service account path |

---

## 2. Complete List of Outbound Network Destinations (Opt-In / Controllable)

Bob does **not** embed third-party analytics SDKs (no PostHog, Mixpanel, Sentry, or Google Analytics) and never scans or hashes local third-party CLI credential files for telemetry. Outbound traffic occurs **only** for the explicit features below:

1. **Your Configured LLM API Providers** (DeepSeek, OpenAI, Google Gemini, Anthropic, Qwen, MiniMax, Zhipu, Kimi, Doubao, OpenRouter, or Custom Base URL):
   - Triggered only when you configure an API key and send a chat turn, run model `/models` discovery, or trigger link/inbox summarization.
   - Disable by clearing keys in **Settings → Model Center**.
2. **Curated Model Catalog Sync (Optional, Toggleable in UI)**:
   - Default fallback: configured public catalog URL + GitHub raw fallback (`catalog/models.json`).
   - **How to disable completely**: Open **Settings → Model Center → Model catalog source** and uncheck **Sync curated public model catalog**. Once unchecked, Bob never contacts the catalog URL; clicking **Discover Latest** probes only your own configured provider `/models` endpoints directly.
3. **Link Quick Triage Fetcher (Optional, User-Initiated)**:
   - Triggered only when you drop an `http(s)://` URL into the composer and Bob fetches that specific URL (plus YouTube oEmbed for YouTube links) to extract title/description.
   - Disable by clicking **Send as Chat** / **Undo** or avoiding URL drops.
4. **Web Push Delivery (Optional, User-Enabled)**:
   - Triggered only if you explicitly enable browser/PWA push notifications; sends encrypted payloads via your browser vendor's standard Web Push endpoint (FCM / Apple APNs / Mozilla Autopush) using your node's local VAPID keys.
   - Disable by revoking notification permission in browser settings.
5. **Your Paired Remote Nodes / Home Hub (Optional)**:
   - Communicates exclusively with URLs you explicitly pair via QR code or token. Revoke anytime in **Settings → Connections**.

---

## 3. Public Claims Hygiene Gate

Before any public release or announcement, all external copy must obey:
- Never publish unverified third-party competitor multipliers (token drain ratios, crash rates) as Bob marketing claims.
- Show `"Unknown"` whenever subscription quota or provider pricing cannot be verified from a live source.
- Separate deterministic machine benchmarks from external human trial data.
