import { describe, expect, it } from 'vitest';
import {
  DRAFT_MAX_CHARS,
  DRAFTS_MAX,
  draftKey,
  dropDraftsOf,
  packDrafts,
  putDraft,
  unpackDrafts,
} from '../src';

describe('drafts kept across launches', () => {
  it('keys a conversation and a member thread apart, under their desktop', () => {
    expect(draftKey('m1', 't1')).toBe('m1/t1');
    expect(draftKey('m1', 't1', 'Reviewer')).toBe('m1/t1/reviewer');
    expect(draftKey(undefined, 't1')).toBeUndefined();
  });
  it('keeps the newest first, replaces a key and forgets an emptied one', () => {
    let drafts = putDraft([], 'm/a', 'one', 1);
    drafts = putDraft(drafts, 'm/b', 'two', 2);
    drafts = putDraft(drafts, 'm/a', 'three', 3);
    expect(drafts.map((d) => [d.key, d.text])).toEqual([
      ['m/a', 'three'],
      ['m/b', 'two'],
    ]);
    expect(putDraft(drafts, 'm/a', '', 4).map((d) => d.key)).toEqual(['m/b']);
  });
  it('is bounded in count and in length', () => {
    let drafts = putDraft([], 'm/long', 'x'.repeat(DRAFT_MAX_CHARS + 10), 0);
    expect(drafts[0]!.text.length).toBe(DRAFT_MAX_CHARS);
    for (let i = 0; i < DRAFTS_MAX + 5; i++) drafts = putDraft(drafts, `m/${i}`, 'text', i + 1);
    expect(drafts).toHaveLength(DRAFTS_MAX);
    expect(drafts[0]!.key).toBe(`m/${DRAFTS_MAX + 4}`);
    expect(drafts.some((d) => d.key === 'm/long')).toBe(false);
  });
  it("goes with its desktop and leaves another desktop's alone", () => {
    const drafts = putDraft(
      putDraft(putDraft([], 'm1/a', 'x', 1), 'm10/a', 'y', 2),
      'm1/a/bob',
      'z',
      3,
    );
    expect(dropDraftsOf(drafts, 'm1').map((d) => d.key)).toEqual(['m10/a']);
  });
  it('round-trips, and reads a damaged record as nothing', () => {
    const drafts = putDraft([], 'm/a', 'hello', 7);
    expect(unpackDrafts(packDrafts(drafts))).toEqual(drafts);
    expect(unpackDrafts('{')).toEqual([]);
    expect(unpackDrafts(JSON.stringify({ v: 99, drafts }))).toEqual([]);
    expect(unpackDrafts(JSON.stringify({ v: 1, drafts: [{ key: 1 }, ...drafts] }))).toEqual(drafts);
    expect(unpackDrafts(null)).toEqual([]);
  });
});
