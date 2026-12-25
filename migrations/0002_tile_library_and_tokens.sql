-- Migration 0002: Tile Library fresh pass (difficulty, task weights, per-player scaling,
-- recipe metadata, Events Team notes) + Admin-issued scoped Automation/Bot API tokens.

ALTER TABLE tile_templates ADD COLUMN difficulty TEXT NOT NULL DEFAULT 'medium';
ALTER TABLE tile_templates ADD COLUMN weight INTEGER NOT NULL DEFAULT 2;
ALTER TABLE tile_templates ADD COLUMN scaling_mode TEXT NOT NULL DEFAULT 'fixed';
ALTER TABLE tile_templates ADD COLUMN scaling_per_player REAL NOT NULL DEFAULT 1.0;
ALTER TABLE tile_templates ADD COLUMN recipe_kind TEXT NOT NULL DEFAULT 'custom';
ALTER TABLE tile_templates ADD COLUMN notes TEXT NOT NULL DEFAULT '';
ALTER TABLE tile_templates ADD COLUMN updated_at INTEGER NOT NULL DEFAULT 0;

ALTER TABLE event_tiles ADD COLUMN difficulty TEXT NOT NULL DEFAULT 'medium';
ALTER TABLE event_tiles ADD COLUMN weight INTEGER NOT NULL DEFAULT 2;

-- Scoped PT Events Automation / Bot Bearer Tokens (completely separate from Torn API keys).
-- Raw token (`pte_...`) is displayed once on creation and ONLY stored as a SHA-256 hex hash.
CREATE TABLE IF NOT EXISTS api_tokens (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    token_prefix TEXT NOT NULL,
    token_hash TEXT NOT NULL UNIQUE,
    scopes TEXT NOT NULL,
    created_by_torn_id INTEGER NOT NULL REFERENCES users(torn_id) ON DELETE CASCADE,
    last_used_at INTEGER,
    expires_at INTEGER,
    revoked_at INTEGER,
    created_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_api_tokens_hash ON api_tokens(token_hash);
CREATE INDEX IF NOT EXISTS idx_api_tokens_active ON api_tokens(revoked_at);
