import { describe, expect, it } from 'vitest';
import { foldOutput, toolRows, workSummary } from '../src';

let seq = 0;
const item = (kind: string, over: object = {}) =>
  ({
    seq: ++seq,
    kind,
    status: null,
    text: '',
    data: null,
    failed: false,
    truncated: false,
    ...over,
  }) as any;
const call = (data: object, over: object = {}) => item('tool_call', { data, ...over });

describe('an agent’s work as rows', () => {
  it('reads kind, title, detail and the file a call was about', () => {
    const [row] = toolRows(
      [
        call(
          {
            title: 'Read',
            tool_kind: 'read',
            detail: 'src/main.rs',
            locations: [{ path: '/repo/src/main.rs', line: 12 }],
          },
          { status: 'completed' },
        ),
      ],
      { cwd: '/repo' },
    );
    expect(row).toMatchObject({
      kind: 'read',
      title: 'Read',
      detail: 'src/main.rs',
      status: 'done',
      path: 'src/main.rs',
      line: 12,
    });
  });
  it('offers no file outside the folder, in .git, or through ..', () => {
    const paths = toolRows(
      [
        call({ title: 'Read', raw_input: { file_path: '/etc/passwd' } }),
        call({ title: 'Read', raw_input: { path: '.git/config' } }),
        call({ title: 'Read', raw_input: { path: '../other/file' } }),
        call({ title: 'Edit', raw_input: { file_path: '/repo/a.ts' } }),
      ],
      { cwd: '/repo' },
    ).map((row) => row.path);
    expect(paths).toEqual([null, null, null, 'a.ts']);
  });
  it('says running only for the turn that runs now, and nothing where the record does not say', () => {
    const items = [
      call({ title: 'Bash' }, { status: 'in_progress' }),
      call({ title: 'Bash' }, { status: null }),
      call({ title: 'Bash' }, { status: 'completed', failed: true }),
      call({ title: 'Bash' }, { status: 'failed' }),
    ];
    expect(toolRows(items, { live: true }).map((r) => r.status)).toEqual([
      'running',
      null,
      'failed',
      'failed',
    ]);
    expect(toolRows(items).map((r) => r.status)).toEqual([null, null, 'failed', 'failed']);
  });
  it('picks an icon kind from the tool’s name only where the record names none', () => {
    const kinds = toolRows([
      call({ title: 'Bash', detail: 'npm test' }),
      call({ title: 'mcp__x__y' }),
      call({ title: 'Grep', tool_kind: 'search' }),
      call({ title: 'anything', tool_name: 'WebFetch' }),
    ]).map((r) => r.kind);
    expect(kinds).toEqual(['execute', 'other', 'search', 'fetch']);
  });
  it('counts what an agent ran inside a Task under it', () => {
    const rows = toolRows([
      call({ title: 'Task', detail: 'review' }, { key: 'k1' }),
      call({ title: 'Read', parent: 'k1' }),
      call({ title: 'Grep', parent: 'k1' }),
    ]);
    expect(rows.map((r) => [r.kind, r.inside, r.nested])).toEqual([
      ['agent', 2, false],
      ['read', 0, true],
      ['search', 0, true],
    ]);
  });
  it('draws the plan once, as it last stood', () => {
    const rows = toolRows(
      [
        item('plan', { data: [{ status: 'pending', content: 'a' }] }),
        item('thought', { text: 'hm' }),
        item('plan', {
          data: [
            { status: 'completed', content: 'a' },
            { status: 'in_progress', content: 'b' },
            { status: 'weird', content: 'c' },
            { status: 'pending', content: '' },
          ],
        }),
      ],
      { live: true },
    );
    expect(rows.map((r) => r.kind)).toEqual(['think', 'plan']);
    expect(rows[1]!.steps.map((s) => s.status)).toEqual(['completed', 'in_progress', 'pending']);
    expect(rows[1]!.status).toBe('running');
    expect(workSummary(rows)).toEqual({ tools: 0, thoughts: 1, plan: true, running: 1, failed: 0 });
  });
  it('summarises a run', () => {
    const rows = toolRows([
      item('thought'),
      call({ title: 'Bash' }, { failed: true }),
      call({ title: 'Read' }, { status: 'completed' }),
    ]);
    expect(workSummary(rows)).toEqual({
      tools: 2,
      thoughts: 1,
      plan: false,
      running: 0,
      failed: 1,
    });
  });
});

describe('long output', () => {
  const text = Array.from({ length: 40 }, (_, i) => `line ${i}`).join('\n');
  it('is folded to its first lines with how many more', () => {
    const folded = foldOutput(text, false);
    expect(folded.text.split('\n')).toHaveLength(12);
    expect(folded.more).toBe(28);
  });
  it('is whole when expanded, and when it is barely over the fold', () => {
    expect(foldOutput(text, true)).toMatchObject({ more: 0, cut: 0 });
    expect(foldOutput('a\nb\nc\n', false)).toEqual({ text: 'a\nb\nc', more: 0, cut: 0 });
    const near = Array.from({ length: 14 }, () => 'x').join('\n');
    expect(foldOutput(near, false).more).toBe(0);
  });
  it('is cut past the most a phone lays out, and says by how much', () => {
    const huge = Array.from({ length: 1000 }, () => 'x').join('\n');
    const shown = foldOutput(huge, true);
    expect(shown.text.split('\n')).toHaveLength(400);
    expect(shown.cut).toBe(600);
  });
});
