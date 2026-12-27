//! Pure parsing of folder and file names. No I/O happens here, which keeps the
//! rules easy to test exhaustively.
//!
//! Folder convention: `Title,category` (e.g. `The Matrix (1999),movie`).
//! Episode naming: `S01E02`, `1x02`, `Season 1/Episode 02`, `S2/E01`,
//! anime style `Show - 05`, and so on. A season directory such as `S2` or
//! `Season 02` supplies the season for files that do not carry one.

use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;

use crate::models::Category;

pub const VIDEO_EXTENSIONS: &[&str] = &[
    "mkv", "mp4", "avi", "mov", "webm", "m4v", "ts", "m2ts", "wmv", "flv", "mpg", "mpeg",
];

// ---------------------------------------------------------------------------
// Folder names
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedFolder {
    /// Display-ready title (separators normalised, year removed).
    pub title: String,
    pub category: Category,
    pub year: Option<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FolderParseError {
    /// No comma: this is not a categorised media folder.
    NoSeparator,
    EmptyTitle,
    EmptyCategory,
    UnknownCategory(String),
}

impl FolderParseError {
    pub fn describe(&self) -> String {
        match self {
            Self::NoSeparator => "Folder name has no ',category' suffix".into(),
            Self::EmptyTitle => "Folder name has no title before the comma".into(),
            Self::EmptyCategory => "Folder name has nothing after the comma".into(),
            Self::UnknownCategory(c) => {
                format!("Unknown category “{c}” (use anime, anime-movie, series or movie)")
            }
        }
    }
}

/// Parses a `Title,category` folder name. The *last* comma separates the
/// category so titles may themselves contain commas.
pub fn parse_folder_name(name: &str) -> Result<ParsedFolder, FolderParseError> {
    let name = name.trim();
    let idx = name.rfind(',').ok_or(FolderParseError::NoSeparator)?;
    let raw_title = name[..idx].trim();
    let raw_cat = name[idx + 1..].trim();
    if raw_title.is_empty() {
        return Err(FolderParseError::EmptyTitle);
    }
    if raw_cat.is_empty() {
        return Err(FolderParseError::EmptyCategory);
    }
    let category = Category::parse(raw_cat)
        .ok_or_else(|| FolderParseError::UnknownCategory(raw_cat.to_string()))?;
    let (title, year) = extract_year(raw_title);
    let title = prettify_title(&title);
    if title.is_empty() {
        return Err(FolderParseError::EmptyTitle);
    }
    Ok(ParsedFolder {
        title,
        category,
        year,
    })
}

static RE_BRACKET_YEAR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[\(\[]\s*((?:19|20)\d{2})\s*[\)\]]").unwrap());
static RE_DOTTED_YEAR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[._-]((?:19|20)\d{2})$").unwrap());

fn current_year() -> u16 {
    // Good enough for plausibility checks; avoids a date-time dependency.
    let secs = crate::util::now_secs();
    (1970 + secs / 31_556_952) as u16
}

/// Returns the title without the year, and the year if one was found.
/// * `(1999)` / `[1999]` anywhere -> always a year.
/// * `.1999` / `_1999` suffix on a "scene style" name (no spaces) -> a year
///   when something else precedes it and it is not in the future.
pub fn extract_year(title: &str) -> (String, Option<u16>) {
    if let Some(caps) = RE_BRACKET_YEAR.captures_iter(title).last() {
        let year: u16 = caps[1].parse().unwrap_or(0);
        let whole = caps.get(0).unwrap();
        let mut s = String::with_capacity(title.len());
        s.push_str(&title[..whole.start()]);
        s.push(' ');
        s.push_str(&title[whole.end()..]);
        let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
        if !s.is_empty() {
            return (s, Some(year));
        }
    }
    if !title.contains(' ') {
        if let Some(caps) = RE_DOTTED_YEAR.captures(title) {
            let year: u16 = caps[1].parse().unwrap_or(0);
            let whole = caps.get(0).unwrap();
            let rest = &title[..whole.start()];
            if !rest.is_empty() && year <= current_year() + 1 {
                return (rest.to_string(), Some(year));
            }
        }
    }
    (title.to_string(), None)
}

const SMALL_WORDS: &[&str] = &[
    "a", "an", "and", "as", "at", "but", "by", "for", "in", "of", "on", "or", "the", "to", "vs",
];

/// `mr.robot` -> `Mr Robot`, `the_boys` -> `The Boys`. Titles that already
/// contain capitals or spaces are left alone apart from whitespace cleanup.
pub fn prettify_title(raw: &str) -> String {
    let mut s = raw.trim().to_string();
    if !s.contains(' ') && (s.contains('.') || s.contains('_')) {
        s = s.replace(['.', '_'], " ");
    }
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let has_upper = s.chars().any(|c| c.is_uppercase());
    let has_lower = s.chars().any(|c| c.is_lowercase());
    if has_lower && !has_upper {
        return s
            .split(' ')
            .enumerate()
            .map(|(i, w)| {
                if i > 0 && SMALL_WORDS.contains(&w) {
                    w.to_string()
                } else {
                    let mut cs = w.chars();
                    match cs.next() {
                        Some(f) => f.to_uppercase().collect::<String>() + cs.as_str(),
                        None => String::new(),
                    }
                }
            })
            .collect::<Vec<_>>()
            .join(" ");
    }
    s
}

// ---------------------------------------------------------------------------
// File filtering
// ---------------------------------------------------------------------------

/// Names that are never interesting: hidden files, OS metadata, temp/partial files.
pub fn is_ignorable_name(name: &str) -> bool {
    if name.is_empty() || name.starts_with('.') || name.starts_with("~") {
        return true;
    }
    let lower = name.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "thumbs.db"
            | "desktop.ini"
            | "ehthumbs.db"
            | "folder.jpg"
            | "@eadir"
            | "$recycle.bin"
            | "lost+found"
    ) || lower.ends_with(".part")
        || lower.ends_with(".crdownload")
        || lower.ends_with(".tmp")
        || lower.ends_with(".temp")
        || lower.ends_with(".!qb")
        || lower.ends_with(".aria2")
        || lower.ends_with(".download")
        || lower.ends_with(".partial")
}

pub fn is_video_extension(ext: &str) -> bool {
    let e = ext.to_ascii_lowercase();
    VIDEO_EXTENSIONS.contains(&e.as_str())
}

/// True for playable video files (case-insensitive extension match) that are
/// not hidden/temporary.
pub fn is_video_file(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    if is_ignorable_name(name) {
        return false;
    }
    path.extension()
        .and_then(|e| e.to_str())
        .map(is_video_extension)
        .unwrap_or(false)
}

// ---------------------------------------------------------------------------
// Episode parsing
// ---------------------------------------------------------------------------

/// How trustworthy the season/episode pair is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Numbering {
    /// Season and episode were stated explicitly (`S01E02`, `Season 1/E02`, `S2/E01`).
    Season,
    /// A bare number that looks like an absolute (series-wide) anime episode
    /// number. It is *not* converted into season numbering.
    Absolute,
    /// Episode known, season defaulted to 1 because nothing established it.
    Assumed,
    /// Single-file movie.
    Movie,
    /// No episode number could be determined.
    None,
}

impl Numbering {
    pub fn as_str(self) -> &'static str {
        match self {
            Numbering::Season => "season",
            Numbering::Absolute => "absolute",
            Numbering::Assumed => "assumed",
            Numbering::Movie => "movie",
            Numbering::None => "none",
        }
    }
    pub fn parse(s: &str) -> Self {
        match s {
            "absolute" => Numbering::Absolute,
            "assumed" => Numbering::Assumed,
            "movie" => Numbering::Movie,
            "none" => Numbering::None,
            _ => Numbering::Season,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParseSource {
    Filename,
    Directory,
    /// Season came from a directory, episode from the file name.
    Combined,
    Fallback,
}

impl ParseSource {
    pub fn as_str(self) -> &'static str {
        match self {
            ParseSource::Filename => "filename",
            ParseSource::Directory => "directory",
            ParseSource::Combined => "combined",
            ParseSource::Fallback => "fallback",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedEpisode {
    /// `None` only when no episode number was found either.
    pub season: Option<u32>,
    pub episode: Option<u32>,
    /// Last episode of a multi-episode file (`S01E01-E02`).
    pub episode_end: Option<u32>,
    pub numbering: Numbering,
    pub source: ParseSource,
    /// Episode title embedded in the file name, when there is one.
    pub title: Option<String>,
    /// Samples, trailers, creditless openings and similar bonus material.
    pub is_extra: bool,
}

impl ParsedEpisode {
    fn unparsed(is_extra: bool, season: Option<u32>) -> Self {
        Self {
            season,
            episode: None,
            episode_end: None,
            numbering: Numbering::None,
            source: ParseSource::Fallback,
            title: None,
            is_extra,
        }
    }
}

macro_rules! re {
    ($name:ident, $pat:expr) => {
        static $name: LazyLock<Regex> = LazyLock::new(|| Regex::new($pat).unwrap());
    };
}

// --- directory patterns ---
re!(
    RE_DIR_SEASON,
    r"(?i)^(?:season|series|staffel|saison|temporada|s)[\s._-]*(\d{1,2})$"
);
re!(
    RE_DIR_SEASON_SUFFIX,
    r"(?i)^(\d{1,2})(?:st|nd|rd|th)?[\s._-]*season$"
);
re!(
    RE_DIR_SEASON_EMBEDDED,
    r"(?i)(?:^|[\s._\[\(-])s(?:eason)?[\s._-]*(\d{1,2})(?:$|[\s._\]\)-])"
);
re!(RE_DIR_SPECIALS, r"(?i)^(?:specials?|ovas?|oads?|sp)$");
re!(
    RE_DIR_EXTRAS,
    r"(?i)^(?:extras?|featurettes?|samples?|trailers?|bonus|behind[\s._-]the[\s._-]scenes|creditless|menus?|nc|scenes|interviews?|shorts)$"
);

// --- file patterns (applied to the file stem) ---
re!(
    RE_SXXEXX,
    r"(?i)(?:^|[^a-z0-9])s(\d{1,2})[\s._-]*e(\d{1,4})(?:[\s._-]*(?:e|-e?)\s*(\d{1,4}))?(?:v\d+)?"
);
re!(
    RE_NXNN,
    r"(?i)(?:^|[^a-z0-9])(\d{1,2})x(\d{2,3})(?:[^a-z0-9]|$)"
);
re!(
    RE_SEASON_EPISODE_WORDS,
    r"(?i)season[\s._-]*(\d{1,2})[\s._-]*(?:episode|ep|e)[\s._-]*(\d{1,4})"
);
re!(
    RE_SPECIAL_NUM,
    r"(?i)(?:^|[^a-z0-9])(?:special|sp|ova|oad)[\s._-]*(\d{1,3})(?:[^a-z0-9]|$)"
);
re!(
    RE_EPISODE_ONLY,
    r"(?i)(?:^|[^a-z0-9])(?:episode|ep|e)[\s._-]*(\d{1,4})(?:v\d+)?(?:[^a-z0-9]|$)"
);
re!(
    RE_DASH_NUMBER,
    r"(?:^|[\s\]\)._])-\s*(\d{1,4})(?:v\d+)?(?:[\s.\[\(_]|$)"
);
re!(RE_BRACKET_NUMBER, r"\[(\d{1,3})(?:v\d+)?\]");
re!(RE_LEADING_NUMBER, r"^(\d{1,3})(?:v\d+)?(?:[\s._-]+|$)");
re!(RE_TRAILING_NUMBER, r"(?:^|[\s._])(\d{1,3})$");
re!(
    RE_EXTRA_NAME,
    r"(?i)(?:^|[^a-z0-9])(?:sample|trailer|teaser|featurette|ncop\d*|nced\d*|creditless[\s._-]*(?:op|ed|opening|ending)?|clean[\s._-]*(?:op|ed)|preview|promo|pv\d*|cm\d*)(?:[^a-z0-9]|$)"
);
re!(
    RE_RELEASE_TAIL,
    r"(?i)[\s._-]*(?:\b(?:2160p|1080[pi]|720p|576p|480p|4k|uhd|x26[45]|h[\s.]?26[45]|hevc|avc|xvid|divx|blu-?ray|bdrip|brrip|web-?dl|web-?rip|webrip|hdtv|dvdrip|hdrip|remux|aac|ac3|eac3|dts|flac|truehd|atmos|10bit|8bit|multi|dual|proper|repack|internal)\b).*$"
);
re!(RE_BRACKETED, r"\[[^\]]*\]|\([^)]*\)|\{[^}]*\}");

/// Season established by a single directory name, if any.
pub fn season_from_dir(name: &str) -> Option<u32> {
    let name = name.trim();
    if let Some(c) = RE_DIR_SEASON.captures(name) {
        return c[1].parse().ok();
    }
    if let Some(c) = RE_DIR_SEASON_SUFFIX.captures(name) {
        return c[1].parse().ok();
    }
    if RE_DIR_SPECIALS.is_match(name) {
        return Some(0);
    }
    // Season-pack folders: "Show.Name.S02.1080p.BluRay" (but not "…S02E01…")
    if !RE_SXXEXX.is_match(name) {
        if let Some(c) = RE_DIR_SEASON_EMBEDDED.captures(name) {
            return c[1].parse().ok();
        }
    }
    None
}

fn dir_is_extras(name: &str) -> bool {
    RE_DIR_EXTRAS.is_match(name.trim())
}

fn plausible_year(n: u32) -> bool {
    (1900..=2100).contains(&n)
}

fn clean_title_fragment(raw: &str) -> Option<String> {
    let mut s = raw.to_string();
    s = RE_RELEASE_TAIL.replace(&s, "").to_string();
    s = RE_BRACKETED.replace_all(&s, " ").to_string();
    let s = s.trim_matches(|c: char| c.is_whitespace() || matches!(c, '-' | '_' | '.' | ':' | '~'));
    let s = if !s.contains(' ') && (s.contains('.') || s.contains('_')) {
        s.replace(['.', '_'], " ")
    } else {
        s.to_string()
    };
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.is_empty()
        || s.chars()
            .all(|c| c.is_ascii_digit() || !c.is_alphanumeric())
        || s.chars().count() > 160
    {
        None
    } else {
        Some(s)
    }
}

/// Parses one file. `rel_components` is the path of the file *relative to the
/// media folder*, split into components (`["S2", "S02E01.mkv"]`).
pub fn parse_episode(rel_components: &[&str], category: Category) -> ParsedEpisode {
    let Some((file_name, dirs)) = rel_components.split_last() else {
        return ParsedEpisode::unparsed(false, None);
    };

    let stem = match Path::new(file_name).file_stem().and_then(|s| s.to_str()) {
        Some(s) => s,
        None => file_name,
    };

    // Directory knowledge: the deepest directory that names a season wins.
    let dir_season = dirs.iter().rev().find_map(|d| season_from_dir(d));
    let in_extras_dir = dirs.iter().any(|d| dir_is_extras(d));
    let is_extra = in_extras_dir || RE_EXTRA_NAME.is_match(stem);

    // 1. S01E02 (+ multi-episode)
    if let Some(c) = RE_SXXEXX.captures(stem) {
        let season: u32 = c[1].parse().unwrap_or(0);
        let ep: u32 = c[2].parse().unwrap_or(0);
        let end = c
            .get(3)
            .and_then(|m| m.as_str().parse::<u32>().ok())
            .filter(|&e| e > ep && e - ep <= 12);
        let tail = &stem[c.get(0).unwrap().end()..];
        return ParsedEpisode {
            season: Some(season),
            episode: Some(ep),
            episode_end: end,
            numbering: Numbering::Season,
            source: ParseSource::Filename,
            title: clean_title_fragment(tail),
            is_extra,
        };
    }
    // 2. "Season 1 Episode 02"
    if let Some(c) = RE_SEASON_EPISODE_WORDS.captures(stem) {
        let tail = &stem[c.get(0).unwrap().end()..];
        return ParsedEpisode {
            season: c[1].parse().ok(),
            episode: c[2].parse().ok(),
            episode_end: None,
            numbering: Numbering::Season,
            source: ParseSource::Filename,
            title: clean_title_fragment(tail),
            is_extra,
        };
    }
    // 3. 1x02
    if let Some(c) = RE_NXNN.captures(stem) {
        let tail = &stem[c.get(0).unwrap().end().saturating_sub(1)..];
        return ParsedEpisode {
            season: c[1].parse().ok(),
            episode: c[2].parse().ok(),
            episode_end: None,
            numbering: Numbering::Season,
            source: ParseSource::Filename,
            title: clean_title_fragment(tail),
            is_extra,
        };
    }
    // 4. Special / OVA N  => season 0
    if let Some(c) = RE_SPECIAL_NUM.captures(stem) {
        let tail = &stem[c.get(0).unwrap().end().saturating_sub(1)..];
        return ParsedEpisode {
            season: Some(dir_season.unwrap_or(0)),
            episode: c[1].parse().ok(),
            episode_end: None,
            numbering: Numbering::Season,
            source: ParseSource::Filename,
            title: clean_title_fragment(tail),
            is_extra: is_extra && !RE_DIR_SPECIALS.is_match(dirs.last().copied().unwrap_or("")),
        };
    }
    // 5. E01 / Ep 01 / Episode 01  (season from directory, else assumed 1)
    if let Some(c) = RE_EPISODE_ONLY.captures(stem) {
        let tail = &stem[c.get(0).unwrap().end().saturating_sub(1).min(stem.len())..];
        return with_dir_season(
            c[1].parse().ok(),
            dir_season,
            Numbering::Assumed,
            clean_title_fragment(tail),
            is_extra,
        );
    }
    // 6. "Show - 05" (anime style); absolute unless a directory fixes the season
    if !category.is_movie() {
        if let Some(c) = RE_DASH_NUMBER.captures_iter(stem).last() {
            let n: u32 = c[1].parse().unwrap_or(0);
            if !plausible_year(n) || n < 1900 {
                let tail = &stem[c.get(0).unwrap().end().saturating_sub(1).min(stem.len())..];
                return with_dir_season(
                    Some(n),
                    dir_season,
                    Numbering::Absolute,
                    clean_title_fragment(tail),
                    is_extra,
                );
            }
        }
        if let Some(c) = RE_BRACKET_NUMBER.captures_iter(stem).find(|c| {
            c[1].parse::<u32>()
                .map(|n| !plausible_year(n))
                .unwrap_or(false)
        }) {
            return with_dir_season(
                c[1].parse().ok(),
                dir_season,
                Numbering::Absolute,
                None,
                is_extra,
            );
        }
        // 7. Leading number: "01 - Title.mkv", "05.mkv"
        if let Some(c) = RE_LEADING_NUMBER.captures(stem) {
            let tail = &stem[c.get(0).unwrap().end()..];
            return with_dir_season(
                c[1].parse().ok(),
                dir_season,
                Numbering::Assumed,
                clean_title_fragment(tail),
                is_extra,
            );
        }
        // 8. Trailing number after words: "Show Name 05.mkv"
        if let Some(c) = RE_TRAILING_NUMBER.captures(stem) {
            let n: u32 = c[1].parse().unwrap_or(0);
            let before = &stem[..c.get(0).unwrap().start()];
            if before.chars().any(|ch| ch.is_alphabetic()) && n > 0 {
                return with_dir_season(Some(n), dir_season, Numbering::Absolute, None, is_extra);
            }
        }
    }

    // Nothing numeric in the name. Keep the file; the season (if a directory
    // established one) is retained so the user can complete the association.
    let mut p = ParsedEpisode::unparsed(is_extra, dir_season);
    if dir_season.is_some() {
        p.source = ParseSource::Directory;
    }
    p.title = clean_title_fragment(stem);
    p
}

fn with_dir_season(
    episode: Option<u32>,
    dir_season: Option<u32>,
    when_unknown: Numbering,
    title: Option<String>,
    is_extra: bool,
) -> ParsedEpisode {
    match dir_season {
        Some(s) => ParsedEpisode {
            season: Some(s),
            episode,
            episode_end: None,
            numbering: Numbering::Season,
            source: ParseSource::Combined,
            title,
            is_extra,
        },
        None => ParsedEpisode {
            season: Some(1),
            episode,
            episode_end: None,
            numbering: when_unknown,
            source: ParseSource::Filename,
            title,
            is_extra,
        },
    }
}

/// Splits `rel` into path components (platform independent).
pub fn components_of(rel: &Path) -> Vec<String> {
    rel.components()
        .filter_map(|c| match c {
            std::path::Component::Normal(s) => s.to_str().map(|s| s.to_string()),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ep(path: &str, cat: Category) -> ParsedEpisode {
        let comps: Vec<&str> = path.split('/').collect();
        parse_episode(&comps, cat)
    }

    // ----- folders ---------------------------------------------------------

    #[test]
    fn parses_the_documented_folder_examples() {
        let p = parse_folder_name("Cyberpunk Edgerunners,anime").unwrap();
        assert_eq!(
            (p.title.as_str(), p.category, p.year),
            ("Cyberpunk Edgerunners", Category::Anime, None)
        );

        let p = parse_folder_name("Seitokai ni mo Ana wa Aru,anime").unwrap();
        assert_eq!(p.title, "Seitokai ni mo Ana wa Aru");

        let p = parse_folder_name("Demon Slayer - Mugen Train,anime-movie").unwrap();
        assert_eq!(
            (p.title.as_str(), p.category),
            ("Demon Slayer - Mugen Train", Category::AnimeMovie)
        );

        let p = parse_folder_name("The Matrix (1999),movie").unwrap();
        assert_eq!(
            (p.title.as_str(), p.category, p.year),
            ("The Matrix", Category::Movie, Some(1999))
        );

        let p = parse_folder_name("mr.robot,series").unwrap();
        assert_eq!(
            (p.title.as_str(), p.category),
            ("Mr Robot", Category::Series)
        );
    }

    #[test]
    fn category_is_case_and_whitespace_tolerant() {
        assert_eq!(
            parse_folder_name("Foo , ANIME ").unwrap().category,
            Category::Anime
        );
        assert_eq!(
            parse_folder_name("Foo,Anime-Movie").unwrap().category,
            Category::AnimeMovie
        );
        assert_eq!(
            parse_folder_name("Foo,   Series").unwrap().category,
            Category::Series
        );
    }

    #[test]
    fn rejects_invalid_folder_names_with_a_reason() {
        assert_eq!(
            parse_folder_name("Just A Folder"),
            Err(FolderParseError::NoSeparator)
        );
        assert_eq!(
            parse_folder_name(",anime"),
            Err(FolderParseError::EmptyTitle)
        );
        assert_eq!(
            parse_folder_name("Foo,"),
            Err(FolderParseError::EmptyCategory)
        );
        assert_eq!(
            parse_folder_name("Foo,tv"),
            Err(FolderParseError::UnknownCategory("tv".into()))
        );
        assert!(FolderParseError::UnknownCategory("tv".into())
            .describe()
            .contains("tv"));
    }

    #[test]
    fn last_comma_separates_the_category() {
        let p = parse_folder_name("Hello, World (2001),movie").unwrap();
        assert_eq!(p.title, "Hello, World");
        assert_eq!(p.year, Some(2001));
    }

    #[test]
    fn year_extraction() {
        assert_eq!(
            extract_year("The Matrix (1999)"),
            ("The Matrix".into(), Some(1999))
        );
        assert_eq!(
            extract_year("The Matrix [1999] Remastered"),
            ("The Matrix Remastered".into(), Some(1999))
        );
        assert_eq!(
            extract_year("The.Matrix.1999"),
            ("The.Matrix".into(), Some(1999))
        );
        // Titles that merely end in a number-like word must not lose it.
        assert_eq!(
            extract_year("Blade Runner 2049"),
            ("Blade Runner 2049".into(), None)
        );
        assert_eq!(
            extract_year("Blade.Runner.2049"),
            ("Blade.Runner.2049".into(), None)
        );
        assert_eq!(extract_year("1917"), ("1917".into(), None));
        assert_eq!(extract_year("(1999)"), ("(1999)".into(), None));
        assert_eq!(
            parse_folder_name("2012 (2009),movie").unwrap().title,
            "2012"
        );
    }

    #[test]
    fn prettify_only_touches_all_lowercase_titles() {
        assert_eq!(prettify_title("the_boys"), "The Boys");
        assert_eq!(prettify_title("lord of the rings"), "Lord of the Rings");
        assert_eq!(
            prettify_title("JoJo's Bizarre Adventure"),
            "JoJo's Bizarre Adventure"
        );
        assert_eq!(prettify_title("  Spaced   Out "), "Spaced Out");
    }

    // ----- file filtering --------------------------------------------------

    #[test]
    fn detects_video_files_case_insensitively() {
        for n in [
            "a.mkv",
            "a.MKV",
            "a.Mp4",
            "a.avi",
            "a.mov",
            "a.webm",
            "a.m4v",
            "a.ts",
            "dir/a.MkV",
        ] {
            assert!(is_video_file(Path::new(n)), "{n}");
        }
        for n in [
            "a.txt",
            "a.srt",
            "a.nfo",
            "a.jpg",
            "a",
            "a.mkv.part",
            "a.mkv.!qB",
            ".hidden.mkv",
            "._a.mkv",
            "Thumbs.db",
            "~tmp.mkv",
        ] {
            assert!(!is_video_file(Path::new(n)), "{n}");
        }
    }

    // ----- episodes: the patterns listed in the specification -------------

    #[test]
    fn spec_patterns() {
        let a = ep("S01E01.mkv", Category::Series);
        assert_eq!(
            (a.season, a.episode, a.numbering),
            (Some(1), Some(1), Numbering::Season)
        );

        let b = ep("S01E02 - Episode Title.mkv", Category::Series);
        assert_eq!((b.season, b.episode), (Some(1), Some(2)));
        assert_eq!(b.title.as_deref(), Some("Episode Title"));

        let c = ep("S02E03.mkv", Category::Series);
        assert_eq!((c.season, c.episode), (Some(2), Some(3)));

        let d = ep("Season 1/Episode 01.mkv", Category::Series);
        assert_eq!(
            (d.season, d.episode, d.numbering, d.source),
            (Some(1), Some(1), Numbering::Season, ParseSource::Combined)
        );

        let e = ep("S2/S02E01.mkv", Category::Anime);
        assert_eq!(
            (e.season, e.episode, e.numbering),
            (Some(2), Some(1), Numbering::Season)
        );

        let f = ep("S2/E01.mkv", Category::Anime);
        assert_eq!(
            (f.season, f.episode, f.numbering, f.source),
            (Some(2), Some(1), Numbering::Season, ParseSource::Combined)
        );

        let g = ep("Season 02/E02 - Episode Name.mkv", Category::Series);
        assert_eq!((g.season, g.episode), (Some(2), Some(2)));
        assert_eq!(g.title.as_deref(), Some("Episode Name"));
    }

    #[test]
    fn season_directory_infers_missing_season() {
        for dir in [
            "S2",
            "S02",
            "s2",
            "Season 2",
            "Season 02",
            "season_2",
            "Season.2",
            "2nd Season",
            "Series 2",
        ] {
            let p = ep(&format!("{dir}/E05.mkv"), Category::Series);
            assert_eq!((p.season, p.episode), (Some(2), Some(5)), "dir {dir}");
            let q = ep(&format!("{dir}/Show - 05.mkv"), Category::Series);
            assert_eq!(
                (q.season, q.episode, q.numbering),
                (Some(2), Some(5), Numbering::Season),
                "dir {dir}"
            );
        }
        // season pack folder names
        assert_eq!(
            season_from_dir("Cyberpunk.Edgerunners.S02.1080p.BluRay"),
            Some(2)
        );
        assert_eq!(season_from_dir("Specials"), Some(0));
        assert_eq!(season_from_dir("Extras"), None);
        assert_eq!(season_from_dir("Some Random Folder"), None);
        assert_eq!(
            season_from_dir("Show S01E01 stuff"),
            None,
            "episode files are not season dirs"
        );
    }

    #[test]
    fn season_dir_is_not_mistaken_for_a_show_name() {
        // `S2` is a season directory, never something with its own identity.
        assert_eq!(season_from_dir("S2"), Some(2));
        assert!(parse_folder_name("S2").is_err());
    }

    #[test]
    fn filename_season_beats_directory_season() {
        let p = ep("Season 1/S02E03.mkv", Category::Series);
        assert_eq!((p.season, p.episode), (Some(2), Some(3)));
    }

    #[test]
    fn common_scene_and_alternative_styles() {
        let p = ep("Mr.Robot.S03E10.1080p.WEB-DL.x264.mkv", Category::Series);
        assert_eq!((p.season, p.episode), (Some(3), Some(10)));
        assert_eq!(p.title, None, "release tags are not a title");

        let p = ep("Show Name - 1x05 - The Title.mkv", Category::Series);
        assert_eq!((p.season, p.episode), (Some(1), Some(5)));
        assert_eq!(p.title.as_deref(), Some("The Title"));

        let p = ep("show.s01.e07.mkv", Category::Series);
        assert_eq!((p.season, p.episode), (Some(1), Some(7)));

        let p = ep("Season 3 Episode 12.mkv", Category::Series);
        assert_eq!((p.season, p.episode), (Some(3), Some(12)));

        let p = ep("S00E01 - Behind the story.mkv", Category::Series);
        assert_eq!((p.season, p.episode), (Some(0), Some(1)));

        let p = ep("s1e1.mkv", Category::Series);
        assert_eq!((p.season, p.episode), (Some(1), Some(1)));
    }

    #[test]
    fn multi_episode_files() {
        let p = ep("S01E01-E02.mkv", Category::Series);
        assert_eq!((p.episode, p.episode_end), (Some(1), Some(2)));
        let p = ep("S01E05E06.mkv", Category::Series);
        assert_eq!((p.episode, p.episode_end), (Some(5), Some(6)));
        // A trailing quality number must not become an episode range.
        let p = ep("S01E01-1080p.mkv", Category::Series);
        assert_eq!((p.episode, p.episode_end), (Some(1), None));
    }

    #[test]
    fn anime_absolute_numbering_is_flagged_not_converted() {
        let p = ep(
            "[SubsPlease] Frieren - 05 (1080p) [ABCD1234].mkv",
            Category::Anime,
        );
        assert_eq!(
            (p.season, p.episode, p.numbering),
            (Some(1), Some(5), Numbering::Absolute)
        );

        let p = ep("One Piece - 1071 [1080p].mkv", Category::Anime);
        assert_eq!((p.episode, p.numbering), (Some(1071), Numbering::Absolute));

        let p = ep("Naruto 025.mkv", Category::Anime);
        assert_eq!((p.episode, p.numbering), (Some(25), Numbering::Absolute));

        let p = ep("[Group] Title [12].mkv", Category::Anime);
        assert_eq!((p.episode, p.numbering), (Some(12), Numbering::Absolute));

        let p = ep("[Group] Title - 07v2 [720p].mkv", Category::Anime);
        assert_eq!(p.episode, Some(7));

        // With a season directory the same name is season-relative.
        let p = ep("Season 2/Title - 07.mkv", Category::Anime);
        assert_eq!(
            (p.season, p.episode, p.numbering),
            (Some(2), Some(7), Numbering::Season)
        );
    }

    #[test]
    fn leading_number_names() {
        let p = ep("01 - Pilot.mkv", Category::Series);
        assert_eq!(
            (p.season, p.episode, p.numbering),
            (Some(1), Some(1), Numbering::Assumed)
        );
        assert_eq!(p.title.as_deref(), Some("Pilot"));
        let p = ep("Season 2/03.mkv", Category::Series);
        assert_eq!((p.season, p.episode), (Some(2), Some(3)));
    }

    #[test]
    fn resolution_and_year_are_not_episode_numbers() {
        let p = ep("Show - 1080p.mkv", Category::Anime);
        assert_eq!(p.episode, None);
        let p = ep("Show 2021.mkv", Category::Series);
        assert_eq!(p.episode, None);
    }

    #[test]
    fn unparseable_files_are_preserved_with_directory_season() {
        let p = ep("Season 3/Some Random Name.mkv", Category::Series);
        assert_eq!(
            (p.season, p.episode, p.numbering),
            (Some(3), None, Numbering::None)
        );
        let p = ep("whatever.mkv", Category::Series);
        assert_eq!((p.season, p.episode), (None, None));
    }

    #[test]
    fn extras_are_recognised() {
        assert!(ep("Extras/Making of.mkv", Category::Series).is_extra);
        assert!(ep("Show.Name.NCOP1.mkv", Category::Anime).is_extra);
        assert!(ep("sample.mkv", Category::Movie).is_extra);
        assert!(ep("Trailer.mkv", Category::Movie).is_extra);
        assert!(!ep("S01E01.mkv", Category::Series).is_extra);
        assert!(!ep("The.Matrix.1999.mkv", Category::Movie).is_extra);
    }

    #[test]
    fn specials_map_to_season_zero() {
        let p = ep("Specials/Show - Special 01.mkv", Category::Anime);
        assert_eq!((p.season, p.episode), (Some(0), Some(1)));
        assert!(!p.is_extra);
        let p = ep("OVA/OVA 2.mkv", Category::Anime);
        assert_eq!((p.season, p.episode), (Some(0), Some(2)));
    }

    #[test]
    fn components_split_platform_paths() {
        let c = components_of(Path::new("S2/S02E01.mkv"));
        assert_eq!(c, vec!["S2", "S02E01.mkv"]);
    }
}
