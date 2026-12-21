#!/usr/bin/env bash
# Writes what a release publishes beside its tarballs: SHA256SUMS and latest.json.
#
#   deploy/release/assemble.sh DIR
#
# DIR holds quark-VERSION-TARGET.tar.gz for every target below, VERSION being the workspace
# version in Cargo.toml. latest.json is the feed `quark update` reads to find a newer release
# (crates/quark-cli/src/update.rs):
#
#   {"version": "X.Y.Z", "assets": {"TARGET": {"url": "...", "sha256": "...", "size": 123}}}
#
# The addresses are those of the GitHub Release of vVERSION in the repository Cargo.toml names.
set -euo pipefail

# The targets a release is built for. The release workflow's matrix and the command's own list
# (TARGETS in update.rs) say the same; a test in crates/quark-cli/tests/release.rs holds all
# three together.
targets=(
  aarch64-apple-darwin
  x86_64-apple-darwin
  aarch64-unknown-linux-musl
  x86_64-unknown-linux-musl
)

if [ $# -ne 1 ] || [ ! -d "$1" ]; then
  echo "usage: deploy/release/assemble.sh DIR" >&2
  exit 2
fi
dir=$1
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
version=$("$here/version.sh")
repository=$(sed -n '/^\[workspace\.package\]/,/^\[/{s/^repository *= *"\([^"]*\)".*/\1/p;}' "$here/../../Cargo.toml")
if ! [[ "$repository" =~ ^https://[A-Za-z0-9._/-]+$ ]]; then
  echo "The repository in Cargo.toml, \"$repository\", is not an https address." >&2
  exit 1
fi

sha256() {
  if command -v sha256sum > /dev/null 2>&1; then
    sha256sum "$1" | cut -d ' ' -f 1
  else
    shasum -a 256 "$1" | cut -d ' ' -f 1
  fi
}

sums=""
assets=""
for target in "${targets[@]}"; do
  file="quark-$version-$target.tar.gz"
  if [ ! -s "$dir/$file" ]; then
    echo "$dir/$file is missing or empty: a release has a tarball for every target." >&2
    exit 1
  fi
  sum=$(sha256 "$dir/$file")
  size=$(($(wc -c < "$dir/$file")))
  sums+="$sum  $file"$'\n'
  [ -z "$assets" ] || assets+=","$'\n'
  assets+="    \"$target\": {"$'\n'
  assets+="      \"url\": \"$repository/releases/download/v$version/$file\","$'\n'
  assets+="      \"sha256\": \"$sum\","$'\n'
  assets+="      \"size\": $size"$'\n'
  assets+="    }"
done

printf '%s' "$sums" > "$dir/SHA256SUMS"
printf '{\n  "version": "%s",\n  "assets": {\n%s\n  }\n}\n' "$version" "$assets" > "$dir/latest.json"
