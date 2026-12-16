#!/bin/sh
# Pre-seed public/vendor (the TRMNL framework css/js cache) so renders never hit the network. Usage: tools/fetch_vendor.sh [dir] [fonts_root]
set -eu
dir=${1:-public/vendor}; fonts=${2:-$(cd "$(dirname "$dir")" && pwd)/fonts}
mkdir -p "$dir"
curl -fsSL https://trmnl.com/css/latest/plugins.css | sed "s#url(\"/fonts/#url(\"file://$fonts/#g" > "$dir/plugins.css"
curl -fsSL https://trmnl.com/js/latest/plugins.js > "$dir/plugins.js"
