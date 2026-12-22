import { expect, test } from 'vitest';
import type { DevelopmentRoute } from '@orochi/protocol';
import { developmentRow, developmentSummary, t } from '../src';

const route: DevelopmentRoute = {
  role: 'fixer',
  lead: true,
  read_only: false,
  state: 'done',
  agent: 'fixture',
  model: 'model-a',
  reasoning: 'medium',
  outcome: 'success',
  error_kind: null,
  messages: 2,
  checks: 2,
  passed: 2,
  prior: false,
};
const ja = (s: string) => t(s, 'ja');

test('the last group distinguishes checked changes, handoffs, and reports', () => {
  const primary = developmentRow(route, ja);
  expect(primary.label).toContain('検証済み');
  expect(primary.detail).toBe('fixture · model-a · medium');
  expect(primary.proof).toContain('検査合格 2/2');
  const report = developmentRow(
    {
      ...route,
      role: 'partner',
      read_only: true,
      lead: false,
      messages: 1,
      checks: 0,
      passed: 0,
      outcome: 'partial_success',
    },
    ja,
  );
  expect(report.label).toBe('partner · 読み取り専用 · 完了');
  expect(report.proof).toBe('送信 1');
  expect(
    developmentRow({ ...route, prior: true, outcome: 'failure', error_kind: 'timeout' }, ja).label,
  ).toContain('引き継ぎ済み · timeout');
});

test('count only current seats, including writers and their integration status', () => {
  const worker = { ...route, lead: false, background: true, org_role: 'engineer', manager: 'maps' };
  const routes = [
    route,
    { ...worker, prior: true },
    { ...worker, workspace: 'merged' },
    { ...worker, workspace: 'patch' },
    { ...worker, workspace: 'open' },
  ];
  expect(developmentSummary(routes, ja)).toBe('参加枠 4 · 統合済み 1/3');
  expect(developmentRow(routes[2]!, ja).detail).toContain('maps · engineer');
  expect(developmentRow(routes[3]!, ja).label).toContain('パッチに保管');
  expect(developmentRow(routes[4]!, ja).label).toContain('統合待ち');
});
