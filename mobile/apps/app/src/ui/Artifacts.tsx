import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { ActivityIndicator, Platform, Pressable, ScrollView, View } from 'react-native';
import * as Clipboard from 'expo-clipboard';
import * as DocumentPicker from 'expo-document-picker';
import { File } from 'expo-file-system';
import { WebView } from 'react-native-webview';
import type {
  ArtifactDocument,
  ArtifactDraft,
  ArtifactFormat,
  ArtifactSummary,
} from '@orochi/protocol';
import { artifactHtml } from '../lib/artifactHtml';
import { usePrefs } from '../state/prefs';
import { useSession } from '../state/session';
import { ErrorState } from './Feedback';
import { Markdown } from './Markdown';
import { useWide } from './Screen';
import { Sheet, type SheetAction } from './Sheet';
import { Text, TextInput } from './Text';
import { radius, space } from './theme';

const FORMATS = { markdown: 'Markdown', text: 'Plain text', html: 'HTML' } as const;
const IMPORT_FORMATS = new Map<string, ArtifactFormat>([
  ['md', 'markdown'],
  ['markdown', 'markdown'],
  ['html', 'html'],
  ['htm', 'html'],
  ['txt', 'text'],
]);
const MAX_BYTES = 1024 * 1024;
const emptyDraft: ArtifactDraft = { title: '', format: 'markdown', body: '' };
type Page =
  | { kind: 'list' }
  | { kind: 'read'; id: string; doc?: ArtifactDocument }
  | { kind: 'edit'; draft: ArtifactDraft; source?: ArtifactDocument };

export function Artifacts({ thread, active }: { thread: string; active: boolean }) {
  const { api } = useSession();
  const { colors, t } = usePrefs();
  const wide = useWide();
  const [rows, setRows] = useState<ArtifactSummary[] | null>(null);
  const [page, setPage] = useState<Page>({ kind: 'list' });
  const [query, setQuery] = useState('');
  const [preview, setPreview] = useState(false);
  const [error, setError] = useState<unknown>(null);
  const [busy, setBusy] = useState(false);
  const [notice, setNotice] = useState('');
  const [sheet, setSheet] = useState<{
    title: string;
    description?: string;
    actions: SheetAction[];
  }>();
  const running = useRef(false);
  const webPicker = useRef<HTMLInputElement>(null);

  const run = useCallback(async (work: () => Promise<void>) => {
    if (running.current) return;
    running.current = true;
    setBusy(true);
    setError(null);
    setNotice('');
    try {
      await work();
    } catch (e) {
      setError(e);
    } finally {
      running.current = false;
      setBusy(false);
    }
  }, []);

  const list = useCallback(async () => {
    if (!api) return;
    setPage({ kind: 'list' });
    setRows(await api.artifacts(thread));
  }, [api, thread]);
  const read = async (id: string, doc?: ArtifactDocument) => {
    if (!api) return;
    setPage({ kind: 'read', id, doc });
    setPage({ kind: 'read', id, doc: await api.artifact(thread, id) });
  };
  const refresh = () => run(() => (page.kind === 'read' ? read(page.id, page.doc) : list()));
  const onList = page.kind === 'list';
  useEffect(() => {
    if (active && onList) void run(list);
  }, [active, onList, run, list]);

  const field = {
    color: colors.text,
    borderColor: colors.line,
    borderWidth: 1,
    borderRadius: radius.card,
    paddingHorizontal: space.md,
    paddingVertical: space.sm,
    minHeight: 46,
    fontSize: 16,
  };
  const small = (line: string) => <Text style={{ color: colors.sub, fontSize: 13 }}>{line}</Text>;
  const summary = (doc: ArtifactSummary) =>
    small(
      [
        t(FORMATS[doc.format]),
        doc.project,
        doc.author === 'You' ? t('You') : doc.author,
        new Date(doc.updated).toLocaleDateString(),
      ].join(' · '),
    );

  const edit = (draft: ArtifactDraft, source?: ArtifactDocument) => {
    setPreview(false);
    setError(null);
    setNotice('');
    setPage({ kind: 'edit', draft, source });
  };

  const loadFile = async (name: string, file: { size: number; text(): Promise<string> }) => {
    const extension = name.slice(name.lastIndexOf('.') + 1).toLowerCase();
    const format = IMPORT_FORMATS.get(extension);
    if (!format) throw new Error(t('Choose a Markdown, HTML or text file.'));
    if (file.size > MAX_BYTES) throw new Error(t('Maximum file size is 1 MiB.'));
    edit({ title: Array.from(name).slice(0, 180).join(''), format, body: await file.text() });
  };
  const importFile = () => {
    if (Platform.OS === 'web') {
      webPicker.current?.click();
      return;
    }
    void run(async () => {
      const result = await DocumentPicker.getDocumentAsync({ copyToCacheDirectory: true });
      if (result.canceled) return;
      const asset = result.assets[0];
      await loadFile(asset.name, new File(asset.uri));
    });
  };

  const button = (
    label: string,
    onPress: () => void,
    options: {
      primary?: boolean;
      disabled?: boolean;
      selected?: boolean;
    } = {},
  ) => {
    const disabled = busy || !api || options.disabled;
    return (
      <Pressable
        key={label}
        accessibilityRole="button"
        accessibilityState={{ disabled, selected: options.selected }}
        disabled={disabled}
        onPress={onPress}
        style={({ pressed }) => ({
          minHeight: 44,
          paddingHorizontal: space.md,
          justifyContent: 'center',
          borderWidth: 1,
          borderRadius: radius.card,
          borderColor: colors.line,
          backgroundColor: options.primary
            ? colors.primary
            : options.selected
              ? colors.raised
              : colors.card,
          opacity: disabled || pressed ? 0.55 : 1,
        })}
      >
        <Text
          style={{
            fontWeight: '600',
            color: options.primary ? colors.onPrimary : colors.text,
          }}
        >
          {t(label)}
        </Text>
      </Pressable>
    );
  };
  const bar = (...children: React.ReactNode[]) => (
    <View style={{ flexDirection: 'row', flexWrap: 'wrap', gap: space.sm }}>{children}</View>
  );
  const filtered = rows?.filter((doc) =>
    [doc.title, doc.project, doc.author, t(FORMATS[doc.format])]
      .join(' ')
      .toLocaleLowerCase()
      .includes(query.trim().toLocaleLowerCase()),
  );

  const doc = page.kind === 'read' ? page.doc : undefined;
  const canManage = doc?.owned;
  const confirmDelete = (doc: ArtifactDocument) =>
    setSheet({
      title: t('Delete document?'),
      actions: [
        {
          label: t('Delete'),
          detail: doc.title,
          danger: true,
          onPress: () =>
            void run(async () => {
              await api!.deleteArtifact(thread, doc.id, doc.revision);
              await list();
            }),
        },
      ],
    });
  const share = (doc: ArtifactDocument) =>
    setSheet({
      title: t('Share with projects'),
      description: t('Shared projects can read this document and future edits.'),
      actions: (doc.targets ?? []).map((target) => ({
        id: target.id,
        label: target.name,
        detail: t(target.enabled ? 'Revoke sharing' : 'Share'),
        selected: target.enabled,
        onPress: () =>
          void run(async () => {
            await api!.shareArtifact(thread, doc.id, doc.revision, target.id, !target.enabled);
            await read(doc.id, doc);
          }),
      })),
    });

  return (
    <>
      <ScrollView
        testID="artifacts"
        key={page.kind}
        keyboardShouldPersistTaps="handled"
        contentContainerStyle={{ ...wide, padding: space.lg, gap: space.md, paddingBottom: 40 }}
      >
        {page.kind === 'list' ? (
          <>
            {bar(
              button('New document', () => edit(emptyDraft), { primary: true }),
              button('Import file', importFile),
              button('Refresh', refresh),
            )}
            {Platform.OS === 'web' ? (
              <input
                ref={webPicker}
                hidden
                type="file"
                accept={Array.from(IMPORT_FORMATS.keys(), (ext) => '.' + ext).join(',')}
                onChange={(event) => {
                  const file = event.currentTarget.files?.[0];
                  event.currentTarget.value = '';
                  if (file) void run(() => loadFile(file.name, file));
                }}
              />
            ) : null}
            {rows?.length ? (
              <TextInput
                value={query}
                onChangeText={setQuery}
                style={field}
                accessibilityLabel={t('Search title, project or author')}
                placeholder={t('Search title, project or author')}
                placeholderTextColor={colors.sub}
              />
            ) : null}
            {filtered?.map((row) => (
              <Pressable
                key={row.id}
                accessibilityRole="button"
                disabled={busy}
                onPress={() => void run(() => read(row.id))}
                style={{
                  padding: space.md,
                  gap: space.xs,
                  minHeight: 48,
                  backgroundColor: colors.card,
                  borderRadius: radius.card,
                  borderWidth: 1,
                  borderColor: colors.line,
                }}
              >
                <Text style={{ color: colors.text, fontSize: 17, fontWeight: '700' }}>
                  {row.title}
                </Text>
                {summary(row)}
                {row.owned ? null : small(t('Shared with this project'))}
              </Pressable>
            ))}
            {filtered && !filtered.length
              ? small(t(rows?.length ? 'No matches' : 'No documents yet.'))
              : null}
          </>
        ) : null}
        {page.kind === 'read' ? (
          <>
            {bar(
              button('Back', () => void run(list)),
              button('Refresh', refresh),
              doc &&
                button(
                  'Copy',
                  () =>
                    void run(async () => {
                      await Clipboard.setStringAsync(doc.body);
                      setNotice(t('Copied'));
                    }),
                ),
              doc &&
                canManage &&
                button(
                  'Edit',
                  () => edit({ title: doc.title, format: doc.format, body: doc.body }, doc),
                  { primary: true },
                ),
            )}
            {doc ? (
              <>
                <Text
                  accessibilityRole="header"
                  style={{ color: colors.text, fontSize: 22, fontWeight: '700' }}
                >
                  {doc.title}
                </Text>
                {summary(doc)}
                {!doc.owned ? small(t('Shared with this project')) : null}
                {canManage
                  ? bar(
                      button('Share with projects', () => share(doc), {
                        disabled: !doc.targets?.length,
                      }),
                      button('Delete', () => confirmDelete(doc)),
                    )
                  : null}
                <Preview doc={doc} />
              </>
            ) : null}
          </>
        ) : null}
        {page.kind === 'edit' ? (
          <>
            {bar(
              button(
                'Save',
                () =>
                  void run(async () => {
                    const source = page.source;
                    const result = await api!.saveArtifact(
                      thread,
                      page.draft,
                      source ? { id: source.id, revision: source.revision } : undefined,
                    );
                    await read(result.id);
                  }),
                { primary: true, disabled: !page.draft.title.trim() || !page.draft.body.trim() },
              ),
              button(preview ? 'Edit' : 'Preview', () => setPreview(!preview)),
              button(
                'Cancel',
                () => void run(() => (page.source ? read(page.source.id, page.source) : list())),
              ),
            )}
            <TextInput
              accessibilityLabel={t('Document title')}
              placeholder={t('Document title')}
              placeholderTextColor={colors.sub}
              style={field}
              value={page.draft.title}
              onChangeText={(title) => setPage({ ...page, draft: { ...page.draft, title } })}
              maxLength={360}
              editable={!busy}
            />
            {bar(
              ...(Object.keys(FORMATS) as ArtifactFormat[]).map((format) =>
                button(
                  FORMATS[format],
                  () => setPage({ ...page, draft: { ...page.draft, format } }),
                  { selected: page.draft.format === format },
                ),
              ),
            )}
            {preview ? (
              <Preview doc={page.draft} />
            ) : (
              <TextInput
                accessibilityLabel={t('Write or paste content')}
                placeholder={t('Write or paste content')}
                placeholderTextColor={colors.sub}
                style={[field, { minHeight: 260, textAlignVertical: 'top' }]}
                value={page.draft.body}
                multiline
                editable={!busy}
                onChangeText={(body) => setPage({ ...page, draft: { ...page.draft, body } })}
              />
            )}
          </>
        ) : null}
        {notice ? (
          <Text accessibilityRole="alert" style={{ color: colors.sub }}>
            {notice}
          </Text>
        ) : null}
        {error ? <ErrorState error={error} compact /> : null}
        {busy ? <ActivityIndicator color={colors.sub} /> : null}
      </ScrollView>
      {sheet ? (
        <Sheet
          visible={active}
          title={sheet.title}
          actions={sheet.actions}
          onClose={() => setSheet(undefined)}
        >
          {sheet.description ? (
            <View style={{ paddingBottom: space.md }}>{small(sheet.description)}</View>
          ) : null}
        </Sheet>
      ) : null}
    </>
  );
}

function Preview({ doc }: { doc: ArtifactDraft }) {
  const { colors, t } = usePrefs();
  const html = useMemo(
    () => (doc.format === 'html' ? artifactHtml(doc.body) : ''),
    [doc.format, doc.body],
  );
  if (doc.format === 'markdown')
    return <Markdown text={doc.body} ctx={{ thread: null, cwd: null }} />;
  if (doc.format === 'text')
    return (
      <Text selectable style={{ color: colors.text, fontSize: 15, lineHeight: 23 }}>
        {doc.body}
      </Text>
    );
  if (Platform.OS === 'web')
    return (
      <iframe
        title={doc.title || t('Preview')}
        sandbox=""
        srcDoc={html}
        style={{ width: '100%', height: 480, border: 0, backgroundColor: 'white' }}
      />
    );
  return (
    <View style={{ height: 480 }}>
      <WebView
        title={doc.title || t('Preview')}
        source={{ html }}
        javaScriptEnabled={false}
        originWhitelist={['*']}
        onShouldStartLoadWithRequest={({ url }) => url === 'about:blank'}
        allowFileAccess={false}
        setSupportMultipleWindows={false}
        nestedScrollEnabled
        style={{ flex: 1, backgroundColor: 'white' }}
      />
    </View>
  );
}
