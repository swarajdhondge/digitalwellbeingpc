# The rpm of Pulse. Built by build-rpm.sh from a staged folder. Installed with sudo, runs in user mode.
Name:           pulse
Version:        %{pulse_version}
Release:        1
Summary:        Pulse, screen time and focus
License:        Proprietary
BuildArch:      %{_arch}
AutoReqProv:    no
Requires:       webkit2gtk4.1
Requires:       gtk3

# The programs are built already; nothing is stripped or rewritten.
%global debug_package %{nil}
%global __os_install_post %{nil}

%description
Installed with sudo, runs in user mode. The programs are in /opt/pulse.

%install
mkdir -p %{buildroot}
cp -a %{pulse_stage}/. %{buildroot}/

%files
/opt/pulse
/usr/bin/pulse
/usr/share/applications/pulse.desktop
/usr/share/icons/hicolor/256x256/apps/pulse.png
/usr/share/gnome-shell/extensions/pulse@digitalwellbeingpc.com

%post
# The full version switches on here only when an admin wrote `full` into /etc/pulse/install-mode.
[ -x /opt/pulse/pulse-full ] && /opt/pulse/pulse-full package-install || true
# An upgrade ($1 is 2 or more): the old programs still run (rpm does not stop them). Note who has Pulse running in user mode, stop the
# old programs; %posttrans starts them again.
if [ "$1" -ge 2 ] 2>/dev/null && [ -x /opt/pulse/pulse-restart ]; then
    /opt/pulse/pulse-restart save || true
    for p in pulse-shell pulse-helper pulse-service pulse-app; do pkill -x "$p" 2>/dev/null || true; done
fi
exit 0

%posttrans
[ -x /opt/pulse/pulse-restart ] && /opt/pulse/pulse-restart start || true
exit 0

%preun
# Stop the programs of Pulse before the files go (exact names). $1 is 0 on a removal, 1 on an upgrade.
if [ "$1" = 0 ]; then
    # Switch the full version off first (the units), so `Restart=always` cannot start the service again.
    [ -x /opt/pulse/pulse-full ] && /opt/pulse/pulse-full package-remove || true
    for p in pulse-shell pulse-helper pulse-service pulse-app; do
        pkill -x "$p" 2>/dev/null || true
    done
    # The helper keeps a lock file for each user and does not remove it on exit. Take it away after the stop.
    rm -f /tmp/pulse3-helper-*.lock /run/user/*/pulse3-helper-*.lock 2>/dev/null || true
fi
exit 0

%postun
# The start-at-login file is written by the service in the home of each user: the package cannot own it. A removal takes away the
# ones that start /opt/pulse. A file for another program stays.
if [ "$1" = 0 ]; then
    for home in /root /home/*; do
        f="$home/.config/autostart/pulse.desktop"
        [ -f "$f" ] && grep -q '/opt/pulse/' "$f" && rm -f "$f"
    done
fi
exit 0
