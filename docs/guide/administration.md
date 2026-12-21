# Administration

For admins: setting up Quark, the people who use it, their limits, the nodes, and public access.

## First setup

A new server has no users. Its setup token is printed in the server's log at first start (the
Helm chart also keeps it in the `quark-setup` secret). Create the first admin with the token and
a password in files, so neither lands in your shell history:

```sh
quark auth setup --server https://quark.example.com --username ada \
    --setup-token-file ./setup-token --password-file ./admin.password
```

## People

```sh
quark user create grace --email grace@example.com --role member   # prints an invite link, valid 7 days
quark user invite grace                                           # a new link; also resets a password
quark user invite grace --no-email                                # the link only, even with email on
quark user update grace --role admin
quark user disable linus --yes                                    # signs out, stops their work
quark user enable linus
```

Roles: `admin` can do everything; `member` runs work within limits; `viewer` reads.

An admin can remove anyone's profile picture: on the person's page, or
`quark user avatar remove --user grace --yes`.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../images/screens/people-dark.webp">
  <img alt="The people page: everyone, their role, and what they used this week" src="../images/screens/people-light.webp">
</picture>

## Email

With email on, Quark mails the links an admin would otherwise pass on by hand: invites, links to
reset a forgotten password (from "Forgot password?" on the sign-in page), and links that confirm
a new address. `quark user create` and `quark user invite` then say whether the email was sent,
failed (with the mail server's answer) or was not sent, and print the link either way;
`--no-email` keeps it to the link.

Turn it on in the dashboard under Settings, Email, or from the CLI. Either way the secret is
sealed under the master key and never shown again. Send yourself a test before relying on it:

```sh
quark settings email set ses --from 'Quark <noreply@example.com>' --region eu-west-1 \
    --access-key-id AKIAIOSFODNN7EXAMPLE --secret-file ./ses-secret-access-key
quark settings email test        # to your own address; prints the mail server's answer
quark settings email off --yes
```

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../images/screens/email-dark.webp">
  <img alt="The email settings: the provider, the address email comes from, and a test" src="../images/screens/email-light.webp">
</picture>

Any other mail server works with `quark settings email set smtp --host smtp.example.com` and its
username and password. When the server's environment configures email (`QUARK_MAIL_*`, see
[configuration](../configuration.md#email)), these settings are read-only.

A reset link goes only to a confirmed address. An address is confirmed when an admin sets it, or
when its owner follows the link Quark mails to it. Addresses from before email was on stay
unconfirmed until one of those happens; the person's own Account page offers to confirm theirs.

### Amazon SES

Quark sends through SES's SMTP interface, with a key of an IAM user that may do nothing else.

1. In the SES console, in the region you will send from, create an identity for your domain
   (`example.com`) and add the DKIM records it lists to your DNS. Wait until it is verified.
   A new account is in the SES sandbox and can only send to verified addresses until you ask
   AWS for production access.
2. In IAM, create a user without console access, with only this inline policy, using your
   region, account ID and domain:

   ```json fragment
   {
     "Version": "2012-10-17",
     "Statement": [{
       "Effect": "Allow",
       "Action": "ses:SendRawEmail",
       "Resource": "arn:aws:ses:eu-west-1:111122223333:identity/example.com"
     }]
   }
   ```

3. Create an access key for that user. Give Quark the region, the access key ID and the secret
   access key, as above, and delete the file afterwards. Quark derives SES's SMTP password from
   the secret key itself; do not use the SES console's separate SMTP credentials.
4. Send a test. The cluster must reach `email-smtp.<region>.amazonaws.com` on port 465 (or 587
   with `--port 587`).

## Limits

Each role has a default policy; any user can carry overrides of single fields.

```sh
quark user policy get grace
quark user policy set grace --cu-weekly 1000 --max-gpu 2 --dry-run
quark user policy set grace --cu-weekly 1000 --max-gpu 2
quark user policy set grace --allow public-services
quark user policy set grace --allow native-runtime    # runs as a node's own user; see Jobs, Use a GPU
quark user policy set grace --inherit cu-weekly       # back to the role's default
```

Defaults for members: up to 8 cores, 16Gi and 1 GPU per worker, 8 workers, 24 hours per job,
priority up to `high`, 4 running jobs, 5 services, 500 CU a week and 1500 a month, 20Gi of
images, and no public services. `quark explain policy` lists every field.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../images/screens/person-dark.webp">
  <img alt="One person's page: their role, limits, overrides and usage" src="../images/screens/person-light.webp">
</picture>

## Compute units and the queue

```sh
quark settings get
quark settings set cu.gpu=12 --dry-run          # a GPU-hour worth 12 CU instead of 10
quark settings set roles.member.cu_weekly=800
quark settings set queue.preemption=true        # urgent jobs may stop preemptible ones
```

See [compute units](compute-units.md) for how the weights turn into rates.

## Nodes

```sh
quark node list
quark node set worker-2 --pool gpu                          # pools: a policy can limit who uses them
quark node set worker-1 --reserve-cpu 2 --reserve-memory 4Gi
quark node set worker-3 --schedulable false                 # drain: running work stays
quark usage --nodes
quark usage --users
```

The reserve is what Quark keeps back on a node for the machine itself and for anything else
running there (1 core and 2Gi by default).

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../images/screens/nodes-dark.webp">
  <img alt="The nodes page: each node's pool, architecture and how full it is" src="../images/screens/nodes-light.webp">
</picture>

## Public services

A service is published on `<service>-<owner>.<domain>`, under a domain you connect. There are
two ways to connect one.

**Let Quark keep a Cloudflare tunnel.** Create a Cloudflare API token with **Account >
Cloudflare Tunnel > Edit**, **Zone > DNS > Edit** and **Zone > Zone > Read** for the zone, save
it to a file, and connect the zone for everyone:

```sh
quark integration cloudflare add --name main --account-id 0123abcd --zone example.com \
    --domain apps.example.com --platform --token-file ./cf.token
quark integration check int-4kz7n2qf8m
```

Quark makes the tunnel, one wildcard DNS record for the domain and the tunnel's routes, and
runs the tunnel's connector in the cluster.

**Bring a route you made yourself.** If you would rather not give Quark an API token, make the
route once by hand: a tunnel (or any proxy) that sends every name under the domain to Quark's
public gateway, and a wildcard DNS record for it. Then tell Quark the domain. With the tunnel's
token, Quark runs the connector for you; without it, you run it:

```sh
quark integration domain add --name main --domain apps.example.com --platform \
    --tunnel-token-file ./tunnel.token
quark integration check int-4kz7n2qf8m
```

`check` asks for a name under the domain from inside the cluster and expects Quark's own
gateway to answer, so it tells you when the wildcard record or the route is missing.

Delete the token file afterwards; Quark keeps a token encrypted and never shows it again.
Members also need the `public_services` permission to publish a service.

## Audit and housekeeping

```sh
quark audit --actor grace --since 2026-12-01T00:00:00Z
quark registry status
quark registry gc
```

## Read next

- `quark user --help`, `quark settings set --help`, `quark node set --help`
- `quark explain policy` (roles, permissions, limits and settings)
- `quark explain email` (invites, password resets and the email settings)
