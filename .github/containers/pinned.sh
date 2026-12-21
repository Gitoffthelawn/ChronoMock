#!/bin/sh
# Prints the image the Dockerfile beside this script pins for a stage: sh pinned.sh <stage>. Fails
# rather than print an image without its digest, so a workflow never runs one by its tag alone.

set -eu
stage=${1:?usage: pinned.sh <stage>}
case $stage in
    *[!a-z0-9-]*) echo "pinned: '$stage' is no stage name (a-z, 0-9 and -)" >&2; exit 1 ;;
    *) ;; # a stage name, looked for below
esac
file="$(dirname "$0")/Dockerfile"
image=$(sed -n "s/^FROM \([^ ]*@sha256:[0-9a-f]\{64\}\) AS $stage\$/\1/p" "$file")
if [ -z "$image" ] || [ "$(printf '%s\n' "$image" | wc -l)" -ne 1 ]; then
    echo "pinned: $file has no single FROM line that pins the stage $stage by digest" >&2
    exit 1
fi
printf '%s\n' "$image"
