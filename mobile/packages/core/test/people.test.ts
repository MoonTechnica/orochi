import { describe, expect, it } from 'vitest';
import { kindOf, lookFor, seedOf } from '../src/avatar';
import {
  isAnonymous,
  leadRoleOf,
  lookOfWho,
  personStateOf,
  whoKey,
  whoNamed,
  whoOf,
} from '../src/people';

const thread = {
  agents: [
    { role: 'lead', agent: 'claude', provider: 'anthropic', lead: true },
    { role: 'implementer', agent: 'opencode', provider: 'opencode', lead: false },
  ],
} as any;

describe('people', () => {
  it('a chat speaker has the Office look for the same role and agent', () => {
    const w = whoOf({ role: 'implementer', agent: 'opencode', provider: 'opencode' }, 'lead');
    expect(lookOfWho(w)).toEqual(
      lookFor(seedOf({ role: 'implementer', agent: 'opencode' }), kindOf({ role: 'implementer' })),
    );
  });
  it('the lead is the lead kind, wherever the thread names its role', () => {
    expect(leadRoleOf(thread)).toBe('lead');
    expect(whoOf({ role: 'fixer', agent: 'x' }, 'fixer').lead).toBe(true);
    expect(lookOfWho(whoOf({ role: 'lead', agent: 'claude' }, 'lead')).kind).toBe('lead');
  });
  it('a name resolves through members, then the thread agents', () => {
    const w = whoNamed('lead', [], thread);
    expect(w).toMatchObject({ role: 'lead', agent: 'claude', lead: true, you: false });
    expect(whoNamed('Implementer', [], thread).agent).toBe('opencode');
  });
  it('the lead is whoever leads now, in a conversation that changed agents', () => {
    const agents: any = [
      { role: 'lead', agent: 'claude', provider: 'anthropic', lead: true, live: 0, led_at: 10 },
      { role: 'lead', agent: 'codex', provider: 'openai', lead: true, live: 0, led_at: 20 },
    ];
    expect(whoNamed('lead', [], { agents }).agent).toBe('codex');
    agents[0].live = 1;
    expect(whoNamed('lead', [], { agents }).agent).toBe('claude');
  });
  it('you is the person, never an agent', () => {
    const me = whoOf({ mine: true, name: 'you' }, 'lead');
    expect(me.you).toBe(true);
    expect(isAnonymous(me)).toBe(false);
    expect(whoKey(me)).toBe('you');
  });
  it('unplaceable speakers are anonymous', () => {
    expect(isAnonymous(whoOf({ name: 'mailbox' }, 'lead'))).toBe(true);
    expect(isAnonymous(whoOf({ role: 'x' }, 'lead'))).toBe(false);
  });
  it('member states map onto the Office states', () => {
    expect(personStateOf({ state: 'asking', live: true } as any)).toBe('asking');
    expect(personStateOf({ state: 'working', live: true } as any)).toBe('working');
    expect(personStateOf({ state: 'done', live: false, reported: true } as any)).toBe('reported');
    expect(personStateOf({ state: 'failed', live: false } as any)).toBe('idle');
  });
});
