import type { ItemRow } from '@orochi/protocol';
import { inTree } from './markdown';

export type ToolKind =
  | 'read'
  | 'edit'
  | 'delete'
  | 'move'
  | 'search'
  | 'execute'
  | 'fetch'
  | 'think'
  | 'agent'
  | 'plan'
  | 'other';

/** Where a call stands, or null where the record does not say. */
export type ToolStatus = 'running' | 'done' | 'failed' | null;

export interface PlanStep {
  status: 'pending' | 'in_progress' | 'completed';
  content: string;
}

export interface ToolRow {
  seq: number;
  kind: ToolKind;
  title: string;
  /** The command, the pattern, the address: what the agent's own CLI said the call was about. */
  detail: string;
  status: ToolStatus;
  /** A file in the conversation's folder the call was about, relative to it. */
  path: string | null;
  line: number | null;
  output: string;
  /** The desktop kept only part of the output. */
  truncated: boolean;
  /** Its words were given cut: the whole is asked for when it is opened. */
  clipped: boolean;
  /** Calls an agent made inside this one (a Task). */
  inside: number;
  /** This call was made inside another. */
  nested: boolean;
  steps: PlanStep[];
}

const KINDS: ToolKind[] = ['read', 'edit', 'delete', 'move', 'search', 'execute', 'fetch', 'think'];
// Only for a call whose record carries no kind: the names the installed CLIs use.
const BY_NAME: Record<string, ToolKind> = {
  bash: 'execute',
  shell: 'execute',
  read: 'read',
  edit: 'edit',
  multiedit: 'edit',
  write: 'edit',
  grep: 'search',
  glob: 'search',
  webfetch: 'fetch',
  websearch: 'fetch',
  task: 'agent',
  agent: 'agent',
};

const stepsOf = (data: unknown): PlanStep[] =>
  Array.isArray(data)
    ? data
        .filter((step) => step && typeof step.content === 'string' && step.content)
        .map((step) => ({
          status:
            step.status === 'completed' || step.status === 'in_progress' ? step.status : 'pending',
          content: step.content,
        }))
    : [];

/**
 * A run of an agent's work as rows to draw: thoughts, tool calls and the plan as it last stood
 * (each plan item is the whole plan again, so only the newest of a run is one). `live` says the
 * run belongs to the turn that is running now; without it a call the record left unfinished is
 * not called running, since nothing says how it ended.
 */
export function toolRows(
  items: readonly ItemRow[],
  options: { cwd?: string | null; live?: boolean } = {},
): ToolRow[] {
  const lastPlan = items.findLast((item) => item.kind === 'plan')?.seq;
  const rows: ToolRow[] = [];
  for (const item of items) {
    const base = {
      seq: item.seq,
      detail: '',
      path: null,
      line: null,
      output: item.text || '',
      truncated: !!item.truncated,
      clipped: !!item.clipped,
      inside: 0,
      nested: false,
      steps: [],
    };
    if (item.kind === 'plan') {
      if (item.seq !== lastPlan) continue;
      const steps = stepsOf(item.data);
      if (!steps.length) continue;
      const open = steps.some((step) => step.status !== 'completed');
      rows.push({
        ...base,
        kind: 'plan',
        title: 'Plan',
        output: '',
        status: open ? (options.live ? 'running' : null) : 'done',
        steps,
      });
      continue;
    }
    if (item.kind === 'thought') {
      rows.push({ ...base, kind: 'think', title: 'Thinking', status: null });
      continue;
    }
    const d = item.data || {};
    const inside = item.key
      ? items.filter((other) => (other.data || {}).parent === item.key).length
      : 0;
    const name = String(d.tool_name || d.title || '').toLowerCase();
    const kind: ToolKind = inside
      ? 'agent'
      : KINDS.includes(d.tool_kind)
        ? d.tool_kind
        : (BY_NAME[String(d.tool_name || '').toLowerCase()] ?? BY_NAME[name] ?? 'other');
    const where = Array.isArray(d.locations) ? d.locations[0] : null;
    const target = where?.path ?? d.raw_input?.file_path ?? d.raw_input?.path;
    const path = typeof target === 'string' ? inTree(target, options.cwd) : null;
    const status: ToolStatus =
      item.failed || item.status === 'failed'
        ? 'failed'
        : item.status === 'completed'
          ? 'done'
          : options.live && (item.status === 'pending' || item.status === 'in_progress')
            ? 'running'
            : null;
    rows.push({
      ...base,
      kind,
      title: String(d.title || d.tool_name || 'tool'),
      detail: typeof d.detail === 'string' ? d.detail : '',
      status,
      path: path && !path.split('/').some((part) => part === '..' || part === '.git') ? path : null,
      line: typeof where?.line === 'number' ? where.line : null,
      inside,
      nested: !!d.parent,
    });
  }
  return rows;
}

export interface WorkSummary {
  tools: number;
  thoughts: number;
  plan: boolean;
  running: number;
  failed: number;
}

export function workSummary(rows: readonly ToolRow[]): WorkSummary {
  const calls = rows.filter((row) => row.kind !== 'think' && row.kind !== 'plan');
  return {
    tools: calls.length,
    thoughts: rows.filter((row) => row.kind === 'think').length,
    plan: rows.some((row) => row.kind === 'plan'),
    running: rows.filter((row) => row.status === 'running').length,
    failed: calls.filter((row) => row.status === 'failed').length,
  };
}

export const OUTPUT_FOLD_LINES = 12;
/** Past this an expanded output is cut: a phone does not lay out a megabyte of log. */
export const OUTPUT_MAX_LINES = 400;

/** Long output as its first lines and how many more there are. */
export function foldOutput(
  text: string,
  expanded: boolean,
  fold = OUTPUT_FOLD_LINES,
  max = OUTPUT_MAX_LINES,
): { text: string; more: number; cut: number } {
  const lines = text.replace(/\s+$/, '').split('\n');
  if (!expanded && lines.length > fold + 2)
    return { text: lines.slice(0, fold).join('\n'), more: lines.length - fold, cut: 0 };
  if (lines.length > max)
    return { text: lines.slice(0, max).join('\n'), more: 0, cut: lines.length - max };
  return { text: lines.join('\n'), more: 0, cut: 0 };
}
