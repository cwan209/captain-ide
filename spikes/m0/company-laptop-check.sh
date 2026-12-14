#!/bin/sh
# Captain M0: company-laptop feasibility check.
#
# Answers three questions from TECH_DESIGN §7.8:
#   1. Can official (signed) Node load an unsigned native module (node-pty, better-sqlite3)?
#      And can node-pty actually spawn a shell in a pty?
#   2. Can an unsigned/ad-hoc-signed Electron app (downloaded with curl/npm, no quarantine) launch?
#   3. Can the browser reach a server on 127.0.0.1:<port>?
# Plus some context: CPU arch, MDM enrollment, Santa / EDR hints, quarantine on downloads.
#
# Everything happens in a temp dir that is deleted at the end (pass --keep to keep it).
# Nothing is installed system-wide, nothing needs sudo, no settings are changed.
# Network: downloads Node from nodejs.org and packages from the npm registry (+ Electron from GitHub).
#
# Usage:  sh company-laptop-check.sh [--keep] [--no-electron] [--no-browser]
# Paste the final "REPORT" block back to Claude.

set -u
NODE_VER="${NODE_VER:-22.12.0}"
KEEP=0; DO_ELECTRON=1; DO_BROWSER=1
for a in "$@"; do case "$a" in --keep) KEEP=1;; --no-electron) DO_ELECTRON=0;; --no-browser) DO_BROWSER=0;; esac; done

W="$(mktemp -d "${TMPDIR:-/tmp}/captain-check.XXXXXX")"
REPORT="$W/report.txt"
cleanup() { if [ "$KEEP" = 1 ]; then echo "kept: $W"; else rm -rf "$W"; fi; }
trap cleanup EXIT
r() { echo "$*" | tee -a "$REPORT"; }
step() { echo; echo "== $*"; }

r "captain-check $(date -u +%Y-%m-%dT%H:%M:%SZ)"
r "macOS: $(sw_vers -productVersion 2>/dev/null) ($(uname -m))"

step "Context"
if profiles status -type enrollment >/dev/null 2>&1; then
  r "mdm: $(profiles status -type enrollment 2>/dev/null | tr '\n' ' ')"
else r "mdm: (profiles command unavailable)"; fi
if command -v santactl >/dev/null 2>&1; then r "santa: present, mode=$(santactl status 2>/dev/null | awk -F'|' '/Mode/{gsub(/ /,"",$2);print $2}')"; else r "santa: not found"; fi
for p in "CrowdStrike Falcon" "falcond" "SentinelAgent" "JamfDaemon" "Kandji" "osqueryd" "Microsoft Defender"; do
  if pgrep -fiq "$p" 2>/dev/null; then r "process seen: $p"; fi
done
r "gatekeeper: $(spctl --status 2>/dev/null)"
r "xcode clt: $(xcode-select -p >/dev/null 2>&1 && echo yes || echo no)"

ARCH="$(uname -m)"; case "$ARCH" in arm64) NARCH=arm64;; x86_64) NARCH=x64;; *) NARCH="$ARCH";; esac

step "1a. Download official Node $NODE_VER with curl"
NODE_TGZ="node-v$NODE_VER-darwin-$NARCH.tar.gz"
if curl -fsSL "https://nodejs.org/dist/v$NODE_VER/$NODE_TGZ" -o "$W/$NODE_TGZ"; then
  tar -xzf "$W/$NODE_TGZ" -C "$W" && NODE_DIR="$W/node-v$NODE_VER-darwin-$NARCH"
  r "node download: ok"
  r "node quarantine xattr: $(xattr -p com.apple.quarantine "$NODE_DIR/bin/node" 2>/dev/null || echo none)"
  r "node runs: $("$NODE_DIR/bin/node" -e 'console.log(process.version)' 2>&1 | head -1)"
else
  r "node download: FAILED (curl to nodejs.org blocked?)"; NODE_DIR=""
fi

if [ -n "$NODE_DIR" ]; then
  export PATH="$NODE_DIR/bin:$PATH"
  mkdir -p "$W/app" && cd "$W/app" && echo '{"name":"captain-check","version":"0.0.0","private":true}' > package.json

  step "1b. npm install node-pty better-sqlite3 (prebuilt if available, else compiles)"
  if npm install --no-audit --no-fund node-pty@1 better-sqlite3@11 >"$W/npm-native.log" 2>&1; then
    r "npm native install: ok"
  else
    r "npm native install: FAILED (see tail below)"; tail -15 "$W/npm-native.log" | sed 's/^/   | /' | tee -a "$REPORT"
  fi
  for f in $(find node_modules -name '*.node' -path '*Release*' 2>/dev/null; find node_modules -name 'spawn-helper' 2>/dev/null); do
    r "  $(echo "$f" | sed 's|node_modules/||'): codesign=$(codesign -dv "$f" 2>&1 | awk -F= '/Signature/{print $2}' | head -1)"
  done

  step "1c. Load native modules and spawn a shell in a pty"
  cat > t-native.js <<'JS'
const out = {}; let printed = false;
try { const Db = require('better-sqlite3'); const db = new Db(':memory:'); out.sqlite = db.prepare('select 41+1 as x').get().x === 42 ? 'ok' : 'bad'; }
catch (e) { out.sqlite = 'FAIL: ' + e.message.split('\n')[0]; }
try {
  const pty = require('node-pty');
  const p = pty.spawn('/bin/sh', ['-c', 'echo PTY_OK $(tty)'], { cols: 80, rows: 24 });
  let buf = ''; p.onData(d => buf += d);
  p.onExit(({ exitCode }) => { out.pty = buf.includes('PTY_OK /dev/') ? 'ok' : 'bad (' + JSON.stringify(buf) + ', exit ' + exitCode + ')'; done(); });
  setTimeout(() => { out.pty = out.pty || 'TIMEOUT'; done(); }, 5000);
} catch (e) { out.pty = 'FAIL: ' + e.message.split('\n')[0]; done(); }
function done() { if (printed) return; printed = true; console.log(JSON.stringify(out)); process.exit(0); }
JS
  r "native: $(node t-native.js 2>&1 | tail -1)"
  # Known node-pty 1.x issue: npm leaves prebuilds/*/spawn-helper without +x -> "posix_spawnp failed".
  for h in node_modules/node-pty/prebuilds/darwin-*/spawn-helper; do
    [ -f "$h" ] && [ ! -x "$h" ] && { r "  spawn-helper not executable ($h) -> chmod +x and retry"; chmod +x "$h"; }
  done
  r "native (after chmod): $(node t-native.js 2>&1 | tail -1)"

  if [ "$DO_ELECTRON" = 1 ]; then
    step "2. Electron: npm install electron, launch a hidden window, quit"
    if npm install --no-audit --no-fund electron@33 >"$W/npm-electron.log" 2>&1; then
      EAPP="$(find node_modules/electron/dist -maxdepth 1 -name '*.app' | head -1)"
      r "electron install: ok ($EAPP)"
      r "electron quarantine xattr: $(xattr -p com.apple.quarantine "$EAPP" 2>/dev/null || echo none)"
      r "electron codesign: $(codesign --verify --deep "$EAPP" >/dev/null 2>&1 && echo valid || echo 'invalid/unsigned')"
      cat > e-main.js <<'JS'
const { app, BrowserWindow } = require('electron');
app.whenReady().then(async () => {
  const w = new BrowserWindow({ show: false });
  await w.loadURL('data:text/html,<p>captain</p>');
  const r = await w.webContents.executeJavaScript('1+1');
  console.log('ELECTRON_OK renderer=' + r + ' v' + process.versions.electron);
  app.quit();
});
setTimeout(() => { console.log('ELECTRON_TIMEOUT'); process.exit(2); }, 20000);
JS
      ELOUT="$(./node_modules/.bin/electron e-main.js 2>&1 | grep -E 'ELECTRON_|rror|killed' | head -3)"
      r "electron launch: ${ELOUT:-no output (blocked or crashed?)}"
    else
      r "electron install: FAILED"; tail -10 "$W/npm-electron.log" | sed 's/^/   | /' | tee -a "$REPORT"
    fi
  fi

  step "3. Localhost: serve on 127.0.0.1, check with curl and (optionally) the browser"
  cat > t-http.js <<'JS'
const http = require('http');
let browserHit = false;
const srv = http.createServer((req, res) => {
  if (req.url === '/ping') { browserHit = true; res.end('pong'); return; }
  res.setHeader('content-type', 'text/html');
  res.end('<h1>Captain localhost check</h1><p id=s>checking…</p><script>fetch("/ping").then(r=>r.text()).then(t=>s.textContent="OK, you can close this tab ("+t+")")</script>');
});
srv.listen(0, '127.0.0.1', () => {
  const port = srv.address().port; console.log('PORT ' + port);
  const ws = process.argv[2] === 'browser' ? 25000 : 0;
  setTimeout(() => { console.log('BROWSER_HIT ' + browserHit); process.exit(0); }, ws || 3000);
});
JS
  if [ "$DO_BROWSER" = 1 ]; then MODE=browser; else MODE=curl; fi
  node t-http.js "$MODE" > "$W/http.out" 2>&1 &
  HP=$!; sleep 1; PORT="$(awk '/^PORT/{print $2}' "$W/http.out")"
  if [ -n "$PORT" ]; then
    r "listen 127.0.0.1: ok (port $PORT)"
    r "curl 127.0.0.1: $(curl -fsS -m 3 "http://127.0.0.1:$PORT/" 2>&1 | grep -o "Captain localhost check" || echo FAILED)"
    if [ "$MODE" = browser ]; then
      echo "Opening your default browser at http://127.0.0.1:$PORT (waits up to 25s)…"
      open "http://127.0.0.1:$PORT" 2>/dev/null
    fi
    wait $HP; r "browser reached server: $(awk '/^BROWSER_HIT/{print $2}' "$W/http.out")$( [ "$MODE" = curl ] && echo ' (skipped)')"
  else
    r "listen 127.0.0.1: FAILED"; cat "$W/http.out" | tee -a "$REPORT"
  fi
fi

echo; echo "================ REPORT (paste this back) ================"
cat "$REPORT"
echo "==========================================================="
