import React, { memo, useState } from 'react';
import { Pressable, View } from 'react-native';
import { Text } from './Text';
import { Image } from 'expo-image';
import { useRouter } from 'expo-router';
import { sourceId, type Resolved } from '@orochi/core';
import { sourceUrl } from '../lib/media';
import { useSession } from '../state/session';
import { usePrefs } from '../state/prefs';
import { Icon } from './Icon';
import { AudioRow } from './Players';
import { stage } from './theme';

/**
 * Every picture and recording in a conversation is this one size, whatever its own shape; a tap
 * opens it whole. The window's tile (app.css) is the same.
 */
const sameTile = (
  a: { url: string; video: boolean; name: string },
  b: { url: string; video: boolean; name: string },
) => a.url === b.url && a.video === b.video && a.name === b.name;

// A conversation is drawn again at every change while an agent works; a picture that is the
// same one is left alone. What it opens follows from its address, so an older handler does.
const Tile = memo(function Tile({
  url,
  video,
  name,
  onOpen,
  onError,
}: {
  url: string;
  video: boolean;
  name: string;
  onOpen: () => void;
  onError?: () => void;
}) {
  const { colors } = usePrefs();
  const { client } = useSession();
  return (
    <Pressable
      onPress={onOpen}
      accessibilityRole={video ? 'button' : 'imagebutton'}
      accessibilityLabel={name}
      style={{
        width: 280,
        maxWidth: '100%',
        aspectRatio: 1.5,
        borderRadius: 10,
        borderWidth: 1,
        borderColor: colors.line,
        overflow: 'hidden',
        backgroundColor: video ? stage.tile : colors.code,
        alignItems: 'center',
        justifyContent: 'center',
      }}
    >
      {video ? (
        <Icon name="play-circle" size={52} color={stage.ink} />
      ) : (
        <Image
          source={{ uri: client?.tileUrl(url) ?? url }}
          style={{ width: '100%', height: '100%' }}
          contentFit="cover"
          onError={onError}
        />
      )}
    </Pressable>
  );
}, sameTile);

/** One media link in a message: an inline image, a video tile or an audio row. */
export function MediaThumb({ resolved, thread }: { resolved: Resolved; thread: string | null }) {
  const { client } = useSession();
  const { colors, t } = usePrefs();
  const router = useRouter();
  const [failed, setFailed] = useState(false);
  if (!resolved.source || !resolved.media) return null;
  const url = sourceUrl(client, resolved.source, thread ?? '');
  const open = () =>
    router.push({
      pathname: '/viewer/media',
      params: { thread: thread ?? '', id: sourceId(resolved.source!) },
    });
  const name = resolved.label;
  if (!url || failed)
    return (
      <Text style={{ color: colors.sub, fontSize: 13 }}>
        {name} · {t('Preview unavailable')}
      </Text>
    );
  if (resolved.media === 'audio') return <AudioRow url={url} name={name} />;
  const video = resolved.media !== 'image';
  return (
    <View>
      <Tile url={url} video={video} name={name} onOpen={open} onError={() => setFailed(true)} />
      {video ? <Text style={{ color: colors.sub, fontSize: 12, marginTop: 3 }}>{name}</Text> : null}
    </View>
  );
}

export function MediaCard({
  url,
  kind,
  name,
  kept,
  onOpen,
}: {
  url: string;
  kind: string;
  name: string;
  kept: boolean;
  onOpen: () => void;
}) {
  const { colors, t } = usePrefs();
  if (!kept) return <Text style={{ color: colors.sub }}>{t('no longer kept')}</Text>;
  if (kind === 'audio') return <AudioRow url={url} name={name} />;
  return (
    <View>
      <Tile url={url} video={kind !== 'image'} name={name} onOpen={onOpen} />
      <Text style={{ color: colors.sub, fontSize: 12, marginTop: 3 }}>{name}</Text>
    </View>
  );
}
