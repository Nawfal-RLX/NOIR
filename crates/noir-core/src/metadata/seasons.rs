//! Seasons of an AniList title.
//!
//! TMDB has seasons: one request per season gives its name, overview, poster, air date, score and
//! episodes. AniList has none. Every cour is an entry of its own, and the entries are tied together
//! by relations. NOIR files all the seasons of an anime under one library item (`Show/S2/...` is
//! season 2 of `Show`, never a second title), so the seasons of such an item are *found* here: by
//! following the entry's SEQUEL relations from the first season to the next.
//!
//! Only what can be relied on is followed:
//!
//! * a link counts only when it is a PREQUEL or SEQUEL to another **TV** (or, for an ONA, another
//!   **ONA**) entry. Movies, OVAs, specials, shorts and music are different works: they stay on the
//!   "related titles" list and never become a season;
//! * SIDE_STORY, SPIN_OFF, PARENT, SOURCE, ADAPTATION, ALTERNATIVE, SUMMARY, COMPILATION, CONTAINS and
//!   CHARACTER are never followed (an entry that hangs off a PARENT is not taken for a first season);
//! * the chain starts at the title's own entry and only when that entry is a first season (it has no
//!   TV prequel). From a later season the numbering of the local files cannot be known;
//! * an entry with two TV sequels is a fork, and the chain stops there instead of guessing;
//! * the next entry must name the previous one as its prequel (the relation is confirmed from both
//!   sides), and no entry is visited twice;
//! * a season whose files hold an episode number beyond what the entry has (the entry says 12
//!   episodes, the files go up to 24) is not that entry's season, and is left without one.
//!
//! What cannot be found automatically can be chosen by hand (`season_match_set`); such a choice is
//! stored with `source_type = 'manual'` and nothing here ever replaces it.

use std::collections::{BTreeMap, HashSet};
use std::future::Future;

use super::models::{LinkDirection, MediaMetadata, SeasonInfo};
use crate::errors::Result;
use crate::models::{Provider, SeasonExtra, SeasonSource};

/// The longest chain followed. Franchises with dozens of entries exist; a season list of more than a
/// dozen is far more likely a mistake than a library.
pub const MAX_CHAIN: usize = 15;

/// Why a chain stopped where it did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChainEnd {
    /// The last entry has no season-like sequel: the list is complete.
    Complete,
    /// An entry has more than one season-like sequel. Which one is the next season is not for us to guess.
    Fork,
    /// The next entry does not name the previous one as its prequel, or it was seen before, or the chain is
    /// too long. What was found before this point stands.
    Inconsistent,
    /// The next entry could not be loaded (offline, provider error). What was found so far is kept and
    /// nothing is removed on account of it.
    Unreachable,
}

/// Where a chain can start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChainStart {
    /// The entry is a first season: the chain begins with it.
    First,
    /// The entry follows (or hangs off) another one. Whether the local "Season 1" is this entry cannot be
    /// told, so nothing is resolved automatically.
    NotFirst,
    /// A format that has no seasons (movie, OVA, special, short, music).
    NoSeasons,
    /// The record does not say what it is related to (it was cached by an older version).
    Unknown,
}

#[derive(Debug, Clone)]
pub struct Chain {
    pub start: ChainStart,
    /// The entries in order. Index 0 is the title's own entry: season 1.
    pub entries: Vec<MediaMetadata>,
    pub end: ChainEnd,
}

/// The formats whose sequels are seasons, as the provider spells them.
fn season_format(entry: &MediaMetadata) -> Option<&'static str> {
    match entry.extra.format.as_deref()?.to_ascii_uppercase().as_str() {
        "TV" => Some("TV"),
        "ONA" => Some("ONA"),
        _ => None,
    }
}

fn follows(links: &[super::models::SeriesLink], direction: LinkDirection, format: &str) -> usize {
    links
        .iter()
        .filter(|l| l.direction == direction && l.format.as_deref() == Some(format))
        .count()
}

/// Follows the SEQUEL relations from `root` (the title's own entry). `fetch` loads another entry by its
/// AniList id; it is called at most `MAX_CHAIN - 1` times.
pub async fn resolve_chain<F, Fut>(root: &MediaMetadata, mut fetch: F) -> Chain
where
    F: FnMut(String) -> Fut,
    Fut: Future<Output = Result<MediaMetadata>>,
{
    let stop = |start, end| Chain {
        start,
        entries: Vec::new(),
        end,
    };
    let Some(links) = root.series_links.as_ref() else {
        return stop(ChainStart::Unknown, ChainEnd::Complete);
    };
    let Some(format) = season_format(root) else {
        return stop(ChainStart::NoSeasons, ChainEnd::Complete);
    };
    if follows(links, LinkDirection::Prequel, format) > 0
        || links.iter().any(|l| l.direction == LinkDirection::Parent)
    {
        return stop(ChainStart::NotFirst, ChainEnd::Complete);
    }

    let mut entries = vec![root.clone()];
    let mut seen: HashSet<String> = HashSet::from([root.external_id.clone()]);
    let end = loop {
        let current = entries.last().expect("the chain starts with the root");
        let links = current.series_links.as_deref().unwrap_or_default();
        let sequels: Vec<&str> = links
            .iter()
            .filter(|l| l.direction == LinkDirection::Sequel && l.format.as_deref() == Some(format))
            .map(|l| l.external_id.as_str())
            .collect();
        match sequels.as_slice() {
            [] => break ChainEnd::Complete,
            [next] => {
                if entries.len() >= MAX_CHAIN || !seen.insert((*next).to_string()) {
                    break ChainEnd::Inconsistent;
                }
                let previous = current.external_id.clone();
                let next = match fetch((*next).to_string()).await {
                    Ok(entry) => entry,
                    Err(_) => break ChainEnd::Unreachable,
                };
                // confirmed from the other side too: the next entry names this one as its prequel
                let back = next.series_links.as_deref().unwrap_or_default();
                let named = back
                    .iter()
                    .any(|l| l.direction == LinkDirection::Prequel && l.external_id == previous);
                let same_format = season_format(&next) == Some(format);
                if !named
                    || !same_format
                    || back.iter().any(|l| l.direction == LinkDirection::Parent)
                {
                    break ChainEnd::Inconsistent;
                }
                entries.push(next);
            }
            _ => break ChainEnd::Fork,
        }
    };
    Chain {
        start: ChainStart::First,
        entries,
        end,
    }
}

/// An AniList entry as a season of the title: every value is the entry's own.
pub fn season_from_entry(entry: &MediaMetadata, number: i32, source: SeasonSource) -> SeasonInfo {
    SeasonInfo {
        number,
        name: Some(entry.title.clone()),
        overview: entry.overview.clone(),
        air_date: entry.start_date.clone(),
        episode_count: entry.episode_count,
        poster: entry.poster.clone(),
        external_id: Some(entry.external_id.clone()),
        provider: Some(Provider::Anilist),
        source,
        original_title: entry.original_title.clone(),
        backdrop: entry.backdrop.clone(),
        rating: entry.rating,
        vote_count: None,
        year: entry.year,
        extra: SeasonExtra {
            title_english: entry.extra.title_english.clone(),
            title_romaji: entry.extra.title_romaji.clone(),
            title_native: entry.extra.title_native.clone(),
            format: entry.extra.format.clone(),
            status: entry.extra.status.clone(),
            season_label: entry.extra.season_label.clone(),
            episode_duration_minutes: entry.extra.episode_duration_minutes,
            genres: entry.genres.clone(),
            tags: entry.extra.tags.clone(),
            studios: entry.extra.studios.clone(),
        },
    }
}

/// The seasons of a title as the provider lists them, ready to be written next to the episode data.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SeasonSet {
    pub seasons: Vec<SeasonInfo>,
    /// The list is the whole truth about the automatic seasons: rows of an earlier automatic
    /// resolution that it no longer contains are removed. False when a part of it could not be loaded
    /// (the missing parts keep what they had).
    pub complete: bool,
}

/// Why an automatic season was left out (for the log and the tests).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Skipped {
    /// The files of that season go beyond the episodes the entry has.
    MoreEpisodesThanTheEntry { season: i32, local: i32, entry: u32 },
}

/// A hand-made association: the season number and the entry the person chose for it (`None` = the entry
/// could not be loaded just now; the season then keeps what it has).
pub type Manual = (i32, Option<MediaMetadata>);

/// Puts the automatic chain and the manual associations together.
///
/// `local` maps a season number to the highest episode number its files carry (only seasons that have
/// files on disk). Returns `None` when there is nothing to say about seasons: the entry is not a first
/// season, has no seasons, or is a single season with nothing chosen by hand.
pub fn assemble(
    chain: &Chain,
    manual: &[Manual],
    local: &BTreeMap<i32, i32>,
) -> Option<(SeasonSet, Vec<Skipped>)> {
    let first = chain.start == ChainStart::First;
    if !first && manual.is_empty() {
        return None;
    }
    let mut skipped = Vec::new();
    let mut seasons: Vec<SeasonInfo> = Vec::new();
    let mut complete = first && chain.end != ChainEnd::Unreachable;

    let chosen: HashSet<i32> = manual.iter().map(|(n, _)| *n).collect();
    if first && chain.entries.len() >= 2 {
        for (index, entry) in chain.entries.iter().enumerate() {
            let number = index as i32 + 1;
            if chosen.contains(&number) {
                continue;
            }
            if number >= 2 {
                if let (Some(top), Some(count)) = (local.get(&number), entry.episode_count) {
                    if *top as u32 > count {
                        skipped.push(Skipped::MoreEpisodesThanTheEntry {
                            season: number,
                            local: *top,
                            entry: count,
                        });
                        continue;
                    }
                }
            }
            let source = if number == 1 {
                SeasonSource::Provider
            } else {
                SeasonSource::Sequel
            };
            seasons.push(season_from_entry(entry, number, source));
        }
    }
    for (number, entry) in manual {
        match entry {
            Some(entry) => seasons.push(season_from_entry(entry, *number, SeasonSource::Manual)),
            None => complete = false,
        }
    }
    seasons.sort_by_key(|s| s.number);
    Some((SeasonSet { seasons, complete }, skipped))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::errors::NoirError;
    use crate::metadata::models::SeriesLink;
    use crate::models::MediaExtra;
    use std::collections::HashMap;

    fn link(direction: LinkDirection, id: &str, format: &str) -> SeriesLink {
        SeriesLink {
            direction,
            external_id: id.into(),
            format: Some(format.into()),
        }
    }

    fn entry(
        id: &str,
        format: &str,
        episodes: Option<u32>,
        links: Vec<SeriesLink>,
    ) -> MediaMetadata {
        MediaMetadata {
            provider: Provider::Anilist,
            external_id: id.into(),
            title: format!("Title {id}"),
            original_title: Some(format!("原題 {id}")),
            alt_titles: vec![],
            year: Some(2020),
            overview: Some(format!("About {id}.")),
            rating: Some(7.5),
            vote_count: None,
            popularity: None,
            genres: vec!["Drama".into()],
            runtime_minutes: None,
            season_count: None,
            episode_count: episodes,
            poster: None,
            backdrop: None,
            extra: MediaExtra {
                format: Some(format.into()),
                ..MediaExtra::default()
            },
            external_ids: Default::default(),
            seasons: vec![],
            episodes: vec![],
            is_sequel: false,
            series_links: Some(links),
            start_date: Some("2020-04-03".into()),
        }
    }

    /// A franchise: `a` (TV, 12) -> `b` (TV, 12) -> `c` (TV, 13); `a` also has a movie sequel, an
    /// OVA and a spin-off that must never become seasons.
    fn franchise() -> HashMap<String, MediaMetadata> {
        use LinkDirection::*;
        let mut m = HashMap::new();
        for e in [
            entry(
                "a",
                "TV",
                Some(12),
                vec![
                    link(Sequel, "b", "TV"),
                    link(Sequel, "movie", "MOVIE"),
                    link(Sequel, "ova", "OVA"),
                ],
            ),
            entry(
                "b",
                "TV",
                Some(12),
                vec![link(Prequel, "a", "TV"), link(Sequel, "c", "TV")],
            ),
            entry("c", "TV", Some(13), vec![link(Prequel, "b", "TV")]),
        ] {
            m.insert(e.external_id.clone(), e);
        }
        m
    }

    async fn run(
        root: &MediaMetadata,
        world: &HashMap<String, MediaMetadata>,
    ) -> (Chain, Vec<String>) {
        let asked = std::sync::Mutex::new(Vec::new());
        let chain = resolve_chain(root, |id| {
            asked.lock().unwrap().push(id.clone());
            let found = world.get(&id).cloned();
            async move { found.ok_or_else(|| NoirError::not_found("entry")) }
        })
        .await;
        let asked = asked.into_inner().unwrap();
        (chain, asked)
    }

    fn ids(chain: &Chain) -> Vec<&str> {
        chain
            .entries
            .iter()
            .map(|e| e.external_id.as_str())
            .collect()
    }

    #[tokio::test]
    async fn follows_tv_sequels_in_order_and_ignores_movies_and_ovas() {
        let world = franchise();
        let (chain, asked) = run(&world["a"], &world).await;
        assert_eq!(chain.start, ChainStart::First);
        assert_eq!(ids(&chain), ["a", "b", "c"]);
        assert_eq!(chain.end, ChainEnd::Complete);
        assert_eq!(
            asked,
            ["b", "c"],
            "the movie and the OVA were never even loaded"
        );
    }

    #[tokio::test]
    async fn a_title_that_is_itself_a_later_season_is_not_resolved() {
        let world = franchise();
        let (chain, asked) = run(&world["b"], &world).await;
        assert_eq!(chain.start, ChainStart::NotFirst);
        assert!(chain.entries.is_empty() && asked.is_empty());
    }

    #[tokio::test]
    async fn an_entry_that_hangs_off_a_parent_story_is_not_a_first_season() {
        use LinkDirection::*;
        let side = entry(
            "x",
            "TV",
            Some(12),
            vec![link(Parent, "a", "TV"), link(Sequel, "y", "TV")],
        );
        let (chain, _) = run(&side, &HashMap::new()).await;
        assert_eq!(chain.start, ChainStart::NotFirst);
    }

    #[tokio::test]
    async fn movies_ovas_specials_and_shorts_have_no_seasons() {
        for format in ["MOVIE", "OVA", "SPECIAL", "TV_SHORT", "MUSIC"] {
            let e = entry(
                "m",
                format,
                Some(1),
                vec![link(LinkDirection::Sequel, "n", "TV")],
            );
            let (chain, asked) = run(&e, &HashMap::new()).await;
            assert_eq!(chain.start, ChainStart::NoSeasons, "{format}");
            assert!(asked.is_empty());
        }
    }

    #[tokio::test]
    async fn relations_unknown_to_an_older_cache_resolve_nothing() {
        let mut e = franchise().remove("a").unwrap();
        e.series_links = None;
        let (chain, asked) = run(&e, &HashMap::new()).await;
        assert_eq!(chain.start, ChainStart::Unknown);
        assert!(asked.is_empty());
    }

    #[tokio::test]
    async fn a_fork_stops_the_chain_instead_of_guessing() {
        use LinkDirection::*;
        let mut world = franchise();
        world.get_mut("b").unwrap().series_links = Some(vec![
            link(Prequel, "a", "TV"),
            link(Sequel, "c", "TV"),
            link(Sequel, "c2", "TV"),
        ]);
        let (chain, _) = run(&world["a"], &world).await;
        assert_eq!(ids(&chain), ["a", "b"]);
        assert_eq!(chain.end, ChainEnd::Fork);
    }

    #[tokio::test]
    async fn the_next_entry_must_name_the_previous_one_as_its_prequel() {
        use LinkDirection::*;
        let mut world = franchise();
        world.get_mut("b").unwrap().series_links = Some(vec![link(Prequel, "other", "TV")]);
        let (chain, _) = run(&world["a"], &world).await;
        assert_eq!(ids(&chain), ["a"]);
        assert_eq!(chain.end, ChainEnd::Inconsistent);
    }

    #[tokio::test]
    async fn the_next_entry_must_be_the_same_kind_of_thing() {
        // a TV entry whose "TV" sequel turns out to be an ONA is not followed
        let mut world = franchise();
        world.get_mut("b").unwrap().extra.format = Some("ONA".into());
        let (chain, _) = run(&world["a"], &world).await;
        assert_eq!(ids(&chain), ["a"]);
        assert_eq!(chain.end, ChainEnd::Inconsistent);
    }

    #[tokio::test]
    async fn a_loop_ends_instead_of_running_forever() {
        use LinkDirection::*;
        let mut world = franchise();
        world.get_mut("c").unwrap().series_links =
            Some(vec![link(Prequel, "b", "TV"), link(Sequel, "b", "TV")]);
        let (chain, _) = run(&world["a"], &world).await;
        assert_eq!(ids(&chain), ["a", "b", "c"]);
        assert_eq!(chain.end, ChainEnd::Inconsistent);
    }

    #[tokio::test]
    async fn a_very_long_chain_is_cut() {
        use LinkDirection::*;
        let mut world = HashMap::new();
        for i in 0..40 {
            let mut links = Vec::new();
            if i > 0 {
                links.push(link(Prequel, &format!("e{}", i - 1), "TV"));
            }
            links.push(link(Sequel, &format!("e{}", i + 1), "TV"));
            let e = entry(&format!("e{i}"), "TV", Some(12), links);
            world.insert(e.external_id.clone(), e);
        }
        let (chain, _) = run(&world["e0"], &world).await;
        assert_eq!(chain.entries.len(), MAX_CHAIN);
        assert_eq!(chain.end, ChainEnd::Inconsistent);
    }

    #[tokio::test]
    async fn an_unreachable_entry_ends_the_chain_without_removing_anything() {
        let mut world = franchise();
        world.remove("c");
        let (chain, _) = run(&world["a"], &world).await;
        assert_eq!(ids(&chain), ["a", "b"]);
        assert_eq!(chain.end, ChainEnd::Unreachable);
        let (set, _) = assemble(&chain, &[], &BTreeMap::new()).unwrap();
        assert!(
            !set.complete,
            "nothing may be removed on account of an outage"
        );
        assert_eq!(set.seasons.len(), 2);
    }

    #[tokio::test]
    async fn the_chain_becomes_seasons_with_their_own_data() {
        let world = franchise();
        let (chain, _) = run(&world["a"], &world).await;
        let (set, skipped) = assemble(&chain, &[], &BTreeMap::new()).unwrap();
        assert!(set.complete && skipped.is_empty());
        let seasons: Vec<_> = set
            .seasons
            .iter()
            .map(|s| {
                (
                    s.number,
                    s.external_id.as_deref().unwrap(),
                    s.source,
                    s.episode_count,
                )
            })
            .collect();
        assert_eq!(
            seasons,
            [
                (1, "a", SeasonSource::Provider, Some(12)),
                (2, "b", SeasonSource::Sequel, Some(12)),
                (3, "c", SeasonSource::Sequel, Some(13)),
            ]
        );
        let s2 = &set.seasons[1];
        assert_eq!(s2.name.as_deref(), Some("Title b"));
        assert_eq!(s2.original_title.as_deref(), Some("原題 b"));
        assert_eq!(s2.overview.as_deref(), Some("About b."));
        assert_eq!(s2.air_date.as_deref(), Some("2020-04-03"));
        assert_eq!((s2.rating, s2.year), (Some(7.5), Some(2020)));
        assert_eq!(s2.provider, Some(Provider::Anilist));
        assert_eq!(s2.extra.format.as_deref(), Some("TV"));
        assert_eq!(s2.extra.genres, ["Drama"]);
    }

    #[tokio::test]
    async fn a_single_season_title_gets_no_season_rows() {
        let only = entry("solo", "TV", Some(12), vec![]);
        let (chain, _) = run(&only, &HashMap::new()).await;
        assert_eq!(chain.end, ChainEnd::Complete);
        let (set, _) = assemble(&chain, &[], &BTreeMap::new()).unwrap();
        assert!(set.seasons.is_empty() && set.complete);
    }

    #[tokio::test]
    async fn files_beyond_the_entrys_episodes_are_not_that_entrys_season() {
        let world = franchise();
        let (chain, _) = run(&world["a"], &world).await;
        // season 2 on disk goes up to episode 24, the entry has 12: it cannot be that entry
        let local = BTreeMap::from([(1, 12), (2, 24), (3, 13)]);
        let (set, skipped) = assemble(&chain, &[], &local).unwrap();
        assert_eq!(
            skipped,
            [Skipped::MoreEpisodesThanTheEntry {
                season: 2,
                local: 24,
                entry: 12
            }]
        );
        assert_eq!(
            set.seasons.iter().map(|s| s.number).collect::<Vec<_>>(),
            [1, 3]
        );
    }

    #[tokio::test]
    async fn a_manual_choice_replaces_the_automatic_one_for_its_season_only() {
        let world = franchise();
        let (chain, _) = run(&world["a"], &world).await;
        let mut chosen = entry("z", "OVA", Some(2), vec![]);
        chosen.title = "Chosen by hand".into();
        let (set, _) = assemble(&chain, &[(2, Some(chosen))], &BTreeMap::new()).unwrap();
        let by_number: Vec<_> = set
            .seasons
            .iter()
            .map(|s| (s.number, s.external_id.clone().unwrap(), s.source))
            .collect();
        assert_eq!(
            by_number,
            [
                (1, "a".to_string(), SeasonSource::Provider),
                (2, "z".to_string(), SeasonSource::Manual),
                (3, "c".to_string(), SeasonSource::Sequel),
            ]
        );
        assert_eq!(set.seasons[1].name.as_deref(), Some("Chosen by hand"));
    }

    #[tokio::test]
    async fn a_manual_choice_works_where_nothing_can_be_resolved_automatically() {
        let world = franchise();
        let (chain, _) = run(&world["b"], &world).await; // not a first season
        assert!(assemble(&chain, &[], &BTreeMap::new()).is_none());
        let (set, _) =
            assemble(&chain, &[(2, Some(world["c"].clone()))], &BTreeMap::new()).unwrap();
        assert_eq!(set.seasons.len(), 1);
        assert_eq!(set.seasons[0].source, SeasonSource::Manual);
        assert!(
            !set.complete,
            "without a chain nothing automatic may be pruned"
        );
    }

    #[tokio::test]
    async fn a_manual_choice_that_cannot_be_loaded_leaves_its_season_alone() {
        let world = franchise();
        let (chain, _) = run(&world["a"], &world).await;
        let (set, _) = assemble(&chain, &[(2, None)], &BTreeMap::new()).unwrap();
        assert!(!set.complete);
        assert_eq!(
            set.seasons.iter().map(|s| s.number).collect::<Vec<_>>(),
            [1, 3]
        );
    }
}
