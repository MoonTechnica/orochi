import React, { useCallback, useState } from 'react';
import { Pressable, ScrollView, View } from 'react-native';
import { Text } from '../../../../../src/ui/Text';
import { useRouter } from 'expo-router';
import { useConversationId } from '../../../../../src/state/conversationId';
import { developmentRow, developmentSummary, seatLabel } from '@orochi/core';
import type { BoardPart, Team } from '@orochi/protocol';
import { usePrefs } from '../../../../../src/state/prefs';
import { useSession } from '../../../../../src/state/session';
import { useData, useThreadRefresh } from '../../../../../src/state/data';
import { Header, useWide } from '../../../../../src/ui/Screen';
import { ErrorState } from '../../../../../src/ui/Feedback';
import { SkeletonCards } from '../../../../../src/ui/Skeleton';
import { useRefresh } from '../../../../../src/ui/useOverviewRefresh';
import { SandboxPanel } from '../../../../../src/ui/SandboxPanel';
import { PeopleProvider } from '../../../../../src/ui/people/People';
import { Board } from '../../../../../src/ui/Board';

/**
 * The work of a conversation: its board first (what everyone is to do and how far it is), then
 * the helpers' worktrees and trials. Approvals show up as prompts.
 */
export default function Work() {
  const id = useConversationId();
  const { api } = useSession();
  const { colors, t } = usePrefs();
  const { prompts, projects } = useData();
  const conversation = projects.flatMap((p) => p.threads).find((th) => th.id === id);
  const router = useRouter();
  const wide = useWide();
  const [team, setTeam] = useState<Team | null>(null);
  const [board, setBoard] = useState<BoardPart[]>([]);
  const [error, setError] = useState<unknown>(null);
  const load = useCallback(async () => {
    if (!api) return;
    try {
      const [tm, bd] = await Promise.all([api.team(id), api.board(id)]);
      setTeam(tm);
      setBoard(bd ?? []);
      setError(null);
    } catch (e) {
      setError(e);
    }
  }, [api, id]);
  useThreadRefresh(id, load);

  const [revision, setRevision] = useState(0);
  const refreshControl = useRefresh(() => {
    setRevision((n) => n + 1);
    return load();
  });
  const asks = prompts.filter((p) => p.thread_id === id);
  const head = (text: string) => (
    <Text
      style={{
        color: colors.sub,
        fontSize: 13,
        fontWeight: '700',
        textTransform: 'uppercase',
        padding: 16,
        paddingBottom: 6,
      }}
    >
      {text}
    </Text>
  );
  const card = (key: string, children: React.ReactNode) => (
    <View
      key={key}
      style={{
        padding: 12,
        paddingHorizontal: 16,
        backgroundColor: colors.card,
        borderBottomWidth: 1,
        borderBottomColor: colors.line,
        gap: 3,
      }}
    >
      {children}
    </View>
  );
  // A desktop older than the board sends none: the parts of the last divided turn stand in.
  const parts = team?.board ? [] : board;
  return (
    <View style={{ flex: 1, backgroundColor: colors.bg }}>
      <Header title={t('Work')} />
      {error && !team ? <ErrorState error={error} onRetry={load} /> : null}
      {!team && !error ? <SkeletonCards /> : null}
      <ScrollView
        contentContainerStyle={{ paddingBottom: 40, ...wide }}
        refreshControl={team ? refreshControl : undefined}
        keyboardShouldPersistTaps="handled"
      >
        <SandboxPanel key={'sandbox-' + id} thread={id} revision={revision} />
        {asks.length > 0 ? (
          <>
            {head(t('Waiting on you'))}
            {asks.map((p) =>
              card(
                p.id,
                <Pressable
                  accessibilityRole="button"
                  hitSlop={12}
                  onPress={() => router.navigate({ pathname: '/thread/[id]', params: { id } })}
                >
                  <Text style={{ color: colors.text, fontWeight: '700' }}>{p.title}</Text>
                  <Text style={{ color: colors.sub, fontSize: 12 }}>
                    {t('Answer it in the conversation.')}
                  </Text>
                </Pressable>,
              ),
            )}
          </>
        ) : null}
        {team?.board ? (
          <PeopleProvider thread={conversation} members={team.members}>
            <Board
              key={id}
              thread={id}
              board={team.board}
              members={team.members}
              working={conversation?.status === 'working'}
              onChanged={load}
              onMember={(name) =>
                router.push({ pathname: '/thread/[id]/member/[name]', params: { id, name } })
              }
            />
          </PeopleProvider>
        ) : null}
        {team?.development?.routes.length
          ? head(`${t('Latest team turn')} #${team.development.ordinal}`)
          : null}
        {team?.development?.routes.length ? (
          <Text style={{ color: colors.sub, fontSize: 13 }}>
            {developmentSummary(team.development.routes, t)}
          </Text>
        ) : null}
        {team?.development?.routes.map((route, index) => {
          const row = developmentRow(route, t, seatLabel(conversation, route.role, t, route.lead));
          return card(
            `${team.development?.turn}-${index}`,
            <>
              <Text style={{ color: colors.text, fontWeight: '700' }}>{row.label}</Text>
              {row.detail ? (
                <Text style={{ color: colors.sub, fontSize: 13 }}>{row.detail}</Text>
              ) : null}
              <Text style={{ color: colors.sub, fontSize: 12 }}>{row.proof}</Text>
            </>,
          );
        })}
        {team && team.workspaces.length > 0 ? head(t('Worktrees')) : null}
        {team?.workspaces.map((w) =>
          card(
            w.id,
            <>
              <Text style={{ color: colors.text, fontWeight: '700' }}>
                {seatLabel(conversation, w.name, t, false)} · {t(w.state)}
              </Text>
              {w.title ? <Text style={{ color: colors.sub, fontSize: 13 }}>{w.title}</Text> : null}
              <Text style={{ color: colors.sub, fontSize: 12 }}>
                {[w.agent, w.model, w.seat_state].filter(Boolean).join(' · ')}
                {w.trial ? ` · ${t('trial')} ${w.trial_state ?? ''}` : ''}
              </Text>
              {w.doing ? (
                <Text style={{ color: colors.sub, fontSize: 12 }} numberOfLines={2}>
                  {w.doing}
                </Text>
              ) : null}
            </>,
          ),
        )}
        {team && team.merges.length > 0 ? head(t('Trials')) : null}
        {team?.merges.map((m) =>
          card(
            m.id,
            <>
              <Text style={{ color: colors.text, fontWeight: '700' }}>
                {seatLabel(conversation, m.workspace, t, false)} #{m.n} · {t(m.state)}
              </Text>
              <Text style={{ color: colors.sub, fontSize: 12 }}>
                {m.files.length} {t('files')}
                {m.overlap.length ? ` · ${m.overlap.length} ${t('overlap')}` : ''}
                {m.conflicts.length ? ` · ${m.conflicts.length} ${t('conflicts')}` : ''}
              </Text>
              {m.checks.map((c) => (
                <Text
                  key={c.name}
                  style={{ color: c.passed ? colors.text : colors.dangerInk, fontSize: 12 }}
                >
                  {c.passed ? '✓' : '✗'} {c.name}
                </Text>
              ))}
              {m.error ? (
                <Text style={{ color: colors.dangerInk, fontSize: 12 }}>{m.error}</Text>
              ) : null}
            </>,
          ),
        )}
        {parts.length > 0 ? head(t('Plan')) : null}
        {parts.map((b) =>
          card(
            b.id,
            <>
              <Text style={{ color: colors.text }}>{b.brief}</Text>
              <Text style={{ color: colors.sub, fontSize: 12 }}>
                {b.wave != null ? `wave ${b.wave} · ` : ''}
                {b.state}
              </Text>
            </>,
          ),
        )}
      </ScrollView>
    </View>
  );
}
