# PT Events

General-purpose **OSRS-style Bingo & Battleship** faction-family event platform for Torn City, built in **Rust (`axum`) + SQLite (`sqlx`) + Askama SSR + HTMX + Alpine.js** with strict Torn City API v2 compliance.

## Highlights
- **Strict Torn City API Compliance**:
  - Official 5-field Torn API Terms of Service disclosure table on every page accepting an API key (`/login`, `/events/:slug`, `/events/:slug/payouts`, `/tos`).
  - **Zero-storage login keys**: verified live against `v2/key/info` + `v2/user/basic` against your family faction allowlist, then immediately discarded.
  - **Least-privilege opt-in event keys**: one-click Torn Custom Key links (`user:basic,log`), inspected via `v2/key/info` with explicit Full Access warning/consent guardrails, **AES-256-GCM encrypted at rest**, one-click player revoke/purge, and **automatic purge on Event Archival**.
  - **Minimal-fetch log polling**: `v2/user/log` always passes `log=<exact active event log IDs>`, `nanostamp` pagination, and `comment=PTEvents`; unrelated personal logs are never fetched or stored.
  - **Respectful rate limits & error pausing**: dual rolling per-user & global IP caps + immediate key pause on Torn error codes `1, 2, 10, 13, 16, 18`.
- **Bingo + Battleship Engine (v1)**:
  - **Bingo**: configurable `R×C` grid, tile points + row/col/diag/blackout bonuses, Standard vs. Lockout toggle.
  - **Battleship**: Hidden Ship Grid + Task Board (Ammo Pool); Captains/Officers place fleets in Setup (with random auto-place fallback at launch), complete repeatable or one-time tasks to earn Ammo, and fire at opponent grids.
- **Non-Technical Events Team Tooling**:
  - Visual Torn-log Goal Rule Builder backed by cached Torn `logcategories`, `logtypes`, and `items` (team counts, sums, single drops, N-distinct teammates, distinct field values, AND/OR sub-goals, data filters) + reusable **Tile Template Library**.
  - Hybrid manual proof uploads (PNG/JPG/WebP magic-byte checked) + Events Team review queue + audited manual progress/ammo overrides.
  - **3-Scope Live Sync**: Player (*Sync My Logs*), Captain/Officer (*Sync My Team*), and Events Team/Admin (*Sync Everybody*) with live HTMX progress bars and configurable dedup cooldown.
  - **Payouts & Per-Faction HQ Accounting**: concurrent-safe `Claim → Pay → Verify` multi-staff locking, cash payouts grouped by recipient faction with per-faction HQ CSV exports, financial budget/spend accounting, immutable audit log, and on-demand Torn item-send log verification.

## Quickstart (Home Server / Cloudflare Tunnel)

1. Copy the example config and generate a 32-byte AES-256-GCM master key:
   ```bash
   cp config.example.toml config.toml
   openssl rand -hex 32
   ```
2. Edit `config.toml` (or set `PT_EVENTS_*` env vars):
   - `server.port` — set any free port so it doesn't collide with other services behind Cloudflare Tunnel (default `8085`).
   - `server.behind_https_proxy = true` — ensures `Secure` flag on session cookies behind Cloudflare Tunnel.
   - `security.master_key_hex` (or `PT_EVENTS_MASTER_KEY`) — paste the 64-char hex key from step 1.
   - `bootstrap.admin_torn_ids` — your Torn Player ID so you are immediately Admin on first login.
   - `bootstrap.allowed_faction_ids` — your PT family faction IDs.
   - `torn_api.public_service_key` *(optional)* — a Public-level Torn API key for syncing public catalogs (`logtypes`, `items`) and family rosters (`faction/members`).
3. Build & run:
   ```bash
   cargo build --release
   ./target/release/pt-events
   ```
4. Point your Cloudflare Tunnel hostname (e.g. `events.qeztorn.com`) at `http://127.0.0.1:<port>`.
