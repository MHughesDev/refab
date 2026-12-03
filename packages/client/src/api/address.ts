// A network printer's address as a person types it (printers-api.md,
// "Probe"; ADR-0045), shared by the phone and the Windows window. Only the
// shape is read here: the PC checks the rules (private ranges only, never
// Refab's own listeners) before anything is contacted.

/** `host`, `host:port` or `[fd12::50]:port`, as typed; `undefined` if it is not one. The PC checks the rules. */
export function parseTyped(text: string): { host: string; port?: number } | undefined {
  const t = text.trim();
  if (!t || /[\s/@]/.test(t) || t.includes('://')) return undefined;
  const v6 = /^\[([0-9a-fA-F:.]+)\](?::(\d{1,5}))?$/.exec(t);
  if (v6) return v6[2] ? { host: v6[1]!, port: Number(v6[2]) } : { host: v6[1]! };
  if ((t.match(/:/g) ?? []).length > 1) return { host: t };
  const [host, port] = t.split(':');
  if (!host) return undefined;
  if (port === undefined) return { host };
  if (!/^\d{1,5}$/.test(port) || Number(port) < 1 || Number(port) > 65535) return undefined;
  return { host, port: Number(port) };
}

/** A network entry's connection, from its `host:port`. */
export function networkConnection(address: string): { kind: 'network'; host: string; port?: number } {
  const p = parseTyped(address);
  return p ? { kind: 'network', ...p } : { kind: 'network', host: address };
}
