#!/bin/sh
# Removes the full install of Pulse from this Mac (run with sudo). The data folder stays unless the first word is
# `--remove-data` (the machine file stays until the person removes it).
set -u
[ "$(id -u)" = 0 ] || { echo "run this with sudo" >&2; exit 2; }
for u in $(/usr/bin/who | /usr/bin/awk '$2=="console" {print $1}' | /usr/bin/sort -u); do
    uid=$(/usr/bin/id -u "$u" 2>/dev/null) && /bin/launchctl bootout "gui/$uid/com.digitalwellbeingpc.pulse.helper" >/dev/null 2>&1
done
/bin/launchctl bootout system/com.digitalwellbeingpc.pulse.service >/dev/null 2>&1
/bin/rm -f /Library/LaunchDaemons/com.digitalwellbeingpc.pulse.service.plist /Library/LaunchAgents/com.digitalwellbeingpc.pulse.helper.plist
/bin/rm -rf /Applications/Pulse.app
/usr/sbin/pkgutil --forget com.digitalwellbeingpc.pulse.full >/dev/null 2>&1
if [ "${1:-}" = "--remove-data" ]; then
    /bin/rm -rf "/Library/Application Support/Pulse"
fi
exit 0
