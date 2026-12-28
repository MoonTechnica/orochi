import React, { useEffect, useState } from 'react';
import { useWebLink } from './WebLink';
import { Pressable } from 'react-native';
import type { BoardIssues, Ticket } from '@orochi/protocol';
import { useSession } from '../state/session';
import { usePrefs } from '../state/prefs';
import { Icon } from './Icon';
import { Sheet } from './Sheet';
import { Text } from './Text';
import { space } from './theme';

function useIssues(thread: string, link?: string) {
  const { api } = useSession();
  const [data, setData] = useState<BoardIssues>();
  const [error, setError] = useState('');
  const [version, reload] = useState(0);
  useEffect(() => {
    let active = true;
    setData(undefined);
    setError('');
    if (api)
      api.boardIssues(thread, link).then(
        (rows) => {
          if (active) setData(rows);
        },
        (err) => {
          if (active) setError(String(err));
        },
      );
    return () => {
      active = false;
    };
  }, [api, thread, link, version]);
  return { data, error, refresh: () => reload((v) => v + 1) };
}

export function IssueStatus({
  thread,
  url,
  onClose,
}: {
  thread: string;
  url: string;
  onClose: () => void;
}) {
  const { ask, chooser } = useWebLink(thread, onClose);
  const { colors, t } = usePrefs();
  const { data, error, refresh } = useIssues(thread, url);
  const issue = data?.issues[0];
  return (
    <>
      {chooser}
      <Text style={{ color: colors.text }} selectable>
        {issue && data
          ? [
              data.repository + ' #' + issue.number,
              issue.title,
              [
                issue.state === 'open' ? t('Open issue') : t('Closed issue'),
                ...issue.assignees.map((a) => '@' + a),
              ].join(' · '),
              ...(data.projects?.map((p) => 'Projects · ' + p) ?? [t('Projects unavailable')]),
            ].join('\n')
          : error || t('Loading…')}
      </Text>
      <Pressable
        accessibilityRole="button"
        onPress={refresh}
        style={{ minHeight: 44, justifyContent: 'center' }}
      >
        <Text style={{ color: colors.text }}>{t('Refresh')}</Text>
      </Pressable>
      {issue &&
      issue.url === url &&
      /^https:\/\/github\.[a-z0-9.-]+\/[\w.-]+\/[\w.-]+\/issues\/[1-9]\d*$/i.test(url) ? (
        <Pressable
          accessibilityRole="link"
          onPress={() => ask(url)}
          style={{ minHeight: 44, justifyContent: 'center' }}
        >
          <Text style={{ color: colors.text }}>{t('Open on GitHub')}</Text>
        </Pressable>
      ) : null}
    </>
  );
}

type Props = {
  thread: string;
  tickets: Ticket[];
  onAdd: (title: string) => void;
  onView: (key: string) => void;
};
function Choices({ thread, tickets, onAdd, onView, close }: Props & { close: () => void }) {
  const { colors, t } = usePrefs();
  const { data, error } = useIssues(thread);
  return (
    <Sheet
      visible
      title={data?.repository ?? t('Import GitHub issue')}
      onClose={close}
      actions={(data?.issues ?? []).map((issue) => {
        const linked = tickets.find((x) => x.issue?.url === issue.url);
        return {
          id: String(issue.number),
          label: '#' + issue.number + ' ' + issue.title,
          detail: linked ? t('On board') : issue.assignees.map((a) => '@' + a).join(' · '),
          onPress: () => (linked ? onView(linked.id) : onAdd(issue.title + ' [' + issue.url + ']')),
        };
      })}
    >
      {!data?.issues.length ? (
        <Text style={{ color: colors.sub, padding: space.md }}>
          {error || (data ? t('No open issues.') : t('Loading…'))}
        </Text>
      ) : null}
    </Sheet>
  );
}
export function IssueImport(props: Props) {
  const { colors, t } = usePrefs();
  const [show, setShow] = useState(false);
  return (
    <>
      <Pressable
        accessibilityRole="button"
        testID="board-issues"
        onPress={() => setShow(true)}
        style={{ flexDirection: 'row', alignItems: 'center', minHeight: 44, gap: space.sm }}
      >
        <Icon name="logo-github" color={colors.text} size={18} />
        <Text style={{ color: colors.text }}>{t('Import GitHub issue')}</Text>
      </Pressable>
      {show ? <Choices {...props} close={() => setShow(false)} /> : null}
    </>
  );
}
