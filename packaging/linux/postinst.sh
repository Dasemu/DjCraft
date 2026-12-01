#!/bin/sh
# deb/rpm post-install and post-remove: refresh the desktop-entry and icon caches, so the menu
# entry, its icon and the "Open with" list pick DjCraft up (or drop it) at once.
# Every tool is optional; missing ones are skipped.
if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database -q /usr/share/applications || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
  gtk-update-icon-cache -q -t -f /usr/share/icons/hicolor || true
fi
exit 0
