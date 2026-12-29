import { describe, expect, it } from 'vitest';
import {
  CATEGORY_ORDER,
  NOTHING,
  checkState,
  chosen,
  consequences,
  describeFacts,
  describeOutcome,
  describeSkip,
  groupByCategory,
  previewTitles,
  pruned,
  selectAll,
  setMany,
  setSelected,
} from '@/pages/settings/missingModel';
import type { Category, MissingMediaItem, PurgeSkipReason } from '@/types/api';

let next = 1;
function item(title: string, category: Category, over: Partial<MissingMediaItem> = {}): MissingMediaItem {
  return {
    id: next++,
    category,
    title,
    year: null,
    poster: null,
    folderPath: `/media/${title}`,
    libraryFolder: '/media',
    libraryFolderAvailable: true,
    filesOnRecord: 0,
    watchedEpisodes: 0,
    favorite: false,
    missingSince: null,
    ...over,
  };
}

const naruto = item('Naruto', 'anime', { filesOnRecord: 220, watchedEpisodes: 12, favorite: true, missingSince: 1_765_000_000 });
const bleach = item('Bleach', 'anime');
const akira = item('Akira', 'anime-movie');
const office = item('The Office', 'series', { libraryFolder: 'E:\\Series', libraryFolderAvailable: false, watchedEpisodes: 3 });
const dune = item('Dune', 'movie', { year: 2021, libraryFolder: 'E:\\Series', libraryFolderAvailable: false });
const all = [naruto, bleach, akira, office, dune];

describe('groups', () => {
  it('come in the order of the request: anime, anime movies, TV series, movies', () => {
    expect(CATEGORY_ORDER).toEqual(['anime', 'anime-movie', 'series', 'movie']);
    const groups = groupByCategory([dune, office, akira, naruto, bleach]);
    expect(groups.map((g) => g.label)).toEqual(['Anime', 'Anime Movies', 'TV Series', 'Movies']);
    expect(groups[0]!.items.map((i) => i.title)).toEqual(['Naruto', 'Bleach']);
  });

  it('leave out categories that have nothing missing', () => {
    expect(groupByCategory([dune]).map((g) => g.label)).toEqual(['Movies']);
    expect(groupByCategory([])).toEqual([]);
  });
});

describe('selection', () => {
  it('selects and deselects one item, and keeps the same set when nothing changes', () => {
    const one = setSelected(NOTHING, naruto.id, true);
    expect([...one]).toEqual([naruto.id]);
    expect(setSelected(one, naruto.id, true)).toBe(one);
    expect(setSelected(NOTHING, naruto.id, false)).toBe(NOTHING);
    expect(setSelected(one, naruto.id, false).size).toBe(0);
    expect(NOTHING.size, 'the shared empty selection is never modified').toBe(0);
  });

  it('selects several, then all, then none', () => {
    const two = setSelected(setSelected(NOTHING, naruto.id, true), akira.id, true);
    expect(two.size).toBe(2);
    expect(selectAll(all).size).toBe(5);
    expect(setMany(NOTHING, [naruto.id, bleach.id], true).size).toBe(2);
    expect(setMany(selectAll(all), [naruto.id, bleach.id], false).size).toBe(3);
    const everything = selectAll(all);
    expect(setMany(everything, all.map((i) => i.id), true)).toBe(everything);
    expect(setMany(everything, all.map((i) => i.id), false).size).toBe(0);
  });

  it('reports none / some / all for a checkbox over a group', () => {
    const anime = [naruto, bleach];
    expect(checkState(NOTHING, anime)).toBe('none');
    expect(checkState(new Set([naruto.id]), anime)).toBe('some');
    expect(checkState(new Set([naruto.id, bleach.id, dune.id]), anime)).toBe('all');
    expect(checkState(selectAll(all), [])).toBe('none');
  });

  it('never names an item that is no longer listed', () => {
    const sel = new Set([naruto.id, dune.id, 999_999]);
    const after = pruned(sel, [naruto, bleach]);
    expect([...after]).toEqual([naruto.id]);
    const unchanged = new Set([naruto.id]);
    expect(pruned(unchanged, all)).toBe(unchanged);
    expect(pruned(NOTHING, all)).toBe(NOTHING);
  });

  it('lists the chosen items in the order of the list, whatever order they were picked in', () => {
    const sel = new Set([dune.id, naruto.id]);
    expect(chosen(sel, all).map((i) => i.title)).toEqual(['Naruto', 'Dune']);
  });
});

describe('what the confirmation says', () => {
  it('counts the titles and what goes with them', () => {
    const c = consequences(chosen(selectAll(all), all));
    expect(c.titles).toBe(5);
    expect(c.watched).toBe(15);
    expect(c.titlesWithHistory).toBe(2);
    expect(c.favorites).toBe(1);
  });

  it('flags titles on a library folder that cannot be read, once per folder', () => {
    const c = consequences([office, dune, naruto]);
    expect(c.unreachable).toBe(2);
    expect(c.unreachableFolders).toEqual(['E:\\Series']);
    const fine = consequences([naruto, bleach]);
    expect(fine.unreachable).toBe(0);
    expect(fine.unreachableFolders).toEqual([]);
  });

  it('names the first titles and counts the rest', () => {
    const many = Array.from({ length: 9 }, (_, i) => item(`Show ${i + 1}`, 'series', { year: i === 0 ? 1999 : null }));
    const p = previewTitles(many, 6);
    expect(p.shown).toHaveLength(6);
    expect(p.shown[0]).toBe('Show 1 (1999)');
    expect(p.more).toBe(3);
    expect(previewTitles([dune]).shown).toEqual(['Dune (2021)']);
    expect(previewTitles([dune]).more).toBe(0);
  });
});

describe('wording', () => {
  it('says how many were removed, and that the video files were not touched', () => {
    const o = describeOutcome({ removed: 3, skipped: [] });
    expect(o.tone).toBe('success');
    expect(o.title).toBe('Permanently removed 3 items');
    expect(o.body).toMatch(/video files were not touched/);
    expect(describeOutcome({ removed: 1, skipped: [] }).title).toBe('Permanently removed 1 item');
  });

  it('says what was kept and why, without pretending it was removed', () => {
    const skipped = [
      { id: 1, title: 'A', reason: 'files-back' as const },
      { id: 2, title: 'B', reason: 'files-back' as const },
      { id: 3, title: 'C', reason: 'in-use' as const },
    ];
    const some = describeOutcome({ removed: 2, skipped });
    expect(some.tone).toBe('success');
    expect(some.body).toContain('3 items were kept because its files are on the disk again, and because it is playing right now.');
    const none = describeOutcome({ removed: 0, skipped });
    expect(none.tone).toBe('warning');
    expect(none.title).toBe('Nothing was removed');
    expect(describeOutcome({ removed: 0, skipped: [{ id: 1, title: null, reason: 'not-found' }] }).body).toContain('1 item was kept');
  });

  it('has a sentence for every reason the engine can give', () => {
    const reasons: PurgeSkipReason[] = ['not-found', 'not-missing', 'files-back', 'in-use', 'unverified'];
    for (const r of reasons) expect(describeSkip(r).length).toBeGreaterThan(5);
    expect(describeSkip('something-new' as PurgeSkipReason)).toBe('it could not be checked');
  });

  it('describes a row: files on record, watched episodes and since when', () => {
    expect(describeFacts(naruto)).toMatch(/^220 files on record · 12 watched · Missing since /);
    expect(describeFacts(bleach)).toBe('');
    expect(describeFacts(item('X', 'movie', { filesOnRecord: 1 }))).toBe('1 file on record');
  });
});
