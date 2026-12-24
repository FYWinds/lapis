#!/bin/sh
# Prints the version after the last stable release that HEAD contains.
# Versions are only kept in tags. Usage: next-version.sh patch|minor|major
set -eu
tag=$(git describe --tags --abbrev=0 --match 'v[0-9]*' --exclude '*-*')
IFS=. read -r major minor patch <<EOF
${tag#v}
EOF
case $1 in
  patch) echo "$major.$minor.$((patch + 1))" ;;
  minor) echo "$major.$((minor + 1)).0" ;;
  major) echo "$((major + 1)).0.0" ;;
  *) echo "Unknown increment: $1" >&2; exit 1 ;;
esac
