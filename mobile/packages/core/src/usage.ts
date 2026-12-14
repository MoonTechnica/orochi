import type { AgentRow } from '@orochi/protocol';
import { toMs } from './time';

export interface UsageMeter {
  key: string;
  /** The window's name as the desktop reports it (`five_hour`, `codex/primary`), or the model an estimate is for. */
  bucket: string;
  /** 0–1 of the allowance still unused. */
  remaining: number;
  reset: number | null;
  /** Orochi's own estimate, where the provider reports no window. */
  estimated: boolean;
}

export interface AgentUsage {
  agent: string;
  meters: UsageMeter[];
  credits: { pool: string; balance: string }[];
  /** The least remaining of its meters, or null with none. */
  lowest: number | null;
}

const LABELS: Record<string, string> = {
  five_hour: '5-hour limit',
  seven_day: '7-day limit',
  primary: 'Primary limit',
  secondary: 'Secondary limit',
  spend_limit: 'Spending limit',
};

/** The translation key for a window, or its name made readable where nobody named it. */
export const usageLabel = (bucket: string) =>
  LABELS[bucket] ?? LABELS[bucket.split('/').pop() ?? ''] ?? bucket.replace(/_/g, ' ');

/**
 * What each agent has left, one entry per agent in the order the desktop listed them. A window the
 * provider reported wins over Orochi's estimate, a window already past its reset is left out, and
 * an agent with nothing to show is left out too.
 */
export function agentUsage(rows: AgentRow[], now = Date.now()): AgentUsage[] {
  const agents = new Map<string, AgentUsage>();
  const of = (agent: string) => {
    let usage = agents.get(agent);
    if (!usage) agents.set(agent, (usage = { agent, meters: [], credits: [], lowest: null }));
    return usage;
  };
  const valid = (remaining: number, reset: number | null) =>
    Number.isFinite(remaining) &&
    remaining >= 0 &&
    remaining <= 1 &&
    (reset === null || reset > now);
  const put = (usage: AgentUsage, meter: UsageMeter) => {
    const at = usage.meters.findIndex((m) => m.key === meter.key);
    if (at < 0) usage.meters.push(meter);
    else usage.meters[at] = meter;
  };
  const withWindows = new Set<string>();
  for (const row of rows) {
    for (const [bucket, remaining, resetAt] of row.windows ?? []) {
      if (bucket.endsWith('/credits')) continue;
      const reset = toMs(resetAt);
      if (!valid(remaining, reset)) continue;
      withWindows.add(row.agent);
      put(of(row.agent), { key: bucket, bucket, remaining, reset, estimated: false });
    }
    for (const [bucket, balance] of row.credits ?? []) {
      const usage = of(row.agent);
      const pool = bucket.replace(/\/credits$/, '');
      const at = usage.credits.findIndex((c) => c.pool === pool);
      if (at < 0) usage.credits.push({ pool, balance });
      else usage.credits[at] = { pool, balance };
    }
  }
  const accountRows = new Set(rows.filter((row) => row.model === '*').map((row) => row.agent));
  for (const row of rows) {
    const remaining = row.quota_estimate;
    const reset = toMs(row.reset_at);
    if (withWindows.has(row.agent) || remaining === null || !valid(remaining, reset)) continue;
    if (row.model !== '*' && accountRows.has(row.agent)) continue;
    put(of(row.agent), {
      key: `model:${row.model}`,
      bucket: row.model === '*' ? '' : row.model,
      remaining,
      reset,
      estimated: true,
    });
  }
  return [...agents.values()]
    .filter((usage) => usage.meters.length || usage.credits.length)
    .map((usage) => ({
      ...usage,
      lowest: usage.meters.length ? Math.min(...usage.meters.map((m) => m.remaining)) : null,
    }));
}
