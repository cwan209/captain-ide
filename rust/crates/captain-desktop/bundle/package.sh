#!/bin/sh
# Wraps a release `captain-desktop` binary into Captain.app (macOS only): Info.plist from
# Info.plist.in, the icon built from icon.png with sips + iconutil (both ship with macOS), and an
# ad-hoc signature. Apple Silicon runs no unsigned code, and a bundle needs a signature over all of
# it, not only the linker's one on the binary. No Developer ID: install.sh downloads with curl, which
# sets no quarantine flag, so Gatekeeper does not ask (DESKTOP-PLAN §G3).
#
#   sh package.sh --bin <captain-desktop> --out <dir> --hash <build hash> [--version vX.Y.Z] [--capi <file>] [--test-app]
#
# Writes <dir>/Captain.app. The build hash goes into Info.plist (CaptainBuildHash), so `capi doctor`
# can tell whether the app matches the installed daemon.
#
# --capi: puts that capi beside the app's binary, where the app looks first (store/start.rs). For a
# build from a checkout, which has no installed capi of its own.
#
# --test-app: a build that is started for a test on a Mac where someone uses Captain. macOS keeps
# privacy permissions, login items and settings per bundle identifier, so with the real one a "yes" or
# "no" to the test app would count for that person's own Captain. It is called "Captain Test".

set -eu

here=$(cd "$(dirname "$0")" && pwd)
bin=""
out=""
hash=""
version=""
capi=""
bundle_id=dev.captain.desktop
name=Captain
while [ $# -gt 0 ]; do
  case "$1" in
    --bin) bin="${2:?--bin needs a file}"; shift 2 ;;
    --out) out="${2:?--out needs a directory}"; shift 2 ;;
    --hash) hash="${2:?--hash needs a value}"; shift 2 ;;
    --version) version="${2:?--version needs a tag}"; shift 2 ;;
    --capi) capi="${2:?--capi needs a file}"; shift 2 ;;
    --test-app) bundle_id=dev.captain.desktop.test; name="Captain Test"; shift ;;
    *) echo "package.sh: unknown option $1" >&2; exit 2 ;;
  esac
done
[ -f "$bin" ] || { echo "package.sh: --bin $bin not found" >&2; exit 2; }
[ -z "$capi" ] || [ -f "$capi" ] || { echo "package.sh: --capi $capi not found" >&2; exit 2; }
[ -n "$out" ] || { echo "package.sh: --out is required" >&2; exit 2; }
case "$hash" in *[!A-Za-z0-9-]* | '') echo "package.sh: bad --hash '$hash'" >&2; exit 2 ;; esac

# CFBundleShortVersionString takes digits and dots only: v0.2.0-pre.1 → 0.2.0. Local builds, which
# have no tag, are 0.0.0; the build hash still tells them apart.
short=$(printf '%s' "${version#v}" | sed -n 's/^\([0-9][0-9]*\.[0-9][0-9]*\.[0-9][0-9]*\).*/\1/p')
[ -n "$short" ] || short=0.0.0

app="$out/Captain.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$bin" "$app/Contents/MacOS/captain-desktop"
chmod 755 "$app/Contents/MacOS/captain-desktop"
if [ -n "$capi" ]; then
  cp "$capi" "$app/Contents/MacOS/capi"
  chmod 755 "$app/Contents/MacOS/capi"
  # Before the bundle: its signature takes no unsigned program inside.
  codesign --force --sign - --timestamp=none "$app/Contents/MacOS/capi"
fi
sed -e "s/@VERSION@/$short/g" -e "s/@BUILD_HASH@/$hash/g" -e "s/@BUNDLE_ID@/$bundle_id/g" \
  -e "s/@NAME@/$name/g" "$here/Info.plist.in" >"$app/Contents/Info.plist"
printf 'APPL????' >"$app/Contents/PkgInfo"
plutil -lint "$app/Contents/Info.plist" >/dev/null

iconset=$(mktemp -d)/AppIcon.iconset
mkdir -p "$iconset"
for px in 16 32 128 256 512; do
  sips -z "$px" "$px" "$here/icon.png" --out "$iconset/icon_${px}x${px}.png" >/dev/null
  sips -z $((px * 2)) $((px * 2)) "$here/icon.png" --out "$iconset/icon_${px}x${px}@2x.png" >/dev/null
done
iconutil -c icns "$iconset" -o "$app/Contents/Resources/AppIcon.icns"
rm -rf "$(dirname "$iconset")"

codesign --force --sign - --timestamp=none "$app"
codesign --verify --strict "$app"
echo "$app"
