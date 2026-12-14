import React, { useEffect, useState } from 'react';
import { ActivityIndicator, Pressable, View } from 'react-native';
import { ago, explainError, linkNotice } from '@orochi/core';
import { useData } from '../state/data';
import { usePrefs } from '../state/prefs';
import { useNow } from '../state/now';
import { Icon, type IconName } from './Icon';
import { Text } from './Text';
import { radius, scaleCap } from './theme';

/**
 * A load that failed: what happened as a sentence, what to try, the raw words small beneath,
 * and a way to try again. Neutral ink on purpose — nothing was lost and nothing is broken on
 * the phone, so it is not drawn as a red error.
 */
export function ErrorState({
  error,
  onRetry,
  icon = 'cloud-offline-outline',
  compact,
}: {
  error: unknown;
  onRetry?: () => void | Promise<unknown>;
  icon?: IconName;
  /** Inside a card or a tab: less air, the same parts. */
  compact?: boolean;
}) {
  const { colors, t } = usePrefs();
  const [busy, setBusy] = useState(false);
  const said = explainError(error);
  const retry = async () => {
    if (!onRetry || busy) return;
    setBusy(true);
    try {
      await onRetry();
    } catch {
      /* the screen shows what failed */
    } finally {
      setBusy(false);
    }
  };
  return (
    <View
      testID="error-state"
      accessibilityRole="alert"
      style={{
        alignItems: 'center',
        paddingHorizontal: 32,
        paddingVertical: compact ? 20 : 48,
        gap: 8,
      }}
    >
      <View
        aria-hidden
        style={{
          width: 52,
          height: 52,
          borderRadius: 26,
          alignItems: 'center',
          justifyContent: 'center',
          backgroundColor: colors.raised,
          marginBottom: 6,
        }}
      >
        <Icon name={icon} size={26} color={colors.sub} />
      </View>
      <Text style={{ color: colors.text, fontSize: 17, fontWeight: '700', textAlign: 'center' }}>
        {t(said.title)}
      </Text>
      {said.hint ? (
        <Text style={{ color: colors.sub, fontSize: 14, lineHeight: 20, textAlign: 'center' }}>
          {t(said.hint)}
        </Text>
      ) : null}
      {said.detail ? (
        <Text
          selectable
          numberOfLines={4}
          style={{ color: colors.sub, fontSize: 12, textAlign: 'center' }}
        >
          {said.detail}
        </Text>
      ) : null}
      {onRetry ? (
        <Pressable
          onPress={retry}
          disabled={busy}
          accessibilityRole="button"
          accessibilityLabel={t('Retry')}
          testID="error-retry"
          style={({ pressed }) => ({
            marginTop: 10,
            minHeight: 44,
            minWidth: 132,
            paddingHorizontal: 20,
            borderRadius: radius.pill,
            flexDirection: 'row',
            gap: 8,
            alignItems: 'center',
            justifyContent: 'center',
            backgroundColor: colors.primary,
            opacity: pressed || busy ? 0.7 : 1,
          })}
        >
          {busy ? (
            <ActivityIndicator size="small" color={colors.onPrimary} />
          ) : (
            <Icon name="refresh" size={17} color={colors.onPrimary} />
          )}
          <Text style={{ color: colors.onPrimary, fontSize: 15, fontWeight: '700' }}>
            {t('Retry')}
          </Text>
        </Pressable>
      ) : null}
    </View>
  );
}

/**
 * Where the composer would be while a conversation is the phone's own record of it: what is
 * above can be read and nothing can be sent, with why and when it was last true.
 */
export function ReadOnlyNote({
  at,
  onRetry,
  safeArea,
}: {
  at: number;
  onRetry: () => void | Promise<unknown>;
  safeArea?: number;
}) {
  const { colors, t, lang } = usePrefs();
  const now = useNow();
  const [busy, setBusy] = useState(false);
  const retry = async () => {
    if (busy) return;
    setBusy(true);
    try {
      await onRetry();
    } catch {
      /* still unreachable: the note stays */
    } finally {
      setBusy(false);
    }
  };
  return (
    <View
      testID="read-only"
      accessibilityRole="summary"
      style={{
        flexDirection: 'row',
        alignItems: 'center',
        gap: 10,
        paddingLeft: 14,
        paddingRight: 8,
        paddingTop: 8,
        paddingBottom: 8 + (safeArea ?? 0),
        borderTopWidth: 1,
        borderTopColor: colors.line,
        backgroundColor: colors.card,
      }}
    >
      <Icon name="lock-closed-outline" size={18} color={colors.sub} />
      <View style={{ flex: 1, minWidth: 0 }}>
        <Text style={{ color: colors.text, fontSize: 14, fontWeight: '700' }}>
          {t('Read-only — this desktop can’t be reached')}
        </Text>
        <Text style={{ color: colors.sub, fontSize: 12, lineHeight: 16 }}>
          {t('These are the messages from {when}. You can write again once it answers.').replace(
            '{when}',
            ago(at, now, lang, true),
          )}
        </Text>
      </View>
      <Pressable
        onPress={retry}
        disabled={busy}
        accessibilityRole="button"
        accessibilityLabel={t('Retry')}
        accessibilityState={{ busy }}
        testID="read-only-retry"
        style={({ pressed }) => ({
          minHeight: 44,
          minWidth: 44,
          paddingHorizontal: 12,
          borderRadius: 10,
          borderWidth: 1,
          borderColor: colors.line,
          alignItems: 'center',
          justifyContent: 'center',
          opacity: pressed || busy ? 0.6 : 1,
        })}
      >
        {busy ? (
          <ActivityIndicator size="small" color={colors.text} />
        ) : (
          <Text style={{ color: colors.text, fontSize: 14, fontWeight: '700' }}>{t('Retry')}</Text>
        )}
      </Pressable>
    </View>
  );
}

/** True under the workspace stack: its headers carry the connection line. */
export const WorkspaceScreens = React.createContext(false);

/**
 * One slim line under a workspace screen's header while its desktop is not answering live. It
 * waits a moment before appearing, so a socket that reconnects at once never flashes it.
 */
export function ConnectionBanner() {
  const { colors, t, lang } = usePrefs();
  const { connection, loaded, error, staleSince, projects } = useData();
  const now = useNow();
  const notice = linkNotice({
    connection,
    loaded,
    failed: !!error,
    stale: staleSince !== null,
  });
  const [shown, setShown] = useState<typeof notice>(null);
  useEffect(() => {
    if (!notice || notice === 'offline') {
      setShown(notice);
      return;
    }
    const timer = setTimeout(() => setShown(notice), 1200);
    return () => clearTimeout(timer);
  }, [notice]);
  if (!shown) return null;
  const has = loaded || staleSince !== null || projects.length > 0;
  const text =
    shown === 'offline'
      ? has
        ? t('Offline — showing the last update')
        : t('Offline')
      : shown === 'reconnecting'
        ? t('Reconnecting…')
        : t('Connecting — showing the last update');
  const when = !loaded && staleSince !== null ? ago(staleSince, now, lang) : null;
  return (
    <View
      testID={`link-${shown}`}
      accessibilityRole="alert"
      accessibilityLiveRegion="polite"
      style={{
        minHeight: 28,
        flexDirection: 'row',
        alignItems: 'center',
        justifyContent: 'center',
        gap: 7,
        paddingHorizontal: 12,
        paddingVertical: 5,
        backgroundColor: colors.raised,
        borderBottomWidth: 1,
        borderBottomColor: colors.line,
      }}
    >
      {shown === 'offline' ? (
        <Icon name="cloud-offline-outline" size={14} color={colors.text} />
      ) : (
        <ActivityIndicator
          size="small"
          color={colors.sub}
          style={{ transform: [{ scale: 0.7 }] }}
        />
      )}
      <Text
        numberOfLines={1}
        maxFontSizeMultiplier={scaleCap.dense}
        style={{ color: colors.text, fontSize: 12, fontWeight: '600', flexShrink: 1 }}
      >
        {text}
        {when ? (
          <Text style={{ color: colors.sub, fontWeight: '400' }}>
            {' · '}
            {when}
          </Text>
        ) : null}
      </Text>
    </View>
  );
}
