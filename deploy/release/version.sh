#!/usr/bin/env bash
# Prints the version a release of the quark command is cut from: the workspace version in
# Cargo.toml. Given a tag, it also holds the tag to that version.
#
#   deploy/release/version.sh           # 0.2.0
#   deploy/release/version.sh v0.2.0    # 0.2.0, or an error unless the tag is v0.2.0
set -euo pipefail

fail() {
  # In a workflow the message is an annotation on the run as well.
  if [ "${GITHUB_ACTIONS:-}" = true ]; then
    echo "::error::$*" >&2
  else
    echo "$*" >&2
  fi
  exit 1
}

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
version=$(sed -n '/^\[workspace\.package\]/,/^\[/{s/^version *= *"\([^"]*\)".*/\1/p;}' "$root/Cargo.toml")
if ! [[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$ ]]; then
  fail "The workspace version in Cargo.toml, \"$version\", is not a version like 1.2.3."
fi
if [ $# -gt 0 ] && [ "$1" != "v$version" ]; then
  fail "The tag is $1, but Cargo.toml says the version is $version. Tag v$version, or change the version first."
fi
echo "$version"
