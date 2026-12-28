import { expect, it } from 'vitest';
import { workPage } from '../src/workPage';
import { fixture } from './fixtures';
import type { Team } from '@orochi/protocol';

it('keeps open worktrees first and clamps pages with a legacy desktop', () => {
  const team: Team = fixture('channel').team;
  team.workspaces = Array.from({ length: 23 }, (_, i) => ({
    ...team.workspaces[0]!,
    id: String(i),
    state: i === 0 ? 'open' : 'closed',
    created_at: i,
  }));
  const first = workPage(team, 'workspaces', 0);
  expect(first.rows.slice(0, 2).map((x) => x.id)).toEqual(['0', '22']);
  const last = workPage(team, 'workspaces', 4);
  expect(last.page).toBe(3);
  expect(last.rows.map((x) => x.id)).toEqual(['3', '2', '1']);
  expect(workPage(last, 'workspaces', 3)).toBe(last);
  expect(workPage(team, 'history', 1).rows.some((x) => x.kind === 'workspace')).toBe(false);
  expect(workPage({ ...team, workspaces: [] }, 'workspaces', 2)).toMatchObject({
    page: 1,
    total: 0,
    rows: [],
  });
});
