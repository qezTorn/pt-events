-- PT Events initial SQLite schema
-- Enforces foreign keys, strict Torn API compliance, Bingo + Battleship engine,
-- visual Torn-log rule tracking, hybrid proof uploads, multi-staff payouts with
-- per-faction HQ cash accounting, and immutable audit logging.

CREATE TABLE IF NOT EXISTS allowed_factions (
    faction_id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    tag TEXT NOT NULL DEFAULT '',
    added_by_torn_id INTEGER,
    synced_at INTEGER,
    created_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS users (
    torn_id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    faction_id INTEGER,
    faction_name TEXT NOT NULL DEFAULT '',
    role TEXT NOT NULL DEFAULT 'player' CHECK (role IN ('player', 'events_team', 'admin')),
    last_login_at INTEGER,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS sessions (
    token_hash TEXT PRIMARY KEY,
    torn_id INTEGER NOT NULL REFERENCES users(torn_id) ON DELETE CASCADE,
    expires_at INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    last_seen_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_sessions_torn_id ON sessions(torn_id);
CREATE INDEX IF NOT EXISTS idx_sessions_expires_at ON sessions(expires_at);

CREATE TABLE IF NOT EXISTS faction_roster_cache (
    torn_id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    faction_id INTEGER NOT NULL REFERENCES allowed_factions(faction_id) ON DELETE CASCADE,
    level INTEGER NOT NULL DEFAULT 0,
    position TEXT NOT NULL DEFAULT '',
    status_state TEXT NOT NULL DEFAULT '',
    last_action_relative TEXT NOT NULL DEFAULT '',
    synced_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_roster_faction ON faction_roster_cache(faction_id);

CREATE TABLE IF NOT EXISTS torn_log_categories (
    id INTEGER PRIMARY KEY,
    title TEXT NOT NULL,
    synced_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS torn_log_types (
    id INTEGER PRIMARY KEY,
    title TEXT NOT NULL,
    category_id INTEGER,
    synced_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_log_types_cat ON torn_log_types(category_id);

CREATE TABLE IF NOT EXISTS torn_items (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    item_type TEXT NOT NULL DEFAULT '',
    market_value INTEGER NOT NULL DEFAULT 0,
    synced_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_torn_items_name ON torn_items(name);

CREATE TABLE IF NOT EXISTS events (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    slug TEXT NOT NULL UNIQUE,
    title TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    mode TEXT NOT NULL CHECK (mode IN ('bingo', 'battleship')),
    status TEXT NOT NULL DEFAULT 'draft' CHECK (status IN ('draft', 'setup', 'live', 'audit_freeze', 'payouts', 'archived')),
    team_mode TEXT NOT NULL DEFAULT 'custom' CHECK (team_mode IN ('custom', 'faction_vs_faction')),
    fog_of_war INTEGER NOT NULL DEFAULT 1,
    grid_rows INTEGER NOT NULL DEFAULT 5,
    grid_cols INTEGER NOT NULL DEFAULT 5,
    bingo_lockout INTEGER NOT NULL DEFAULT 0,
    bingo_row_bonus INTEGER NOT NULL DEFAULT 5,
    bingo_col_bonus INTEGER NOT NULL DEFAULT 5,
    bingo_diag_bonus INTEGER NOT NULL DEFAULT 10,
    bingo_blackout_bonus INTEGER NOT NULL DEFAULT 25,
    battleship_grid_size INTEGER NOT NULL DEFAULT 10,
    battleship_fleet_json TEXT NOT NULL DEFAULT '[5,4,3,3,2]',
    battleship_hit_points INTEGER NOT NULL DEFAULT 10,
    battleship_sink_points INTEGER NOT NULL DEFAULT 25,
    battleship_surviving_ship_points INTEGER NOT NULL DEFAULT 15,
    starts_at INTEGER,
    ends_at INTEGER,
    discord_public_webhook TEXT NOT NULL DEFAULT '',
    discord_staff_webhook TEXT NOT NULL DEFAULT '',
    budget_cash INTEGER NOT NULL DEFAULT 0,
    created_by_torn_id INTEGER NOT NULL REFERENCES users(torn_id),
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS teams (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    event_id INTEGER NOT NULL REFERENCES events(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    color TEXT NOT NULL DEFAULT '#38bdf8',
    faction_id INTEGER,
    ammo_earned INTEGER NOT NULL DEFAULT 0,
    ammo_spent INTEGER NOT NULL DEFAULT 0,
    ammo_manual_adj INTEGER NOT NULL DEFAULT 0,
    ships_locked INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    UNIQUE(event_id, name)
);
CREATE INDEX IF NOT EXISTS idx_teams_event ON teams(event_id);

CREATE TABLE IF NOT EXISTS team_members (
    event_id INTEGER NOT NULL REFERENCES events(id) ON DELETE CASCADE,
    team_id INTEGER NOT NULL REFERENCES teams(id) ON DELETE CASCADE,
    torn_id INTEGER NOT NULL,
    player_name TEXT NOT NULL,
    payout_faction_id INTEGER,
    payout_faction_name TEXT NOT NULL DEFAULT '',
    team_role TEXT NOT NULL DEFAULT 'member' CHECK (team_role IN ('member', 'officer', 'captain')),
    joined_at INTEGER NOT NULL,
    PRIMARY KEY(event_id, torn_id)
);
CREATE INDEX IF NOT EXISTS idx_team_members_team ON team_members(team_id);

-- Encrypted per-event opt-in API keys (AES-256-GCM). Auto-purged on event archival or player revoke.
CREATE TABLE IF NOT EXISTS event_api_keys (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    event_id INTEGER NOT NULL REFERENCES events(id) ON DELETE CASCADE,
    torn_id INTEGER NOT NULL REFERENCES users(torn_id) ON DELETE CASCADE,
    encrypted_key BLOB NOT NULL,
    key_last4 TEXT NOT NULL,
    access_type TEXT NOT NULL,
    selections_json TEXT NOT NULL DEFAULT '{}',
    full_access_consented INTEGER NOT NULL DEFAULT 0,
    tos_accepted_at INTEGER NOT NULL,
    status TEXT NOT NULL DEFAULT 'active' CHECK (status IN ('active', 'paused_error', 'revoked')),
    last_error_code INTEGER,
    last_error_msg TEXT NOT NULL DEFAULT '',
    last_sync_at INTEGER,
    cursor_timestamp INTEGER,
    cursor_nanostamp TEXT,
    created_at INTEGER NOT NULL,
    UNIQUE(event_id, torn_id)
);
CREATE INDEX IF NOT EXISTS idx_event_api_keys_active ON event_api_keys(event_id, status);

CREATE TABLE IF NOT EXISTS tile_templates (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    title TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    category_tag TEXT NOT NULL DEFAULT 'General',
    points INTEGER NOT NULL DEFAULT 10,
    ammo_reward INTEGER NOT NULL DEFAULT 1,
    repeatable INTEGER NOT NULL DEFAULT 0,
    verification_mode TEXT NOT NULL DEFAULT 'hybrid' CHECK (verification_mode IN ('auto', 'manual', 'hybrid')),
    rule_json TEXT NOT NULL,
    created_by_torn_id INTEGER NOT NULL REFERENCES users(torn_id),
    created_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS event_tiles (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    event_id INTEGER NOT NULL REFERENCES events(id) ON DELETE CASCADE,
    row_idx INTEGER NOT NULL,
    col_idx INTEGER NOT NULL,
    title TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    points INTEGER NOT NULL DEFAULT 10,
    ammo_reward INTEGER NOT NULL DEFAULT 1,
    repeatable INTEGER NOT NULL DEFAULT 0,
    max_completions INTEGER,
    verification_mode TEXT NOT NULL DEFAULT 'hybrid' CHECK (verification_mode IN ('auto', 'manual', 'hybrid')),
    rule_json TEXT NOT NULL,
    locked_by_team_id INTEGER REFERENCES teams(id) ON DELETE SET NULL,
    locked_at INTEGER,
    created_at INTEGER NOT NULL,
    UNIQUE(event_id, row_idx, col_idx)
);
CREATE INDEX IF NOT EXISTS idx_event_tiles_event ON event_tiles(event_id);

-- Minimal derived event contributions only (never raw unrelated Torn logs)
CREATE TABLE IF NOT EXISTS tile_contributions (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    event_id INTEGER NOT NULL REFERENCES events(id) ON DELETE CASCADE,
    tile_id INTEGER NOT NULL REFERENCES event_tiles(id) ON DELETE CASCADE,
    team_id INTEGER NOT NULL REFERENCES teams(id) ON DELETE CASCADE,
    torn_id INTEGER NOT NULL,
    player_name TEXT NOT NULL DEFAULT '',
    subgoal_idx INTEGER NOT NULL DEFAULT 0,
    source TEXT NOT NULL CHECK (source IN ('torn_log', 'manual_proof', 'staff_override')),
    source_ref TEXT NOT NULL,
    log_type_id INTEGER,
    delta_value REAL NOT NULL DEFAULT 1.0,
    distinct_key TEXT,
    summary TEXT NOT NULL DEFAULT '',
    occurred_at INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    UNIQUE(event_id, tile_id, subgoal_idx, source, source_ref)
);
CREATE INDEX IF NOT EXISTS idx_contrib_event_tile_team ON tile_contributions(event_id, tile_id, team_id);

CREATE TABLE IF NOT EXISTS team_tile_state (
    event_id INTEGER NOT NULL REFERENCES events(id) ON DELETE CASCADE,
    team_id INTEGER NOT NULL REFERENCES teams(id) ON DELETE CASCADE,
    tile_id INTEGER NOT NULL REFERENCES event_tiles(id) ON DELETE CASCADE,
    completions_count INTEGER NOT NULL DEFAULT 0,
    progress_value REAL NOT NULL DEFAULT 0.0,
    target_value REAL NOT NULL DEFAULT 1.0,
    completed_at INTEGER,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY(team_id, tile_id)
);
CREATE INDEX IF NOT EXISTS idx_team_tile_event ON team_tile_state(event_id);

CREATE TABLE IF NOT EXISTS battleship_ships (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    event_id INTEGER NOT NULL REFERENCES events(id) ON DELETE CASCADE,
    team_id INTEGER NOT NULL REFERENCES teams(id) ON DELETE CASCADE,
    ship_index INTEGER NOT NULL,
    ship_name TEXT NOT NULL,
    length INTEGER NOT NULL,
    row_idx INTEGER NOT NULL,
    col_idx INTEGER NOT NULL,
    orientation TEXT NOT NULL CHECK (orientation IN ('H', 'V')),
    UNIQUE(team_id, ship_index)
);
CREATE INDEX IF NOT EXISTS idx_bs_ships_event ON battleship_ships(event_id);

CREATE TABLE IF NOT EXISTS battleship_shots (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    event_id INTEGER NOT NULL REFERENCES events(id) ON DELETE CASCADE,
    attacker_team_id INTEGER NOT NULL REFERENCES teams(id) ON DELETE CASCADE,
    target_team_id INTEGER NOT NULL REFERENCES teams(id) ON DELETE CASCADE,
    row_idx INTEGER NOT NULL,
    col_idx INTEGER NOT NULL,
    fired_by_torn_id INTEGER NOT NULL,
    is_hit INTEGER NOT NULL DEFAULT 0,
    hit_ship_id INTEGER REFERENCES battleship_ships(id) ON DELETE SET NULL,
    sunk_ship INTEGER NOT NULL DEFAULT 0,
    fired_at INTEGER NOT NULL,
    UNIQUE(target_team_id, row_idx, col_idx)
);
CREATE INDEX IF NOT EXISTS idx_bs_shots_event ON battleship_shots(event_id);

CREATE TABLE IF NOT EXISTS proof_submissions (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    event_id INTEGER NOT NULL REFERENCES events(id) ON DELETE CASCADE,
    tile_id INTEGER NOT NULL REFERENCES event_tiles(id) ON DELETE CASCADE,
    team_id INTEGER NOT NULL REFERENCES teams(id) ON DELETE CASCADE,
    submitted_by_torn_id INTEGER NOT NULL,
    subgoal_idx INTEGER NOT NULL DEFAULT 0,
    claimed_delta REAL NOT NULL DEFAULT 1.0,
    note TEXT NOT NULL DEFAULT '',
    external_url TEXT NOT NULL DEFAULT '',
    image_filename TEXT,
    status TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'approved', 'rejected')),
    reviewed_by_torn_id INTEGER,
    review_note TEXT NOT NULL DEFAULT '',
    reviewed_at INTEGER,
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_proofs_event_status ON proof_submissions(event_id, status);

-- Multi-staff Claim -> Pay -> Verify payout & per-faction HQ cash accounting ledger
CREATE TABLE IF NOT EXISTS payouts (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    event_id INTEGER NOT NULL REFERENCES events(id) ON DELETE CASCADE,
    team_id INTEGER REFERENCES teams(id) ON DELETE SET NULL,
    recipient_torn_id INTEGER NOT NULL,
    recipient_name TEXT NOT NULL,
    recipient_faction_id INTEGER,
    recipient_faction_name TEXT NOT NULL DEFAULT '',
    asset_type TEXT NOT NULL CHECK (asset_type IN ('cash', 'item', 'custom')),
    cash_amount INTEGER NOT NULL DEFAULT 0,
    item_id INTEGER,
    item_name TEXT NOT NULL DEFAULT '',
    item_qty INTEGER NOT NULL DEFAULT 0,
    custom_label TEXT NOT NULL DEFAULT '',
    reason TEXT NOT NULL DEFAULT '',
    status TEXT NOT NULL DEFAULT 'unclaimed' CHECK (status IN ('unclaimed', 'claimed', 'paid', 'verified', 'cancelled')),
    claimed_by_torn_id INTEGER,
    claimed_at INTEGER,
    paid_by_torn_id INTEGER,
    paid_at INTEGER,
    payment_method TEXT NOT NULL DEFAULT '',
    payment_ref TEXT NOT NULL DEFAULT '',
    created_by_torn_id INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_payouts_event_faction ON payouts(event_id, recipient_faction_id, status);

CREATE TABLE IF NOT EXISTS audit_logs (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    event_id INTEGER REFERENCES events(id) ON DELETE CASCADE,
    actor_torn_id INTEGER NOT NULL,
    actor_name TEXT NOT NULL,
    category TEXT NOT NULL CHECK (category IN ('lifecycle', 'roster', 'progress', 'ammo', 'proof', 'payout', 'admin', 'privacy')),
    action TEXT NOT NULL,
    target_summary TEXT NOT NULL DEFAULT '',
    details_json TEXT NOT NULL DEFAULT '{}',
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_audit_event_time ON audit_logs(event_id, created_at DESC);
