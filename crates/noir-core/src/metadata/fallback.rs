//! The optional TMDB episode fallback for anime.
//!
//! AniList has no dependable per-episode data. When the user explicitly enables
//! "Use TMDB for anime episode titles", the app may look the same show up on TMDB
//! and borrow its episode list - but only when everything lines up:
//!
//! 1. TMDB must have one series that is *clearly* the same show (title match,
//!    release year within a year, and a decisive lead over every other result);
//! 2. exactly one of its seasons must fit the AniList entry (same episode count,
//!    same year; or, while the entry is still airing, season 1 of a first season);
//! 3. the season's episode list must agree with that count.
//!
//! Anything less and no episode data is attached - the UI keeps showing
//! "Episode 01" - rather than risking the wrong title on a file. Whatever is
//! attached is recorded as `tmdb-fallback` and flagged in the details page.
//!
//! Everything in this module is a pure function; the service does the fetching.

use super::apply::EpisodeBundle;
use super::matching::{rank, Decision, LocalShape, MatchPolicy, MatchQuery};
use super::models::{Candidate, MediaMetadata, SeasonDetails};
use crate::models::{Category, Provider};

/// How close the winning TMDB title must be (its title similarity, 0 - 1).
const MIN_TITLE_SCORE: f32 = 0.92;

pub fn year_of(date: Option<&str>) -> Option<i32> {
    date.filter(|d| d.len() >= 4)
        .and_then(|d| d[..4].parse::<i32>().ok())
        .filter(|y| (1850..=2200).contains(y))
}

/// The one TMDB series that is clearly this show, if there is one.
pub fn pick_series(anilist: &MediaMetadata, candidates: Vec<Candidate>) -> Option<Candidate> {
    let mut others: Vec<String> = Vec::new();
    others.extend(anilist.original_title.clone());
    others.extend(anilist.extra.title_romaji.clone());
    others.extend(anilist.extra.title_english.clone());
    others.extend(anilist.alt_titles.iter().take(8).cloned());
    others.retain(|t| *t != anilist.title);
    others.dedup();

    let query = MatchQuery {
        title: &anilist.title,
        alt_titles: &others,
        year: anilist.year.and_then(|y| u16::try_from(y).ok()),
        category: Category::Series,
        shape: LocalShape::default(),
    };
    let policy = MatchPolicy::default();
    let ranking = rank(&query, candidates, &policy);
    let Decision::Resolved(i) = ranking.decision else {
        return None;
    };
    let top = ranking.scored.get(i)?;
    if top.title_score < MIN_TITLE_SCORE {
        return None;
    }
    // A remake shares its title with the original: the years must agree.
    if let (Some(want), Some(got)) = (anilist.year, top.candidate.year) {
        if (want - got).abs() > 1 {
            return None;
        }
    }
    Some(top.candidate.clone())
}

/// The TMDB season that corresponds to this AniList entry, if exactly one does.
pub fn pick_season(anilist: &MediaMetadata, tmdb: &MediaMetadata) -> Option<i32> {
    let seasons: Vec<_> = tmdb.seasons.iter().filter(|s| s.number >= 1).collect();
    let year_fits = |air: Option<&str>| match (anilist.year, year_of(air)) {
        (Some(want), Some(got)) => (want - got).abs() <= 1,
        // without a year on either side there is nothing to confirm the season with
        _ => false,
    };

    match anilist.episode_count {
        Some(count) => {
            let fits: Vec<_> = seasons
                .iter()
                .filter(|s| s.episode_count == Some(count) && year_fits(s.air_date.as_deref()))
                .collect();
            match fits.as_slice() {
                [only] => Some(only.number),
                _ => None,
            }
        }
        // Still airing: the total is unknown, so only the first season of a
        // first-season entry can be told apart reliably.
        None if !anilist.is_sequel => seasons
            .iter()
            .find(|s| s.number == 1 && year_fits(s.air_date.as_deref()))
            .map(|s| s.number),
        None => None,
    }
}

/// Turns a TMDB season into episode data for the local season `local_season`.
/// `expected` is the episode count AniList reports (when it does).
pub fn into_bundle(
    season: &SeasonDetails,
    expected: Option<u32>,
    local_season: i32,
) -> Option<EpisodeBundle> {
    if season.episodes.is_empty() {
        return None;
    }
    let count = season.episodes.len() as u32;
    if let Some(n) = expected {
        let numbered_one_to_n = season.episodes.iter().map(|e| e.number).max() == Some(n as i32)
            && season.episodes.iter().all(|e| e.number >= 1);
        if count != n || !numbered_one_to_n {
            return None;
        }
    }
    let episodes = season
        .episodes
        .iter()
        .cloned()
        .map(|mut e| {
            e.season = local_season;
            e
        })
        .collect();
    Some(EpisodeBundle {
        source: "tmdb-fallback",
        image_provider: Provider::Tmdb,
        seasons: Vec::new(),
        episodes,
        complete: true,
        filled: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metadata::models::{EpisodeMetadata, SeasonInfo};
    use crate::models::MediaExtra;
    use std::collections::BTreeMap;

    fn anilist(title: &str, year: i32, episodes: Option<u32>, sequel: bool) -> MediaMetadata {
        MediaMetadata {
            provider: Provider::Anilist,
            external_id: "1".into(),
            title: title.into(),
            original_title: Some("進撃の巨人".into()),
            alt_titles: vec!["Shingeki no Kyojin".into()],
            year: Some(year),
            overview: None,
            rating: None,
            vote_count: None,
            popularity: None,
            genres: vec![],
            runtime_minutes: None,
            season_count: None,
            episode_count: episodes,
            poster: None,
            backdrop: None,
            extra: MediaExtra::default(),
            external_ids: BTreeMap::new(),
            seasons: vec![],
            episodes: vec![],
            is_sequel: sequel,
            series_links: None,
            start_date: None,
        }
    }

    fn series(id: &str, title: &str, year: i32) -> Candidate {
        Candidate {
            provider: Provider::Tmdb,
            external_id: id.into(),
            title: title.into(),
            original_title: None,
            alt_titles: vec![],
            year: Some(year),
            overview: None,
            poster: None,
            rating: None,
            popularity: Some(10.0),
            format: Some("tv".into()),
            episode_count: None,
            adult: false,
        }
    }

    fn tmdb_with(seasons: &[(i32, u32, &str)]) -> MediaMetadata {
        let mut m = anilist("Attack on Titan", 2013, Some(25), false);
        m.provider = Provider::Tmdb;
        m.seasons = seasons
            .iter()
            .map(|(n, count, air)| SeasonInfo {
                number: *n,
                name: None,
                overview: None,
                air_date: Some((*air).to_string()),
                episode_count: Some(*count),
                poster: None,
                external_id: None,
                ..SeasonInfo::default()
            })
            .collect();
        m
    }

    #[test]
    fn a_clear_title_and_year_match_is_accepted() {
        let a = anilist("Attack on Titan", 2013, Some(25), false);
        let got = pick_series(
            &a,
            vec![
                series("1429", "Attack on Titan", 2013),
                series("2", "Attack on Titan: Junior High", 2015),
            ],
        );
        assert_eq!(got.unwrap().external_id, "1429");
    }

    #[test]
    fn remakes_with_the_same_title_are_told_apart_by_year_or_refused() {
        let new = anilist("Fruits Basket", 2019, Some(25), false);
        let both = vec![
            series("a", "Fruits Basket", 2001),
            series("b", "Fruits Basket", 2019),
        ];
        assert_eq!(pick_series(&new, both).unwrap().external_id, "b");
        // only the old one exists on TMDB: better nothing than the wrong show
        assert!(pick_series(&new, vec![series("a", "Fruits Basket", 2001)]).is_none());
    }

    #[test]
    fn weak_or_ambiguous_title_matches_are_refused() {
        let a = anilist("Attack on Titan", 2013, Some(25), false);
        assert!(pick_series(
            &a,
            vec![series("x", "Attack on Titan: Final Season Special", 2013)]
        )
        .is_none());
        assert!(pick_series(&a, vec![series("x", "Titans", 2013)]).is_none());
        assert!(pick_series(&a, vec![]).is_none());
        // two equally good records: nobody wins
        let twins = vec![
            series("a", "Attack on Titan", 2013),
            series("b", "Attack on Titan", 2013),
        ];
        assert!(pick_series(&a, twins).is_none());
    }

    #[test]
    fn a_native_title_can_confirm_the_match() {
        let mut a = anilist("Shingeki no Kyojin", 2013, Some(25), false);
        a.original_title = Some("進撃の巨人".into());
        a.extra.title_english = Some("Attack on Titan".into());
        let got = pick_series(&a, vec![series("1429", "Attack on Titan", 2013)]);
        assert!(got.is_some(), "the English title is compared as well");
    }

    #[test]
    fn the_season_must_agree_in_episode_count_and_year() {
        let t = tmdb_with(&[
            (0, 8, "2013-12-01"),
            (1, 25, "2013-04-07"),
            (2, 12, "2017-04-01"),
            (3, 22, "2018-07-23"),
        ]);
        assert_eq!(
            pick_season(&anilist("AoT", 2013, Some(25), false), &t),
            Some(1)
        );
        assert_eq!(
            pick_season(&anilist("AoT 2", 2017, Some(12), true), &t),
            Some(2)
        );
        // right count, wrong year (a different cour of equal length)
        assert_eq!(pick_season(&anilist("AoT", 2021, Some(25), true), &t), None);
        // right year, count nobody has
        assert_eq!(
            pick_season(&anilist("AoT", 2013, Some(24), false), &t),
            None
        );
        // specials never qualify
        assert_eq!(
            pick_season(&anilist("Specials", 2013, Some(8), false), &t),
            None
        );
    }

    #[test]
    fn two_equally_fitting_seasons_mean_no_season() {
        let t = tmdb_with(&[(1, 12, "2020-01-05"), (2, 12, "2020-10-04")]);
        assert_eq!(
            pick_season(&anilist("Show", 2020, Some(12), false), &t),
            None
        );
    }

    #[test]
    fn airing_entries_only_map_to_a_first_season() {
        let t = tmdb_with(&[(1, 9, "2023-10-01"), (2, 3, "2024-01-07")]);
        assert_eq!(
            pick_season(&anilist("New Show", 2023, None, false), &t),
            Some(1)
        );
        assert_eq!(
            pick_season(&anilist("New Show 2", 2024, None, true), &t),
            None
        );
        // without a year nothing can confirm the season
        let mut no_year = anilist("New Show", 2023, None, false);
        no_year.year = None;
        assert_eq!(pick_season(&no_year, &t), None);
    }

    fn season_details(numbers: &[i32]) -> SeasonDetails {
        SeasonDetails {
            info: SeasonInfo {
                number: 3,
                name: None,
                overview: None,
                air_date: None,
                episode_count: None,
                poster: None,
                external_id: None,
                ..SeasonInfo::default()
            },
            episodes: numbers
                .iter()
                .map(|n| EpisodeMetadata {
                    season: 3,
                    number: *n,
                    title: Some(format!("Title {n}")),
                    overview: None,
                    air_date: None,
                    runtime_minutes: None,
                    still: None,
                    rating: None,
                    vote_count: None,
                })
                .collect(),
        }
    }

    #[test]
    fn a_consistent_season_becomes_flagged_episode_data_in_the_local_season() {
        let b = into_bundle(&season_details(&[1, 2, 3]), Some(3), 2).unwrap();
        assert_eq!(b.source, "tmdb-fallback");
        assert_eq!(b.image_provider, Provider::Tmdb);
        assert!(b.complete && b.seasons.is_empty());
        assert_eq!(
            b.episodes
                .iter()
                .map(|e| (e.season, e.number))
                .collect::<Vec<_>>(),
            vec![(2, 1), (2, 2), (2, 3)]
        );
        assert_eq!(b.episodes[1].title.as_deref(), Some("Title 2"));
        // while airing the expected count is unknown
        assert!(into_bundle(&season_details(&[1, 2]), None, 1).is_some());
    }

    #[test]
    fn an_inconsistent_season_is_not_used() {
        assert!(into_bundle(&season_details(&[]), None, 1).is_none());
        assert!(
            into_bundle(&season_details(&[1, 2]), Some(3), 1).is_none(),
            "wrong count"
        );
        assert!(
            into_bundle(&season_details(&[2, 3, 4]), Some(3), 1).is_none(),
            "numbering does not run 1..n"
        );
        assert!(
            into_bundle(&season_details(&[0, 1, 2]), Some(3), 1).is_none(),
            "a special mixed in"
        );
    }

    #[test]
    fn a_reliable_season_brings_the_score_of_each_of_its_own_episodes_and_nothing_else() {
        let mut season = season_details(&[1, 2, 3]);
        season.episodes[0].rating = Some(8.7);
        season.episodes[0].vote_count = Some(412);
        season.episodes[2].rating = Some(6.4);
        season.episodes[2].vote_count = Some(95);
        // a score on the season itself is not an episode's score
        season.info.rating = Some(9.9);
        let b = into_bundle(&season, Some(3), 2).unwrap();
        assert_eq!(
            b.episodes.iter().map(|e| e.rating).collect::<Vec<_>>(),
            [Some(8.7), None, Some(6.4)],
            "the episode nobody rated has no score, not a copy of its neighbours' or the season's"
        );
    }

    #[test]
    fn a_season_that_may_not_be_the_entrys_brings_no_scores_at_all() {
        let mut season = season_details(&[1, 2]);
        for e in &mut season.episodes {
            e.rating = Some(9.0);
            e.vote_count = Some(500);
        }
        // AniList says three episodes: these two cannot be told to be the same ones
        assert!(into_bundle(&season, Some(3), 1).is_none());
        // two seasons that fit equally well are no mapping either
        let t = tmdb_with(&[(1, 12, "2020-01-01"), (2, 12, "2020-10-01")]);
        assert_eq!(
            pick_season(&anilist("Show", 2020, Some(12), false), &t),
            None
        );
    }

    #[test]
    fn years_are_read_from_dates() {
        assert_eq!(year_of(Some("2013-04-07")), Some(2013));
        assert_eq!(year_of(Some("")), None);
        assert_eq!(year_of(Some("n/a")), None);
        assert_eq!(year_of(None), None);
    }
}
