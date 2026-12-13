-- Phase 15: Everyday Chat & Social Polish (pins, threads, full-text search, custom server emojis)

ALTER TABLE messages
    ADD COLUMN IF NOT EXISTS pinned_at TIMESTAMPTZ,
    ADD COLUMN IF NOT EXISTS pinned_by UUID REFERENCES users(id) ON DELETE SET NULL,
    ADD COLUMN IF NOT EXISTS thread_root_id UUID REFERENCES messages(id) ON DELETE CASCADE;

CREATE INDEX IF NOT EXISTS idx_messages_content_fts
    ON messages USING GIN (to_tsvector('english', content))
    WHERE deleted_at IS NULL;

CREATE INDEX IF NOT EXISTS idx_messages_channel_pinned
    ON messages(channel_id, pinned_at DESC)
    WHERE pinned_at IS NOT NULL AND deleted_at IS NULL;

CREATE INDEX IF NOT EXISTS idx_messages_thread_root
    ON messages(thread_root_id, id ASC)
    WHERE thread_root_id IS NOT NULL AND deleted_at IS NULL;

CREATE TABLE IF NOT EXISTS community_emojis (
    id              UUID PRIMARY KEY,
    community_id    UUID NOT NULL REFERENCES communities(id) ON DELETE CASCADE,
    name            TEXT NOT NULL,
    uploader_id     UUID NOT NULL REFERENCES users(id),
    storage_key     TEXT NOT NULL UNIQUE,
    mime_type       TEXT NOT NULL,
    animated        BOOLEAN NOT NULL DEFAULT FALSE,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT NOW()
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_community_emojis_name
    ON community_emojis(community_id, LOWER(name));
