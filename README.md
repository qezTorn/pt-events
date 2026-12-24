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

Prerequisites on your Linux box: `rustup`/`cargo`, `git`, `openssl`, `curl`, `systemd`, and [`just`](https://github.com/casey/just) (plus optional `sqlite3` for online `.backup` snapshots).

### First-Time Deploy (`just deploy`)
```bash
git clone https://github.com/qezTorn/pt-events.git
cd pt-events
just deploy
```
`just deploy` will:
1. Create `data/uploads`, `data/backups`, and `bin/`.
2. Copy `config.example.toml` → `config.toml` (`chmod 600`) with a freshly generated 32-byte AES-256-GCM master key (if `config.toml` doesn't already exist).
3. Build the release binary into `bin/pt-events`.
4. Install, enable, and start the hardened `/etc/systemd/system/pt-events.service` unit.
5. Verify `GET /health` and print the local origin URL for your Cloudflare Tunnel.

Then edit `config.toml` to set your `server.port`, `bootstrap.admin_torn_ids`, `bootstrap.allowed_faction_ids`, and optional `torn_api.public_service_key`, and run:
```bash
just restart
```
Point your Cloudflare Tunnel hostname (e.g. `events.qeztorn.com`) at `http://127.0.0.1:<port>`.

### Deploying Updates (`just update`)
```bash
just update
```
`just update` fast-forward pulls `origin/master`, takes a timestamped SQLite backup in `data/backups/` (keeping the latest 14), compiles the new release binary while the live service keeps running, atomically swaps `bin/pt-events`, restarts `pt-events.service`, and checks `/health`.

Other handy recipes (`just` lists all of them): `just status`, `just logs`, `just backup`, `just restart`, `just dev`, `just test`, `just uninstall`.
