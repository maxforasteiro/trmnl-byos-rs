#!/bin/sh
# Rebuilds ../static/{app.js,app.css,auth.js,auth.css}. Needs `npm ci` once.
cd "$(dirname "$0")" && ./node_modules/.bin/esbuild js/app.js js/auth.js --bundle --minify --outdir=../static --external:/assets/* --legal-comments=none
