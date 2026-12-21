# Examples

Working examples to copy. Each one builds and runs on its own; replace `ada` with your username
(`quark whoami --json | jq -r .user.username`) in the image names.

| Example | What it shows |
|---|---|
| [training-pipeline](training-pipeline/) | A training pipeline at high priority: prepare, train (checkpoints, resumes, pushes metrics), evaluate; a dashboard; a status page; a password-protected control page to stop, start and restart it. |
| [service](service/) | A small HTTP service: temporary for an hour, then the same service persistent and public behind a password. |
| [sweep](sweep/) | Four trainings with different settings that wait for one preparation job, ordered by priority in the queue. |

Every command in these files is checked against the real `quark` command, and every manifest
and spec against Quark's own types, by `cargo test -p quark-cli --test docs`.

The [user guide](../docs/guide/README.md) explains the ideas; `quark explain` lists the topics
the command can explain by itself.
