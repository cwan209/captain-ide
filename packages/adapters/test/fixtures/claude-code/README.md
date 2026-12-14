# Claude Code signal fixtures

**Hand-written, not recorded.** The M0 spike (docs/spikes/M0.md §5, §6, §3) logged which fields each
hook carries but kept no payload files. These follow those field lists for Claude Code 2.1.346.
Replace them with recorded payloads on the first contract-test run on the Mac mini (issue #15):
`CAPTAIN_RECORD_FIXTURES=1` makes `cap hook` keep a copy of every payload (see cli/src/local/hook.ts).
