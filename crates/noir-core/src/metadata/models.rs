//! Provider-neutral metadata records.
//!
//! The TMDB and AniList clients translate their very different wire formats
//! into these types; everything above the clients (matching, caching, applying
//! results to the library) only ever sees them. They are serialised as the
//! payload of the SQLite metadata cache, so every field added later must have a
//! serde default.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::config::settings::TitleLanguage;
use crate::models::{Category, MediaExtra, Provider, SeasonExtra, SeasonSource};

/// A remote image: an absolute URL plus the size variant it was requested at
/// (`w500`, `w1280`, `extraLarge`, ...). The artwork cache downloads it lazily.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageRef {
    pub url: String,
    pub variant: String,
}

/// What a search is looking for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchRequest {
    pub title: String,
    pub year: Option<u16>,
    pub category: Category,
    /// Manual searches look at every format; automatic matching only at the formats
    /// that fit the category (an `anime-movie` folder only matches movies).
    pub all_formats: bool,
}

/// One search result. Cheap to produce, enough to score and to show in the
/// manual selection screen.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Candidate {
    pub provider: Provider,
    pub external_id: String,
    pub title: String,
    #[serde(default)]
    pub original_title: Option<String>,
    /// Every other title the provider knows (English / romaji / native /
    /// synonyms / alternative titles). Used for matching only.
    #[serde(default)]
    pub alt_titles: Vec<String>,
    #[serde(default)]
    pub year: Option<i32>,
    #[serde(default)]
    pub overview: Option<String>,
    #[serde(default)]
    pub poster: Option<ImageRef>,
    #[serde(default)]
    pub rating: Option<f64>,
    #[serde(default)]
    pub popularity: Option<f64>,
    /// Provider format: `MOVIE`, `TV`, `OVA`, ... for AniList; `movie` / `tv` for TMDB.
    #[serde(default)]
    pub format: Option<String>,
    #[serde(default)]
    pub episode_count: Option<u32>,
    /// Adult content flag (filtered unless the user opted in).
    #[serde(default)]
    pub adult: bool,
}

impl Candidate {
    /// Every title this candidate can be known by.
    pub fn all_titles(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.title.as_str())
            .chain(self.original_title.as_deref())
            .chain(self.alt_titles.iter().map(String::as_str))
    }
}

/// One season of a title, with everything the provider says about *that season*.
///
/// TMDB lists the seasons of a show (and answers one request per season for the details); AniList has no
/// seasons: each cour is an entry of its own and the entries are linked by PREQUEL / SEQUEL relations, so
/// a season there is the data of one entry (see `metadata::seasons`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct SeasonInfo {
    pub number: i32,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub overview: Option<String>,
    #[serde(default)]
    pub air_date: Option<String>,
    #[serde(default)]
    pub episode_count: Option<u32>,
    #[serde(default)]
    pub poster: Option<ImageRef>,
    /// TMDB: the season's id. AniList: the id of the entry that is the season.
    #[serde(default)]
    pub external_id: Option<String>,
    /// The provider this record is from; `None` = the title's own provider.
    #[serde(default)]
    pub provider: Option<Provider>,
    #[serde(default)]
    pub source: SeasonSource,
    #[serde(default)]
    pub original_title: Option<String>,
    /// TMDB has no season backdrops (only posters); an AniList entry has its banner.
    #[serde(default)]
    pub backdrop: Option<ImageRef>,
    /// 0-10, like `MediaMetadata::rating`.
    #[serde(default)]
    pub rating: Option<f64>,
    #[serde(default)]
    pub vote_count: Option<u32>,
    #[serde(default)]
    pub year: Option<i32>,
    #[serde(default)]
    pub extra: SeasonExtra,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EpisodeMetadata {
    pub season: i32,
    pub number: i32,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub overview: Option<String>,
    #[serde(default)]
    pub air_date: Option<String>,
    #[serde(default)]
    pub runtime_minutes: Option<u32>,
    #[serde(default)]
    pub still: Option<ImageRef>,
    /// 0-10, with the number of votes behind it (TMDB).
    #[serde(default)]
    pub rating: Option<f64>,
    #[serde(default)]
    pub vote_count: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SeasonDetails {
    pub info: SeasonInfo,
    pub episodes: Vec<EpisodeMetadata>,
}

/// Everything the provider knows about one title.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MediaMetadata {
    pub provider: Provider,
    pub external_id: String,
    pub title: String,
    #[serde(default)]
    pub original_title: Option<String>,
    #[serde(default)]
    pub alt_titles: Vec<String>,
    #[serde(default)]
    pub year: Option<i32>,
    #[serde(default)]
    pub overview: Option<String>,
    /// Normalised to a 0-10 scale (AniList's 0-100 is divided by ten).
    #[serde(default)]
    pub rating: Option<f64>,
    #[serde(default)]
    pub vote_count: Option<u32>,
    #[serde(default)]
    pub popularity: Option<f64>,
    #[serde(default)]
    pub genres: Vec<String>,
    /// Movie runtime in minutes. Per-episode durations live in `extra`.
    #[serde(default)]
    pub runtime_minutes: Option<u32>,
    #[serde(default)]
    pub season_count: Option<u32>,
    /// Episodes the provider says exist. Never confused with local counts.
    #[serde(default)]
    pub episode_count: Option<u32>,
    #[serde(default)]
    pub poster: Option<ImageRef>,
    #[serde(default)]
    pub backdrop: Option<ImageRef>,
    /// Format, status, tags, studios, related titles, language titles ...
    #[serde(default)]
    pub extra: MediaExtra,
    /// Identifiers on other services (`imdb`, `tvdb`, `mal`, `anilist`, `tmdb`).
    #[serde(default)]
    pub external_ids: BTreeMap<String, String>,
    /// TMDB: the list of seasons (without their episodes).
    #[serde(default)]
    pub seasons: Vec<SeasonInfo>,
    /// Episodes delivered together with the details (AniList streaming episodes).
    #[serde(default)]
    pub episodes: Vec<EpisodeMetadata>,
    /// The title is a sequel/continuation of another entry (AniList PREQUEL).
    /// Episode numbers of such entries do not line up with absolute numbering.
    #[serde(default)]
    pub is_sequel: bool,
    /// AniList: the PREQUEL / SEQUEL relations of the entry, as the provider states them.
    /// `None` = the record predates this field (a payload cached by an older version): the relations are
    /// *unknown*, which is not the same as "there are none" (`Some(vec![])`).
    #[serde(default)]
    pub series_links: Option<Vec<SeriesLink>>,
    /// AniList: the first airing as `YYYY-MM-DD`, when the provider knows the whole date. TMDB's
    /// dates live on the seasons and episodes.
    #[serde(default)]
    pub start_date: Option<String>,
}

/// Which way a [`SeriesLink`] points.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LinkDirection {
    Prequel,
    Sequel,
    /// The entry hangs off another one (AniList PARENT: a side story, a spin-off, an extra). Not a
    /// season of anything: it only exists so that such an entry is never taken for a first season.
    Parent,
}

/// A PREQUEL, SEQUEL or PARENT relation of an AniList entry. Season resolution follows PREQUEL and
/// SEQUEL and nothing else: side stories, spin-offs, alternatives, summaries and compilations are
/// different works, not seasons.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeriesLink {
    pub direction: LinkDirection,
    pub external_id: String,
    /// The provider's own format name of the other entry: `TV`, `TV_SHORT`, `MOVIE`, `OVA`, `ONA`,
    /// `SPECIAL` ...
    #[serde(default)]
    pub format: Option<String>,
}

/// TMDB image configuration (`/configuration`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageConfig {
    pub base_url: String,
    pub poster_sizes: Vec<String>,
    pub backdrop_sizes: Vec<String>,
    pub still_sizes: Vec<String>,
}

impl Default for ImageConfig {
    /// The values TMDB has documented for years; used until (or unless) the
    /// live configuration could be fetched.
    fn default() -> Self {
        Self {
            base_url: "https://image.tmdb.org/t/p/".into(),
            poster_sizes: ["w92", "w154", "w185", "w342", "w500", "w780", "original"]
                .map(String::from)
                .to_vec(),
            backdrop_sizes: ["w300", "w780", "w1280", "original"]
                .map(String::from)
                .to_vec(),
            still_sizes: ["w92", "w185", "w300", "original"]
                .map(String::from)
                .to_vec(),
        }
    }
}

impl ImageConfig {
    /// The smallest advertised size that is at least `want_width` wide; the
    /// largest one when none is big enough.
    pub fn pick(sizes: &[String], want_width: u32) -> String {
        let mut best: Option<(u32, &String)> = None;
        let mut largest: Option<(u32, &String)> = None;
        for s in sizes {
            let Some(w) = s.strip_prefix('w').and_then(|n| n.parse::<u32>().ok()) else {
                continue;
            };
            if w >= want_width && best.map(|(b, _)| w < b).unwrap_or(true) {
                best = Some((w, s));
            }
            if largest.map(|(l, _)| w > l).unwrap_or(true) {
                largest = Some((w, s));
            }
        }
        best.or(largest)
            .map(|(_, s)| s.clone())
            .unwrap_or_else(|| "original".to_string())
    }

    pub fn url(&self, size: &str, path: &str) -> String {
        let base = self.base_url.trim_end_matches('/');
        format!("{base}/{size}/{}", path.trim_start_matches('/'))
    }
}

/// The title to show, following the user's language preference and falling back
/// to whatever the provider does have. Blank strings count as absent.
pub fn display_title(
    preference: TitleLanguage,
    english: Option<&str>,
    romaji: Option<&str>,
    native: Option<&str>,
) -> Option<String> {
    fn clean(s: Option<&str>) -> Option<&str> {
        s.map(str::trim).filter(|s| !s.is_empty())
    }
    let (e, r, n) = (clean(english), clean(romaji), clean(native));
    let order = match preference {
        TitleLanguage::English => [e, r, n],
        TitleLanguage::Romaji => [r, e, n],
        TitleLanguage::Native => [n, r, e],
    };
    order.into_iter().flatten().next().map(str::to_string)
}

/// Provider supplied image URLs are untrusted input: only plain `http(s)` URLs
/// without embedded credentials are ever handed to the artwork downloader.
pub fn clean_image_url(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() || raw.len() > 2048 {
        return None;
    }
    let url = reqwest::Url::parse(raw).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    Some(url.to_string())
}

/// A trending entry for the Discover shelf.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrendingItem {
    pub candidate: Candidate,
    /// `movie` | `series` | `anime`
    pub kind: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_smallest_sufficient_image_size() {
        let cfg = ImageConfig::default();
        assert_eq!(ImageConfig::pick(&cfg.poster_sizes, 400), "w500");
        assert_eq!(ImageConfig::pick(&cfg.poster_sizes, 500), "w500");
        assert_eq!(ImageConfig::pick(&cfg.backdrop_sizes, 1200), "w1280");
        assert_eq!(ImageConfig::pick(&cfg.still_sizes, 300), "w300");
        // nothing large enough: the biggest numbered size, never `original` (which can be 20 MB)
        assert_eq!(ImageConfig::pick(&cfg.still_sizes, 5000), "w300");
        assert_eq!(ImageConfig::pick(&[], 300), "original");
    }

    #[test]
    fn builds_image_urls_without_double_slashes() {
        let cfg = ImageConfig::default();
        assert_eq!(
            cfg.url("w500", "/abc.jpg"),
            "https://image.tmdb.org/t/p/w500/abc.jpg"
        );
        let cfg = ImageConfig {
            base_url: "https://img.example/t/p".into(),
            ..ImageConfig::default()
        };
        assert_eq!(cfg.url("w92", "x.png"), "https://img.example/t/p/w92/x.png");
    }

    #[test]
    fn candidates_list_all_titles_once_each_in_priority_order() {
        let c = Candidate {
            provider: Provider::Tmdb,
            external_id: "1".into(),
            title: "A".into(),
            original_title: Some("B".into()),
            alt_titles: vec!["C".into()],
            year: None,
            overview: None,
            poster: None,
            rating: None,
            popularity: None,
            format: None,
            episode_count: None,
            adult: false,
        };
        assert_eq!(c.all_titles().collect::<Vec<_>>(), vec!["A", "B", "C"]);
    }

    #[test]
    fn display_titles_follow_the_preference_and_fall_back() {
        use TitleLanguage::*;
        let all = (
            Some("Attack on Titan"),
            Some("Shingeki no Kyojin"),
            Some("進撃の巨人"),
        );
        assert_eq!(
            display_title(English, all.0, all.1, all.2).as_deref(),
            Some("Attack on Titan")
        );
        assert_eq!(
            display_title(Romaji, all.0, all.1, all.2).as_deref(),
            Some("Shingeki no Kyojin")
        );
        assert_eq!(
            display_title(Native, all.0, all.1, all.2).as_deref(),
            Some("進撃の巨人")
        );
        // English is missing (very common on AniList): romaji, then native
        assert_eq!(
            display_title(English, None, Some("Kimi no Na wa."), Some("君の名は。")).as_deref(),
            Some("Kimi no Na wa.")
        );
        assert_eq!(
            display_title(English, Some("  "), None, Some("君の名は。")).as_deref(),
            Some("君の名は。")
        );
        assert_eq!(
            display_title(Native, None, Some("Romaji only"), None).as_deref(),
            Some("Romaji only")
        );
        assert_eq!(display_title(English, None, Some(""), None), None);
    }

    #[test]
    fn only_plain_http_image_urls_are_accepted() {
        assert_eq!(
            clean_image_url(" https://s4.anilist.co/file/a.jpg ").as_deref(),
            Some("https://s4.anilist.co/file/a.jpg")
        );
        assert!(clean_image_url("http://127.0.0.1:9/x.png").is_some());
        for bad in [
            "",
            "   ",
            "file:///etc/passwd",
            "data:image/png;base64,AAAA",
            "ftp://h/x.png",
            "javascript:alert(1)",
            "https://user:pw@h/x.png",
            "not a url",
            "//h/x.png",
        ] {
            assert!(clean_image_url(bad).is_none(), "{bad:?}");
        }
        assert!(clean_image_url(&format!("https://h/{}", "a".repeat(3000))).is_none());
    }

    #[test]
    fn cached_payloads_tolerate_missing_fields() {
        // a payload written by an older version (no `episodes`, no `is_sequel`) still loads
        let json = r#"{"provider":"tmdb","external_id":"1","title":"T"}"#;
        let m: MediaMetadata = serde_json::from_str(json).unwrap();
        assert!(m.episodes.is_empty() && !m.is_sequel && m.genres.is_empty());
    }
}
