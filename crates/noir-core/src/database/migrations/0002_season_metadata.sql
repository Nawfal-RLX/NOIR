-- 0002: season-specific metadata.
--
-- 0001 gave a season a title, an overview, an air date, a poster and an episode count. A season is now a
-- record of its own: its own artwork, rating, provider entry and update time, so that choosing a season
-- on the details page can show that season and not the series.
--
-- Nothing is rebuilt and nothing is dropped: every change below adds a column, so the seasons, episodes,
-- watched marks, positions, favourites, file paths and cached artwork that exist keep their rows and
-- their values. The two UPDATE statements only fill the new columns from what the old rows already say.

-- the title in the language of the provider's original release (AniList: native), when it differs
ALTER TABLE seasons ADD COLUMN original_title      TEXT;
-- TMDB has no season backdrops; AniList has a banner per entry. NULL means "none: show the series'".
ALTER TABLE seasons ADD COLUMN backdrop_cache_key  TEXT;
ALTER TABLE seasons ADD COLUMN rating              REAL;
ALTER TABLE seasons ADD COLUMN vote_count          INTEGER;
ALTER TABLE seasons ADD COLUMN release_year        INTEGER;
-- what only some providers know about a season (AniList: format, status, genres, tags, studios, the
-- title variants, the length of an episode) as JSON, like media_items.extra
ALTER TABLE seasons ADD COLUMN extra               TEXT NOT NULL DEFAULT '{}';
-- Where the season's data came from (`source` says which provider, `external_id` which entry of it):
--   'provider' the series' own provider lists the season (a TMDB season of the show)
--   'sequel'   found by following the provider's TV sequel relations (an AniList sequel entry)
--   'manual'   chosen by the person; automatic matching never replaces it
ALTER TABLE seasons ADD COLUMN source_type         TEXT NOT NULL DEFAULT 'provider'
    CHECK (source_type IN ('provider', 'sequel', 'manual'));
-- when the provider was last asked for this season (NULL: never)
ALTER TABLE seasons ADD COLUMN metadata_updated_at INTEGER;

UPDATE seasons SET metadata_updated_at = updated_at WHERE source IS NOT NULL;
UPDATE seasons SET release_year = CAST(substr(air_date, 1, 4) AS INTEGER)
 WHERE release_year IS NULL AND air_date GLOB '[0-9][0-9][0-9][0-9]*';

-- an episode's own score, as TMDB gives it
ALTER TABLE episodes ADD COLUMN rating             REAL;
ALTER TABLE episodes ADD COLUMN vote_count         INTEGER;
