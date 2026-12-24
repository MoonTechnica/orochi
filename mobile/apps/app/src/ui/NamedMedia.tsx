import React, { useEffect, useMemo, useState } from 'react';
import { View } from 'react-native';
import { useRouter } from 'expo-router';
import { namedMedia, viewKindOf } from '@orochi/core';
import { useSession } from '../state/session';
import { MediaCard } from './MediaThumb';

interface Located {
  path: string | null;
  dir: boolean;
  modified_at: number;
}
const PREVIEWS = 4;

/** The pictures and recordings a reply names as paths, seen under it where the desktop has them. */
export function NamedMedia({
  text,
  thread,
  shown,
}: {
  text: string;
  thread: string | null;
  shown?: string[];
}) {
  const { client } = useSession();
  const router = useRouter();
  const [found, setFound] = useState<Located[]>([]);
  // The same words ask once, however often the conversation is drawn.
  const asked = useMemo(() => JSON.stringify(namedMedia(text)), [text]);
  useEffect(() => {
    if (!client || !thread || asked === '[]') return setFound([]);
    let live = true;
    client.rpc<(Located | null)[]>('locate_paths', { thread, paths: JSON.parse(asked) }).then(
      (all) => live && setFound(all.filter((f): f is Located => Boolean(f?.path) && !f!.dir)),
      // An older desktop does not know the question.
      () => {},
    );
    return () => {
      live = false;
    };
  }, [client, thread, asked]);
  const name = (path: string) => path.split('/').pop()!;
  const files = found
    .filter((f, n) => found.findIndex((g) => g.path === f.path) === n)
    .filter((f) => !shown?.includes(name(f.path!)))
    .slice(0, PREVIEWS);
  if (!files.length || !client || !thread) return null;
  return (
    <View style={{ gap: 8, marginTop: 6 }}>
      {files.map((f) => (
        <MediaCard
          key={f.path}
          url={`${client.fileUrl(thread, f.path!)}&at=${f.modified_at}`}
          kind={viewKindOf(f.path!)}
          name={name(f.path!)}
          kept
          onOpen={() =>
            router.push({ pathname: '/viewer/media', params: { thread, id: `file:${f.path}` } })
          }
        />
      ))}
    </View>
  );
}
