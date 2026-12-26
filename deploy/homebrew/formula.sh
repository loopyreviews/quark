#!/usr/bin/env bash
# Prints the Homebrew formula of a release: quark.rb.in with the version and the SHA-256 of
# each tarball filled in.
#
#   deploy/homebrew/formula.sh VERSION SHA256SUMS > Formula/quark.rb
#
# SHA256SUMS is the file a release publishes (deploy/release/assemble.sh writes it), with a
# line "SUM  quark-VERSION-TARGET.tar.gz" for every tarball the template names. The release
# workflow publishes the result with the release as quark.rb, and the tap fetches it from there
# (deploy/homebrew/tap), which is where `brew install breezyindustries/quark/quark` finds it.
set -euo pipefail

if [ $# -ne 2 ] || [ ! -f "$2" ]; then
  echo "usage: deploy/homebrew/formula.sh VERSION SHA256SUMS" >&2
  exit 2
fi
version=$1
sums=$2
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
if ! [[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$ ]]; then
  echo "\"$version\" is not a version like 1.2.3." >&2
  exit 1
fi
repository=$(sed -n '/^\[workspace\.package\]/,/^\[/{s/^repository *= *"\([^"]*\)".*/\1/p;}' "$here/../../Cargo.toml")
if ! [[ "$repository" =~ ^https://[A-Za-z0-9._/-]+$ ]]; then
  echo "The repository in Cargo.toml, \"$repository\", is not an https address." >&2
  exit 1
fi

formula=$(sed -e "s|@VERSION@|$version|g" -e "s|@REPOSITORY@|$repository|g" "$here/quark.rb.in")
# The template says which tarballs the formula installs: one @SHA256:TARGET@ for each.
targets=$(grep -o '@SHA256:[^@]*@' "$here/quark.rb.in" | sed -e 's/^@SHA256://' -e 's/@$//' | sort -u)
for target in $targets; do
  file="quark-$version-$target.tar.gz"
  sum=$(awk -v file="$file" '$2 == file || $2 == "*" file { print $1 }' "$sums")
  if ! [[ "$sum" =~ ^[0-9a-f]{64}$ ]]; then
    echo "$sums has no SHA-256 for $file." >&2
    exit 1
  fi
  formula=${formula//@SHA256:$target@/$sum}
done
if grep -q '@[A-Z0-9_]*[:@]' <<< "$formula"; then
  echo "The formula still has a placeholder nothing filled in:" >&2
  grep -n '@[A-Z0-9_]*[:@]' <<< "$formula" >&2
  exit 1
fi
printf '%s\n' "$formula"
