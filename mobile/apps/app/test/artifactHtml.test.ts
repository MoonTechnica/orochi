import { expect, it } from 'vitest';
import { artifactHtml } from '../src/lib/artifactHtml';

it('keeps artifact document styling while dropping active and navigable HTML', () => {
  const preview = artifactHtml(
    '<meta http-equiv="refresh" content="0;url=/elsewhere">' +
      '<p style="color:red" onclick="activate()">Hello</p>' +
      '<script>activate()</script><iframe src="/elsewhere"></iframe>' +
      '<img src="/elsewhere"><a href="/elsewhere">Go</a>',
  );
  expect(preview).toContain('<p style="color:red">Hello</p>');
  expect(preview).toContain("default-src 'none'");
  expect(preview).not.toMatch(/refresh|elsewhere|onclick|activate/);
});
