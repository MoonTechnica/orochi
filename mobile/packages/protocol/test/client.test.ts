import { describe, expect, it, vi } from 'vitest';
import {
  RemoteClient,
  RemoteError,
  parsePairingLink,
  baseUrl,
  isTailnetDnsName,
  isTailnetAddress,
  api,
} from '../src';

describe('pairing link', () => {
  it('parses a full link', () => {
    expect(
      parsePairingLink('orochi://pair?host=100.64.1.2&port=7421&code=ABC123&name=My%20Mac'),
    ).toEqual({
      host: '100.64.1.2',
      port: 7421,
      code: 'ABC123',
      name: 'My Mac',
    });
  });
  it('rejects other schemes, bad ports and missing code', () => {
    expect(parsePairingLink('https://x')).toBeNull();
    expect(parsePairingLink('orochi://pair?host=1.2.3.4&port=0&code=a')).toBeNull();
    expect(parsePairingLink('orochi://pair?host=1.2.3.4&port=80')).toBeNull();
    expect(parsePairingLink('orochi://pair?host=a b&port=80&code=x')).toBeNull();
  });
  it('uses HTTPS for MagicDNS hosts and brackets local IPv6 addresses', () => {
    expect(baseUrl('fd7a::1', 80)).toBe('http://[fd7a::1]:80');
    expect(baseUrl('workstation.example-tailnet.ts.net', 47822)).toBe(
      'https://workstation.example-tailnet.ts.net:47822',
    );
    expect(isTailnetDnsName('workstation.example-tailnet.ts.net.attacker.example')).toBe(false);
    expect(isTailnetDnsName('one.ts.net')).toBe(false);
    expect(isTailnetDnsName('100.64.1.2')).toBe(false);
  });

  it('recognizes literal Tailscale IPv4 and IPv6 ranges for development', () => {
    for (const address of [
      '100.64.0.1',
      '100.127.255.254',
      'fd7a:115c:a1e0::1',
      'FD7A:115C:A1E0:0::27',
    ]) {
      expect(isTailnetAddress(address), address).toBe(true);
    }
    for (const address of [
      '100.63.1.1',
      '100.128.1.1',
      '100.64.256.1',
      '100.064.1.1',
      '8.8.8.8',
      '192.168.1.2',
      '127.0.0.1',
      'desktop.example.com',
      'fd7a:115c:a1e1::1',
      'fd7a:115c:a1e0:bad',
    ]) {
      expect(isTailnetAddress(address), address).toBe(false);
    }
  });
});

const reply = (body: unknown, status = 200) =>
  new Response(typeof body === 'string' ? body : JSON.stringify(body), { status });

describe('RemoteClient', () => {
  it('does not send an upload or message when the privacy gate rejects it', async () => {
    const fetch = vi.fn(async () => reply({}));
    const beforeRpc = vi.fn(async (command: string) => {
      if (command === 'send' || command === 'keep_upload') throw new Error('Not allowed');
    });
    const client = new RemoteClient({ base: 'http://h:1', fetch: fetch as any, beforeRpc });
    await expect(api(client).keepUpload('t1', 'note.txt', 'data')).rejects.toThrow('Not allowed');
    await expect(api(client).send('t1', 'draft')).rejects.toThrow('Not allowed');
    expect(fetch).not.toHaveBeenCalled();
    await api(client).sidebar();
    expect(fetch).toHaveBeenCalledOnce();
  });
  it.each(['headers', 'body'])(
    'times out stalled %s even when native abort is ignored',
    async (phase) => {
      vi.useFakeTimers();
      try {
        const stalled = new Promise<never>(() => {});
        const response = reply({});
        vi.spyOn(response, 'text').mockReturnValue(stalled);
        const fetch = vi.fn(async (_url: string, _init?: RequestInit) =>
          phase === 'headers' ? stalled : response,
        );
        const c = new RemoteClient({ base: 'http://h:1', fetch: fetch as any, timeoutMs: 100 });
        const result = expect(c.health()).rejects.toMatchObject({
          status: 0,
          message: 'timed out',
        });
        await vi.advanceTimersByTimeAsync(100);
        await result;
        expect(fetch.mock.calls[0]?.[1]?.signal?.aborted).toBe(true);
      } finally {
        vi.useRealTimers();
      }
    },
  );

  it('reads GitHub issues in the conversation repository', async () => {
    const fetchMock = vi.fn(async (_url: string, _init: RequestInit) => reply({ issues: [] }));
    const client = new RemoteClient({ base: 'http://h:1', token: 'tok', fetch: fetchMock as any });
    await api(client).boardIssues('c1', 'https://github.com/demo/app/issues/42');
    const [url, init] = fetchMock.mock.calls[0]!;
    expect(url).toBe('http://h:1/rpc/board_issues');
    expect(JSON.parse(String(init.body))).toEqual({
      thread: 'c1',
      link: 'https://github.com/demo/app/issues/42',
    });
  });
  it('requests sandbox status by conversation only', async () => {
    const fetchMock = vi.fn(async (_url: string, _init: RequestInit) => reply(null));
    const client = new RemoteClient({ base: 'http://h:1', token: 'tok', fetch: fetchMock as any });
    await expect(api(client).sandboxStatus('c1')).resolves.toBeNull();
    const [url, init] = fetchMock.mock.calls[0]!;
    expect(url).toBe('http://h:1/rpc/sandbox_status');
    expect(init.body).toBe(JSON.stringify({ thread: 'c1' }));
  });

  it.each([
    { status: 200, body: true },
    { status: 200, body: false },
    { status: 404, body: { error: 'unknown command' } },
    { status: 500, body: { error: 'stop failed' } },
  ])(
    'targets only the displayed request when stop_request returns $status $body',
    async ({ status, body }) => {
      const fetchMock = vi.fn(async (_url: string, _init: RequestInit) => reply(body, status));
      const client = new RemoteClient({
        base: 'http://h:1',
        token: 'tok',
        fetch: fetchMock as any,
      });
      const stop = api(client).stopRequest('c1', 'displayed-turn');
      if (status === 200) {
        await expect(stop).resolves.toBe(body);
      } else {
        await expect(stop).rejects.toMatchObject({ status });
      }
      expect(fetchMock).toHaveBeenCalledTimes(1);
      const [url, init] = fetchMock.mock.calls[0]!;
      expect(url).toBe('http://h:1/rpc/stop_request');
      expect(init.method).toBe('POST');
      expect(init.body).toBe(JSON.stringify({ thread: 'c1', turn: 'displayed-turn' }));
    },
  );

  it('sends the exact wait identifier once, even when that wait has already ended', async () => {
    const fetchMock = vi.fn(async () => reply(false));
    const client = new RemoteClient({ base: 'http://h:1', token: 'tok', fetch: fetchMock as any });
    const since = 1_798_207_000_123;
    expect(await api(client).cancelWait('c1', since)).toBe(false);
    expect(fetchMock).toHaveBeenCalledTimes(1);
    const [url, init] = fetchMock.mock.calls[0] as any;
    expect(url).toBe('http://h:1/rpc/cancel_wait');
    expect(JSON.parse(init.body)).toEqual({ thread: 'c1', since });
  });

  it('sends the bearer token and JSON body to /rpc', async () => {
    const fetchMock = vi.fn(async () => reply([{ id: 'p' }]));
    const c = new RemoteClient({ base: 'http://h:1/', token: 'tok', fetch: fetchMock as any });
    const out = await api(c).sidebar();
    expect(out).toEqual([{ id: 'p' }]);
    const [url, init] = fetchMock.mock.calls[0] as any;
    expect(url).toBe('http://h:1/rpc/sidebar');
    expect(init.method).toBe('POST');
    expect(init.headers.Authorization).toBe('Bearer tok');
    expect(JSON.parse(init.body)).toEqual({ limit: 200, archived: false });
  });
  it('pair and health send no token', async () => {
    const fetchMock = vi.fn(async () => reply({ token: 't', name: 'Mac' }));
    const c = new RemoteClient({ base: 'http://h:1', token: 'old', fetch: fetchMock as any });
    await c.pair('CODE', 'iPhone');
    const init = (fetchMock.mock.calls[0] as any)[1];
    expect(init.headers.Authorization).toBeUndefined();
    expect(JSON.parse(init.body)).toEqual({ code: 'CODE', device: 'iPhone' });
  });
  it('pair sends the install id when there is one', async () => {
    const fetchMock = vi.fn(async () => reply({ token: 't', name: 'Mac' }));
    const c = new RemoteClient({ base: 'http://h:1', fetch: fetchMock as any });
    await c.pair('CODE', 'iPhone', 'abc123');
    const init = (fetchMock.mock.calls[0] as any)[1];
    expect(JSON.parse(init.body)).toEqual({ code: 'CODE', device: 'iPhone', device_id: 'abc123' });
  });
  it('turns { error } bodies into RemoteError with the status', async () => {
    const c = new RemoteClient({
      base: 'http://h:1',
      token: 'x',
      fetch: (async () => reply({ error: 'bad code' }, 401)) as any,
    });
    const error = await c.me().catch((e) => e);
    expect(error).toBeInstanceOf(RemoteError);
    expect(error.unauthorized).toBe(true);
    expect(error.message).toBe('bad code');
  });
  it('reports an unreachable machine as status 0', async () => {
    const c = new RemoteClient({
      base: 'http://h:1',
      fetch: (async () => {
        throw new Error('nope');
      }) as any,
    });
    const error = await c.health().catch((e) => e);
    expect(error.status).toBe(0);
  });
  it('builds media and file urls with the token', () => {
    const c = new RemoteClient({ base: 'http://h:1', token: 'a b' });
    expect(c.mediaUrl('t1', 'abc')).toBe('http://h:1/media/t1/abc?token=a%20b');
    expect(c.tileUrl(c.mediaUrl('t1', 'abc'))).toBe('http://h:1/media/t1/abc?token=a%20b&side=900');
    expect(c.tileUrl('https://e.com/a.png')).toBe('https://e.com/a.png');
    expect(c.fileUrl('t1', 'a dir/x.png')).toBe(
      'http://h:1/file?thread=t1&path=a%20dir%2Fx.png&token=a%20b',
    );
    expect(c.eventsUrl()).toBe('ws://h:1/events?token=a%20b');
  });
});

class FakeSocket {
  static all: FakeSocket[] = [];
  onopen?: () => void;
  onclose?: (e: any) => void;
  onmessage?: (m: any) => void;
  onerror?: () => void;
  constructor(public url: string) {
    FakeSocket.all.push(this);
  }
  close() {
    this.onclose?.({ code: 1000 });
  }
}

describe('events', () => {
  it('recovers from a silent handshake or an error without a close frame', async () => {
    vi.useFakeTimers();
    try {
      FakeSocket.all = [];
      const client = new RemoteClient({ base: 'http://h:1', token: 't', WebSocket: FakeSocket });
      const sub = client.subscribe(vi.fn());
      await vi.advanceTimersByTimeAsync(11000);
      expect(FakeSocket.all).toHaveLength(2);
      FakeSocket.all[1]!.onopen!();
      await vi.advanceTimersByTimeAsync(30000);
      expect(FakeSocket.all).toHaveLength(2);
      FakeSocket.all[1]!.onerror!();
      await vi.advanceTimersByTimeAsync(2000);
      expect(FakeSocket.all).toHaveLength(3);
      sub.close();
      await vi.advanceTimersByTimeAsync(30000);
      expect(FakeSocket.all).toHaveLength(3);
    } finally {
      vi.useRealTimers();
    }
  });

  it('manual refresh bypasses backoff and ignores late events from replaced sockets', async () => {
    vi.useFakeTimers();
    try {
      FakeSocket.all = [];
      const received = vi.fn();
      const revoked = vi.fn();
      const states: string[] = [];
      const c = new RemoteClient({ base: 'http://h:1', token: 't', WebSocket: FakeSocket });
      const sub = c.subscribe(received, (state) => states.push(state), revoked);
      FakeSocket.all[0]!.onclose!({ code: 1006 });
      sub.reconnect();
      expect(FakeSocket.all).toHaveLength(2);
      const pending = FakeSocket.all[1]!;
      sub.reconnect();
      FakeSocket.all[2]!.onopen!();
      pending.onmessage!({ data: '{"type":"hello"}' });
      pending.onerror!();
      pending.onclose!({ code: 4401 });
      expect(revoked).not.toHaveBeenCalled();
      expect(received).not.toHaveBeenCalled();
      expect(states.at(-1)).toBe('open');
      await vi.advanceTimersByTimeAsync(20000);
      expect(FakeSocket.all).toHaveLength(3);
      sub.close();
      sub.reconnect();
      expect(FakeSocket.all).toHaveLength(3);
    } finally {
      vi.useRealTimers();
    }
  });

  it('delivers events and reconnects with backoff', async () => {
    vi.useFakeTimers();
    FakeSocket.all = [];
    const events: any[] = [];
    const states: string[] = [];
    const c = new RemoteClient({ base: 'http://h:1', token: 't', WebSocket: FakeSocket });
    const sub = c.subscribe(
      (e) => events.push(e),
      (s) => states.push(s),
    );
    FakeSocket.all[0]!.onopen!();
    FakeSocket.all[0]!.onmessage!({ data: '{"type":"changed","threads":["a"]}' });
    FakeSocket.all[0]!.onmessage!({ data: 'garbage' });
    expect(events).toEqual([{ type: 'changed', threads: ['a'] }]);
    FakeSocket.all[0]!.onclose!({ code: 1006 });
    expect(FakeSocket.all).toHaveLength(1);
    await vi.advanceTimersByTimeAsync(1000);
    expect(FakeSocket.all).toHaveLength(2);
    sub.close();
    FakeSocket.all[1]!.onclose!({ code: 1006 });
    await vi.advanceTimersByTimeAsync(20000);
    expect(FakeSocket.all).toHaveLength(2);
    expect(states).toContain('open');
    vi.useRealTimers();
  });
});

describe('machine scoping of urls', () => {
  it('two clients never share a base or a token in media and file urls', () => {
    const a = new RemoteClient({ base: 'http://a:1', token: 'TA' });
    const b = new RemoteClient({ base: 'http://b:2', token: 'TB' });
    for (const url of [a.mediaUrl('t', 's'), a.fileUrl('t', 'p'), a.eventsUrl()]) {
      expect(url).toContain('TA');
      expect(url).not.toContain('TB');
    }
    expect(b.mediaUrl('t', 's')).toBe('http://b:2/media/t/s?token=TB');
    expect(b.eventsUrl()).toBe('ws://b:2/events?token=TB');
  });
  it('a pairing link carries the machine id, and an older link without one still parses', () => {
    expect(
      parsePairingLink('orochi://pair?host=1.2.3.4&port=5&code=c&name=m&id=abcdef0123456789')?.id,
    ).toBe('abcdef0123456789');
    expect(parsePairingLink('orochi://pair?host=1.2.3.4&port=5&code=c')?.id).toBeUndefined();
    expect(
      parsePairingLink('orochi://pair?host=1.2.3.4&port=5&code=c&id=bad id!')?.id,
    ).toBeUndefined();
  });
});

it('routes frames, navigation and close to a particular phone tab, keeping the old tab separate', async () => {
  const send = vi.fn(async (_url: string, _init: RequestInit) => reply({}));
  const remote = api(new RemoteClient({ base: 'http://h:1', token: 'tok', fetch: send as any }));
  await remote.browser('room', 'view_open', { url: 'https://example.org' }, undefined, 'web-a');
  await remote.browser('room', 'view_frame', {}, undefined, 'web-b');
  await remote.browser('room', 'view_close', {}, undefined, 'web-a');
  await remote.browser('room', 'view_close', {}, undefined, 'browser');
  expect(
    send.mock.calls.map(([url, init]) => [url.split('/').pop(), JSON.parse(String(init.body)).tab]),
  ).toEqual([
    ['browser_tab', 'web-a'],
    ['browser_tab', 'web-b'],
    ['browser_tab', 'web-a'],
    ['browser', undefined],
  ]);
});
