export interface PairingLink {
  host: string;
  port: number;
  code: string;
  name: string;
  /** The desktop's machine id; absent in a link from an older desktop. */
  id?: string;
}

/** Parses `orochi://pair?host=&port=&code=&name=`; returns null for anything else. */
export function parsePairingLink(input: string): PairingLink | null {
  const text = input.trim();
  const match = /^orochi:\/\/pair\?(.*)$/i.exec(text);
  if (!match) return null;
  const params = new URLSearchParams(match[1]);
  const host = params.get('host');
  const port = Number(params.get('port'));
  const code = params.get('code');
  const rawId = params.get('id');
  const id = rawId && /^[A-Za-z0-9]{8,64}$/.test(rawId) ? rawId : undefined;
  if (!host || !code || !Number.isInteger(port) || port < 1 || port > 65535) return null;
  if (!/^[A-Za-z0-9._:-]+$/.test(host) || /\s/.test(code)) return null;
  return { host, port, code, name: params.get('name') ?? host, ...(id ? { id } : {}) };
}

/** A machine's fully qualified MagicDNS name, for which Tailscale Serve issues TLS certificates. */
export function isTailnetDnsName(host: string): boolean {
  const labels = host.toLowerCase().split('.');
  return (
    host.length <= 253 &&
    labels.length === 4 &&
    labels[2] === 'ts' &&
    labels[3] === 'net' &&
    labels.slice(0, 2).every((label) => /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/.test(label))
  );
}

export const baseUrl = (host: string, port: number) => {
  const authority = host.includes(':') && !host.startsWith('[') ? `[${host}]` : host;
  return `${isTailnetDnsName(host) ? 'https' : 'http'}://${authority}:${port}`;
};

/** Recognize the addresses used by development builds that connect directly to the tailnet. */
export function isTailnetAddress(host: string): boolean {
  const ipv4 = /^100\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})$/.exec(host);
  if (ipv4) {
    const octets = ipv4.slice(1).map(Number);
    return (
      octets.every((value, index) => value <= 255 && String(value) === ipv4[index + 1]) &&
      octets[0] >= 64 &&
      octets[0] <= 127
    );
  }
  if (!host.includes(':') || !/^[\da-f:]+$/i.test(host)) return false;
  try {
    return new URL(`http://[${host}]`).hostname.startsWith('[fd7a:115c:a1e0:');
  } catch {
    return false;
  }
}
