#!/usr/bin/env bash
# Check the MERGED binary manifest via official SDK Build Tools, not the source
# manifest. This is a package contract, not a test of MediaProjection on-device.
set -euo pipefail
export LC_ALL=C
if [[ $# != 2 ]]; then echo 'Usage: check-apk-boundary.sh AAPT2 DEBUG_APK' >&2; exit 2; fi
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
"$1" dump xmltree "$2" --file AndroidManifest.xml > "$work/xmltree"

# AAPT2 lists a node's attributes immediately after its E: line, before any
# children. Keep both node counts and scoped attributes so an exported=false
# on another component cannot satisfy the projection service check.
awk '
  $1 == "E:" {
    match($0, /[^[:space:]]/); indent = RSTART-1
    while (depth && indent <= levels[depth]) depth--
    parent = depth ? nodes[depth] : ""
    node = $2; depth++; levels[depth] = indent; nodes[depth] = node
    if (node ~ /^uses-permission/ || node ~ /^(application|activity|activity-alias|service|receiver|provider|instrumentation|intent-filter|action|category)$/)
      print "node", parent "/" node
    next
  }
  $1 == "A:" && index($2, "http://schemas.android.com/apk/res/android:") == 1 {
    pair = $2
    sub(/^http:\/\/schemas.android.com\/apk\/res\/android:/, "", pair)
    equals = index(pair, "="); if (!equals) next
    key = substr(pair, 1, equals-1); sub(/\(.*/, "", key)
    value = substr(pair, equals+1); gsub(/^"|"$/, "", value)
    if (node == "service" && key == "foregroundServiceType" && (value ~ /^0x0*20$/ || value == "32")) value = "mediaProjection"
    if ((node ~ /^uses-permission/ && key == "name") ||
        (node == "application" && key ~ /^(allowBackup|usesCleartextTraffic)$/) ||
        (node ~ /^(activity|service)$/ && key ~ /^(name|exported)$/) ||
        (node == "service" && key ~ /^(stopWithTask|foregroundServiceType)$/) ||
        (node ~ /^(action|category)$/ && key == "name"))
      print node, key, value
  }
' "$work/xmltree" | sort > "$work/actual"

sort > "$work/expected" <<'CONTRACT'
node manifest/uses-permission
node manifest/uses-permission
node manifest/uses-permission
uses-permission name android.permission.FOREGROUND_SERVICE
uses-permission name android.permission.FOREGROUND_SERVICE_MEDIA_PROJECTION
uses-permission name android.permission.POST_NOTIFICATIONS
node manifest/application
application allowBackup false
application usesCleartextTraffic false
node application/activity
activity name org.lapauto.android.MainActivity
activity exported true
node activity/intent-filter
node intent-filter/action
action name android.intent.action.MAIN
node intent-filter/category
category name android.intent.category.LAUNCHER
node application/service
service name org.lapauto.android.ProjectionService
service exported false
service stopWithTask true
service foregroundServiceType mediaProjection
CONTRACT

diff -u "$work/expected" "$work/actual"
echo 'PASS packaged Android manifest: exact permission list, launcher and private projection service.'
