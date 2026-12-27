//! Choosing the right provider record for a local folder.
//!
//! The first search result is *never* picked blindly. Every candidate is scored
//! from independent signals - title similarity over *all* of its known titles,
//! release year, format versus category and, where the provider reports it,
//! episode structure - and the outcome is one of:
//!
//! * [`Decision::Resolved`] - one candidate is clearly the best: it scores high
//!   enough in absolute terms **and** leads the runner-up by a safe margin;
//! * [`Decision::Ambiguous`] - plausible candidates exist but none is decisive
//!   (two entries with the same title, a remake, a weak single hit): the user
//!   picks from a list with posters, years and descriptions;
//! * [`Decision::NotFound`] - nothing resembles the folder.
//!
//! Everything here is a pure function, so the rules are tested exhaustively
//! without any network.

use strsim::{jaro_winkler, normalized_damerau_levenshtein};

use super::models::Candidate;
use crate::models::Category;
use crate::util::normalize_title;

/// What is known locally about the folder being matched.
#[derive(Debug, Clone, Default)]
pub struct LocalShape {
    pub max_season: Option<u32>,
    /// Highest episode number among local files of season 1 / absolute numbering.
    pub max_episode: Option<u32>,
    pub file_count: u32,
}

#[derive(Debug, Clone)]
pub struct MatchQuery<'a> {
    pub title: &'a str,
    /// Additional spellings to compare against (rarely used).
    pub alt_titles: &'a [String],
    pub year: Option<u16>,
    pub category: Category,
    pub shape: LocalShape,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MatchPolicy {
    /// Minimum score of the winner.
    pub accept: f32,
    /// Minimum lead over the runner-up.
    pub gap: f32,
    /// Candidates below this are not worth showing.
    pub show: f32,
    /// Most candidates handed to the selection screen.
    pub max_shown: usize,
}

impl Default for MatchPolicy {
    fn default() -> Self {
        Self {
            accept: 0.82,
            gap: 0.08,
            show: 0.45,
            max_shown: 8,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Scored {
    pub candidate: Candidate,
    /// Final 0.0 - 1.0 confidence, as shown to the user.
    pub score: f32,
    /// The same score before clamping. Candidates are ranked and compared on this
    /// value, so that two strong candidates do not look closer than they are
    /// merely because both are capped at 1.0.
    pub raw: f32,
    pub title_score: f32,
    pub year_adjust: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Decision {
    /// Index into [`Ranking::scored`].
    Resolved(usize),
    Ambiguous,
    NotFound,
}

#[derive(Debug, Clone)]
pub struct Ranking {
    /// Best first.
    pub scored: Vec<Scored>,
    pub decision: Decision,
}

impl Ranking {
    pub fn winner(&self) -> Option<&Scored> {
        match self.decision {
            Decision::Resolved(i) => self.scored.get(i),
            _ => None,
        }
    }

    /// The candidates worth showing the user.
    pub fn shortlist(&self, policy: &MatchPolicy) -> Vec<&Scored> {
        let mut v: Vec<&Scored> = self
            .scored
            .iter()
            .filter(|s| s.score >= policy.show)
            .collect();
        if v.is_empty() {
            v = self.scored.iter().take(3).collect();
        }
        v.truncate(policy.max_shown);
        v
    }
}

fn strip_article(s: &str) -> &str {
    for a in ["the ", "a ", "an "] {
        if let Some(rest) = s.strip_prefix(a) {
            return rest;
        }
    }
    s
}

/// Similarity of two *already normalised* titles, 0.0 - 1.0. Only literally
/// identical titles reach 1.0.
pub fn title_similarity(q: &str, c: &str) -> f32 {
    if q.is_empty() || c.is_empty() {
        return 0.0;
    }
    if q == c {
        return 1.0;
    }
    let (qa, ca) = (strip_article(q), strip_article(c));
    if qa == ca {
        return 0.99;
    }
    let qt: Vec<&str> = qa.split(' ').collect();
    let ct: Vec<&str> = ca.split(' ').collect();

    // spelling variants and typos
    let char_sim =
        0.5 * jaro_winkler(qa, ca) as f32 + 0.5 * normalized_damerau_levenshtein(qa, ca) as f32;

    // same words in another order / with extras
    let mut pool = ct.clone();
    let mut inter = 0usize;
    for t in &qt {
        if let Some(pos) = pool.iter().position(|p| p == t) {
            pool.swap_remove(pos);
            inter += 1;
        }
    }
    let dice = 2.0 * inter as f32 / (qt.len() + ct.len()) as f32;

    // one title is the other plus a subtitle ("Demon Slayer" / "Demon Slayer Kimetsu no Yaiba")
    let shorter = qt.len().min(ct.len());
    let longer = qt.len().max(ct.len());
    let contain = if inter == shorter && shorter > 0 {
        0.60 + 0.20 * shorter as f32 / longer as f32
    } else {
        0.0
    };

    (char_sim.max(dice).max(contain) * 0.995).min(0.98)
}

fn year_adjust(want: Option<u16>, got: Option<i32>, category: Category) -> f32 {
    let (Some(w), Some(g)) = (want, got) else {
        return 0.0;
    };
    let diff = (w as i32 - g).abs();
    // Series and anime start in one year and are often labelled with another one.
    let lenient = !category.is_movie();
    match diff {
        0 => 0.10,
        1 => 0.04,
        2 if lenient => -0.03,
        2 => -0.08,
        _ if lenient => -0.12,
        _ => -0.20,
    }
}

fn format_adjust(category: Category, format: Option<&str>) -> f32 {
    let Some(f) = format else { return 0.0 };
    let f = f.to_ascii_uppercase();
    match category {
        Category::AnimeMovie => match f.as_str() {
            "MOVIE" => 0.05,
            "OVA" | "SPECIAL" => -0.03,
            "TV" | "TV_SHORT" | "ONA" => -0.15,
            _ => 0.0,
        },
        Category::Anime => match f.as_str() {
            "TV" | "TV_SHORT" | "ONA" => 0.03,
            "OVA" => -0.02,
            "SPECIAL" => -0.08,
            "MOVIE" => -0.15,
            _ => 0.0,
        },
        _ => 0.0,
    }
}

/// An entry with fewer episodes than the highest local episode number cannot be
/// the folder's show (typically a different season or a sequel).
fn structure_adjust(shape: &LocalShape, candidate: &Candidate, category: Category) -> f32 {
    if category.is_movie() {
        return 0.0;
    }
    match (shape.max_episode, candidate.episode_count) {
        (Some(local), Some(known)) if known > 0 && local > known => -0.15,
        _ => 0.0,
    }
}

pub fn score_candidate(q: &MatchQuery<'_>, c: &Candidate) -> Scored {
    let mut variants: Vec<String> = vec![normalize_title(q.title)];
    variants.extend(q.alt_titles.iter().map(|t| normalize_title(t)));
    variants.retain(|v| !v.is_empty());
    variants.dedup();

    let mut title_score = 0.0f32;
    for cand_title in c.all_titles() {
        let cn = normalize_title(cand_title);
        for v in &variants {
            title_score = title_score.max(title_similarity(v, &cn));
        }
    }
    let year = year_adjust(q.year, c.year, q.category);
    // A year only counts as confirmation when the title is already close.
    let year = if year > 0.0 && title_score < 0.6 {
        0.0
    } else {
        year
    };
    let raw = title_score
        + year
        + format_adjust(q.category, c.format.as_deref())
        + structure_adjust(&q.shape, c, q.category);
    Scored {
        candidate: c.clone(),
        score: raw.clamp(0.0, 1.0),
        raw,
        title_score,
        year_adjust: year,
    }
}

/// Scores, orders and judges `candidates`.
pub fn rank(q: &MatchQuery<'_>, candidates: Vec<Candidate>, policy: &MatchPolicy) -> Ranking {
    let max_pop = candidates
        .iter()
        .filter_map(|c| c.popularity)
        .fold(0.0f64, f64::max);
    let mut scored: Vec<Scored> = candidates
        .iter()
        .map(|c| {
            let mut s = score_candidate(q, c);
            // Only ever breaks ties between otherwise equal candidates.
            if max_pop > 0.0 {
                s.raw += 0.02 * (c.popularity.unwrap_or(0.0) / max_pop) as f32;
            }
            s.score = s.raw.clamp(0.0, 1.0);
            s
        })
        .collect();
    scored.sort_by(|a, b| {
        b.raw
            .partial_cmp(&a.raw)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.candidate.external_id.cmp(&b.candidate.external_id))
    });

    let decision = match scored.first() {
        None => Decision::NotFound,
        Some(top) if top.raw >= policy.accept => {
            let lead = scored
                .get(1)
                .map(|second| top.raw - second.raw)
                .unwrap_or(1.0);
            if lead >= policy.gap {
                Decision::Resolved(0)
            } else {
                Decision::Ambiguous
            }
        }
        Some(top) if top.score >= policy.show => Decision::Ambiguous,
        Some(_) => Decision::NotFound,
    };
    Ranking { scored, decision }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::Provider;

    fn cand(id: &str, title: &str, year: Option<i32>) -> Candidate {
        Candidate {
            provider: Provider::Tmdb,
            external_id: id.into(),
            title: title.into(),
            original_title: None,
            alt_titles: vec![],
            year,
            overview: None,
            poster: None,
            rating: None,
            popularity: None,
            format: None,
            episode_count: None,
            adult: false,
        }
    }

    fn ani(id: &str, title: &str, year: i32, format: &str, episodes: Option<u32>) -> Candidate {
        Candidate {
            provider: Provider::Anilist,
            format: Some(format.into()),
            episode_count: episodes,
            ..cand(id, title, Some(year))
        }
    }

    fn query(title: &str, year: Option<u16>, category: Category) -> MatchQuery<'_> {
        MatchQuery {
            title,
            alt_titles: &[],
            year,
            category,
            shape: LocalShape::default(),
        }
    }

    fn run(q: &MatchQuery<'_>, c: Vec<Candidate>) -> Ranking {
        rank(q, c, &MatchPolicy::default())
    }

    fn winner_id(r: &Ranking) -> Option<&str> {
        r.winner().map(|w| w.candidate.external_id.as_str())
    }

    #[test]
    fn similarity_orders_obviously_similar_titles_correctly() {
        let s = |a: &str, b: &str| title_similarity(&normalize_title(a), &normalize_title(b));
        assert_eq!(s("Mr. Robot", "mr robot"), 1.0);
        assert!(
            s("The Matrix", "Matrix") > 0.98,
            "a leading article does not matter"
        );
        assert!(
            s("Cyberpunk Edgerunner", "Cyberpunk: Edgerunners") > 0.9,
            "a typo is still close"
        );
        assert!(s("Pokémon", "Pokemon") == 1.0);
        let exact = s("Naruto", "Naruto");
        let sub = s("Naruto", "Naruto Shippuden");
        let other = s("Naruto", "Bleach");
        assert!(exact > sub && sub > other, "{exact} {sub} {other}");
        assert!(
            sub < MatchPolicy::default().accept,
            "a longer title must not be auto-accepted"
        );
        assert!(other < MatchPolicy::default().show);
        assert_eq!(s("", "x"), 0.0);
        assert_eq!(s("鬼滅の刃", "鬼滅の刃"), 1.0);
    }

    #[test]
    fn word_order_and_extra_subtitles_are_tolerated_but_not_over_trusted() {
        let s = |a: &str, b: &str| title_similarity(&normalize_title(a), &normalize_title(b));
        assert!(s("Breaking Bad", "Bad Breaking") > 0.9);
        let partial = s(
            "Demon Slayer Mugen Train",
            "Demon Slayer Kimetsu no Yaiba The Movie Mugen Train",
        );
        assert!(partial > 0.6 && partial < 0.8, "{partial}");
    }

    #[test]
    fn a_single_exact_hit_is_resolved() {
        let r = run(
            &query("Mr Robot", None, Category::Series),
            vec![cand("1", "Mr. Robot", Some(2015))],
        );
        assert_eq!(winner_id(&r), Some("1"));
    }

    #[test]
    fn the_exact_title_beats_longer_titles_that_merely_contain_it() {
        let r = run(
            &query("Naruto", None, Category::Anime),
            vec![
                ani("2", "Naruto: Shippuden", 2007, "TV", Some(500)),
                ani("1", "Naruto", 2002, "TV", Some(220)),
                ani(
                    "3",
                    "Boruto: Naruto Next Generations",
                    2017,
                    "TV",
                    Some(293),
                ),
            ],
        );
        assert_eq!(winner_id(&r), Some("1"));
        assert_eq!(r.scored[0].candidate.external_id, "1");
    }

    #[test]
    fn identical_titles_without_a_year_are_ambiguous() {
        let r = run(
            &query("Death Note", None, Category::Series),
            vec![
                cand("a", "Death Note", Some(2006)),
                cand("b", "Death Note", Some(2015)),
            ],
        );
        assert_eq!(
            r.decision,
            Decision::Ambiguous,
            "{:?}",
            r.scored.iter().map(|s| s.score).collect::<Vec<_>>()
        );
        assert_eq!(r.shortlist(&MatchPolicy::default()).len(), 2);
    }

    #[test]
    fn the_folder_year_separates_remakes() {
        let candidates = vec![
            cand("1982", "The Thing", Some(1982)),
            cand("2011", "The Thing", Some(2011)),
        ];
        let r = run(
            &query("The Thing", Some(1982), Category::Movie),
            candidates.clone(),
        );
        assert_eq!(winner_id(&r), Some("1982"));
        let r = run(
            &query("The Thing", Some(2011), Category::Movie),
            candidates.clone(),
        );
        assert_eq!(winner_id(&r), Some("2011"));
        let r = run(&query("The Thing", None, Category::Movie), candidates);
        assert_eq!(r.decision, Decision::Ambiguous);
    }

    #[test]
    fn a_wrong_year_alone_does_not_hide_the_right_title_but_prevents_blind_acceptance() {
        // folder says 2010, the only hit is from 1999: still shown, not silently chosen
        let r = run(
            &query("Fight Club", Some(2010), Category::Movie),
            vec![cand("1", "Fight Club", Some(1999))],
        );
        assert_eq!(r.decision, Decision::Ambiguous);
        assert_eq!(r.shortlist(&MatchPolicy::default()).len(), 1);
    }

    #[test]
    fn a_year_cannot_rescue_an_unrelated_title() {
        let r = run(
            &query("Zzyzx Qwerty", Some(2020), Category::Movie),
            vec![cand("1", "Completely Different", Some(2020))],
        );
        assert_eq!(r.decision, Decision::NotFound);
        assert_eq!(r.scored[0].year_adjust, 0.0);
    }

    #[test]
    fn anime_format_must_fit_the_category() {
        let tv = ani("tv", "Demon Slayer: Kimetsu no Yaiba", 2019, "TV", Some(26));
        let movie = ani(
            "movie",
            "Demon Slayer: Kimetsu no Yaiba - The Movie: Mugen Train",
            2020,
            "MOVIE",
            Some(1),
        );
        // as a movie folder with the year, the film wins decisively
        let r = run(
            &query(
                "Demon Slayer - Mugen Train",
                Some(2020),
                Category::AnimeMovie,
            ),
            vec![tv.clone(), movie.clone()],
        );
        assert_eq!(
            winner_id(&r),
            Some("movie"),
            "{:?}",
            r.scored
                .iter()
                .map(|s| (&s.candidate.external_id, s.score))
                .collect::<Vec<_>>()
        );
        // ... and the TV series folder never lands on the film
        let r = run(
            &query("Demon Slayer Kimetsu no Yaiba", Some(2019), Category::Anime),
            vec![tv, movie],
        );
        assert_eq!(winner_id(&r), Some("tv"));
    }

    #[test]
    fn episode_counts_exclude_entries_that_cannot_hold_the_local_episodes() {
        let shape = LocalShape {
            max_episode: Some(120),
            file_count: 120,
            ..LocalShape::default()
        };
        let q = MatchQuery {
            title: "One Piece",
            alt_titles: &[],
            year: None,
            category: Category::Anime,
            shape,
        };
        let r = rank(
            &q,
            vec![
                ani("film", "One Piece", 2001, "TV", Some(13)), // a short run with the same title
                ani("main", "One Piece", 1999, "TV", None),     // still airing: unknown count
            ],
            &MatchPolicy::default(),
        );
        assert_eq!(r.scored[0].candidate.external_id, "main");
        assert_eq!(
            r.decision,
            Decision::Resolved(0),
            "{:?}",
            r.scored.iter().map(|s| s.raw).collect::<Vec<_>>()
        );
    }

    #[test]
    fn alternative_titles_find_romaji_and_native_names() {
        let mut c = ani("16498", "Attack on Titan", 2013, "TV", Some(25));
        c.original_title = Some("進撃の巨人".into());
        c.alt_titles = vec!["Shingeki no Kyojin".into(), "AoT".into()];
        let r = run(
            &query("Shingeki no Kyojin", Some(2013), Category::Anime),
            vec![c.clone()],
        );
        assert_eq!(winner_id(&r), Some("16498"));
        let r = run(&query("進撃の巨人", None, Category::Anime), vec![c]);
        assert_eq!(winner_id(&r), Some("16498"));
    }

    #[test]
    fn a_weak_single_hit_is_never_auto_accepted() {
        let r = run(
            &query("Death", None, Category::Series),
            vec![cand("1", "Death Note", None)],
        );
        assert_eq!(r.decision, Decision::Ambiguous);
        let r = run(
            &query("Death", None, Category::Series),
            vec![cand("1", "Sunshine", None)],
        );
        assert_eq!(r.decision, Decision::NotFound);
    }

    #[test]
    fn popularity_only_breaks_ties_and_never_creates_a_winner() {
        let mut a = cand("a", "Dune", Some(1984));
        let mut b = cand("b", "Dune", Some(1984));
        a.popularity = Some(90.0);
        b.popularity = Some(5.0);
        let r = run(&query("Dune", Some(1984), Category::Movie), vec![b, a]);
        assert_eq!(
            r.scored[0].candidate.external_id, "a",
            "the more popular one is listed first"
        );
        assert_eq!(
            r.decision,
            Decision::Ambiguous,
            "but two identical entries still need a human"
        );
    }

    #[test]
    fn no_candidates_is_not_found() {
        let r = run(&query("Anything", None, Category::Movie), vec![]);
        assert_eq!(r.decision, Decision::NotFound);
        assert!(r.shortlist(&MatchPolicy::default()).is_empty());
    }

    #[test]
    fn the_shortlist_is_ordered_capped_and_never_empty_when_candidates_exist() {
        let many: Vec<Candidate> = (0..20)
            .map(|i| cand(&i.to_string(), &format!("Star Wars {i}"), Some(2000 + i)))
            .collect();
        let r = run(&query("Star Wars", None, Category::Movie), many);
        let policy = MatchPolicy::default();
        let list = r.shortlist(&policy);
        assert!(list.len() <= policy.max_shown);
        assert!(list.windows(2).all(|w| w[0].score >= w[1].score));

        let r = run(
            &query("Qqq", None, Category::Movie),
            vec![cand("1", "Zzzzzz Yyyyy", None)],
        );
        assert_eq!(r.decision, Decision::NotFound);
        assert_eq!(
            r.shortlist(&policy).len(),
            1,
            "something to offer in the manual search"
        );
    }

    #[test]
    fn ranking_is_deterministic() {
        let c = vec![
            cand("2", "Same", None),
            cand("1", "Same", None),
            cand("3", "Same", None),
        ];
        let a = run(&query("Same", None, Category::Series), c.clone());
        let b = run(
            &query("Same", None, Category::Series),
            c.into_iter().rev().collect(),
        );
        let ids = |r: &Ranking| {
            r.scored
                .iter()
                .map(|s| s.candidate.external_id.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(&a), ids(&b));
    }
}
