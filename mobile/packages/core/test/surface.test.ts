import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';
import type { ItemRow } from '@orochi/protocol';
import { A2UI, surfaceOf, surfacePress, type Surface, type SurfaceNode } from '../src/surface';
import { parseMarkdown } from '../src/markdown';

const BASIC = 'https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json';

const surface = (components: Surface['components'], dataModel = {}, more = {}): Surface => ({
  surfaceId: 'main',
  catalogId: BASIC,
  components,
  dataModel,
  ...more,
});

const find = (tree: SurfaceNode | null, id: string): SurfaceNode => {
  let found: SurfaceNode | undefined;
  A2UI.walk(tree, (node: SurfaceNode) => {
    if (node.id === id && !found) found = node;
  });
  if (!found) throw new Error(`no ${id}`);
  return found;
};

describe('A2UI v1.0 surfaces', () => {
  it('the window and the phone read a surface with the same file', () => {
    const here = (path: string) =>
      readFileSync(fileURLToPath(new URL(path, import.meta.url)), 'utf8');
    expect(here('../src/a2ui.js')).toBe(here('../../../../desktop/src/a2ui.js'));
  });

  it('a binding, a function and a format string resolve against the model as it is now', () => {
    const shown = surface(
      [
        { id: 'root', component: 'Column', children: ['hello', 'count', 'price', 'day', 'esc'] },
        {
          id: 'hello',
          component: 'Text',
          text: {
            '@call': 'formatString',
            args: { value: 'Hello ${/user/name}, ${/user/missing}!' },
          },
        },
        {
          id: 'count',
          component: 'Text',
          text: {
            '@call': 'pluralize',
            args: { value: { '@path': '/n' }, one: 'one file', other: '${/n} files' },
          },
        },
        {
          id: 'price',
          component: 'Text',
          text: {
            '@call': 'formatString',
            args: {
              value:
                "${formatNumber(value:${/total}, decimals:2, grouping:true)} at ${formatDate(value:${/at}, format:'yyyy-MM-dd HH:mm')}",
            },
          },
        },
        { id: 'day', component: 'Text', text: { '@path': '/user/name' }, variant: 'caption' },
        {
          id: 'esc',
          component: 'Text',
          text: { '@call': 'formatString', args: { value: 'cost \\${5}' } },
        },
      ],
      { user: { name: 'Ada' }, n: 3, total: 1234.5, at: '2026-12-16T09:05:00' },
    );
    const tree = A2UI.view(shown, shown.dataModel, { locale: 'en-US' });
    expect(find(tree, 'hello').text).toBe('Hello Ada, !');
    // A plural's own words are a literal; only formatString interpolates.
    expect(find(tree, 'count').text).toBe('${/n} files');
    expect(find(tree, 'price').text).toBe('1,234.50 at 2026-12-16 09:05');
    expect(find(tree, 'day')).toMatchObject({ text: 'Ada', variant: 'caption' });
    expect(find(tree, 'esc').text).toBe('cost ${5}');
    const one = A2UI.view(shown, { ...shown.dataModel, n: 1 }, { locale: 'en-US' });
    expect(find(one, 'count').text).toBe('one file');
  });

  it('a template draws one child per item, each reading its own item and its index', () => {
    const shown = surface(
      [
        { id: 'root', component: 'List', children: { componentId: 'row', path: '/people' } },
        { id: 'row', component: 'Row', children: ['n', 'name', 'pick'] },
        { id: 'n', component: 'Text', text: { '@call': '@index', args: { offset: 1 } } },
        { id: 'name', component: 'Text', text: { '@path': 'name' } },
        {
          id: 'pick',
          component: 'CheckBox',
          label: { '@path': 'name' },
          value: { '@path': 'picked' },
        },
      ],
      { people: [{ name: 'Ada' }, { name: 'Grace', picked: true }] },
    );
    const tree = A2UI.view(shown, shown.dataModel)!;
    const rows = tree.children!;
    expect(rows.map((row) => row.key)).toEqual(['row:0', 'row:1']);
    expect(rows.map((row) => row.children!.map((cell) => cell.text ?? cell.value))).toEqual([
      ['1', 'Ada', false],
      ['2', 'Grace', true],
    ]);
    expect(rows[1].children![2].path).toBe('/people/1/picked');
    // Writing where an input is bound changes that item and nothing the old model shares.
    const next = A2UI.set(shown.dataModel, '/people/0/picked', true) as typeof shown.dataModel;
    expect((shown.dataModel.people as unknown[])[0]).toEqual({ name: 'Ada' });
    expect(A2UI.view(shown, next)!.children![0].children![2].value).toBe(true);
  });

  it('checks say what is wrong and hold a button back until they pass', () => {
    const shown = surface(
      [
        { id: 'root', component: 'Column', children: ['mail', 'go'] },
        {
          id: 'mail',
          component: 'TextField',
          label: 'Email',
          value: { '@path': '/mail' },
          '@checks': [
            {
              condition: { '@call': 'required', args: { value: { '@path': '/mail' } } },
              message: 'Needed',
            },
            { condition: { '@call': 'email', args: { value: { '@path': '/mail' } } } },
          ],
        },
        { id: 'label', component: 'Text', text: 'Send' },
        {
          id: 'go',
          component: 'Button',
          child: 'label',
          action: { event: { name: 'send' } },
          '@checks': [
            {
              condition: {
                '@call': 'and',
                args: {
                  values: [
                    { '@call': 'email', args: { value: { '@path': '/mail' } } },
                    { '@call': 'length', args: { value: { '@path': '/mail' }, max: 40 } },
                  ],
                },
              },
              message: 'Fill in the email first',
            },
          ],
        },
      ],
      { mail: '' },
    );
    const empty = A2UI.view(shown, shown.dataModel)!;
    expect(find(empty, 'mail').errors).toEqual(['Needed', 'Not an email address']);
    expect(find(empty, 'go').errors).toEqual(['Fill in the email first']);
    const filled = A2UI.view(shown, { mail: 'ada@example.com' })!;
    expect(find(filled, 'mail').errors).toEqual([]);
    expect(find(filled, 'go')).toMatchObject({ errors: [], label: 'Send' });
  });

  it('a press is the action message A2UI names, sent as the person’s own words', () => {
    const shown = surface(
      [
        { id: 'root', component: 'Column', children: ['note', 'where', 'tag', 'go', 'open'] },
        { id: 'note', component: 'TextField', label: 'Note', value: { '@path': '/note' } },
        {
          id: 'where',
          component: 'ChoicePicker',
          label: 'Channel',
          options: [
            { label: 'Stable', value: 'stable' },
            { label: 'Beta', value: 'beta' },
          ],
          value: { '@path': '/channel' },
        },
        { id: 'tag', component: 'CheckBox', label: 'Tag it', value: false },
        { id: 'go-label', component: 'Text', text: 'Publish' },
        {
          id: 'go',
          component: 'Button',
          child: 'go-label',
          variant: 'primary',
          action: {
            event: {
              name: 'publish',
              context: {
                channel: { '@path': '/channel' },
                fixed: 7,
                gone: { '@path': '/nothing' },
              },
            },
          },
        },
        { id: 'open-label', component: 'Text', text: 'See the work' },
        {
          id: 'open',
          component: 'Button',
          child: 'open-label',
          action: { functionCall: { '@call': 'openUrl', args: { url: 'orochi://thread/t-1' } } },
        },
      ],
      { note: 'by noon', channel: ['beta'] },
      { sendDataModel: true },
    );
    // An input bound to nothing keeps what was entered beside the model, never in it.
    const tag = find(A2UI.view(shown, shown.dataModel), 'tag');
    expect(tag.path).toBe('/__local__/tag');
    const data = A2UI.set(shown.dataModel, tag.path!, true);
    const tree = A2UI.view(shown, data)!;
    expect(find(tree, 'tag').value).toBe(true);

    const now = new Date('2026-12-16T00:00:00Z');
    const sent = surfacePress(shown, data, find(tree, 'go'), { now });
    expect(sent.open).toBeNull();
    const [words, block] = sent.message!.split('\n\n```a2ui\n');
    expect(words).toBe('Publish\n- Note: by noon\n- Channel: Beta\n- Tag it: yes');
    const [action, metadata] = block
      .replace(/\n```$/, '')
      .split('\n')
      .map((line) => JSON.parse(line));
    expect(action).toEqual({
      version: '1.0',
      action: {
        name: 'publish',
        surfaceId: 'main',
        sourceComponentId: 'go',
        timestamp: '2026-12-16T00:00:00.000Z',
        context: { channel: ['beta'], fixed: 7, gone: null },
      },
    });
    expect(metadata).toEqual({
      a2uiRendererDataModel: {
        version: '1.0',
        surfaces: { main: { note: 'by noon', channel: ['beta'] } },
      },
    });
    // What the person reads of their own message is the words, not the action under them.
    expect(A2UI.spoken(sent.message!)).toBe(words);
    expect(A2UI.spoken('plain words\n```a2ui is a fence')).toBe('plain words\n```a2ui is a fence');

    expect(surfacePress(shown, data, find(tree, 'open'))).toEqual({
      open: { kind: 'thread', id: 't-1' },
      message: null,
    });
  });

  it('nothing but a place in the app is opened, and nothing but a kept file is loaded', () => {
    const shown = surface(
      [
        { id: 'root', component: 'Column', children: ['web', 'pic', 'kept'] },
        { id: 'l', component: 'Text', text: 'Out' },
        {
          id: 'web',
          component: 'Button',
          child: 'l',
          action: { functionCall: { '@call': 'openUrl', args: { url: { '@path': '/url' } } } },
        },
        { id: 'pic', component: 'Image', url: { '@path': '/url' } },
        {
          id: 'kept',
          component: 'Image',
          url: { media: { sha: 'abc', mime: 'image/png', name: 'a.png' } },
        },
      ],
      { url: 'https://example.com/x.png?secret=1' },
    );
    const tree = A2UI.view(shown, shown.dataModel)!;
    expect(surfacePress(shown, shown.dataModel, find(tree, 'web'))).toEqual({
      open: null,
      message: null,
    });
    expect(find(tree, 'pic').media).toBeNull();
    expect(find(tree, 'kept').media).toEqual({ sha: 'abc', mime: 'image/png', name: 'a.png' });
  });

  it('a numbered line keeps its number when it is drawn as Markdown', () => {
    // A template's "2. Linux" is a list of one item, and it begins at 2.
    expect(parseMarkdown('2. Linux')).toEqual([
      { t: 'list', ordered: true, start: 2, items: [[{ t: 'text', text: 'Linux' }]] },
    ]);
  });

  it('a row is a surface only when it holds one, and a cycle draws nothing twice', () => {
    const item = (data: unknown) => ({ kind: 'surface', data }) as unknown as ItemRow;
    expect(surfaceOf(item({ surfaceId: 's', components: [], dataModel: {} }))?.surfaceId).toBe('s');
    expect(surfaceOf(item({ surfaceId: 's', deleted: true }))?.deleted).toBe(true);
    expect(surfaceOf(item({ root: {} }))).toBeNull();
    expect(
      surfaceOf({ kind: 'media', data: { surfaceId: 's', components: [] } } as unknown as ItemRow),
    ).toBeNull();
    const looped = surface([
      { id: 'root', component: 'Card', child: 'a' },
      { id: 'a', component: 'Card', child: 'root' },
    ]);
    expect(A2UI.view(looped, {})).toMatchObject({
      id: 'root',
      children: [{ id: 'a', children: [] }],
    });
  });
});
