import React, { useCallback, useRef, useState } from 'react';
import { Pressable, ScrollView, View } from 'react-native';
import { developmentRow, seatLabel, hhmm, workPage } from '@orochi/core';
import type { ThreadRow, WorkEntry, WorkSection, WorkPage } from '@orochi/protocol';
import { useSession } from '../state/session';
import { usePrefs } from '../state/prefs';
import { useThreadRefresh } from '../state/data';
import { Text } from './Text';
import { Icon } from './Icon';
import { useWide } from './Screen';
import { SkeletonCards } from './Skeleton';
import { ErrorState } from './Feedback';
import { useRefresh } from './useOverviewRefresh';

function WorkRow({ entry: x, conversation }: { entry: WorkEntry; conversation?: ThreadRow }) {
  const { t, colors } = usePrefs();
  const seat =
    x.kind === 'seat' ? developmentRow(x, t, seatLabel(conversation, x.role, t, x.lead)) : null;
  const title =
    x.kind === 'workspace'
      ? [seatLabel(conversation, x.name, t, false), t(x.state)].join(' · ')
      : x.kind === 'trial'
        ? `${seatLabel(conversation, x.workspace, t, false)} · ${t('trial')} #${x.n} · ${t(x.state)}`
        : `#${x.ordinal} · ${seat?.label}`;
  const detail =
    x.kind === 'workspace'
      ? [
          x.agent,
          x.model,
          x.seat_state ? t(x.seat_state) : '',
          x.trial ? [t('trial'), t(x.trial_state ?? '')].join(' ') : '',
        ]
          .filter(Boolean)
          .join(' · ')
      : x.kind === 'trial'
        ? [
            `${x.files} ${t(x.files === 1 ? 'file' : 'files')}`,
            x.overlap && `${x.overlap} ${t('overlap')}`,
            x.conflicts && `${x.conflicts} ${t('conflicts')}`,
          ]
            .filter(Boolean)
            .join(' · ')
        : seat?.detail;
  const caption = { color: colors.sub, fontSize: 12, lineHeight: 18 };
  return (
    <View
      style={{
        paddingHorizontal: 16,
        paddingVertical: 13,
        borderBottomWidth: 1,
        borderBottomColor: colors.line,
        gap: 4,
        backgroundColor: colors.card,
      }}
    >
      <Text style={{ color: colors.text, fontSize: 15, fontWeight: '700' }}>{title}</Text>
      {x.kind !== 'trial' && x.title ? (
        <Text style={{ color: colors.text, fontSize: 14 }} numberOfLines={3}>
          {x.title}
        </Text>
      ) : null}
      {detail ? <Text style={caption}>{detail}</Text> : null}
      {seat ? <Text style={caption}>{seat.proof}</Text> : null}
      {x.kind === 'workspace' && x.doing ? (
        <Text numberOfLines={2} style={caption}>
          {x.doing}
        </Text>
      ) : null}
      {x.kind === 'trial' ? (
        <>
          {x.checks.map((c, i) => (
            <Text key={i} style={{ ...caption, color: c.passed ? colors.text : colors.dangerInk }}>
              {c.passed ? '✓' : '✗'} {c.name}
            </Text>
          ))}
          {x.error ? <Text style={{ ...caption, color: colors.dangerInk }}>{x.error}</Text> : null}
        </>
      ) : null}
      {x.at ? (
        <Text style={caption}>
          {new Date(x.at).toLocaleDateString()} · {hhmm(x.at)}
        </Text>
      ) : null}
    </View>
  );
}

/** Keyed by conversation, section and page. A late response cannot fill a different tab. */
export function WorkList({
  id,
  section,
  page,
  change,
  conversation,
}: {
  id: string;
  section: WorkSection;
  page: number;
  change: (next: number) => void;
  conversation?: ThreadRow;
}) {
  const { api } = useSession();
  const { colors, t } = usePrefs();
  const wide = useWide();
  const [data, setData] = useState<WorkPage | null>(null);
  const [error, setError] = useState<unknown>(null);
  const serial = useRef(0);
  const load = useCallback(async () => {
    if (!api) return;
    const request = ++serial.current;
    try {
      const next = workPage(await api.workPage(id, section, page), section, page);
      if (request !== serial.current) return;
      setData(next);
      setError(null);
    } catch (e) {
      if (request === serial.current) setError(e);
    }
  }, [api, id, section, page]);
  useThreadRefresh(id, load);
  const refresh = useRefresh(load);
  if (!data) return error ? <ErrorState error={error} onRetry={load} /> : <SkeletonCards />;
  const { total, limit, page: current } = data;
  const start = (data.page - 1) * limit + 1;
  const end = Math.min(data.page * limit, total);
  const pages = Math.ceil(total / limit);
  function arrow(forward: boolean) {
    const disabled = forward ? current >= pages : current <= 1;
    return (
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={t(forward ? 'Next page' : 'Previous page')}
        accessibilityState={{ disabled }}
        disabled={disabled}
        onPress={() => change(current + (forward ? 1 : -1))}
        style={({ pressed }) => ({
          minWidth: 44,
          minHeight: 44,
          alignItems: 'center',
          justifyContent: 'center',
          opacity: disabled ? 0.25 : pressed ? 0.55 : 1,
        })}
      >
        <Icon size={19} color={colors.text} name={forward ? 'chevron-forward' : 'chevron-back'} />
      </Pressable>
    );
  }
  return (
    <View style={{ flex: 1 }}>
      {total > 0 ? (
        <View
          style={{
            ...wide,
            width: '100%',
            paddingHorizontal: 12,
            flexDirection: 'row',
            alignItems: 'center',
            borderBottomWidth: 1,
            borderColor: colors.line,
            minHeight: 44,
          }}
        >
          <Text
            accessibilityLiveRegion="polite"
            style={{ flex: 1, color: colors.sub, fontSize: 13 }}
          >
            {t('{start}–{end} of {total}')
              .replace('{start}', String(start))
              .replace('{end}', String(end))
              .replace('{total}', String(total))}
          </Text>
          {pages > 1 ? (
            <>
              {arrow(false)}
              <Text style={{ color: colors.text, fontWeight: '600', fontSize: 13 }}>
                {data.page} / {pages}
              </Text>
              {arrow(true)}
            </>
          ) : null}
        </View>
      ) : null}
      <ScrollView refreshControl={refresh} contentContainerStyle={{ ...wide, paddingBottom: 40 }}>
        {error ? <ErrorState compact error={error} onRetry={load} /> : null}
        {!total ? (
          <Text style={{ padding: 24, color: colors.sub, textAlign: 'center' }}>
            {t(section === 'workspaces' ? 'No worktrees yet.' : 'No work history yet.')}
          </Text>
        ) : null}
        {data.rows.map((row) => (
          <WorkRow key={row.kind + row.id} entry={row} conversation={conversation} />
        ))}
      </ScrollView>
    </View>
  );
}
