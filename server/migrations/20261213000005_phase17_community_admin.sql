ALTER TABLE communities
    ADD COLUMN IF NOT EXISTS banner_key TEXT;

CREATE TABLE IF NOT EXISTS channel_categories (
    id              UUID PRIMARY KEY,
    community_id    UUID NOT NULL REFERENCES communities(id) ON DELETE CASCADE,
    name            TEXT NOT NULL,
    position        INTEGER NOT NULL DEFAULT 0,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT NOW()
);
CREATE INDEX IF NOT EXISTS idx_channel_categories_community
    ON channel_categories(community_id, position);

ALTER TABLE channels
    ADD COLUMN IF NOT EXISTS category_id UUID REFERENCES channel_categories(id) ON DELETE SET NULL;

ALTER TABLE channels
    ADD COLUMN IF NOT EXISTS slowmode_seconds INTEGER NOT NULL DEFAULT 0;

ALTER TABLE community_members
    ADD COLUMN IF NOT EXISTS timed_out_until TIMESTAMPTZ;

CREATE TABLE IF NOT EXISTS community_bans (
    community_id    UUID NOT NULL REFERENCES communities(id) ON DELETE CASCADE,
    user_id         UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    banned_by       UUID NOT NULL REFERENCES users(id),
    reason          TEXT,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (community_id, user_id)
);
CREATE INDEX IF NOT EXISTS idx_community_bans_community
    ON community_bans(community_id, created_at DESC);

CREATE INDEX IF NOT EXISTS idx_audit_logs_community
    ON audit_logs(community_id, created_at DESC);
