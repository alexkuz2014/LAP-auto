#!/usr/bin/env bash
# Verify an EXTRACTED Linux artifact on its own architecture, without a real
# home/config, account, Android SDK, or Telegram. Never run this against a
# package from an untrusted source: SHA256SUMS is not a signature.
set -euo pipefail
export LC_ALL=C
umask 077
if [[ $# != 1 ]]; then echo "Usage: bash smoke-linux-download.sh EXTRACTED_PACKAGE" >&2; exit 2; fi
package=$(realpath -e -- "$1")
[[ -d $package ]] || exit 1
repo_root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT

# Inventory the extracted files ourselves instead of following paths supplied
# by the manifest. Detect missing, modified, duplicate, or unlisted payloads.
(
    cd -- "$package"
    [[ -z $(find . ! -type d ! -type f -print -quit) ]]
    required=(SHA256SUMS lap-auto-linux lap-multi-check README.md
        docs/RUST-RUNTIME.md docs/SAAS-ARCHITECTURE.md docs/MULTI-RUNTIME.md
        docs/AUTOMATION.md docs/RESOURCE-SOURCES.md docs/GAMEPLAY.md
        docs/TELEGRAM-SETUP.md docs/PLAN-TRANSFER.md docs/multi-telegram-preview.md docs/windows-sdk-repair.md docs/windows-input-and-graphics.md)
    # Exact expected reference files from the same commit, never from untrusted artifact paths.
    for src in "$repo_root"/docs/gameplay/*.md; do
        [[ -f $src ]] || exit 1
        required+=("docs/gameplay/${src##*/}")
    done
    printf '%s\n' "${required[@]}" | sort > "$scratch/required-names"
    find . -type f -printf '%P\n' | sort > "$scratch/actual-names"
    cmp --silent "$scratch/required-names" "$scratch/actual-names" || { echo 'Unexpected package file list' >&2; exit 1; }
    for name in "${required[@]}"; do
        [[ -s $name ]] || { echo "Missing required file: $name" >&2; exit 1; }
    done
    find . -type f ! -path './SHA256SUMS' -printf '%P\0' | xargs -0r sha256sum -- | sort > "$scratch/actual"
    sort SHA256SUMS > "$scratch/expected"
    cmp --silent "$scratch/actual" "$scratch/expected" || { echo 'Package manifest mismatch' >&2; exit 1; }
)

# Artifact ZIPs do not guarantee executable bits. Restore them on fresh copies
# only; don't change the downloaded package or consult the build tree.
cd -- "$scratch"
mkdir home bin
install -m 700 -- "$package/lap-auto-linux" "$package/lap-multi-check" bin/
cat > bin/emulator <<'SH'
#!/bin/sh
: > "$HOME/unexpected-start"
exit 99
SH
chmod 700 bin/emulator
cat > config <<CFG
AVD_NAME=SmokeOnly
EMULATOR_PATH=$scratch/bin/emulator
CFG
run_clean() { timeout -k 2 15 env -i HOME="$scratch/home" PATH="$scratch/bin" LC_ALL=C "$@" </dev/null; }
expect_exit() {
    local expected=$1 status=0
    shift
    run_clean "$@" > stdout 2> stderr || status=$?
    if [[ $status != "$expected" ]]; then echo "Unexpected status $status; expected $expected for $1 $2" >&2; exit 1; fi
}

expect_exit 0 bin/lap-auto-linux --version
grep -Eq '^lap-auto-linux [0-9]+\.[0-9]+\.[0-9]+' stdout
[[ "${GITHUB_SHA:-}" =~ ^[0-9a-f]{40}$ ]] || { echo 'Expected exact source commit' >&2; exit 1; }
expect_exit 0 bin/lap-auto-linux "--check-build=$GITHUB_SHA"
wrong=0000000000000000000000000000000000000000
[[ "$GITHUB_SHA" != "$wrong" ]] || wrong=1111111111111111111111111111111111111111
expect_exit 2 bin/lap-auto-linux "--check-build=$wrong"
expect_exit 2 bin/lap-auto-linux "--check-build=$GITHUB_SHA" --start

# Both read-only tutorial commands must route before Telegram/device setup,
# including on the ARM64 package with no OCR installed. No user's image needed.
expect_exit 0 bin/lap-auto-linux --help
grep -Fq -- '--compare-tutorial BEFORE.png AFTER.png en|ru' stdout
grep -Fq -- '--compare-expedition BEFORE.png AFTER.png en|ru' stdout
expect_exit 2 bin/lap-auto-linux --compare-expedition a.png b.png xx
expect_exit 1 bin/lap-auto-linux --compare-expedition PRIVATE-FRAME.png b.png ru
grep -Fq 'обычных локальных PNG' stderr
if grep -Fq 'PRIVATE-FRAME' stderr; then exit 1; fi
expect_exit 1 bin/lap-auto-linux --inspect-game-image PRIVATE-FRAME.png en tutorial
grep -Fq 'обычный локальный файл' stderr
if grep -Fq 'PRIVATE-FRAME' stderr; then exit 1; fi
expect_exit 2 bin/lap-auto-linux --compare-tutorial a.png b.png xx
expect_exit 1 bin/lap-auto-linux --compare-tutorial PRIVATE-FRAME.png b.png en
grep -Fq 'два обычных локальных PNG' stderr
if grep -Fq 'PRIVATE-FRAME' stderr; then exit 1; fi
[[ ! -e home/unexpected-start ]]

expect_exit 0 bin/lap-auto-linux --expedition caravan shard,grain win
grep -Fq 'Локальный стенд' stdout
expect_exit 0 bin/lap-auto-linux --expedition covert 244 243 pending
expect_exit 0 bin/lap-auto-linux --expedition covert compare 244 243/243/17/allowed/other/5/1/fresh/new/ready 243/243/17/4/fresh/receipt:gearstone:20
grep -Fq 'получена квитанция чужой операции #17' stdout
expect_exit 0 bin/lap-auto-linux --expedition covert compare 243 243/243/17/allowed/other/5/1/fresh/new/ready 243/243/17/4/fresh/receipt:gearstone:20
grep -Fq 'Не подтверждено' stdout
! grep -Fq 'получена квитанция' stdout
expect_exit 0 bin/lap-auto-linux --expedition covert rank 244 gearstone,grain 243/243/17/allowed/other/5/1/fresh/new/ready/gearstone:20+grain:10 243/243/19/allowed/other/5/0/fresh/new/ready/gearstone:10+grain:90
grep -Fq 'операция #17' stdout

expect_exit 0 bin/lap-auto-linux --expedition thieves lost 8
expect_exit 0 bin/lap-auto-linux --expedition gather grain:60,timber:35 complete 8
expect_exit 2 bin/lap-auto-linux --expedition invalid

# Exercise the compiled public user flows, not a reconstruction of their logic.
expect_exit 0 bin/lap-auto-linux --event-overlap 0 90 60 120 '?'
grep -Fq 'с +60 до +90 мин от замера (30 мин)' stdout
grep -Fq 'Условия очков не сверены' stdout
expect_exit 0 bin/lap-auto-linux --event-overlap 0 90 90 120 both
grep -Fq 'Общего времени нет' stdout
expect_exit 2 bin/lap-auto-linux --event-overlap '?' 90 60 120 '?'
expect_exit 2 bin/lap-auto-linux --verify-disposable-android "$scratch" "$scratch/home"
grep -Fq '.lap-disposable-boot' stderr
[[ ! -e home/unexpected-start ]]
# SDK-free planner route never starts or acquires a device.
expect_exit 0 bin/lap-auto-linux --planner-only --check-config
grep -Fq 'без Android' stdout
expect_exit 2 bin/lap-auto-linux --planner-only --check-config --start
expect_exit 2 bin/lap-auto-linux --planner-only --check-config --visible
expect_exit 2 bin/lap-auto-linux --planner-only --check-config --avd-name SmokeOnly
expect_exit 2 bin/lap-auto-linux --planner-only --allowed-user-ids 17

expect_exit 0 bin/lap-auto-linux --check-config --config config
expect_exit 0 bin/lap-auto-linux --check-config --visible --config config
expect_exit 2 bin/lap-auto-linux --check-config --start --config config
chmod 644 config
expect_exit 2 bin/lap-auto-linux --check-config --config config
[[ ! -e home/unexpected-start ]]

# Real release checker against synthetic AVD registrations, not guest data.
for id in 1 2; do
    mkdir "Smoke${id}.avd"
    printf 'path=%s/Smoke%s.avd\n' "$scratch" "$id" > "Smoke${id}.ini"
    printf 'fixture=metadata\n' > "Smoke${id}.avd/config.ini"
done
jq -n --arg root "$scratch" '{
  version: 1, budget: {ram_mib:8192,cpu_millicores:5000},
  instances: ([1,2] | map(tostring as $i | {
    id:("p"+$i), avd_name:("Smoke"+$i), writable_avd_dir:($root+"/Smoke"+$i+".avd"),
    memory_mb:3072, cpu_cores:2
  }))
}' > multi.json
expect_exit 0 bin/lap-multi-check --check-multi multi.json --host-ram-mib 16384 --host-logical-cores 8 --host-free-disk-gib 100 --json
jq -e '.instance_count == 2 and .requested_guest_ram_mib == 6144' stdout > /dev/null
expect_exit 3 bin/lap-multi-check --check-multi multi.json --host-ram-mib 4096
echo 'PASS downloaded Linux package: complete hashes, CLI config/privacy gates, two-profile offline checker.'
