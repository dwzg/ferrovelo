#!/bin/sh
# Rebuilds the bitmap fonts from Roboto Condensed Bold (Apache License 2.0,
# see LICENSE-Roboto.txt). On Fedora the font is in google-roboto-condensed-fonts.
set -eu
cd "$(dirname "$0")"
FONT=${FONT:-/usr/share/fonts/google-roboto/RobotoCondensed-Bold.ttf}
gen() { cargo run -q --release -p ferrovelo-fontgen -- --font "$FONT" "$@"; }
gen --size 300 --chars digits --out hero.fvf    # the one big value
gen --size 140 --chars digits --out big.fvf     # data fields
gen --size 96 --chars ascii --out medium.fvf    # drawer numbers, short words
gen --size 54 --chars latin --out text.fvf      # street and rider names
gen --size 42 --chars latin --out label.fvf     # labels and units
