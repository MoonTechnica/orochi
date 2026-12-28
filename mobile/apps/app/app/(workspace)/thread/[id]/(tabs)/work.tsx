import React, { useCallback, useState, useRef } from 'react';
import { Pressable, ScrollView, View } from 'react-native';
import { Text } from '../../../../../src/ui/Text';
import { useRouter } from 'expo-router';
import { useConversationId } from '../../../../../src/state/conversationId';
import { WorkList } from '../../../../../src/ui/WorkList';
import type { BoardPart, Team, WorkSection } from '@orochi/protocol';
import { usePrefs } from '../../../../../src/state/prefs';
import { useSession } from '../../../../../src/state/session';
import { useData, useThreadRefresh } from '../../../../../src/state/data';
import { Header, useWide } from '../../../../../src/ui/Screen';
import { ErrorState } from '../../../../../src/ui/Feedback';
import { SkeletonCards } from '../../../../../src/ui/Skeleton';
import { useRefresh } from '../../../../../src/ui/useOverviewRefresh';
import { SandboxPanel } from '../../../../../src/ui/SandboxPanel';
import { PeopleProvider } from '../../../../../src/ui/people/People';
import { Artifacts } from '../../../../../src/ui/Artifacts';
import { Board } from '../../../../../src/ui/Board';

const sections = [
  ['board', 'Kanban'],
  ['artifact', 'Artifact'],
  ['workspaces', 'Worktrees'],
  ['history', 'Work history'],
] as const;

export default function Work() {
  const id = useConversationId();
  return <WorkTabs key={id} id={id} />;
}

function WorkTabs({ id }: { id: string }) {
  const { colors, t } = usePrefs();
  const { projects } = useData();
  const conversation = projects.flatMap((p) => p.threads).find((th) => th.id === id);
  const [section, select] = useState<'board' | 'artifact' | WorkSection>('board');
  const [pages, setPages] = useState({ workspaces: 1, history: 1 });
  const wide = useWide();
  return (
    <View style={{ flex: 1, backgroundColor: colors.bg }}>
      <Header title={t('Work')} />
      <View
        accessibilityRole="tablist"
        style={{
          ...wide,
          width: '100%',
          flexDirection: 'row',
          paddingHorizontal: 10,
          borderBottomWidth: 1,
          borderColor: colors.line,
        }}
      >
        {sections.map(([key, label]) => (
          <Pressable
            key={key}
            accessibilityRole="tab"
            accessibilityState={{ selected: section === key }}
            onPress={() => select(key)}
            style={{
              flex: 1,
              minHeight: 46,
              alignItems: 'center',
              justifyContent: 'center',
              borderBottomWidth: 2,
              borderColor: key === section ? colors.text : 'transparent',
            }}
          >
            <Text
              numberOfLines={1}
              adjustsFontSizeToFit
              style={{
                fontSize: 14,
                fontWeight: '600',
                color: key === section ? colors.text : colors.sub,
              }}
            >
              {t(label)}
            </Text>
          </Pressable>
        ))}
      </View>
      <View style={{ flex: 1, display: section === 'board' ? 'flex' : 'none' }}>
        <BoardTab id={id} active={section === 'board'} />
      </View>
      <View style={{ flex: 1, display: section === 'artifact' ? 'flex' : 'none' }}>
        <Artifacts thread={id} active={section === 'artifact'} />
      </View>
      {section === 'workspaces' || section === 'history' ? (
        <WorkList
          key={section + pages[section]}
          conversation={conversation}
          section={section}
          id={id}
          page={pages[section]}
          change={(page) => setPages((previous) => ({ ...previous, [section]: page }))}
        />
      ) : null}
    </View>
  );
}

function BoardTab({ id, active }: { id: string; active: boolean }) {
  const { api } = useSession();
  const { colors, t } = usePrefs();
  const { prompts, projects } = useData();
  const conversation = projects.flatMap((p) => p.threads).find((th) => th.id === id);
  const router = useRouter();
  const wide = useWide();
  const [team, setTeam] = useState<Team | null>(null);
  const [board, setBoard] = useState<BoardPart[]>([]);
  const [error, setError] = useState<unknown>(null);
  const serial = useRef(0);
  const load = useCallback(async () => {
    if (!api || !active) return;
    const request = ++serial.current;
    try {
      const tm = await api.team(id, 'board');
      const bd = tm.board ? [] : await api.board(id);
      if (serial.current !== request) return;
      setTeam(tm);
      setBoard(bd ?? []);
      setError(null);
    } catch (e) {
      if (serial.current === request) setError(e);
    }
  }, [api, id, active]);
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
      {error && !team ? <ErrorState error={error} onRetry={load} /> : null}
      {!team && !error ? <SkeletonCards /> : null}
      <ScrollView
        contentContainerStyle={{ paddingBottom: 40, ...wide }}
        refreshControl={team ? refreshControl : undefined}
        keyboardShouldPersistTaps="handled"
      >
        {active ? <SandboxPanel key={'sandbox-' + id} thread={id} revision={revision} /> : null}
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
