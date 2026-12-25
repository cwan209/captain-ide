#!/bin/sh
# Lets macOS notifications show Quoll.app's new icon after an update that changed it. install.sh runs
# the copy in the tarball, app.sh this one, both after the new app is in place and registered.
#
#   sh refresh-icon.sh <cksum of the old AppIcon.icns, or ''> <Quoll.app>
#
# macOS keeps the icon of an app's first notification and shows it for good, though the Dock and Finder
# take the new one. Tried without effect on macOS 27.2 (Mac mini, 12/25): another icon file name or
# format, registering the app again, replacing all of it, restarting NotificationCenter and usernoted.
# What helps is a new index of the user's icon cache; macOS builds it again by itself.
#
# Always ends well: an old picture is no reason to fail an install.

was="${1-}"
app="${2:?refresh-icon.sh <old cksum> <Quoll.app>}"

# A first install, or the same picture.
now=$(cksum 2>/dev/null <"$app/Contents/Resources/AppIcon.icns") || exit 0
if [ -z "$was" ] || [ "$was" = "$now" ]; then exit 0; fi

# The cache belongs to the person, whatever HOME says: an install into a test home leaves it alone.
home=$(dscl . -read "/Users/$(id -un)" NFSHomeDirectory 2>/dev/null | sed -n 's/^NFSHomeDirectory: //p')
[ -n "$home" ] && [ "$app" = "$home/Applications/Quoll.app" ] || exit 0

cache=$(getconf DARWIN_USER_CACHE_DIR 2>/dev/null) || exit 0
index="${cache%/}/com.apple.iconservices/store.index"
if [ -z "$cache" ] || [ ! -f "$index" ] || [ ! -O "$index" ]; then exit 0; fi
# Moved, not deleted: the icon service has it open until it ends, which can take minutes.
mv -f "$index" "$index.quoll-old" 2>/dev/null || exit 0
# Exact names, this user's only. macOS starts both again when it needs them, and either may not be
# running now.
killall -u "$(id -un)" iconservicesagent 2>/dev/null || true
killall -u "$(id -un)" NotificationCenter 2>/dev/null || true
