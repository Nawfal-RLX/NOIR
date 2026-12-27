-- NOIR schema v1
--
-- Design notes
--  * `episodes` rows are *logical* episodes (media item + season + number). They
--    may come from provider metadata, from local files, or both. Watch progress
--    hangs off the logical episode, so renaming / moving / temporarily losing a
--    file never loses history.
--  * `file_entries` are physical files. A file is linked to at most one logical
--    episode; several files may map to the same episode (duplicates/versions).
--  * Aggregate counters on `media_items` (local/watched) are maintained inside the
--    same transaction as every mutation (see database::counters) and can always be
--    re-derived and verified from the base tables.
--  * Artwork bytes never live in SQLite; only identities and cache bookkeeping.

CREATE TABLE library_roots (
    id                      INTEGER PRIMARY KEY AUTOINCREMENT,
    path                    TEXT    NOT NULL UNIQUE,
    label                   TEXT,
    enabled                 INTEGER NOT NULL DEFAULT 1,
    created_at              INTEGER NOT NULL,
    last_scan_started_at    INTEGER,
    last_scan_finished_at   INTEGER,
    last_successful_scan_at INTEGER
);

CREATE TABLE media_items (
    id                      INTEGER PRIMARY KEY AUTOINCREMENT,
    root_id                 INTEGER NOT NULL REFERENCES library_roots(id) ON DELETE CASCADE,
    folder_path             TEXT    NOT NULL UNIQUE,
    folder_name             TEXT    NOT NULL,
    category                TEXT    NOT NULL CHECK (category IN ('anime','anime-movie','series','movie')),
    folder_title            TEXT    NOT NULL,
    folder_year             INTEGER,

    title                   TEXT    NOT NULL,
    normalized_title        TEXT    NOT NULL,
    original_title          TEXT,
    alt_titles              TEXT    NOT NULL DEFAULT '[]',
    release_year            INTEGER,
    description             TEXT,
    rating                  REAL,
    vote_count              INTEGER,
    popularity              REAL,
    runtime_minutes         INTEGER,
    genres                  TEXT    NOT NULL DEFAULT '[]',
    season_count            INTEGER,
    metadata_episode_count  INTEGER,
    -- provider specific display data (status, format, tags, related, titles, ...)
    extra                   TEXT    NOT NULL DEFAULT '{}',

    -- Keys into `artwork_cache` (the remote location lives there, never here).
    poster_cache_key        TEXT,
    backdrop_cache_key      TEXT,

    metadata_provider       TEXT,
    external_metadata_id    TEXT,
    external_ids            TEXT    NOT NULL DEFAULT '{}',
    metadata_state          TEXT    NOT NULL DEFAULT 'pending'
        CHECK (metadata_state IN ('pending','matched','manual','ambiguous','not_found','needs_credentials','error')),
    metadata_error          TEXT,
    metadata_attempts       INTEGER NOT NULL DEFAULT 0,
    last_metadata_attempt   INTEGER,
    last_metadata_refresh   INTEGER,

    local_episode_count     INTEGER NOT NULL DEFAULT 0,
    watched_local_count     INTEGER NOT NULL DEFAULT 0,
    -- local, unwatched episodes flagged `new_since` (drives "New Episodes")
    new_local_count         INTEGER NOT NULL DEFAULT 0,
    last_watched_at         INTEGER,
    last_local_added_at     INTEGER,

    search_text             TEXT    NOT NULL DEFAULT '',
    missing_on_disk         INTEGER NOT NULL DEFAULT 0,
    created_at              INTEGER NOT NULL,
    updated_at              INTEGER NOT NULL
);

CREATE INDEX idx_media_root        ON media_items(root_id);
CREATE INDEX idx_media_category    ON media_items(category);
CREATE INDEX idx_media_norm_title  ON media_items(normalized_title);
CREATE INDEX idx_media_created     ON media_items(created_at DESC);
CREATE INDEX idx_media_watched_at  ON media_items(last_watched_at DESC);
CREATE INDEX idx_media_state       ON media_items(metadata_state);
CREATE INDEX idx_media_year        ON media_items(release_year);
CREATE INDEX idx_media_rating      ON media_items(rating);

CREATE TABLE seasons (
    id                      INTEGER PRIMARY KEY AUTOINCREMENT,
    media_item_id           INTEGER NOT NULL REFERENCES media_items(id) ON DELETE CASCADE,
    season_number           INTEGER NOT NULL,
    title                   TEXT,
    overview                TEXT,
    air_date                TEXT,
    poster_cache_key        TEXT,
    metadata_episode_count  INTEGER,
    external_id             TEXT,
    source                  TEXT,
    created_at              INTEGER NOT NULL,
    updated_at              INTEGER NOT NULL,
    UNIQUE (media_item_id, season_number)
);

CREATE TABLE episodes (
    id                      INTEGER PRIMARY KEY AUTOINCREMENT,
    media_item_id           INTEGER NOT NULL REFERENCES media_items(id) ON DELETE CASCADE,
    season_number           INTEGER NOT NULL,
    episode_number          INTEGER NOT NULL,
    title                   TEXT,
    title_norm              TEXT,
    description             TEXT,
    air_date                TEXT,
    duration_seconds        INTEGER,
    still_cache_key         TEXT,
    -- 'tmdb' | 'anilist' | 'tmdb-fallback' | NULL (no provider data, never invented)
    metadata_source         TEXT,
    -- set when the episode was attached by an incremental sync (drives "New Episodes")
    new_since               INTEGER,
    created_at              INTEGER NOT NULL,
    updated_at              INTEGER NOT NULL,
    UNIQUE (media_item_id, season_number, episode_number)
);

CREATE INDEX idx_episodes_media     ON episodes(media_item_id);
CREATE INDEX idx_episodes_new       ON episodes(new_since) WHERE new_since IS NOT NULL;
CREATE INDEX idx_episodes_title     ON episodes(title_norm);

CREATE TABLE file_entries (
    id                      INTEGER PRIMARY KEY AUTOINCREMENT,
    media_item_id           INTEGER NOT NULL REFERENCES media_items(id) ON DELETE CASCADE,
    path                    TEXT    NOT NULL UNIQUE,
    rel_path                TEXT    NOT NULL,
    file_name               TEXT    NOT NULL,
    size                    INTEGER NOT NULL,
    mtime_ms                INTEGER NOT NULL,
    file_key                TEXT,
    status                  TEXT    NOT NULL DEFAULT 'present' CHECK (status IN ('present','missing')),
    role                    TEXT    NOT NULL DEFAULT 'episode' CHECK (role IN ('episode','extra')),
    parsed_season           INTEGER,
    parsed_episode          INTEGER,
    parsed_episode_end      INTEGER,
    numbering               TEXT    NOT NULL DEFAULT 'season' CHECK (numbering IN ('season','absolute','assumed','movie','none')),
    parse_source            TEXT    NOT NULL DEFAULT '',
    file_title              TEXT,
    manual_override         INTEGER NOT NULL DEFAULT 0,
    episode_id              INTEGER REFERENCES episodes(id) ON DELETE SET NULL,
    discovered_incrementally INTEGER NOT NULL DEFAULT 0,
    first_seen_at           INTEGER NOT NULL,
    last_seen_at            INTEGER NOT NULL,
    missing_since           INTEGER
);

CREATE INDEX idx_files_media        ON file_entries(media_item_id);
CREATE INDEX idx_files_episode      ON file_entries(episode_id, status);
CREATE INDEX idx_files_status       ON file_entries(status);
CREATE INDEX idx_files_key          ON file_entries(file_key) WHERE file_key IS NOT NULL;

CREATE TABLE watch_progress (
    episode_id              INTEGER PRIMARY KEY REFERENCES episodes(id) ON DELETE CASCADE,
    media_item_id           INTEGER NOT NULL REFERENCES media_items(id) ON DELETE CASCADE,
    position_seconds        REAL    NOT NULL DEFAULT 0,
    duration_seconds        REAL,
    watched                 INTEGER NOT NULL DEFAULT 0,
    completed_at            INTEGER,
    last_watched_at         INTEGER,
    play_count              INTEGER NOT NULL DEFAULT 0,
    updated_at              INTEGER NOT NULL
);

CREATE INDEX idx_progress_media     ON watch_progress(media_item_id);
CREATE INDEX idx_progress_recent    ON watch_progress(last_watched_at DESC);

CREATE TABLE watch_history (
    id                      INTEGER PRIMARY KEY AUTOINCREMENT,
    episode_id              INTEGER NOT NULL REFERENCES episodes(id) ON DELETE CASCADE,
    media_item_id           INTEGER NOT NULL REFERENCES media_items(id) ON DELETE CASCADE,
    started_at              INTEGER NOT NULL,
    ended_at                INTEGER NOT NULL,
    start_position          REAL    NOT NULL DEFAULT 0,
    end_position            REAL    NOT NULL DEFAULT 0,
    duration_seconds        REAL,
    completed               INTEGER NOT NULL DEFAULT 0
);

CREATE INDEX idx_history_recent     ON watch_history(ended_at DESC);

CREATE TABLE favorites (
    media_item_id           INTEGER PRIMARY KEY REFERENCES media_items(id) ON DELETE CASCADE,
    added_at                INTEGER NOT NULL
);

CREATE TABLE metadata_cache (
    provider                TEXT    NOT NULL,
    kind                    TEXT    NOT NULL,
    cache_key               TEXT    NOT NULL,
    payload                 TEXT    NOT NULL,
    etag                    TEXT,
    fetched_at              INTEGER NOT NULL,
    expires_at              INTEGER NOT NULL,
    PRIMARY KEY (provider, kind, cache_key)
);

-- One row per image the application wants. The bytes live on disk
-- (`<cache>/artwork/<key>.<ext>`), never in SQLite. A row is created as soon as
-- an image is *referenced* (`pending`), so the artwork protocol can download it
-- on demand and a background worker can prefetch it. `evicted` rows were
-- downloaded once and removed again (cache limit, "clear cache"): they are
-- fetched again when someone looks at them, but never prefetched.
CREATE TABLE artwork_cache (
    cache_key               TEXT    PRIMARY KEY,
    provider                TEXT    NOT NULL,
    kind                    TEXT    NOT NULL,
    variant                 TEXT    NOT NULL,
    remote                  TEXT    NOT NULL,
    status                  TEXT    NOT NULL DEFAULT 'pending' CHECK (status IN ('pending','ready','failed','evicted')),
    local_path              TEXT,
    content_type            TEXT,
    bytes                   INTEGER NOT NULL DEFAULT 0,
    attempts                INTEGER NOT NULL DEFAULT 0,
    last_error              TEXT,
    next_attempt_at         INTEGER,
    created_at              INTEGER NOT NULL,
    fetched_at              INTEGER,
    last_access_at          INTEGER
);

CREATE INDEX idx_artwork_status ON artwork_cache(status, next_attempt_at);

CREATE TABLE app_settings (
    key                     TEXT    PRIMARY KEY,
    value                   TEXT    NOT NULL,
    updated_at              INTEGER NOT NULL
);

CREATE TABLE ignored_discoveries (
    id                      INTEGER PRIMARY KEY AUTOINCREMENT,
    kind                    TEXT    NOT NULL CHECK (kind IN ('new_media','new_episodes')),
    folder_path             TEXT    NOT NULL,
    title                   TEXT,
    detail                  TEXT    NOT NULL DEFAULT '[]',
    created_at              INTEGER NOT NULL,
    UNIQUE (kind, folder_path)
);

CREATE TABLE discoveries (
    id                      INTEGER PRIMARY KEY AUTOINCREMENT,
    kind                    TEXT    NOT NULL CHECK (kind IN ('new_media','new_episodes')),
    state                   TEXT    NOT NULL DEFAULT 'pending' CHECK (state IN ('pending','imported','ignored','obsolete')),
    root_id                 INTEGER NOT NULL REFERENCES library_roots(id) ON DELETE CASCADE,
    media_item_id           INTEGER REFERENCES media_items(id) ON DELETE CASCADE,
    folder_path             TEXT    NOT NULL,
    folder_name             TEXT    NOT NULL,
    category                TEXT    NOT NULL,
    title                   TEXT    NOT NULL,
    year                    INTEGER,
    file_count              INTEGER NOT NULL DEFAULT 0,
    files                   TEXT    NOT NULL DEFAULT '[]',
    notified_at             INTEGER,
    created_at              INTEGER NOT NULL,
    updated_at              INTEGER NOT NULL,
    resolved_at             INTEGER
);

CREATE UNIQUE INDEX idx_discoveries_pending ON discoveries(kind, folder_path) WHERE state = 'pending';
CREATE INDEX idx_discoveries_state ON discoveries(state);

CREATE TABLE scan_jobs (
    id                      INTEGER PRIMARY KEY AUTOINCREMENT,
    root_id                 INTEGER REFERENCES library_roots(id) ON DELETE SET NULL,
    kind                    TEXT    NOT NULL,
    state                   TEXT    NOT NULL DEFAULT 'running'
        CHECK (state IN ('running','completed','cancelled','failed','interrupted')),
    started_at              INTEGER NOT NULL,
    finished_at             INTEGER,
    stats                   TEXT    NOT NULL DEFAULT '{}',
    error                   TEXT
);

CREATE TABLE sync_jobs (
    id                      INTEGER PRIMARY KEY AUTOINCREMENT,
    operations              TEXT    NOT NULL,
    state                   TEXT    NOT NULL DEFAULT 'running'
        CHECK (state IN ('running','completed','cancelled','failed','interrupted')),
    started_at              INTEGER NOT NULL,
    finished_at             INTEGER,
    summary                 TEXT    NOT NULL DEFAULT '{}',
    error                   TEXT
);

-- Refresh requests that could not run (offline / missing credentials) and are
-- retried once the provider becomes reachable again.
CREATE TABLE refresh_queue (
    media_item_id           INTEGER PRIMARY KEY REFERENCES media_items(id) ON DELETE CASCADE,
    fields                  TEXT    NOT NULL DEFAULT '[]',
    requested_at            INTEGER NOT NULL
);
