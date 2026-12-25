#!/usr/bin/env bash
# Brings an installed AshlarOS up to date without a USB stick or an ISO, for versions whose
# Settings app cannot do it yet:
#   curl -fsSL https://raw.githubusercontent.com/wilsonsamiano/ashlar-os/main/update.sh | sudo bash
set -euo pipefail

main() {
    local branch="${1:-main}" tmp
    tmp="$(mktemp -d)"
    trap 'rm -rf "'"$tmp"'"' EXIT
    curl -fsSL "https://raw.githubusercontent.com/wilsonsamiano/ashlar-os/$branch/archiso-profile/airootfs/usr/local/sbin/ashlar-self-update" \
        -o "$tmp/ashlar-self-update"
    ASHLAR_BRANCH="$branch" bash "$tmp/ashlar-self-update"
}

main "$@"
