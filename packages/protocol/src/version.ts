/**
 * Wire protocol version, semver (docs/PROTOCOL.md). Frozen at 1.0.0: a minor bump adds methods,
 * optional params, result fields, enum values or event types; anything that breaks a caller is a
 * new major, in its own PR. Every version has a snapshot in packages/protocol/api/ and the compat
 * test checks each against the one before it.
 */
export const PROTOCOL_VERSION = '1.0.0';
export const PROTOCOL_STABILITY = 'frozen' as 'unstable' | 'frozen';
