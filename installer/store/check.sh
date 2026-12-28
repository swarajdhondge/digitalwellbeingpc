#!/bin/sh
#, "wrong way" check: the manifest declares no service and no capability besides runFullTrust (the one that the 2.x
# Store package has). Usage: sh check.sh <AppxManifest.xml>. Exit 0 when it holds.
set -u
m="${1:?usage: check.sh AppxManifest.xml}"
bad=0
if grep -qi 'windows.service\|<desktop6:Service\|desktop6:Service' "$m"; then echo "FAIL: the manifest declares a service"; bad=1; fi
caps=$(grep -o 'Capability Name="[^"]*"' "$m" | sort -u | tr '\n' ' ')
case "$caps" in 'Capability Name="runFullTrust" ') ;; *) echo "FAIL: capabilities are: $caps"; bad=1 ;; esac
[ "$bad" = 0 ] && echo "ok: no service; capabilities: $caps"
exit "$bad"
