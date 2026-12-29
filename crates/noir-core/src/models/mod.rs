//! Domain types shared by the library engine, the metadata layer and the IPC
//! surface. Types that cross the IPC boundary serialise to camelCase.

pub mod dto;

use serde::{Deserialize, Serialize};

pub use dto::*;

/// The four folder categories understood by the scanner.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, sqlx::Type,
)]
#[serde(rename_all = "kebab-case")]
#[sqlx(type_name = "TEXT", rename_all = "kebab-case")]
pub enum Category {
    Anime,
    AnimeMovie,
    Series,
    Movie,
}

impl Category {
    pub const ALL: [Category; 4] = [
        Category::Anime,
        Category::AnimeMovie,
        Category::Series,
        Category::Movie,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Category::Anime => "anime",
            Category::AnimeMovie => "anime-movie",
            Category::Series => "series",
            Category::Movie => "movie",
        }
    }

    /// Parses the category part of a `Title,category` folder name. Matching is
    /// case-insensitive and tolerant of surrounding whitespace and of
    /// `-`, `_` or a space as the separator in `anime-movie`.
    pub fn parse(raw: &str) -> Option<Self> {
        let key: String = raw
            .trim()
            .to_lowercase()
            .chars()
            .map(|c| {
                if c == '_' || c.is_whitespace() {
                    '-'
                } else {
                    c
                }
            })
            .collect();
        match key.as_str() {
            "anime" => Some(Category::Anime),
            "anime-movie" | "animemovie" | "anime-movies" => Some(Category::AnimeMovie),
            "series" => Some(Category::Series),
            "movie" | "movies" => Some(Category::Movie),
            _ => None,
        }
    }

    /// Movies (live action or anime) are a single playable unit.
    pub fn is_movie(self) -> bool {
        matches!(self, Category::Movie | Category::AnimeMovie)
    }

    pub fn is_anime(self) -> bool {
        matches!(self, Category::Anime | Category::AnimeMovie)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Tmdb,
    Anilist,
}

impl Provider {
    pub fn as_str(self) -> &'static str {
        match self {
            Provider::Tmdb => "tmdb",
            Provider::Anilist => "anilist",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "tmdb" => Some(Provider::Tmdb),
            "anilist" => Some(Provider::Anilist),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MetadataState {
    Pending,
    Matched,
    Manual,
    Ambiguous,
    NotFound,
    NeedsCredentials,
    Error,
}

impl MetadataState {
    pub fn as_str(self) -> &'static str {
        match self {
            MetadataState::Pending => "pending",
            MetadataState::Matched => "matched",
            MetadataState::Manual => "manual",
            MetadataState::Ambiguous => "ambiguous",
            MetadataState::NotFound => "not_found",
            MetadataState::NeedsCredentials => "needs_credentials",
            MetadataState::Error => "error",
        }
    }
    pub fn parse(s: &str) -> Self {
        match s {
            "matched" => MetadataState::Matched,
            "manual" => MetadataState::Manual,
            "ambiguous" => MetadataState::Ambiguous,
            "not_found" => MetadataState::NotFound,
            "needs_credentials" => MetadataState::NeedsCredentials,
            "error" => MetadataState::Error,
            _ => MetadataState::Pending,
        }
    }
    /// States whose provider identity is settled; automatic matching never overrides them.
    pub fn is_resolved(self) -> bool {
        matches!(self, MetadataState::Matched | MetadataState::Manual)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn category_parsing_is_case_and_whitespace_tolerant() {
        assert_eq!(Category::parse("anime"), Some(Category::Anime));
        assert_eq!(Category::parse("  ANIME "), Some(Category::Anime));
        assert_eq!(Category::parse("Anime-Movie"), Some(Category::AnimeMovie));
        assert_eq!(Category::parse("anime movie"), Some(Category::AnimeMovie));
        assert_eq!(Category::parse("anime_movie"), Some(Category::AnimeMovie));
        assert_eq!(Category::parse("Series"), Some(Category::Series));
        assert_eq!(Category::parse("\tMOVIE\n"), Some(Category::Movie));
        assert_eq!(Category::parse("tv"), None);
        assert_eq!(Category::parse(""), None);
    }

    #[test]
    fn category_serialises_as_kebab_case() {
        assert_eq!(
            serde_json::to_string(&Category::AnimeMovie).unwrap(),
            "\"anime-movie\""
        );
        let c: Category = serde_json::from_str("\"series\"").unwrap();
        assert_eq!(c, Category::Series);
    }
}
