/**
 * Wire protocol version. v0 = unstable: anything may change until the M0 spike reports
 * (it may reshape AgentEvent and LaunchPlan). After the freeze: additive changes only.
 */
export const PROTOCOL_VERSION = '0.2.0';
export const PROTOCOL_STABILITY = 'unstable' as 'unstable' | 'frozen';
