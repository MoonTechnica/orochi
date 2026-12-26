import React, { useCallback, useRef, useState } from 'react';
import { View } from 'react-native';
import { useFocusEffect } from 'expo-router';
import type { ThreadBoard } from '@orochi/protocol';
import { useData } from '../../../src/state/data';
import { useOpenThread } from '../../../src/state/open';
import { usePrefs } from '../../../src/state/prefs';
import { useSession } from '../../../src/state/session';
import { BoardAcross } from '../../../src/ui/BoardAcross';

/** What is open in every conversation of this desktop, on one board. */
export default function WorkspaceWork() {
  const { colors } = usePrefs();
  const { api, active } = useSession();
  const { onChanged } = useData();
  const open = useOpenThread();
  const [boards, setBoards] = useState<ThreadBoard[] | null>(null);
  const [failed, setFailed] = useState(false);
  const load = useRef<() => Promise<void>>(async () => {});

  // Read when the tab is in sight, again shortly after anything changes there, and now and
  // then besides, since a ticket's age and a helper's ending are not always a change of ours.
  useFocusEffect(
    useCallback(() => {
      if (!api) return;
      let current = true;
      let soon: ReturnType<typeof setTimeout> | undefined;
      const read = async () => {
        try {
          const next = await api.boards();
          if (!current) return;
          setBoards(Array.isArray(next) ? next : []);
          setFailed(false);
        } catch {
          if (current) setFailed(true);
        }
      };
      load.current = read;
      void read();
      const off = onChanged(() => {
        if (soon) clearTimeout(soon);
        soon = setTimeout(read, 600);
      });
      const timer = setInterval(read, 20000);
      return () => {
        current = false;
        off();
        clearInterval(timer);
        if (soon) clearTimeout(soon);
      };
    }, [api, onChanged]),
  );

  return (
    <View style={{ flex: 1, backgroundColor: colors.bg }}>
      <BoardAcross
        opens={active?.key ?? 'desktop'}
        sources={[{ boards: boards ?? [] }]}
        loading={boards === null && !failed}
        missing={failed && active ? [active.name] : []}
        refresh={() => load.current()}
        onOpen={(x) => void open(active?.key, x.thread)}
      />
    </View>
  );
}
