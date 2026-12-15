import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { FlatList, Pressable, ScrollView, View } from 'react-native';
import { Text } from '../../src/ui/Text';
import { Image } from 'expo-image';
import { useLocalSearchParams } from 'expo-router';
import { fileKind, fileTab, highlightLines } from '@orochi/core';
import type { DiffScope, FileText } from '@orochi/protocol';
import { usePrefs } from '../../src/state/prefs';
import { SafeEdges } from '../../src/ui/keyboard';
import { useSession } from '../../src/state/session';
import { haptic } from '../../src/lib/haptics';
import { Tokens } from '../../src/ui/Code';
import { DiffView } from '../../src/ui/DiffView';
import { ErrorState } from '../../src/ui/Feedback';
import { SkeletonCode } from '../../src/ui/Skeleton';
import { AudioRow, VideoPlayerView } from '../../src/ui/Players';
import { Empty, Header } from '../../src/ui/Screen';
import { TextPrompt } from '../../src/ui/Sheet';
import { mono, scaleCap } from '../../src/ui/theme';
import { TabsButton } from '../../src/ui/Tabs';
import { openTab, useTabScope } from '../../src/state/tabs';

/**
 * Text, code, images, video, audio and diffs. `patch` shows one recorded change, `scope` the
 * working tree's diff for the path (where review comments can be written), `commit` a commit.
 */
export default function FileViewer() {
  const { thread, path, line, patch, scope, commit } = useLocalSearchParams<{
    thread: string;
    path?: string;
    line?: string;
    patch?: string;
    scope?: string;
    commit?: string;
  }>();
  const { api, client } = useSession();
  const { colors, t } = usePrefs();
  const [file, setFile] = useState<FileText | null>(null);
  const [diff, setDiff] = useState<string | null>(null);
  const [error, setError] = useState<unknown>(null);
  const [loading, setLoading] = useState(true);
  const [showDiff, setShowDiff] = useState(!!(patch || scope || commit));
  const [asking, setAsking] = useState<{ line: number; text: string } | null>(null);
  const [review, setReview] = useState<[string, number, string][]>([]);
  const [sent, setSent] = useState(false);
  const list = useRef<FlatList>(null);
  const name = path ?? commit?.slice(0, 8) ?? '';
  const kind = path ? fileKind(path) : 'text';
  // A file read is a tab; one change or one commit looked at is not.
  const scopeKey = useTabScope(thread);
  const whole = path && !patch && !scope && !commit ? path : null;
  useEffect(() => {
    if (scopeKey && whole)
      openTab(scopeKey, {
        id: fileTab(whole),
        kind: 'file',
        title: whole.split('/').pop() ?? whole,
        // The folder it is in; its name is already the title.
        detail: whole.includes('/') ? whole.slice(0, whole.lastIndexOf('/')) : undefined,
        path: whole,
        shows: kind === 'image' || kind === 'video' || kind === 'audio' ? kind : 'text',
      });
  }, [scopeKey, whole, kind]);

  const load = useCallback(async () => {
    if (!api) return;
    setLoading(true);
    setError(null);
    try {
      if (commit) setDiff(await api.gitShow(thread, commit));
      else if (patch) setDiff(await api.patch(Number(patch)));
      else if (scope && path) setDiff(await api.treePatch(thread, scope, path));
      if (path && kind === 'text' && !commit) setFile(await api.treeRead(thread, path));
    } catch (e) {
      setError(e);
    } finally {
      setLoading(false);
    }
  }, [api, thread, path, patch, scope, commit, kind]);
  useEffect(() => {
    load();
  }, [load]);

  const url = client && path ? client.fileUrl(thread, path) : null;
  const text = file?.text ?? '';
  const lines = useMemo(() => text.split('\n'), [text]);
  const tokens = useMemo(() => highlightLines(lines, path), [lines, path]);
  const target = Number(line) || 0;
  const hasDiff = !!diff;
  const canReview = !!scope && !!path;
  const send = async () => {
    if (!api || review.length === 0) return;
    await api.comment(thread, review);
    await api.ensureHost(thread).catch(() => {});
    haptic.success();
    setReview([]);
    setSent(true);
  };

  return (
    <View style={{ flex: 1, backgroundColor: colors.bg }}>
      <Header
        title={name.split('/').pop() ?? name}
        subtitle={commit ? t('Commit') : path}
        right={<TabsButton thread={thread} current={whole ? fileTab(whole) : 'other'} />}
      />
      <SafeEdges>
        {error ? <ErrorState error={error} onRetry={load} /> : null}
        {!error && loading && !file && !diff && kind === 'text' ? <SkeletonCode /> : null}
        {!error && !loading && showDiff && diff === '' ? (
          <Empty icon="git-compare-outline" text={t('No changes.')} />
        ) : null}
        {kind === 'image' && url ? (
          <Image source={{ uri: url }} style={{ flex: 1 }} contentFit="contain" />
        ) : null}
        {kind === 'video' && url ? <VideoPlayerView url={url} active /> : null}
        {kind === 'audio' && url ? (
          <View style={{ padding: 16 }}>
            <AudioRow url={url} name={name} />
          </View>
        ) : null}
        {file?.binary ? (
          <Empty icon="document-outline" text={t('This file is not text, so it is not shown.')} />
        ) : null}
        {file?.truncated ? (
          <Text style={{ color: colors.text, padding: 8, fontSize: 12 }}>{t('Truncated')}</Text>
        ) : null}
        {showDiff && hasDiff ? (
          <DiffView
            text={diff!}
            path={path}
            onLine={canReview ? (n, tx) => setAsking({ line: n, text: tx }) : undefined}
            marked={new Set(review.map((r) => r[1]))}
          />
        ) : null}
        {!showDiff && file && !file.binary && kind === 'text' ? (
          <ScrollView horizontal contentContainerStyle={{ flexGrow: 1 }}>
            <FlatList
              ref={list}
              data={lines}
              keyExtractor={(_, i) => String(i)}
              initialNumToRender={60}
              onLayout={() =>
                target > 0 &&
                list.current?.scrollToIndex({
                  index: Math.min(lines.length - 1, target - 1),
                  animated: false,
                })
              }
              onScrollToIndexFailed={() => {}}
              renderItem={({ item, index }) => (
                <View
                  style={{
                    flexDirection: 'row',
                    backgroundColor: index + 1 === target ? colors.mark : undefined,
                  }}
                >
                  <Text
                    maxFontSizeMultiplier={scaleCap.dense}
                    style={{
                      width: 46,
                      textAlign: 'right',
                      paddingRight: 10,
                      color: colors.sub,
                      fontFamily: mono,
                      fontSize: 11,
                      lineHeight: 20,
                    }}
                  >
                    {index + 1}
                  </Text>
                  <Text
                    selectable
                    maxFontSizeMultiplier={scaleCap.dense}
                    style={{
                      fontFamily: mono,
                      fontSize: 12,
                      lineHeight: 20,
                      color: colors.text,
                      paddingRight: 16,
                    }}
                  >
                    {item ? <Tokens tokens={tokens[index] ?? []} /> : ' '}
                  </Text>
                </View>
              )}
            />
          </ScrollView>
        ) : null}
        {canReview && showDiff ? (
          <Text style={{ color: colors.sub, fontSize: 12, padding: 8 }}>
            {sent ? t('Review sent.') : t('Tap a line to comment on it.')}
          </Text>
        ) : null}
        {review.length > 0 ? (
          <Pressable
            onPress={send}
            accessibilityRole="button"
            style={{
              margin: 12,
              minHeight: 48,
              borderRadius: 12,
              backgroundColor: colors.primary,
              alignItems: 'center',
              justifyContent: 'center',
            }}
          >
            <Text style={{ color: colors.onPrimary, fontWeight: '700', fontSize: 16 }}>
              {t('Send review')} ({review.length})
            </Text>
          </Pressable>
        ) : null}
        {hasDiff && file ? (
          <Pressable
            accessibilityRole="button"
            onPress={() => setShowDiff(!showDiff)}
            style={{ minHeight: 44, alignItems: 'center', justifyContent: 'center' }}
          >
            <Text style={{ color: colors.text }}>{showDiff ? t('Open file') : t('Changes')}</Text>
          </Pressable>
        ) : null}
      </SafeEdges>
      <TextPrompt
        visible={!!asking}
        title={`${t('Comment')} · ${path}:${asking?.line ?? ''}`}
        confirm={t('Add')}
        onClose={() => setAsking(null)}
        onSubmit={(note) => {
          if (note && asking && path) {
            haptic.select();
            setReview((r) => [...r, [path, asking.line, note]]);
          }
        }}
      />
    </View>
  );
}
export type { DiffScope };
