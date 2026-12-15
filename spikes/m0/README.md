# M0 spike scripts (throwaway)

Findings: [docs/spikes/M0.md](../../docs/spikes/M0.md). These scripts hard-code paths from the Mac mini
session that ran them (scratch dir, test project); they are kept as a record, not as reusable tools.

- `ptydrv.py`: tiny Python pty driver + hook log reader + message-socket sender
- `s2_interactive_socket.py`: TUI in a pty, hooks/statusLine via `--settings`, socket delivery idle/busy
- `s3_resume_alternate.py`: pty ↔ `-p --resume` on one session, incl. concurrent writer
- `s4_headless_longlived.py`: long-lived `-p` stream-json: turns, queueing, socket, interrupt
- `s5_bg.py`: `claude --bg`: socket, attach, stop, `--bg --resume`
- `s6_trust.py`: trust dialog in fresh dirs under a trusted parent
- `s7_peer_trust.py`: peer-message refusal vs. a role system prompt
- `company-laptop-check.sh`: for Luke to run on the company laptop (Node + native modules, Electron, localhost)
