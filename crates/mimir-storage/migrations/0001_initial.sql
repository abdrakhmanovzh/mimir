CREATE TABLE items (
    id                 TEXT PRIMARY KEY,
    owner_id           TEXT NOT NULL,
    source_url         TEXT,
    source_domain      TEXT,
    raw_text           TEXT,
    user_note          TEXT,
    user_tags_json     TEXT NOT NULL DEFAULT '[]',
    visibility         TEXT NOT NULL DEFAULT 'private',
    status             TEXT NOT NULL DEFAULT 'pending',
    resolved_kind      TEXT NOT NULL DEFAULT 'unknown',
    resolved_title     TEXT,
    resolved_summary   TEXT,
    resolved_category  TEXT,
    resolved_tags_json TEXT NOT NULL DEFAULT '[]',
    preview_blob_id    TEXT,
    created_at         INTEGER NOT NULL,
    updated_at         INTEGER NOT NULL,
    deleted_at         INTEGER
);

CREATE INDEX idx_items_owner_created ON items (owner_id, created_at DESC, id DESC) WHERE deleted_at IS NULL;
CREATE INDEX idx_items_owner_kind ON items (owner_id, resolved_kind) WHERE deleted_at IS NULL;
CREATE INDEX idx_items_owner_domain ON items (owner_id, source_domain) WHERE deleted_at IS NULL;

CREATE TABLE blobs (
    id          TEXT PRIMARY KEY,
    owner_id    TEXT NOT NULL,
    item_id     TEXT NOT NULL REFERENCES items(id) ON DELETE CASCADE,
    role        TEXT NOT NULL,
    mime_type   TEXT NOT NULL,
    byte_size   INTEGER NOT NULL,
    sha256      TEXT NOT NULL,
    filename    TEXT,
    width       INTEGER,
    height      INTEGER,
    storage_key TEXT NOT NULL,
    created_at  INTEGER NOT NULL
);

CREATE INDEX idx_blobs_item ON blobs (item_id);
CREATE INDEX idx_blobs_owner_sha ON blobs (owner_id, sha256);

CREATE TABLE item_enrichments (
    item_id        TEXT NOT NULL REFERENCES items(id) ON DELETE CASCADE,
    plugin_id      TEXT NOT NULL,
    stage          TEXT NOT NULL,
    detected_kind  TEXT,
    title          TEXT,
    summary        TEXT,
    extracted_text TEXT,
    category       TEXT,
    auto_tags_json TEXT NOT NULL DEFAULT '[]',
    confidence     REAL,
    data_json      TEXT NOT NULL DEFAULT '{}',
    error          TEXT,
    updated_at     INTEGER NOT NULL,
    PRIMARY KEY (item_id, plugin_id, stage)
);

CREATE TABLE collections (
    id         TEXT PRIMARY KEY,
    owner_id   TEXT NOT NULL,
    name       TEXT NOT NULL,
    kind       TEXT NOT NULL,
    query      TEXT,
    visibility TEXT NOT NULL DEFAULT 'private',
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE INDEX idx_collections_owner ON collections (owner_id, created_at DESC);

CREATE TABLE collection_items (
    collection_id TEXT NOT NULL REFERENCES collections(id) ON DELETE CASCADE,
    item_id       TEXT NOT NULL REFERENCES items(id) ON DELETE CASCADE,
    added_at      INTEGER NOT NULL,
    PRIMARY KEY (collection_id, item_id)
);

CREATE TABLE jobs (
    id           TEXT PRIMARY KEY,
    owner_id     TEXT NOT NULL,
    item_id      TEXT NOT NULL REFERENCES items(id) ON DELETE CASCADE,
    stage        TEXT NOT NULL,
    plugin_id    TEXT,
    status       TEXT NOT NULL DEFAULT 'queued',
    attempts     INTEGER NOT NULL DEFAULT 0,
    max_attempts INTEGER NOT NULL DEFAULT 3,
    run_after    INTEGER NOT NULL,
    last_error   TEXT,
    created_at   INTEGER NOT NULL,
    updated_at   INTEGER NOT NULL
);

CREATE INDEX idx_jobs_poll ON jobs (status, run_after, created_at);

CREATE TABLE plugin_kv (
    plugin_id  TEXT NOT NULL,
    owner_id   TEXT NOT NULL,
    key        TEXT NOT NULL,
    value_json TEXT NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (plugin_id, owner_id, key)
);

CREATE VIRTUAL TABLE items_fts USING fts5 (
    item_id UNINDEXED,
    owner_id UNINDEXED,
    title,
    summary,
    user_note,
    raw_text,
    extracted_text,
    tags,
    source_url,
    tokenize = 'unicode61 remove_diacritics 2'
);
