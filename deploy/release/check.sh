#!/usr/bin/env bash
# Checks what a release would publish, from made-up tarballs: the checksums, the feed
# `quark update` reads, and the Homebrew formula. Also that the tap's workflow takes that formula
# and no other, and that the chart names the version being released. Run from anywhere. Needs
# Ruby, which also reads the formula (any Ruby from 2.6 on), and git; uses shellcheck on the
# scripts when it is installed.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."
temp=$(mktemp -d)
trap 'rm -rf "$temp"' EXIT

refused() {
  if "$@" > /dev/null 2>&1; then
    echo "This should have been refused: $*" >&2
    exit 1
  fi
}

if command -v shellcheck > /dev/null 2>&1; then
  shellcheck deploy/release/*.sh deploy/homebrew/*.sh
fi

# The version is the workspace's, and a tag has to be v + that version.
version=$(deploy/release/version.sh)
[ "$(deploy/release/version.sh "v$version")" = "$version" ]
refused deploy/release/version.sh "$version"
refused deploy/release/version.sh "v$version-rc.1"
refused deploy/release/version.sh "v0.0.0"

# The server is released at the same version, and the chart says which server it installs.
chart=$(sed -n 's/^appVersion: *"\{0,1\}\([^"]*\)"\{0,1\} *$/\1/p' deploy/chart/Chart.yaml)
if [ "$chart" != "$version" ]; then
  echo "deploy/chart/Chart.yaml has appVersion \"$chart\", but Cargo.toml says the version is $version." >&2
  exit 1
fi

targets=(aarch64-apple-darwin x86_64-apple-darwin aarch64-unknown-linux-musl x86_64-unknown-linux-musl)
mkdir "$temp/dist"
for target in "${targets[@]}"; do
  printf 'A stand-in for the %s build.\n' "$target" > "$temp/dist/quark-$version-$target.tar.gz"
done

deploy/release/assemble.sh "$temp/dist"
deploy/homebrew/formula.sh "$version" "$temp/dist/SHA256SUMS" > "$temp/quark.rb"
ruby -c "$temp/quark.rb" > /dev/null

# The feed and the checksums describe the tarballs, and the formula installs, on each system,
# the tarball built for it. The formula is loaded with a stand-in for Homebrew's Formula class
# that only notes which url and sha256 are given for which system.
ruby -rjson -rdigest - "$temp/dist" "$version" "$temp/quark.rb" "${targets[@]}" << 'RUBY'
dir, version, formula, *targets = ARGV
file = ->(target) { "quark-#{version}-#{target}.tar.gz" }
sum = ->(target) { Digest::SHA256.file(File.join(dir, file.(target))).hexdigest }
check = ->(what, ok) { abort("check.sh: #{what}") unless ok }

sums = File.readlines(File.join(dir, "SHA256SUMS"), chomp: true)
check.("SHA256SUMS has a line for each tarball, and no other",
       sums.sort == targets.map { |t| "#{sum.(t)}  #{file.(t)}" }.sort)

feed = JSON.parse(File.read(File.join(dir, "latest.json")))
check.("latest.json names the version", feed["version"] == version)
check.("latest.json has an asset for each target, and no other", feed["assets"].keys.sort == targets.sort)
targets.each do |target|
  asset = feed["assets"][target]
  check.("#{target}: only url, sha256 and size", asset.keys.sort == %w[sha256 size url])
  check.("#{target}: the url is the release's", asset["url"].start_with?("https://") &&
         asset["url"].end_with?("/releases/download/v#{version}/#{file.(target)}"))
  check.("#{target}: the sha256 is the tarball's", asset["sha256"] == sum.(target))
  check.("#{target}: the size is the tarball's", asset["size"] == File.size(File.join(dir, file.(target))))
end

# Shared by Formula and the formula's own class, which is where the methods are called.
NOTED = { at: [], given: Hash.new { |hash, key| hash[key] = {} }, version: nil }

class Formula
  class << self
    %i[on_macos on_linux on_arm on_intel].each do |system|
      define_method(system) do |&block|
        NOTED[:at].push(system)
        block.call
        NOTED[:at].pop
      end
    end

    def url(value)
      NOTED[:given][NOTED[:at].dup][:url] = value
    end

    def sha256(value)
      NOTED[:given][NOTED[:at].dup][:sha256] = value
    end

    def version(value = nil)
      NOTED[:version] = value if value
      NOTED[:version]
    end

    # What the check does not look at.
    def desc(*); end

    def homepage(*); end

    def license(*); end

    def test; end
  end
end
load formula

systems = {
  %i[on_macos on_arm] => "aarch64-apple-darwin",
  %i[on_macos on_intel] => "x86_64-apple-darwin",
  %i[on_linux on_arm] => "aarch64-unknown-linux-musl",
  %i[on_linux on_intel] => "x86_64-unknown-linux-musl",
}
check.("the formula is Quark, at this version", Quark.version == version)
check.("the formula covers each system, and no other", NOTED[:given].keys.sort == systems.keys.sort)
systems.each do |system, target|
  given = NOTED[:given][system]
  check.("#{system.join(" ")}: the url is the #{target} tarball",
         given[:url] == feed["assets"][target]["url"])
  check.("#{system.join(" ")}: the sha256 is the #{target} tarball's", given[:sha256] == sum.(target))
end
RUBY

# A release without one of its tarballs, or a formula without one of its checksums, is refused.
mkdir "$temp/short"
cp "$temp/dist/quark-$version-${targets[0]}.tar.gz" "$temp/short/"
refused deploy/release/assemble.sh "$temp/short"
grep -v "${targets[3]}" "$temp/dist/SHA256SUMS" > "$temp/short/SHA256SUMS"
refused deploy/homebrew/formula.sh "$version" "$temp/short/SHA256SUMS"
refused deploy/homebrew/formula.sh "not-a-version" "$temp/dist/SHA256SUMS"

# The tap takes the formula a release publishes. This is its workflow's own script
# (deploy/homebrew/tap/update.yml), run in a scratch tap with a stand-in for the download: a
# curl that hands over the file named in RELEASED, or answers 404 when there is none.
ruby -ryaml -e 'workflow = YAML.load_file(ARGV[0])
puts workflow.dig("jobs", "update", "steps").find { |step| step["run"] }["run"]' \
  deploy/homebrew/tap/update.yml > "$temp/tap.sh"
source=$(ruby -ryaml -e 'puts YAML.load_file(ARGV[0]).dig("env", "SOURCE")' deploy/homebrew/tap/update.yml)
mkdir "$temp/bin" "$temp/runner"
cat > "$temp/bin/curl" << 'CURL'
#!/usr/bin/env bash
while [ $# -gt 0 ]; do
  if [ "$1" = --output ]; then
    out=$2
  fi
  shift
done
if [ -f "$RELEASED" ]; then
  cp "$RELEASED" "$out"
  printf 200
else
  printf 404
fi
CURL
chmod +x "$temp/bin/curl"
git init --quiet --bare "$temp/tap.git"
git clone --quiet "$temp/tap.git" "$temp/tap" 2> /dev/null

# One run of the tap's workflow, with RELEASED as the newest release's quark.rb.
tap() {
  (cd "$temp/tap" && PATH="$temp/bin:$PATH" SOURCE="$source" RELEASED="$1" RUNNER_TEMP="$temp/runner" \
    GITHUB_STEP_SUMMARY="$temp/summary" bash "$temp/tap.sh" > "$temp/tap.log" 2>&1)
}
# What the tap has: how many commits, and what the last one is called.
tap_has() {
  [ "$(git -C "$temp/tap.git" rev-list --count --all)" = "$1" ] &&
    { [ "$1" = 0 ] || [ "$(git -C "$temp/tap.git" log -1 --format=%s)" = "$2" ]; }
}
expect() {
  local what=$1
  shift
  if ! "$@"; then
    echo "check.sh: $what" >&2
    cat "$temp/tap.log" >&2
    exit 1
  fi
}
# The formula of another version, as its release would publish it.
formula_of() {
  sed "s/quark-$version-/quark-$1-/" "$temp/dist/SHA256SUMS" > "$temp/sums-$1"
  deploy/homebrew/formula.sh "$1" "$temp/sums-$1" > "$temp/quark-$1.rb"
}
formula_of 0.0.1
formula_of 999.0.0
formula_of 1000.0.0
formula_of 1001.0.0-rc.1
sed 's|url "https://[^/]*/|url "https://example.com/|' "$temp/quark-1000.0.0.rb" > "$temp/elsewhere.rb"
sed 's|url "https://[^/]*/|url "https://example.com/|' "$temp/quark.rb" > "$temp/moved.rb"
# The same formula without its last line, the `end` of the class: no longer Ruby.
sed '$d' "$temp/quark-1000.0.0.rb" > "$temp/cut-short.rb"

expect "the tap's workflow fails when there is no release yet" tap "$temp/none.rb"
expect "the tap changed with no release to take" tap_has 0
expect "the tap's workflow fails on a release's formula" tap "$temp/quark.rb"
expect "the tap did not take the release's formula" tap_has 1 "quark $version"
expect "the tap's formula is not the release's" cmp -s "$temp/quark.rb" "$temp/tap/Formula/quark.rb"
expect "the tap's workflow fails on the release it already has" tap "$temp/quark.rb"
expect "the tap took the same release twice" tap_has 1 "quark $version"
# A release keeps the addresses it was published with when the repository moves to another owner.
expect "the tap's workflow fails on the release it has, published under another address" tap "$temp/moved.rb"
expect "the tap took the same release from another address" tap_has 1 "quark $version"
expect "the tap's workflow fails on an older release" tap "$temp/quark-0.0.1.rb"
expect "the tap went back to an older release" tap_has 1 "quark $version"
expect "the tap's workflow fails on a newer release" tap "$temp/quark-999.0.0.rb"
expect "the tap did not move to the newer release" tap_has 2 "quark 999.0.0"
refused tap "$temp/elsewhere.rb"
refused tap "$temp/quark-1001.0.0-rc.1.rb"
refused tap "$temp/cut-short.rb"
refused tap "$temp/dist/SHA256SUMS"
expect "the tap took a formula it should have refused" tap_has 2 "quark 999.0.0"

echo "The release of $version would publish a feed and a formula that hold together, and the tap would take it."
