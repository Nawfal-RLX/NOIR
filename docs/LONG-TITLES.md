# Long titles

How the interface copes with very long titles and the tests that check it.

Titles, episode names and file names are of any length and in any script, so no card relies on a title being
short. One set of rules in `src/styles/base.css` and `ui.css` is used everywhere:

* a text box may shrink below its content (`min-width: 0`, grid tracks are `minmax(0, 1fr)`), and a very long
  word with no spaces breaks where it must (`overflow-wrap: anywhere`). The one place the grid rule does not
  apply is a table cell and a form control (`th, td, input` keep `auto` tracks): a table sizes its columns from the
  widest line of each cell, which a collapsed track would hide, and WebKit draws the tick of a checkbox off-centre
  in a track as wide as the whole box;
* card captions are one line of title and one line of facts, cut with an ellipsis, so every card of a grid has the
  same size (the virtual grid depends on that); descriptions are clamped to two lines (`.clamp-2`);
* big headings are set a little smaller as the title gets longer (`data-length`), and are cut with an ellipsis only
  after three lines;
* whatever is cut can be read in full: the element has a `title` (hover), and a card also shows its full text in a
  flyout while it has keyboard focus (`data-full`).

`tests/e2e/layout.test.mjs` checks this in a real browser with titles of 100+ letters, one 135-letter word, a
three-part episode name, and Arabic, Japanese and Latin in one line, on the library pages, the details pages, all
eight Settings screens, the player and the search box, at window widths of 1440, 1100, 860, 640 and 420 px: no text
may leave its card or the window, no text may be written over other text, cut text must say so with an ellipsis and
be readable in full, pictures of a list must have one size, and the page must not scroll sideways.
`tests/e2e/onboarding-layout.test.mjs` does the same for the five first-run screens, including a folder with a
very long name. The one allowance is the lettering on the stand-in of a picture that has not arrived (it is
decoration, hidden from assistive technology): it may be cut short when the page prints the same words in full
elsewhere, and that copy is audited like all other text. Because whether a picture has arrived when a page is
looked at is a matter of timing, the same pages are also audited with every picture refused, at 1440, 860 and 420
px. A few tests of their own show that the audit lets off only that and no more.
