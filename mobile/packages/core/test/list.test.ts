import { expect, test } from 'vitest';
import type { ProjectRow } from '@orochi/protocol';
import { listSections, projectConversations } from '../src/list';
import { fixture } from './fixtures';

test('resident conversations stay out of project navigation by thread and home', () => {
  const [project]: ProjectRow[] = fixture('sidebar').projects;
  const home = '/data/residents/assistant';
  const assistant = { ...project.threads[0], id: 'resident', pinned: true };
  const privateProject = { ...project, id: 'private', root: home, threads: [assistant] };
  const sameName = { ...project, name: 'assistant' };
  const residents = [{ thread_id: assistant.id, home }];

  const visible = projectConversations([privateProject, sameName], residents);
  expect(visible).toEqual([sameName]);
  expect(listSections(visible).flatMap((section) => section.threads)).not.toContainEqual(assistant);
  expect(projectConversations([{ ...privateProject, threads: [] }], residents)).toEqual([]);
  expect(
    projectConversations(
      [{ ...privateProject, threads: [assistant, project.threads[1]] }],
      residents,
    )[0].threads,
  ).toEqual([project.threads[1]]);
  expect(privateProject.threads).toEqual([assistant]);
});
