import React from 'react';
import { View } from 'react-native';
import { agentUsage, usageLabel, type AgentUsage, type UsageMeter } from '@orochi/core';
import type { AgentRow } from '@orochi/protocol';
import { usePrefs } from '../state/prefs';
import { Text } from './Text';

/** Under this an allowance is nearly spent, and the meter says so in words: red is for failures only. */
const LOW = 0.15;

function Meter({ meter }: { meter: UsageMeter }) {
  const { colors, t, lang } = usePrefs();
  const percent = Math.round(meter.remaining * 100);
  const low = meter.remaining < LOW;
  const name = meter.bucket ? t(usageLabel(meter.bucket)) : t('Allowance');
  const left = t(meter.estimated ? 'Estimated {n}% left' : '{n}% left').replace(
    '{n}',
    String(percent),
  );
  return (
    <View style={{ gap: 6 }}>
      <View
        style={{
          flexDirection: 'row',
          flexWrap: 'wrap',
          alignItems: 'baseline',
          justifyContent: 'space-between',
          gap: 6,
        }}
      >
        <Text style={{ color: colors.sub, fontSize: 14, flexShrink: 1 }}>{name}</Text>
        <Text
          style={{
            color: colors.text,
            fontSize: 16,
            fontWeight: '700',
            fontVariant: ['tabular-nums'],
          }}
        >
          {left}
        </Text>
      </View>
      <View
        accessibilityRole="progressbar"
        accessibilityLabel={name}
        accessibilityValue={{ min: 0, now: percent, max: 100, text: left }}
        style={{
          height: 8,
          backgroundColor: colors.raised,
          borderRadius: 4,
          overflow: 'hidden',
        }}
      >
        <View
          style={{
            height: '100%',
            width: `${percent}%`,
            borderRadius: 4,
            backgroundColor: colors.text,
          }}
        />
      </View>
      {low || meter.reset !== null ? (
        <Text
          style={{
            color: low ? colors.text : colors.sub,
            fontSize: 12,
            fontWeight: low ? '700' : '400',
          }}
        >
          {[
            low ? t('Running low') : null,
            meter.reset !== null
              ? t('Resets {time}').replace(
                  '{time}',
                  new Date(meter.reset).toLocaleString(lang, {
                    month: 'numeric',
                    day: 'numeric',
                    hour: 'numeric',
                    minute: '2-digit',
                  }),
                )
              : null,
          ]
            .filter(Boolean)
            .join(' · ')}
        </Text>
      ) : null}
    </View>
  );
}

function Agent({ usage, first }: { usage: AgentUsage; first: boolean }) {
  const { colors, t } = usePrefs();
  return (
    <View
      testID={`usage-${usage.agent}`}
      style={{
        gap: 12,
        paddingTop: first ? 0 : 14,
        borderTopWidth: first ? 0 : 1,
        borderTopColor: colors.line,
      }}
    >
      <Text
        accessibilityRole="header"
        style={{ color: colors.text, fontSize: 16, fontWeight: '700' }}
      >
        {usage.agent}
      </Text>
      {usage.meters.map((meter) => (
        <Meter key={meter.key} meter={meter} />
      ))}
      {usage.credits.map(({ pool, balance }) => (
        <View
          key={pool}
          style={{
            flexDirection: 'row',
            flexWrap: 'wrap',
            alignItems: 'baseline',
            justifyContent: 'space-between',
            gap: 6,
          }}
        >
          <Text style={{ color: colors.sub, fontSize: 14, flexShrink: 1 }}>
            {pool === usage.agent ? t('Credit balance') : `${t('Credit balance')} · ${pool}`}
          </Text>
          <Text
            style={{
              color: colors.text,
              fontSize: 16,
              fontWeight: '700',
              fontVariant: ['tabular-nums'],
            }}
          >
            {balance === 'unlimited'
              ? t('Unlimited')
              : balance === 'unknown'
                ? t('Unknown balance')
                : t('{n} credits').replace('{n}', balance)}
          </Text>
        </View>
      ))}
    </View>
  );
}

/** What each agent on one desktop has left: its allowance windows and its credit balance. */
export function Usage({ agents, empty }: { agents: AgentRow[]; empty: string }) {
  const { colors } = usePrefs();
  const usage = agentUsage(agents);
  if (!usage.length) return <Text style={{ color: colors.sub, fontSize: 14 }}>{empty}</Text>;
  return (
    <View style={{ gap: 14 }}>
      {usage.map((one, index) => (
        <Agent key={one.agent} usage={one} first={index === 0} />
      ))}
    </View>
  );
}
