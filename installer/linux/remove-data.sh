#!/bin/sh
# "Remove everything". The package owns this file. It removes the data of Pulse that the package does not own: the
# data folder of the system mode and the data folder of the light mode of every user. The deb package does it by itself on
# `apt purge`. An rpm package has no purge: run `sudo /opt/pulse/remove-data.sh` before `dnf remove pulse` to remove
# everything. Without it, the removal keeps the data (the choice "keep my data").
set -u
rm -rf /var/opt/pulse
for home in /root /home/*; do
    [ -d "$home" ] || continue
    rm -rf "$home/.local/share/pulse"
done
exit 0
