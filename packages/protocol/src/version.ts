/**
 * Wire protocol version, semver (docs/PROTOCOL.md). Frozen at 1.0.0: a minor bump adds methods,
 * optional params, result fields, enum values or event types; anything that breaks a caller is a
 * new major, in its own PR. Every version has a snapshot in packages/protocol/api/ and the compat
 * test checks each against the one before it.
 */
export const PROTOCOL_VERSION = '1.24.0';
export const PROTOCOL_STABILITY = 'frozen' as 'unstable' | 'frozen';

/**
 * Whether the daemon accepts a client's `hello.protocol` (docs/PROTOCOL.md): same major version.
 * Within a major, versions only add, so an older client still finds everything it calls and a newer
 * one (a `capi` hook updated before the daemon restarts) gets `unknown method` only for what is new.
 */
export function isCompatibleProtocol(daemon: string, client: string): boolean {
  const major = (v: string) => /^(\d+)\.\d+\.\d+$/.exec(v)?.[1];
  const d = major(daemon);
  return d !== undefined && d === major(client);
}
