import { describe, expect, it } from 'vitest';
import type { AgentRow } from '@orochi/protocol';
import { agentUsage, usageLabel } from '../src/usage';

const row = (over: Partial<AgentRow>): AgentRow => ({
  agent: 'claude',
  model: '*',
  status: 'ready',
  cooling: 0,
  reset_at: null,
  quota_estimate: null,
  failures: 0,
  windows: [],
  ...over,
});
const NOW = 1_800_000_000_000;

describe('agentUsage', () => {
  it('groups what is left by agent, and a reported window wins over the estimate', () => {
    const usage = agentUsage(
      [
        row({ quota_estimate: 0.6, windows: [['five_hour', 0.7, null, true]] }),
        row({ model: 'opus', quota_estimate: 0.2 }),
        row({
          agent: 'codex',
          windows: [
            ['codex/primary', 0.42, NOW / 1000 + 1200, true],
            ['codex/secondary', 0.9, null, true],
          ],
          credits: [['codex/credits', '12.50']],
        }),
      ],
      NOW,
    );
    expect(usage.map((u) => u.agent)).toEqual(['claude', 'codex']);
    expect(usage[0].meters).toEqual([
      { key: 'five_hour', bucket: 'five_hour', remaining: 0.7, reset: null, estimated: false },
    ]);
    expect(usage[1].meters.map((m) => m.remaining)).toEqual([0.42, 0.9]);
    expect(usage[1].meters[0].reset).toBe(NOW + 1_200_000);
    expect(usage[1].lowest).toBe(0.42);
    expect(usage[1].credits).toEqual([{ pool: 'codex', balance: '12.50' }]);
  });

  it('falls back to the estimate, the account row over its models', () => {
    const usage = agentUsage(
      [
        row({ agent: 'gemini', quota_estimate: 0.5 }),
        row({ agent: 'gemini', model: 'pro', quota_estimate: 0.1 }),
        row({ agent: 'opencode', model: 'local/a', quota_estimate: 0.3 }),
      ],
      NOW,
    );
    expect(usage[0].meters).toEqual([
      { key: 'model:*', bucket: '', remaining: 0.5, reset: null, estimated: true },
    ]);
    expect(usage[1].meters[0].bucket).toBe('local/a');
  });

  it('leaves out a window past its reset, a nonsense figure and an agent with nothing to show', () => {
    const usage = agentUsage(
      [
        row({ windows: [['five_hour', 0.1, NOW / 1000 - 60, true]] }),
        row({ agent: 'codex', windows: [['codex/primary', 1.4, null, true]] }),
      ],
      NOW,
    );
    expect(usage).toEqual([]);
  });

  it('names a window by its last part, or by its own words', () => {
    expect(usageLabel('codex/primary')).toBe('Primary limit');
    expect(usageLabel('seven_day')).toBe('7-day limit');
    expect(usageLabel('fable_pool')).toBe('fable pool');
  });
});
