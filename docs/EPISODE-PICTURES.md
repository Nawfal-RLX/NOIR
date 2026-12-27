# Episode pictures

Where an episode's picture comes from and how it is chosen.

An episode's picture is shown by `Artwork` (`src/components/media/Artwork.tsx`) from a chain, best first: the
episode's own still, the show's backdrop, the show's poster, and last a typeset card (a placeholder that says what
it is). The pictures after the first are real art of the same title, never made up, and a stand-in is shown dimmed
so it cannot pass for the episode's own picture. A picture that cannot be loaded is stepped past at once, so there
is never a broken-image symbol.

**Where the pictures come from.** Posters, backdrops and stills are downloaded in the background and kept in the
artwork cache, a folder of files named by a hash of their address, so they keep working offline. A file is written
to a temporary name and renamed into place only when it is complete and really is an image; a picture that works is
never replaced by one that failed. The interface reads them through the `noir://` protocol (the dev server's
`/art/<key>`): a picture that is there is answered `200` with `Cache-Control: immutable`; anything else is answered
`404` or `503` with `no-store`, so the webview never remembers a picture as missing.

**AniList lists only some episodes.** AniList's list of episodes is whatever the streaming sites publish, often
the first few. NOIR merges it with what is on disk instead of treating it as complete: an episode the provider
does not list keeps the plain name ("Episode 06") and the show's art, and a notice on the details page says which
episodes are missing and offers **Fill in from TMDB**. That button turns on *Borrow anime episode details from
TMDB* (Settings → Metadata), which is off unless you choose it, and refreshes the title. NOIR then takes titles and
stills from TMDB only when the match is unambiguous: the same title, the same year and a season with the same number
of episodes as AniList's. What AniList did list is never overwritten, anything borrowed is marked "TMDB", and the
pictures that worked are not downloaded again.

**Episodes a provider describes late.** A show that airs weekly, or a list that names five episodes of twelve,
leaves files on disk without a title or a picture. NOIR looks at such a show again in the background, even with
*Refresh Metadata* off: daily for the first two months after the files appeared, then as often as stale data is
renewed (*cache lifetime*, 7 days by default). The check asks the provider about the episodes you have and nothing
else. It adds no row for an episode that is not in your library (a file that arrives later is still recognised as a
new episode), leaves the title's own details as they are, and notes that it asked, so a provider that has nothing
more to say is asked again tomorrow and not on every pass. Movies are never part of it, and nothing is run while a
scan or a synchronisation is busy or while the provider cannot be reached.

**When a picture fails.** The engine records why, with one of these reasons (they are in the log, in Settings →
Storage and in the `cache_stats` command):

| reason | meaning |
|---|---|
| `no_image` | the provider has no picture for this episode |
| `invalid_url` | the provider gave an address that cannot be used |
| `network` | the request did not get through (timeout, refused, DNS, TLS); tried again after 30 s, 2 min, then every 10 min. A host that keeps failing is left alone for a while, per host, so one dead host does not delay the pictures of the others |
| `http_error` | the server answered with an error. A `404` (often an image that has not reached the CDN yet) is tried again after 10 minutes, then an hour, then daily; other errors after 1 min, 5 min, 30 min, 2 h, then daily |
| `not_an_image` | the server sent something that is not a picture (a web page, an empty file, a cut-off download) |
| `cache_write` / `cache_read` | the file could not be saved on, or read from, this computer; a damaged file is thrown away and downloaded again |
| `render` | the file is intact but the interface could not draw it |

Failures are tried again, later each time, and never marked "permanently missing". They are tried at once when the
window comes back to the front, when the network returns, when you refresh the title, and with **Try again now**
in Settings → Storage. When the interface cannot draw a picture it tells the engine (`artwork_report`), which
checks the file and logs the reason. To see it all: `NOIR_LOG=noir_core::metadata=debug`.
