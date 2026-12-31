#!/usr/bin/env bash
# Draws the small pictures of the boot animation (needs rsvg-convert and the font Inter).
# What moves them is archiso-profile/airootfs/usr/share/plymouth/themes/ashlar/ashlar.script.
set -euo pipefail
to="$(dirname "$0")/../archiso-profile/airootfs/usr/share/plymouth/themes/ashlar"

# picture <name> <width> <height> <viewBox>, with the drawing on the input
picture() {
    { printf '<svg xmlns="http://www.w3.org/2000/svg" viewBox="%s">' "$4"; cat; printf '</svg>'; } |
        rsvg-convert -w "$2" -h "$3" -o "$to/$1.png"
}

# The four stones of the emblem, 4 dots for each unit of ashlar-logo.svg, with half a unit around them
stone() {
    local name=$1 x=$2 y=$3 w=$4 h=$5 color=$6
    picture "$name" $(((w + 1) * 4)) $(((h + 1) * 4)) "$x.5 $y.5 $((w + 1)) $((h + 1))" <<SVG
<defs><clipPath id="c"><rect x="$((x + 1))" y="$((y + 1))" width="$w" height="$h" rx="2.200"/></clipPath></defs>
<g clip-path="url(#c)"><rect x="$x" y="$y" width="60" height="60" fill="$color"/>
<rect x="$x" y="$((y + 1))" width="60" height="1.800" fill="#fff" fill-opacity="0.45"/>
<rect x="$x" y="$((y + h - 1)).200" width="60" height="1.800" fill="#000" fill-opacity="0.22"/></g>
SVG
}
stone stone-1 25 25 34 28 "#F4EFE6"
stone stone-2 63 25 18 28 "#CDBEAB"
stone stone-3 25 57 16 24 "#B6A68F"
stone stone-4 45 57 36 24 "#E7DCCE"

picture wordmark 200 52 "0 0 200 52" <<'SVG'
<text x="102" y="38" text-anchor="middle" font-family="Inter" font-size="34" font-weight="500" letter-spacing="4" fill="#ece6da">Ashlar</text>
SVG
# The light that runs along, the same as in every window that waits (wait-bar in theme/controls.css): three times
picture light 504 8 "0 0 504 8" <<'SVG'
<defs><linearGradient id="l" gradientUnits="userSpaceOnUse" x1="0" y1="0" x2="168" y2="0" spreadMethod="repeat">
<stop offset="0" stop-color="#58b4c4" stop-opacity="0"/><stop offset="0.45" stop-color="#58b4c4"/><stop offset="0.5" stop-color="#fff"/>
<stop offset="0.55" stop-color="#58b4c4"/><stop offset="1" stop-color="#58b4c4" stop-opacity="0"/></linearGradient></defs>
<rect width="504" height="8" fill="url(#l)"/>
SVG
picture track 256 12 "0 0 256 12" <<'SVG'
<rect x="0.500" y="0.500" width="255" height="11" rx="5.500" fill="#fff" fill-opacity="0.10" stroke="#fff" stroke-opacity="0.30"/>
SVG
picture dot 10 10 "0 0 10 10" <<'SVG'
<circle cx="5" cy="5" r="4.200" fill="#d6e8f5"/>
SVG
