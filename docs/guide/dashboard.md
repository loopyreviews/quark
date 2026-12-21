# The dashboard

Every Quark server serves a dashboard at its own address: the same jobs, services, images and
numbers as the command, for people who would rather look than type. It updates as things change,
so a page never needs reloading.

## Overview

The first page shows your compute units this week and this month against your limits, your
running and waiting work, your services, and how full the cluster is.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../images/screens/overview-dark.webp">
  <img alt="The overview: compute units against limits, running work, services and the cluster" src="../images/screens/overview-light.webp">
</picture>

The sidebar groups every page:

| group | pages |
|---|---|
| Workloads | Overview, [Jobs](jobs.md), [Queue](queue.md), [Services](services.md), [Pipelines](pipelines.md), [Controls](controls.md) |
| Resources | [Images](images.md), [Secrets and Volumes](volumes-and-secrets.md), [Dashboards](dashboards.md), [Integrations](domains.md#integrations) |
| Cluster | Nodes, [Usage](compute-units.md) |
| Admin | [People, Settings and the Audit log](administration.md), for admins |

On a phone the sidebar folds into the menu at the top right.

## Search and keys

**⌘K** (Ctrl K elsewhere) opens the command palette: every page, the common actions, and a search
of your jobs by name.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../images/screens/palette-dark.webp">
  <img alt="The command palette, searching jobs" src="../images/screens/palette-light.webp">
</picture>

| keys | does |
|---|---|
| `⌘K` / `Ctrl K` | The command palette: pages, actions and job search. |
| `/` | Focus the page's search field, or open the palette. |
| `g` then `o` `j` `q` `s` `p` `i` `d` `n` `u` | Go to Overview, Jobs, Queue, Services, Pipelines, Images, Dashboards, Nodes, Usage. |
| `g` then `a` | Your account. |
| `c` | New job. |
| `n` / `N`, `/`, `End` in a log | Next or previous match, search, back to the newest line. |

## Your account

**Account**, in the menu under your picture, shows who you are and what your role allows, lets you
change your password, and holds your API tokens. A token is what the command, scripts and
`docker login` use: make one there for a script or CI, with the scopes it needs and an expiry.
Its secret is shown once, when it is made. `quark token list` shows your tokens and
`quark token delete` revokes one.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../images/screens/account-dark.webp">
  <img alt="The Account page: who you are and your limits, your email address and your password" src="../images/screens/account-light.webp">
</picture>

Your picture is set there too: choose a file, drag and zoom it under the circle, save. It shows
wherever you do: the people list, the queue, your jobs and services, the audit log. From the
command line, give a PNG, JPEG or WebP file of at most 512 KiB, already square:

```sh
quark user avatar set ./me.png
quark user avatar remove --yes
```

On a server that sends email, your address is there as well. **Change** asks for your password
and mails a link to the new address: the change takes effect when you follow it, within 30
minutes, and the old address is told. If you forget your password, **Forgot password?** on the
sign-in page mails a link to your confirmed address. It works for an hour, and using it signs
you out everywhere else.

The theme follows your system until you pick one with the sun or moon in the top bar. These docs
use the same choice.

## Read next

- [Quickstart](getting-started.md), [jobs](jobs.md)
- `quark token --help`
