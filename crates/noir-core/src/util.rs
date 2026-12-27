//! Small shared helpers: time, text normalisation, sanitising provider text.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use regex::Regex;
use unicode_normalization::UnicodeNormalization;

pub fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Lower-cases, strips diacritics and collapses everything that is not a letter
/// or digit into single spaces. CJK characters are letters and are preserved.
///
/// `"Pokémon: The Movie!"` -> `"pokemon the movie"`.
pub fn normalize_title(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut last_space = true;
    for c in input.nfkd() {
        if is_combining_mark(c) {
            continue;
        }
        if c.is_alphanumeric() {
            for lc in c.to_lowercase() {
                out.push(lc);
            }
            last_space = false;
        } else if !last_space {
            out.push(' ');
            last_space = true;
        }
    }
    while out.ends_with(' ') {
        out.pop();
    }
    out
}

fn is_combining_mark(c: char) -> bool {
    matches!(c as u32,
        0x0300..=0x036F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0xFE20..=0xFE2F)
}

static RE_BR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)<\s*br\s*/?\s*>").unwrap());
static RE_BLOCK_END: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)</\s*(p|div|li)\s*>").unwrap());
static RE_TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<[^>]*>").unwrap());
static RE_SPOILER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)~!.*?!~").unwrap());
static RE_MULTI_SP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[ \t]{2,}").unwrap());
static RE_SP_AROUND_NL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[ \t]*\n[ \t]*").unwrap());
static RE_MULTI_NL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\n{3,}").unwrap());
static RE_NUM_ENTITY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"&#(x?)([0-9a-fA-F]{1,6});").unwrap());

/// Turns provider supplied markup (AniList descriptions contain HTML and
/// `~!spoiler!~` markers) into plain text. Spoilers are dropped: the markers
/// exist so that clients can hide them, and a library the user has not finished
/// watching is the last place to show them. The frontend only ever renders text
/// nodes, so this is defence in depth rather than the only barrier.
pub fn sanitize_text(input: &str) -> String {
    let s = RE_BR.replace_all(input, "\n");
    let s = RE_BLOCK_END.replace_all(&s, "\n");
    let s = RE_TAG.replace_all(&s, "");
    let s = RE_SPOILER.replace_all(&s, "");
    let s = s
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#039;", "'")
        .replace("&apos;", "'")
        .replace("&amp;", "&");
    let s = RE_NUM_ENTITY.replace_all(&s, |caps: &regex::Captures| {
        let radix = if &caps[1] == "x" { 16 } else { 10 };
        u32::from_str_radix(&caps[2], radix)
            .ok()
            .and_then(char::from_u32)
            .map(|c| c.to_string())
            .unwrap_or_default()
    });
    let s = RE_MULTI_SP.replace_all(&s, " ");
    let s = RE_SP_AROUND_NL.replace_all(&s, "\n");
    let s = RE_MULTI_NL.replace_all(&s, "\n\n");
    s.trim().to_string()
}

/// Serialises asynchronous work per key ("single flight"): the second caller for
/// a key waits for the first and then finds the work done. Entries disappear as
/// soon as nobody holds or waits for them, so the map never grows.
#[derive(Clone, Default)]
pub struct KeyedLocks {
    map: Arc<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>>,
}

pub struct KeyedGuard {
    guard: Option<tokio::sync::OwnedMutexGuard<()>>,
    map: Arc<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>>,
    key: String,
}

impl KeyedLocks {
    pub async fn lock(&self, key: &str) -> KeyedGuard {
        let mutex = self
            .map
            .lock()
            .unwrap()
            .entry(key.to_string())
            .or_default()
            .clone();
        KeyedGuard {
            guard: Some(mutex.lock_owned().await),
            map: self.map.clone(),
            key: key.to_string(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.map.lock().unwrap().is_empty()
    }
}

impl Drop for KeyedGuard {
    fn drop(&mut self) {
        let mut map = self.map.lock().unwrap();
        // The map's own handle plus ours: nobody else is waiting.
        if map
            .get(&self.key)
            .is_some_and(|m| Arc::strong_count(m) <= 2)
        {
            map.remove(&self.key);
        }
        drop(map);
        self.guard.take();
    }
}

/// Strips query strings (API keys!) and fragments before a URL is logged.
pub fn redact_url(url: &reqwest::Url) -> String {
    let mut u = url.clone();
    u.set_query(None);
    u.set_fragment(None);
    let _ = u.set_username("");
    let _ = u.set_password(None);
    u.to_string()
}

pub fn json_string_array(values: &[String]) -> String {
    serde_json::to_string(values).unwrap_or_else(|_| "[]".into())
}

pub fn parse_json_string_array(raw: &str) -> Vec<String> {
    serde_json::from_str(raw).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_titles() {
        assert_eq!(normalize_title("Pokémon: The Movie!"), "pokemon the movie");
        assert_eq!(normalize_title("  mr.robot  "), "mr robot");
        assert_eq!(
            normalize_title("Demon Slayer - Mugen Train"),
            "demon slayer mugen train"
        );
        assert_eq!(normalize_title("鬼滅の刃"), "鬼滅の刃");
        assert_eq!(normalize_title("***"), "");
    }

    #[test]
    fn sanitizes_html() {
        let raw = "A <b>bold</b> claim<br>second&nbsp;line &amp; more<br><br><br><br>end ~!spoiler!~ &#39;x&#39;";
        let clean = sanitize_text(raw);
        assert!(!clean.contains('<'));
        assert!(clean.contains("A bold claim\nsecond line & more"));
        assert!(
            !clean.contains("spoiler"),
            "spoilers are removed, not unmasked: {clean:?}"
        );
        assert!(!clean.contains("~!"));
        assert!(clean.contains("'x'"));
        assert!(!clean.contains("\n\n\n"));
        assert!(
            !clean.contains("  "),
            "no double spaces are left behind: {clean:?}"
        );
    }

    #[test]
    fn multi_line_spoiler_blocks_and_stray_whitespace_are_cleaned() {
        let raw = "Intro.  <br> ~!The hero\ndies at the end!~ <br>Outro.";
        assert_eq!(sanitize_text(raw), "Intro.\n\nOutro.");
        assert_eq!(sanitize_text("~!only a spoiler!~"), "");
    }

    #[tokio::test]
    async fn keyed_locks_serialise_per_key_and_clean_up() {
        use std::sync::atomic::{AtomicU32, Ordering};
        let locks = KeyedLocks::default();
        let running = Arc::new(AtomicU32::new(0));
        let max_seen = Arc::new(AtomicU32::new(0));
        let mut tasks = Vec::new();
        for _ in 0..6 {
            let (locks, running, max_seen) = (locks.clone(), running.clone(), max_seen.clone());
            tasks.push(tokio::spawn(async move {
                let _g = locks.lock("same").await;
                let now = running.fetch_add(1, Ordering::SeqCst) + 1;
                max_seen.fetch_max(now, Ordering::SeqCst);
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                running.fetch_sub(1, Ordering::SeqCst);
            }));
        }
        for t in tasks {
            t.await.unwrap();
        }
        assert_eq!(
            max_seen.load(Ordering::SeqCst),
            1,
            "one holder at a time for one key"
        );
        assert!(locks.is_empty(), "no entries are left behind");

        // different keys do not block each other
        let a = locks.lock("a").await;
        let b = tokio::time::timeout(std::time::Duration::from_millis(200), locks.lock("b")).await;
        assert!(b.is_ok());
        drop(a);
        drop(b);
        assert!(locks.is_empty());
    }

    #[test]
    fn redacts_query() {
        let u =
            reqwest::Url::parse("https://api.themoviedb.org/3/search/tv?api_key=SECRET&query=x")
                .unwrap();
        let s = redact_url(&u);
        assert!(!s.contains("SECRET"));
        assert!(s.starts_with("https://api.themoviedb.org/3/search/tv"));
    }
}
