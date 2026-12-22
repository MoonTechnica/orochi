import { describe, expect, it } from 'vitest';
import { brief, buildTimeline, dutyOf, labelOf, seatLabel, whoNamed } from '../src';
import { fixture } from './fixtures';

const base = () => structuredClone(fixture('channel'));
const posts = (c: any) =>
  buildTimeline({ thread: c.thread, said: c.room, members: c.members, prompts: [] }).flatMap((e) =>
    e.type === 'post' ? [e.voice] : [],
  );

describe('a given name', () => {
  it('always comes with the role, and an agent without one is its role', () => {
    const t = (k: string) => (({ lead: 'リード', implementer: '実装担当' }) as any)[k] ?? k;
    const names = { lead: 'ハル', server: 'ミナ' };
    expect(labelOf(names, 'lead', t)).toBe('ハル · リード');
    expect(labelOf(names, 'server', t, 'implementer')).toBe('ミナ · server (実装担当)');
    expect(labelOf(names, 'client', t)).toBe('client');
    expect(labelOf(undefined, 'lead', t)).toBe('リード');
  });
});

describe('a seat seen from outside its conversation', () => {
  it("reads a lead's work as the lead doing it, and a member as itself", () => {
    const row: any = {
      names: { lead: 'Haru', server: 'Mina' },
      agents: [
        { role: 'implement', lead: true, beside: false },
        { role: 'server', lead: false, beside: true, org_role: 'implementer' },
      ],
    };
    const t = (k: string) => k;
    expect(seatLabel(row, 'implement', t)).toBe('Haru · lead · implementing');
    expect(seatLabel(row, 'server', t)).toBe('Mina · server (implementer)');
    expect(seatLabel(undefined, 'design', t, true)).toBe('lead · designing');
    expect(seatLabel(undefined, 'partner', t)).toBe('partner');
  });
});

describe('one name per agent', () => {
  it('keeps the lead the lead, with what it was doing beside it', () => {
    const c = base();
    for (const i of c.thread.items)
      if (i.kind === 'agent_message' && !i.member) i.role = 'implement';
    const spoken = posts(c).filter((v) => v.duty);
    expect(spoken.length).toBeGreaterThan(0);
    expect(new Set(spoken.map((v) => `${v.who} ${v.duty}`))).toEqual(
      new Set(['lead implementing']),
    );
    expect(dutyOf('lead')).toBeNull();
    expect(dutyOf('cartographer')).toBe('cartographer');
    const agents: any = [{ role: 'design', agent: 'claude', provider: 'anthropic', lead: true }];
    expect(whoNamed('lead', [], { agents }).role).toBe('lead');
  });

  it("shows a finished member's report in its own name, and not a look at running work", () => {
    const c = base();
    const lead = c.thread.seats.find((s: any) => s.lead);
    const add = (id: string, seq: number, text: string) => {
      c.thread.seats.push({
        ...lead,
        seat_id: id,
        lead: false,
        role: 'reviewer',
        member: 'reviewer',
        background: true,
        state: 'done',
        origin: 'lead',
        ordinal: 100,
      });
      c.thread.items.push({
        seq,
        turn: lead.turn,
        turn_ordinal: 1,
        lane: 100,
        role: 'reviewer',
        agent: 'codex',
        model: 'm',
        provider: 'openai',
        kind: 'agent_message',
        status: null,
        text,
        data: null,
        truncated: false,
        patches: 0,
        at: 1790000900000 + seq,
        failed: false,
        member: 'reviewer',
        seat_id: id,
        turn_origin: null,
      });
    };
    add('s-a', 900, 'I am looking');
    c.thread.seats.pop();
    add('s-a', 901, 'Two tests are missing');
    add('s-b', 902, 'CHECK: on course — fine');
    const texts = posts(c)
      .filter((v) => v.who === 'reviewer')
      .map((v) => v.text);
    expect(texts).toContain('Two tests are missing');
    expect(texts).not.toContain('I am looking');
    expect(texts.join()).not.toContain('CHECK');
  });

  it('cuts a long report between paragraphs', () => {
    const long = `${'a'.repeat(500)}\n\n${'b'.repeat(500)}`;
    expect(brief(long)).toBe(`${'a'.repeat(500)}\n\n…`);
    expect(brief('short')).toBe('short');
  });
});
