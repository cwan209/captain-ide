#!/bin/sh
# Captain installer (docs/TECH_DESIGN.md §7.8). Everything goes under your home directory: no sudo,
# no DMG. Safe to run again: that upgrades or repairs.
#
#   curl -fsSLO https://github.com/cwan209/captain-ide/releases/latest/download/install.sh
#   less install.sh && sh install.sh
#
# While the repository is private, anonymous downloads fail. Then either:
#   sh install.sh                      # uses `gh` if it is installed and signed in
#   sh install.sh --from captain-darwin-arm64.tar.gz   # a tarball copied over (its .sig next to it)
#
# Options:
#   --from <tarball>     install this file; <tarball>.sig must sit next to it
#   --version <tag>      a release tag instead of the newest (stable if any, else prerelease)
#   --workspace <dir>    the repository Captain works in (passed to the daemon)
#   --no-launchd         install files only; do not register or start the daemon
#   --no-desktop         ignored (kept so old commands still work; there is no desktop app)
#
# What it does: download the pinned Node and check its SHA-256 → get the Captain tarball and its
# signature → check the Ed25519 signature with that Node → unpack to ~/.captain/daemon/<hash>/ →
# point ~/.captain/daemon/current at it → ~/.local/bin/capi → `capi daemon install` → `capi status`.
#
# The whole script is one function called on the last line, so a cut-off download runs nothing.

captain_install() {
  set -eu

  REPO="cwan209/captain-ide"
  # Release signing key (offline Ed25519, §7.8). Changing it is a security-relevant change.
  PUBKEY="MCowBQYDK2VwAyEAJppXOyCRttCcuD5FHUOU2jbYEpNFksr2cMW1wBEEgNU="
  NODE_VERSION="v22.22.0"
  # From https://nodejs.org/dist/v22.22.0/SHASUMS256.txt
  NODE_SHA_darwin_arm64="5ed4db0fcf1eaf84d91ad12462631d73bf4576c1377e192d222e48026a902640"
  NODE_SHA_darwin_x64="5ea50c9d6dea3dfa3abb66b2656f7a4e1c8cef23432b558d45fb538c7b5dedce"

  say() { printf '%s\n' "captain: $*"; }
  die() {
    printf '%s\n' "captain: error: $*" >&2
    exit 1
  }

  from=""
  version=""
  workspace=""
  launchd=1
  while [ $# -gt 0 ]; do
    case "$1" in
      --from) from="${2:?--from needs a file}"; shift 2 ;;
      --version) version="${2:?--version needs a tag}"; shift 2 ;;
      --workspace) workspace="${2:?--workspace needs a directory}"; shift 2 ;;
      --no-launchd) launchd=0; shift ;;
      --no-desktop) shift ;;
      -h | --help) sed -n '2,24p' "$0" 2>/dev/null || true; return 0 ;;
      *) die "unknown option $1" ;;
    esac
  done

  case "$(uname -s)" in
    Darwin) os=darwin ;;
    Linux) os=linux; launchd=0 ;;
    *) die "unsupported system $(uname -s)" ;;
  esac
  case "$(uname -m)" in
    arm64 | aarch64) arch=arm64 ;;
    x86_64) arch=x64 ;;
    *) die "unsupported CPU $(uname -m)" ;;
  esac

  home="${CAPTAIN_HOME:-$HOME/.captain}"
  mkdir -p "$home"
  chmod 700 "$home"
  work="$home/.install.$$"
  rm -rf "$work"
  mkdir -p "$work"
  trap 'rm -rf "$work"' EXIT INT TERM

  sha256() {
    if command -v shasum >/dev/null 2>&1; then shasum -a 256 "$1" | cut -d' ' -f1
    else sha256sum "$1" | cut -d' ' -f1; fi
  }

  # Tests only: an existing Node and a throwaway key. Never set these for a real install.
  if [ "${CAPTAIN_INSTALL_TEST:-}" = 1 ]; then
    node="${CAPTAIN_INSTALL_TEST_NODE:?}"
    PUBKEY="${CAPTAIN_INSTALL_TEST_PUBKEY:?}"
    say "TEST MODE: using $node and a test signing key"
  else
    [ "$os" = darwin ] || die "only macOS installs download Node; Linux is for tests"
    node_name="node-$NODE_VERSION-$os-$arch"
    node_dir="$home/runtime/$node_name"
    node="$node_dir/bin/node"
    if [ ! -x "$node" ]; then
      eval "want=\$NODE_SHA_${os}_${arch}"
      say "downloading Node $NODE_VERSION"
      curl -fsSL "https://nodejs.org/dist/$NODE_VERSION/$node_name.tar.gz" -o "$work/node.tar.gz"
      got=$(sha256 "$work/node.tar.gz")
      [ "$got" = "$want" ] || die "Node download has SHA-256 $got, expected $want"
      mkdir -p "$home/runtime"
      tar -xzf "$work/node.tar.gz" -C "$work"
      rm -rf "$node_dir"
      mv "$work/$node_name" "$node_dir"
    fi
  fi
  "$node" --version >/dev/null 2>&1 || die "$node does not run"

  # The Captain tarball and its signature.
  if [ -n "$from" ]; then
    [ -f "$from" ] || die "$from not found"
    [ -f "$from.sig" ] || die "$from.sig not found: the signature must sit next to the tarball"
    cp "$from" "$work/captain.tar.gz"
    cp "$from.sig" "$work/captain.tar.gz.sig"
  else
    asset="captain-$os-$arch.tar.gz"
    if [ -z "$version" ]; then
      # GitHub's releases/latest skips prereleases, and so far every release is one. Take the newest
      # stable release, else the newest prerelease (the same rule as `capi self-update`).
      pick='let s="";process.stdin.on("data",d=>s+=d).on("end",()=>{const l=JSON.parse(s).filter(r=>!r.draft);const r=l.find(r=>!r.prerelease)||l[0];if(!r)process.exit(1);console.log(r.tag_name)})'
      version=$(curl -fsSL "https://api.github.com/repos/$REPO/releases?per_page=20" 2>/dev/null \
        | "$node" -e "$pick") \
        || version=$(gh api "repos/$REPO/releases?per_page=20" 2>/dev/null | "$node" -e "$pick") \
        || die "could not find a release of $REPO; pass --version <tag> or --from <tarball>"
      case "$version" in *[!A-Za-z0-9._-]* | '') die "unexpected release tag $version" ;; esac
      say "newest release: $version"
    fi
    if command -v gh >/dev/null 2>&1 && gh auth status >/dev/null 2>&1; then
      say "downloading $asset with gh"
      gh release download "$version" -R "$REPO" -p "$asset" -p "$asset.sig" -D "$work" \
        || die "gh could not download $asset"
    else
      base="https://github.com/$REPO/releases/download/$version"
      say "downloading $asset"
      curl -fsSL "$base/$asset" -o "$work/$asset" \
        || die "download of $asset ($version) failed; where github.com is blocked, copy the tarball and its .sig over and use --from"
      curl -fsSL "$base/$asset.sig" -o "$work/$asset.sig" || die "signature download failed"
    fi
    mv "$work/$asset" "$work/captain.tar.gz"
    mv "$work/$asset.sig" "$work/captain.tar.gz.sig"
  fi

  # Verify before unpacking anything. macOS tools can't check Ed25519 reliably; the pinned Node can.
  "$node" -e '
    const c = require("node:crypto"), fs = require("node:fs");
    const [pub, file] = process.argv.slice(1);
    const key = c.createPublicKey({ key: Buffer.from(pub, "base64"), format: "der", type: "spki" });
    const sig = Buffer.from(fs.readFileSync(file + ".sig", "utf8").trim(), "base64");
    process.exit(c.verify(null, fs.readFileSync(file), key, sig) ? 0 : 1);
  ' "$PUBKEY" "$work/captain.tar.gz" || die "signature check FAILED: not installing this tarball"
  say "signature OK"

  mkdir -p "$work/unpack"
  tar -xzf "$work/captain.tar.gz" -C "$work/unpack"
  set -- "$work"/unpack/captain-*
  [ $# -eq 1 ] && [ -f "$1/BUILD_HASH" ] || die "unexpected tarball layout"
  hash=$(cat "$1/BUILD_HASH")
  case "$hash" in *[!A-Za-z0-9-]* | '') die "bad build hash" ;; esac
  dest="$home/daemon/$hash"
  mkdir -p "$home/daemon"
  rm -rf "$dest"
  mv "$1" "$dest"
  ln -s "$node" "$dest/node"
  # The tarball keeps the exec bit, but an unpacker that drops it breaks every pty (spike §10).
  chmod 755 "$dest"/node_modules/node-pty/prebuilds/*/spawn-helper 2>/dev/null || true
  if [ "$os" = darwin ]; then
    # Apple Silicon needs at least an ad-hoc signature on native code (§7.8).
    for f in "$dest"/node_modules/*/prebuilds/*/*.node "$dest"/node_modules/*/prebuilds/*.node \
      "$dest"/node_modules/node-pty/prebuilds/*/spawn-helper; do
      [ -e "$f" ] || continue
      codesign --verify "$f" 2>/dev/null || codesign -s - -f "$f" 2>/dev/null \
        || die "cannot sign $f"
    done
  fi

  # Switch `current` with a rename so a running daemon never sees a half-switched link.
  ln -s "$dest" "$home/daemon/current.new"
  if [ "$os" = darwin ]; then mv -fh "$home/daemon/current.new" "$home/daemon/current"
  else mv -fT "$home/daemon/current.new" "$home/daemon/current"; fi
  cur="$home/daemon/current"

  bindir="$HOME/.local/bin"
  mkdir -p "$bindir"
  cat >"$bindir/capi.new" <<EOF
#!/bin/sh
CAPTAIN_HOME="$home" exec "$cur/bin/capi" "\$@"
EOF
  chmod 755 "$bindir/capi.new"
  mv -f "$bindir/capi.new" "$bindir/capi"
  # The CLI was called `cap` until 12/15 and clashed with other tools named cap. Remove our old
  # shim, and only ours: the one that execs into this Captain home.
  if [ -f "$bindir/cap" ] && grep -q "CAPTAIN_HOME=\"$home\" exec" "$bindir/cap" 2>/dev/null; then
    rm -f "$bindir/cap"
    say "removed the old $bindir/cap shim; the command is now capi"
  fi
  say "installed build $hash in $dest"

  if [ "$launchd" = 1 ]; then
    # Through `current`, so a later upgrade only moves the link and restarts.
    env CAPTAIN_HOME="$home" CAPTAIN_DAEMON_ENTRY="$cur/captaind.mjs" \
      CAPTAIN_CAP_PATH="$cur/bin/capi" ${workspace:+"CAPTAIN_WORKSPACE=$workspace"} \
      "$cur/bin/capi" daemon install
    i=0
    until CAPTAIN_HOME="$home" "$cur/bin/capi" status >/dev/null 2>&1; do
      i=$((i + 1))
      [ $i -lt 20 ] || die "the daemon did not answer; see $home/logs/captaind.err.log"
      sleep 0.5
    done
    CAPTAIN_HOME="$home" "$cur/bin/capi" status
  fi

  case ":$PATH:" in
    *":$bindir:"*) ;;
    *) say "add $bindir to your PATH, e.g.: echo 'export PATH=\"\$HOME/.local/bin:\$PATH\"' >> ~/.zshrc" ;;
  esac
  say "done"
}

captain_install "$@"
