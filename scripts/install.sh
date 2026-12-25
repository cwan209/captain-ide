#!/bin/sh
# Quoll installer, v2 (docs/proposals/V2-RUST.md; TECH_DESIGN §7.8). One Rust binary, everything
# under your home directory: no sudo, no Node. Safe to run again: that upgrades or repairs.
#
#   curl -fsSLO https://github.com/cwan209/quoll/releases/latest/download/install.sh
#   less install.sh && sh install.sh
#
# Where anonymous downloads fail:
#   sh install.sh                      # uses `gh` if it is installed and signed in
#   sh install.sh --from captain-darwin-arm64.tar.gz   # a tarball copied over, its .sshsig next to it
#
# Options:
#   --from <tarball>     install this file; <tarball>.sshsig (or .sig, see below) must sit next to it
#   --version <tag>      a release tag instead of the newest (stable if any, else prerelease)
#   --workspace <dir>    the repository Quoll works in (passed to the daemon)
#   --no-launchd         install files only; do not register or start the daemon
#   --no-desktop         macOS: leave Quoll.app out of ~/Applications
#
# What it does: get the tarball and its signature → check the Ed25519 signature with
# `ssh-keygen -Y verify` (OpenSSH 8.1+, on every current Mac and Linux) → unpack to
# ~/.captain/daemon/<hash>/ → point ~/.captain/daemon/current at it → ~/.local/bin/capi →
# `capi daemon install` (a LaunchAgent running `capi daemon run`) → `capi status`. On macOS the
# tarball also carries Quoll.app (the desktop client), which goes to ~/Applications/Quoll.app.
#
# The signature: <tarball>.sshsig is the release key's signature in OpenSSH's envelope. Only when
# that file is missing (an update started by an older capi that fetched only the raw .sig) does it
# check <tarball>.sig with a Node that is already there (a v1 install's pinned one, or `node`).
#
# The whole script is one function called on the last line, so a cut-off download runs nothing.

captain_install() {
  set -eu

  REPO="cwan209/quoll"
  # Release signing key (offline Ed25519, §7.8), SPKI DER in base64. Changing it is a
  # security-relevant change; the SSH form used below is derived from it.
  PUBKEY="MCowBQYDK2VwAyEAJppXOyCRttCcuD5FHUOU2jbYEpNFksr2cMW1wBEEgNU="

  # A terminal that was closed takes no text; that must not stop an install half way.
  say() { printf '%s\n' "capi: $*" || true; }
  die() {
    printf '%s\n' "capi: error: $*" >&2
    exit 1
  }

  from=""
  version=""
  workspace=""
  launchd=1
  desktop=1
  while [ $# -gt 0 ]; do
    case "$1" in
      --from) from="${2:?--from needs a file}"; shift 2 ;;
      --version) version="${2:?--version needs a tag}"; shift 2 ;;
      --workspace) workspace="${2:?--workspace needs a directory}"; shift 2 ;;
      --no-launchd) launchd=0; shift ;;
      --no-desktop) desktop=0; shift ;;
      -h | --help) sed -n '2,30p' "$0" 2>/dev/null || true; return 0 ;;
      *) die "unknown option $1" ;;
    esac
  done

  case "$(uname -s)" in
    Darwin) os=darwin ;;
    # No launchd on Linux: run `capi daemon run` yourself (or under systemd).
    Linux) os=linux; launchd=0 ;;
    *) die "unsupported system $(uname -s)" ;;
  esac
  case "$(uname -m)" in
    arm64 | aarch64) arch=arm64 ;;
    x86_64) arch=x64 ;;
    *) die "unsupported CPU $(uname -m)" ;;
  esac

  if [ -n "$workspace" ]; then
    # Checked before anything is installed: a daemon in a directory that is not there runs, and
    # refuses every task. An absolute path, because launchd starts the daemon in another directory.
    [ -d "$workspace" ] || die "--workspace: no directory $workspace (create it first: mkdir -p '$workspace')"
    workspace=$(cd "$workspace" && pwd)
  fi

  # A command of the same name that Quoll did not write is the person's own (this is the test
  # `capi doctor` and `capi uninstall` use for our shim).
  shim="$HOME/.local/bin/capi"
  for s in "$HOME/.local/bin/quoll" "$shim"; do
    if [ -e "$s" ] && ! head -c 4096 "$s" | grep -aq 'CAPTAIN_HOME=.*/daemon/current/bin/cap'; then
      die "$s is there already and is not Quoll's: rename or remove it, then run this again (nothing was changed)"
    fi
  done

  home="${CAPTAIN_HOME:-$HOME/.captain}"
  mkdir -p "$home"
  # Absolute: the shim and launchd use it from other directories.
  home=$(cd "$home" && pwd)
  chmod 700 "$home"
  # One install at a time. A link, because making it and writing our number into it is one step.
  lock="$home/.install.lock"
  if ! ln -s "$$" "$lock" 2>/dev/null; then
    pid=$(readlink "$lock" || true)
    # A number is used again: only a shell can be another install.
    case "$(ps -p "${pid:-0}" -o comm= 2>/dev/null)" in
      *sh) die "another install into $home is running (process $pid); wait for it, then run this again" ;;
    esac
    rm -f "$lock"
    ln -s "$$" "$lock" 2>/dev/null || die "another install into $home has just started; wait for it"
  fi
  trap 'rm -rf "$home"/.install.*' EXIT
  # Without an exit the script would go on, its work directory gone.
  stopped_at="nothing was changed"
  stopped() {
    printf 'capi: stopped, %s; run this again to finish\n' "$stopped_at" >&2
    exit "$1"
  }
  heed_signals() {
    trap 'stopped 129' HUP
    trap 'stopped 130' INT
    trap 'stopped 143' TERM
  }
  heed_signals
  # Also what an install that was killed left behind, about 30 MB each.
  rm -rf "$home"/.install.[0-9]*
  work="$home/.install.$$"
  mkdir -p "$work"

  # Tests only: a throwaway key. Never set this for a real install.
  if [ "${CAPTAIN_INSTALL_TEST:-}" = 1 ]; then
    PUBKEY="${CAPTAIN_INSTALL_TEST_PUBKEY:?}"
    say "TEST MODE: using a test signing key"
  fi

  no_ssh_keygen="ssh-keygen not found; it checks the signature (OpenSSH 8.1+; Debian and Ubuntu: apt install openssh-client)"
  # The Quoll tarball and its signature(s).
  if [ -n "$from" ]; then
    [ -f "$from" ] || die "$from not found"
    [ -f "$from.sshsig" ] || [ -f "$from.sig" ] \
      || die "$from.sshsig not found: the signature must sit next to the tarball"
    cp "$from" "$work/captain.tar.gz"
    if [ -f "$from.sshsig" ]; then cp "$from.sshsig" "$work/captain.tar.gz.sshsig"; fi
    if [ -f "$from.sig" ]; then cp "$from.sig" "$work/captain.tar.gz.sig"; fi
  else
    # Before the download, not after it.
    command -v ssh-keygen >/dev/null 2>&1 || die "$no_ssh_keygen"
    asset="captain-$os-$arch.tar.gz"
    if [ -z "$version" ]; then
      # GitHub's releases/latest skips prereleases. Take the newest stable release, else the newest
      # prerelease (the same rule as `capi self-update`). No JSON parser here: cut the answer at
      # every "tag_name" (one per release; assets have none), so each piece holds one release's tag
      # and its draft/prerelease flags, which follow the tag in the API's objects.
      pick() {
        tr -d '\n' | awk '{ gsub(/"tag_name": */, "\n"); print }' | awk 'NR > 1 {
            tag = $0; sub(/^"/, "", tag); sub(/".*/, "", tag)
            if ($0 ~ /"draft": *true/) next
            if ($0 ~ /"prerelease": *false/) { print tag; found = 1; exit }
            if (pre == "") pre = tag
          }
          END { if (!found && pre != "") print pre }'
      }
      version=$(curl -fsSL --connect-timeout 30 --max-time 60 "https://api.github.com/repos/$REPO/releases?per_page=20" 2>"$work/curl.err" | pick) || true
      if [ -z "$version" ] && command -v gh >/dev/null 2>&1; then
        version=$(gh api "repos/$REPO/releases?per_page=20" 2>/dev/null | pick) || true
      fi
      if [ -z "$version" ] && [ -s "$work/curl.err" ]; then
        die "cannot ask GitHub for the newest release ($(head -1 "$work/curl.err")); behind a proxy set HTTPS_PROXY, or download $asset and $asset.sshsig in a browser and use --from $asset"
      fi
      [ -n "$version" ] || die "could not find a release of $REPO; pass --version <tag> or --from <tarball>"
      case "$version" in *[!A-Za-z0-9._-]*) die "unexpected release tag $version" ;; esac
      say "newest release: $version"
    fi
    if command -v gh >/dev/null 2>&1 && gh auth status >/dev/null 2>&1; then
      say "downloading $asset with gh"
      gh release download "$version" -R "$REPO" -p "$asset" -p "$asset.sshsig" -D "$work" \
        || die "gh could not download $asset"
    else
      base="https://github.com/$REPO/releases/download/$version"
      say "downloading $asset"
      # A connection that dies half way sends no word of it: give up after 30 s of nearly nothing.
      curl -fL --progress-bar --connect-timeout 30 --speed-limit 1000 --speed-time 30 \
        "$base/$asset" -o "$work/$asset" \
        || die "download of $asset ($version) failed, run this again; where github.com is blocked, copy the tarball and its .sshsig over and use --from"
      curl -fsSL --connect-timeout 30 --max-time 60 "$base/$asset.sshsig" -o "$work/$asset.sshsig" || die "signature download failed"
    fi
    mv "$work/$asset" "$work/captain.tar.gz"
    mv "$work/$asset.sshsig" "$work/captain.tar.gz.sshsig"
  fi

  # Quoll.app → ~/Applications. Moved, not copied: the bundle is large and the build directory
  # does not need it. curl and gh set no quarantine flag, so Gatekeeper does not ask; the ad-hoc
  # signature from the build is checked and kept.
  install_app() {
    apps="${CAPTAIN_APPS_DIR:-$HOME/Applications}"
    app="$apps/Quoll.app"
    mkdir -p "$apps"
    # Left empty by an install that was stopped while it filled the folder (below).
    rmdir "$app" 2>/dev/null || true
    # Replace only our own app (same bundle id): a Quoll.app from somewhere else stays, and so does
    # the real one when this is a test build (build-rust.ts --test-app).
    bundle_id() { /usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$1/Contents/Info.plist" 2>/dev/null || true; }
    if [ -e "$app" ] && [ "$(bundle_id "$app")" != "$(bundle_id "$1")" ]; then
      say "warning: $app is not Quoll's desktop app; leaving it, not installing the app"
      rm -rf "$1"
      return 0
    fi
    codesign --verify --strict "$1" 2>/dev/null || die "the signature of Quoll.app does not check out"
    # Until 12/24 the app was Captain.app. Its place becomes a link to the new one, so no second app is
    # left, and the old app's own "click to reopen" still finds one. Hidden: in Finder it would look like
    # another app.
    old="$apps/Captain.app"
    if [ -d "$old" ] && [ ! -L "$old" ] && [ "$(bundle_id "$old")" = "$(bundle_id "$1")" ]; then
      if [ -e "$app" ]; then rm -rf "$old"; else mv "$old" "$app"; fi
      ln -s Quoll.app "$old"
      chflags -h hidden "$old" 2>/dev/null || true
      say "Captain is called Quoll now: $old became $app"
    fi
    icon=$(cksum 2>/dev/null <"$app/Contents/Resources/AppIcon.icns" || true)
    rm -rf "$apps/.Quoll.app.new" "$apps/.Quoll.app.old"
    mv "$1" "$apps/.Quoll.app.new"
    xattr -dr com.apple.quarantine "$apps/.Quoll.app.new" 2>/dev/null || true
    # A Dock icon or an alias of Captain.app remembers the folder itself and does not take the link for
    # it (Mac mini, 12/24). So our folder stays, at every update, and only what is in it is replaced: two
    # renames, never a half-written file. If that fails, the whole app is replaced. A running app keeps
    # its old files until it quits.
    if [ ! -d "$app/Contents" ] || ! { mv "$app/Contents" "$apps/.Quoll.app.old" && mv "$apps/.Quoll.app.new/Contents" "$app/Contents"; }; then
      if [ -e "$app" ]; then rm -rf "$apps/.Quoll.app.old"; mv "$app" "$apps/.Quoll.app.old"; fi
      mv "$apps/.Quoll.app.new" "$app"
    fi
    rm -rf "$apps/.Quoll.app.old" "$apps/.Quoll.app.new"
    # So Spotlight and `open -a Quoll` find it before Finder has looked at the folder.
    /System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister \
      -f "$app" >/dev/null 2>&1 || true
    # Notifications would go on showing the old icon. (A build from before 12/25 has no such script.)
    [ ! -f "$dest/refresh-icon.sh" ] || sh "$dest/refresh-icon.sh" "$icon" "$app" || true
    say "installed $app (quit and reopen it if it was running)"
  }

  # Verify before unpacking anything.
  tgz="$work/captain.tar.gz"
  if [ -f "$tgz.sshsig" ]; then
    command -v ssh-keygen >/dev/null 2>&1 || die "$no_ssh_keygen"
    # PUBKEY is SPKI DER: a fixed 12-byte Ed25519 header, then the 32-byte key. The SSH wire form
    # of the same key is string("ssh-ed25519") string(key).
    hdr=$(printf '%s' "$PUBKEY" | base64 --decode 2>/dev/null | head -c 12 | od -An -v -tx1 | tr -d ' \n')
    [ "$hdr" = "302a300506032b6570032100" ] || die "the pinned signing key is not an Ed25519 key"
    sshkey=$({
      printf '\000\000\000\013ssh-ed25519\000\000\000\040'
      printf '%s' "$PUBKEY" | base64 --decode | tail -c 32
    } | base64 | tr -d '\n')
    printf 'captain-release ssh-ed25519 %s\n' "$sshkey" >"$work/allowed_signers"
    ssh-keygen -Y verify -f "$work/allowed_signers" -I captain-release -n captain-release \
      -s "$tgz.sshsig" <"$tgz" >/dev/null 2>&1 \
      || die "signature check FAILED: not installing this tarball"
  else
    node=""
    for n in "$home"/runtime/node-*/bin/node "$(command -v node 2>/dev/null || true)"; do
      if [ -n "$n" ] && [ -x "$n" ]; then node="$n"; break; fi
    done
    [ -n "$node" ] || die "$from.sshsig not found, and no Node to check the .sig with"
    "$node" -e '
      const c = require("node:crypto"), fs = require("node:fs");
      const [pub, file] = process.argv.slice(1);
      const key = c.createPublicKey({ key: Buffer.from(pub, "base64"), format: "der", type: "spki" });
      const sig = Buffer.from(fs.readFileSync(file + ".sig", "utf8").trim(), "base64");
      process.exit(c.verify(null, fs.readFileSync(file), key, sig) ? 0 : 1);
    ' "$PUBKEY" "$tgz" || die "signature check FAILED: not installing this tarball"
  fi
  say "signature OK"

  mkdir -p "$work/unpack"
  tar -xzf "$tgz" -C "$work/unpack"
  set -- "$work"/unpack/captain-*
  [ $# -eq 1 ] && [ -f "$1/BUILD_HASH" ] && [ -f "$1/bin/capi" ] || die "unexpected tarball layout"
  hash=$(cat "$1/BUILD_HASH")
  case "$hash" in *[!A-Za-z0-9-]* | '') die "bad build hash" ;; esac
  chmod 755 "$1/bin/capi"
  if [ "$os" = darwin ]; then
    # Apple Silicon runs no unsigned native code; the linker's ad-hoc signature is enough (§7.8).
    codesign --verify "$1/bin/capi" 2>/dev/null || codesign -s - -f "$1/bin/capi" 2>/dev/null \
      || die "cannot sign $1/bin/capi"
  fi
  "$1/bin/capi" --help >/dev/null 2>&1 || die "the new capi does not run on this machine"

  # A daemon refuses a database newer than itself, and launchd would start it for ever. `capi upgrade`
  # refuses too, and says how to go back. The schema is PRAGMA user_version: four bytes, big-endian,
  # at byte 60 of the file. The od of macOS prints an empty line after them.
  if [ -f "$1/SCHEMA" ] && [ -s "$home/captain.db" ]; then
    knows=$(cat "$1/SCHEMA")
    case "$knows" in *[!0-9]* | '') die "bad SCHEMA in the tarball" ;; esac
    has=$(od -An -tu1 -j60 -N4 "$home/captain.db" | awk 'NF == 4 { print (($1 * 256 + $2) * 256 + $3) * 256 + $4 }')
    [ "$has" -le "$knows" ] \
      || die "this build is older than your data in $home (schema v$has, it knows up to v$knows): it could not start. Install a newer one (nothing was changed)"
  fi

  # Asked now: refused at the end, the install would already have switched capi and Quoll.app over.
  # A build from before this question (--from) does not know it.
  check=check
  [ "$launchd" = 1 ] || check=check-home
  no=$(CAPTAIN_HOME="$home" "$1/bin/capi" daemon "$check" 2>&1) || case "$no" in
    *'which daemon command?'*) ;;
    *) die "not installed: $no" ;;
  esac

  dest="$home/daemon/$hash"
  mkdir -p "$home/daemon"
  # Switch `current` with a rename so a running daemon never sees a half-switched link.
  # A leftover current.new linking to a dir would make ln put the new link inside it.
  switch_to() {
    rm -f "$home/daemon/current.new"
    ln -s "$1" "$home/daemon/current.new"
    if [ "$os" = darwin ]; then mv -fh "$home/daemon/current.new" "$home/daemon/current"
    else mv -fT "$home/daemon/current.new" "$home/daemon/current"; fi
    [ "$(readlink "$home/daemon/current")" = "$1" ] || die "cannot switch $home/daemon/current to $1"
  }
  # From here to the new daemon a few seconds that must not stop half way: an install stopped between
  # unloading the old daemon and loading the new one left none running.
  trap '' HUP INT TERM
  # Reinstalling the build that is live: swap the directory, never delete it under the daemon.
  # Meanwhile `current` names a copy, so an install that dies there (power, kill -9) still leaves a
  # capi that runs.
  if [ -e "$dest" ]; then
    # On a Mac a clone: it takes no room.
    if [ "$os" = darwin ]; then cp -Rpc "$1" "$dest.$$"; else cp -Rp "$1" "$dest.$$"; fi || {
      rm -rf "$dest.$$"
      die "cannot copy the build to $dest.$$ (is the disk full?); the installed one stays"
    }
    switch_to "$dest.$$"
    rm -rf "$dest.old"
    mv "$dest" "$dest.old"
  fi
  mv "$1" "$dest"
  switch_to "$dest"
  # A build is named by its hash; with a dot it is a copy left by this or by a killed install.
  rm -rf "$home/daemon"/*.*
  cur="$home/daemon/current"

  bindir="$HOME/.local/bin"
  mkdir -p "$bindir"
  if [ -f "$shim" ] && ! grep -qF "CAPTAIN_HOME=\"$home\" exec" "$shim"; then
    say "note: $shim was for another Quoll home; it is now for $home"
  fi
  # `quoll` is the command; `capi`, its name until 12/24, goes on working: agents and scripts call it.
  for name in quoll capi; do
    cat >"$bindir/$name.new" <<EOF
#!/bin/sh
CAPTAIN_HOME="$home" exec "$cur/bin/capi" "\$@"
EOF
    chmod 755 "$bindir/$name.new"
    mv -f "$bindir/$name.new" "$bindir/$name"
  done
  # The CLI was called `cap` until 12/15. Remove our old shim, and only ours: the one that execs
  # into this Quoll home.
  if [ -f "$bindir/cap" ] && grep -q "CAPTAIN_HOME=\"$home\" exec" "$bindir/cap" 2>/dev/null; then
    rm -f "$bindir/cap"
    say "removed the old $bindir/cap shim; the command is now quoll"
  fi
  say "installed build $hash in $dest"
  stopped_at="build $hash is installed"

  if [ "$os" = darwin ] && [ "$desktop" = 1 ] && [ -d "$dest/Quoll.app" ]; then
    install_app "$dest/Quoll.app"
  fi

  if [ "$launchd" = 1 ]; then
    # Through `current`, so a later upgrade only moves the link and restarts.
    env CAPTAIN_HOME="$home" CAPTAIN_CAP_PATH="$cur/bin/capi" \
      ${workspace:+"CAPTAIN_WORKSPACE=$workspace"} "$cur/bin/capi" daemon install
    heed_signals
    i=0
    until CAPTAIN_HOME="$home" "$cur/bin/capi" status >/dev/null 2>&1; do
      i=$((i + 1))
      [ $i -lt 20 ] || die "the daemon did not answer; see $home/logs/captaind.err.log"
      sleep 0.5
    done
    CAPTAIN_HOME="$home" "$cur/bin/capi" status
  fi

  heed_signals

  case ":$PATH:" in
    *":$bindir:"*) ;;
    *)
      shell="${SHELL:-}"
      case "${shell##*/}" in
        fish) say "add $bindir to your PATH: fish_add_path $bindir" ;;
        bash) say "add $bindir to your PATH, e.g.: echo 'export PATH=\"\$HOME/.local/bin:\$PATH\"' >> ~/.bashrc" ;;
        *) say "add $bindir to your PATH, e.g.: echo 'export PATH=\"\$HOME/.local/bin:\$PATH\"' >> ~/.zshrc" ;;
      esac
      ;;
  esac
  command -v claude >/dev/null 2>&1 \
    || say "Claude Code is not on your PATH; agents need it: https://docs.claude.com/en/docs/claude-code"
  # Not after an upgrade: that daemon runs already.
  if [ "$os" = linux ] && ! CAPTAIN_HOME="$home" "$cur/bin/capi" status >/dev/null 2>&1; then
    say "nothing runs yet: start the daemon in a terminal of its own (or under systemd) with"
    say "  CAPTAIN_WORKSPACE='${workspace:-<your repositories>}' $bindir/capi daemon run"
  fi
  say "done"
}

captain_install "$@"
