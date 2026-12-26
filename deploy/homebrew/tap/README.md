# homebrew-quark

The Homebrew tap of [`quark`](https://github.com/breezyindustries/quark), the command for a Quark
cluster.

```sh
brew install breezyindustries/quark/quark
```

Installed this way, `quark` keeps itself up to date through Homebrew: it looks for a newer
release once a day, and `quark update` looks now.

`Formula/quark.rb` is written by each release of quark, and this repository's
[workflow](.github/workflows/update.yml) fetches it every hour. A change made to it here is lost
with the next release: change `deploy/homebrew/quark.rb.in` in quark's repository.
