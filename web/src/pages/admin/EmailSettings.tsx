// The Email card on the admin settings page: how the server sends email, and a test.
//
// Once email is on, every field saves itself and the secret is never shown again: its field is
// empty and says "Saved", and typing a new one replaces it. Turning email on, or moving it to
// another provider, needs several fields at once (and a secret), so that alone is a draft with
// one button. When the server's environment configures email the card shows it, read-only.
import { useState } from "react";
import { ApiError } from "../../api/client.ts";
import { deleteMailSettings, getMailSettings, putMailSettings, testMail } from "../../api/endpoints.ts";
import { SES_REGIONS, type MailSettings, type SetMailSettings, type SmtpSecurity } from "../../api/types.ts";
import { useResource } from "../../lib/resource.ts";
import { accessKeyIdError, mailFromError, mailHostError, mailPortError, secretAccessKeyError } from "../../lib/validation.ts";
import { useMe } from "../../session.tsx";
import { AutoPicker, AutoTextField, saveError, useSaveQueue } from "../../ui/AutoSave.tsx";
import { Button } from "../../ui/controls.tsx";
import { PasswordField, Picker, TextField, type PickerOption } from "../../ui/fields.tsx";
import { Icon } from "../../ui/icons/Icon.tsx";
import { Modal } from "../../ui/overlay.tsx";
import { Bone, Card, ErrorLine, ErrorState, Section, SettingRow, Settings } from "../../ui/page.tsx";
import { afterPress } from "../../ui/form.ts";

type Choice = "off" | "ses" | "smtp";

/** Amazon's orange reads on both themes. */
const AWS_ORANGE = "#ff9900";

const PROVIDERS: PickerOption<Choice>[] = [
  { value: "off", title: "Off", desc: "Links are passed on by hand", icon: "ban" },
  { value: "ses", title: "Amazon SES", desc: "Through its SMTP interface", icon: "brand-aws", iconColor: AWS_ORANGE },
  { value: "smtp", title: "SMTP", desc: "Any mail server", icon: "mail" },
];

const REGION_NAMES: Record<string, string> = {
  "us-east-1": "N. Virginia",
  "us-east-2": "Ohio",
  "us-west-1": "N. California",
  "us-west-2": "Oregon",
  "ca-central-1": "Canada",
  "eu-west-1": "Ireland",
  "eu-west-2": "London",
  "eu-west-3": "Paris",
  "eu-central-1": "Frankfurt",
  "eu-north-1": "Stockholm",
  "eu-south-1": "Milan",
  "ap-south-1": "Mumbai",
  "ap-northeast-1": "Tokyo",
  "ap-northeast-2": "Seoul",
  "ap-northeast-3": "Osaka",
  "ap-southeast-1": "Singapore",
  "ap-southeast-2": "Sydney",
  "sa-east-1": "São Paulo",
  "me-south-1": "Bahrain",
  "af-south-1": "Cape Town",
  "il-central-1": "Tel Aviv",
  "us-gov-west-1": "GovCloud (US-West)",
};

const REGIONS: PickerOption<string>[] = SES_REGIONS.map((r) => ({ value: r, title: r, desc: REGION_NAMES[r], icon: "world" }));

const SES_PORTS: PickerOption<"465" | "587">[] = [
  { value: "465", title: "465", desc: "TLS", icon: "lock" },
  { value: "587", title: "587", desc: "STARTTLS", icon: "lock-open" },
];

const SECURITY: PickerOption<SmtpSecurity>[] = [
  { value: "starttls", title: "STARTTLS", desc: "Required, usually on 587", icon: "lock-open" },
  { value: "tls", title: "TLS", desc: "From the first byte, usually on 465", icon: "lock" },
  { value: "none", title: "None", desc: "Only for a relay on a trusted network", icon: "alert-triangle" },
];

/** Every field of the card as text, for either provider. */
interface Draft {
  from: string;
  region: string;
  access_key_id: string;
  ses_port: "465" | "587";
  secret: string;
  host: string;
  port: string;
  security: SmtpSecurity;
  username: string;
}

function draftOf(m: MailSettings | null): Draft {
  return {
    from: m?.from ?? "",
    region: m?.ses?.region ?? "eu-west-1",
    access_key_id: m?.ses?.access_key_id ?? "",
    ses_port: m?.ses?.port === 587 ? "587" : "465",
    secret: "",
    host: m?.smtp?.host ?? "",
    port: String(m?.smtp?.port ?? 587),
    security: m?.smtp?.security ?? "starttls",
    username: m?.smtp?.username ?? "",
  };
}

/** The request that saves `d` for `provider`. The secret goes only when one was typed. */
function request(provider: "ses" | "smtp", d: Draft): SetMailSettings {
  if (provider === "ses") {
    return {
      provider,
      from: d.from.trim(),
      region: d.region,
      access_key_id: d.access_key_id.trim(),
      port: Number(d.ses_port),
      ...(d.secret.trim() ? { secret_access_key: d.secret.trim() } : {}),
    };
  }
  return {
    provider,
    from: d.from.trim(),
    host: d.host.trim().toLowerCase(),
    port: Number(d.port.trim()),
    security: d.security,
    username: d.username.trim(),
    ...(d.secret ? { password: d.secret } : {}),
  };
}

/** The first error of a draft, field by field, with the server's rules. */
function draftErrors(provider: "ses" | "smtp", d: Draft, keepsSecret: boolean): Partial<Record<keyof Draft, string>> {
  const e: Partial<Record<keyof Draft, string>> = {};
  const from = mailFromError(d.from);
  if (from) {
    e.from = from;
  }
  if (provider === "ses") {
    const key = accessKeyIdError(d.access_key_id);
    if (key) {
      e.access_key_id = key;
    }
    const secret = d.secret.trim() ? secretAccessKeyError(d.secret) : keepsSecret ? null : "Enter the IAM user's secret access key.";
    if (secret) {
      e.secret = secret;
    }
  } else {
    const host = mailHostError(d.host);
    if (host) {
      e.host = host;
    }
    const port = mailPortError(d.port);
    if (port) {
      e.port = port;
    }
    if (d.username.trim().length > 256) {
      e.username = "Use a username of at most 256 characters.";
    }
    if (d.secret.length > 512) {
      e.secret = "Use a password of at most 512 characters.";
    }
  }
  return e;
}

/** Puts a server's violations next to their fields. */
function violationsOf(e: unknown): Partial<Record<keyof Draft, string>> {
  const out: Partial<Record<keyof Draft, string>> = {};
  if (e instanceof ApiError) {
    for (const v of e.violations) {
      const key = ({ secret_access_key: "secret", password: "secret" } as Record<string, keyof Draft>)[v.field] ?? (v.field as keyof Draft);
      out[key] ??= v.message;
    }
  }
  return out;
}

/** Sends a test to the admin's own address; the outcome shows on the button, the reply under it. */
function SendTest({ to }: { to?: string }) {
  const [state, setState] = useState<"idle" | "busy" | "sent" | "failed">("idle");
  const [reply, setReply] = useState<string | null>(null);
  return (
    <SettingRow name="Test" why={to ? `Sends to ${to}.` : "Add an email address to your account first."}>
      <span className="setting-inline">
        <Button
          size="chip"
          tone={state === "failed" ? "danger" : "secondary"}
          icon={state === "sent" ? "check" : state === "failed" ? "alert-triangle" : "send"}
          className={state === "sent" ? "btn-done" : ""}
          busy={state === "busy"}
          disabled={!to}
          aria-live="polite"
          onClick={async () => {
            setState("busy");
            setReply(null);
            try {
              await testMail();
              setState("sent");
              window.setTimeout(() => setState((s) => (s === "sent" ? "idle" : s)), 2500);
            } catch (e) {
              setState("failed");
              setReply(saveError(e));
            }
          }}
        >
          {state === "sent" ? "Sent" : state === "failed" ? "Failed" : "Send test"}
        </Button>
      </span>
      {reply ? (
        <span className="field-error mail-reply" role="alert">
          {reply}
        </span>
      ) : null}
    </SettingRow>
  );
}

/** What the server's environment set: plain values, nothing to change. */
function FromEnvironment({ m, to }: { m: MailSettings; to?: string }) {
  const provider = m.provider === "ses" ? PROVIDERS[1] : m.provider === "smtp" ? PROVIDERS[2] : null;
  return (
    <Settings>
      <SettingRow name="Provider" why="Set by the server's environment.">
        <span className="setting-value provider-value">
          <Icon name={provider?.icon ?? "folder"} size={14} className={m.provider === "ses" ? "aws-mark" : undefined} />
          {m.provider === "file" ? "Files" : (provider?.title ?? m.via)}
        </span>
      </SettingRow>
      {m.provider === "file" && m.via ? (
        <SettingRow name="Directory">
          <span className="setting-value mono">{m.via.replace(/^files in /, "")}</span>
        </SettingRow>
      ) : null}
      <SettingRow name="From">
        <span className="setting-value">{m.from}</span>
      </SettingRow>
      {m.ses ? (
        <>
          <SettingRow name="Region">
            <span className="setting-value mono">{m.ses.region}</span>
          </SettingRow>
          <SettingRow name="Access key ID">
            <span className="setting-value mono">{m.ses.access_key_id}</span>
          </SettingRow>
        </>
      ) : null}
      {m.smtp ? (
        <SettingRow name="Server">
          <span className="setting-value mono">
            {m.smtp.host}:{m.smtp.port}
          </span>
        </SettingRow>
      ) : null}
      <SendTest to={to} />
    </Settings>
  );
}

function EmailCard({ initial }: { initial: MailSettings }) {
  const me = useMe();
  const queue = useSaveQueue();
  const [m, setM] = useState<MailSettings>(initial);
  const saved: Choice = m.source === "off" ? "off" : m.provider === "smtp" ? "smtp" : "ses";
  const [choice, setChoice] = useState<Choice>(saved);
  const [draft, setDraft] = useState<Draft>(() => draftOf(initial));
  const [shown, setShown] = useState<Partial<Record<keyof Draft, boolean>>>({});
  const [serverErrors, setServerErrors] = useState<Partial<Record<keyof Draft, string>>>({});
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<unknown>(null);
  const [confirmOff, setConfirmOff] = useState(false);

  if (m.source === "environment") {
    return (
      <Card>
        <FromEnvironment m={m} to={me.user.email} />
      </Card>
    );
  }

  const isDraft = choice !== "off" && choice !== saved;

  /** Saves one change to the settings as they are now. */
  const saveField = (patch: Partial<Draft>) =>
    queue(async () => {
      const base = { ...draftOf(m), ...patch };
      const next = await putMailSettings(request(saved as "ses" | "smtp", base));
      setM(next);
      setDraft(draftOf(next));
    });

  const pick = (c: Choice) => {
    setError(null);
    setServerErrors({});
    if (c === "off") {
      if (saved === "off") {
        setChoice("off");
      } else {
        setConfirmOff(true);
      }
      return;
    }
    setChoice(c);
    setShown({});
    setDraft({ ...draftOf(c === saved ? m : null), from: draft.from || m.from || "" });
  };

  const fromServer = Object.fromEntries(Object.entries(serverErrors).filter(([, v]) => v)) as Partial<Record<keyof Draft, string>>;
  const errors = isDraft ? { ...draftErrors(choice as "ses" | "smtp", draft, false), ...fromServer } : {};
  const errorOf = (k: keyof Draft) => (isDraft && (shown[k] || draft[k] !== draftOf(null)[k]) ? (errors[k] ?? null) : null);
  const draftField = (k: keyof Draft) => ({
    value: draft[k],
    onChange: (v: string) => {
      setDraft((d) => ({ ...d, [k]: v }));
      setServerErrors((e) => ({ ...e, [k]: undefined }));
    },
    onBlur: () => void afterPress(() => setShown((s) => ({ ...s, [k]: true }))),
    error: errorOf(k),
  });
  const valid = isDraft && Object.values(errors).every((x) => !x);

  const turnOn = async () => {
    setShown({ from: true, access_key_id: true, secret: true, host: true, port: true, username: true });
    if (!valid) {
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const next = await putMailSettings(request(choice as "ses" | "smtp", draft));
      setM(next);
      setDraft(draftOf(next));
      setChoice(next.provider === "smtp" ? "smtp" : "ses");
    } catch (e) {
      setServerErrors(violationsOf(e));
      setError(e instanceof ApiError && e.violations.length ? null : e);
    } finally {
      setBusy(false);
    }
  };

  const providerRow = (
    <SettingRow name="Provider" why={saved === "off" && choice === "off" ? "Invites and resets give links to pass on by hand." : undefined}>
      <Picker label="Provider" value={choice} options={PROVIDERS} onChange={pick} menuWidth={300} align="end" />
    </SettingRow>
  );

  const fields =
    choice === "off" ? null : isDraft ? (
      <>
        <SettingRow name="From" why="May carry a name.">
          <TextField aria-label="From" placeholder="Quark <noreply@example.com>" autoComplete="off" {...draftField("from")} />
        </SettingRow>
        {choice === "ses" ? (
          <>
            <SettingRow name="Region" why="Of the verified identity.">
              <Picker label="Region" value={draft.region} options={REGIONS} searchable onChange={(v) => setDraft((d) => ({ ...d, region: v }))} align="end" />
            </SettingRow>
            <SettingRow name="Access key ID">
              <TextField aria-label="Access key ID" mono placeholder="AKIAIOSFODNN7EXAMPLE" autoComplete="off" {...draftField("access_key_id")} />
            </SettingRow>
            <SettingRow name="Secret access key">
              <PasswordField aria-label="Secret access key" mono autoComplete="new-password" {...draftField("secret")} />
            </SettingRow>
            <SettingRow name="Port">
              <Picker label="Port" value={draft.ses_port} options={SES_PORTS} onChange={(v) => setDraft((d) => ({ ...d, ses_port: v }))} align="end" />
            </SettingRow>
          </>
        ) : (
          <>
            <SettingRow name="Host">
              <TextField aria-label="Host" mono placeholder="smtp.example.com" autoComplete="off" {...draftField("host")} />
            </SettingRow>
            <SettingRow name="Port">
              <TextField aria-label="Port" inputMode="numeric" {...draftField("port")} />
            </SettingRow>
            <SettingRow name="Security">
              <Picker label="Security" value={draft.security} options={SECURITY} onChange={(v) => setDraft((d) => ({ ...d, security: v }))} align="end" menuWidth={320} />
            </SettingRow>
            <SettingRow name="Username">
              <TextField aria-label="Username" mono placeholder="Optional" autoComplete="off" {...draftField("username")} />
            </SettingRow>
            <SettingRow name="Password">
              <PasswordField aria-label="Password" placeholder="Optional" autoComplete="new-password" {...draftField("secret")} />
            </SettingRow>
          </>
        )}
      </>
    ) : (
      <>
        <SettingRow name="From" why="May carry a name.">
          <AutoTextField label="From" value={m.from ?? ""} validate={mailFromError} save={(v) => saveField({ from: v })} />
        </SettingRow>
        {saved === "ses" && m.ses ? (
          <>
            <SettingRow name="Region" why="Of the verified identity.">
              <AutoPicker label="Region" value={m.ses.region} options={REGIONS} save={(region) => saveField({ region })} />
            </SettingRow>
            <SettingRow name="Access key ID">
              <AutoTextField label="Access key ID" mono value={m.ses.access_key_id} validate={accessKeyIdError} save={(v) => saveField({ access_key_id: v })} />
            </SettingRow>
            <SettingRow name="Secret access key">
              <AutoTextField
                label="Secret access key"
                mono
                secret
                value=""
                placeholder={m.has_secret ? "Saved" : "None"}
                validate={(v) => (v.trim() ? secretAccessKeyError(v) : null)}
                save={(v) => saveField({ secret: v })}
              />
            </SettingRow>
            <SettingRow name="Port">
              <AutoPicker label="Port" value={m.ses.port === 587 ? "587" : "465"} options={SES_PORTS} save={(v) => saveField({ ses_port: v })} />
            </SettingRow>
          </>
        ) : null}
        {saved === "smtp" && m.smtp ? (
          <>
            <SettingRow name="Host">
              <AutoTextField label="Host" mono value={m.smtp.host} validate={mailHostError} save={(v) => saveField({ host: v })} />
            </SettingRow>
            <SettingRow name="Port">
              <AutoTextField label="Port" inputMode="numeric" value={String(m.smtp.port)} validate={mailPortError} save={(v) => saveField({ port: v })} />
            </SettingRow>
            <SettingRow name="Security">
              <AutoPicker label="Security" value={m.smtp.security} options={SECURITY} menuWidth={320} save={(security) => saveField({ security })} />
            </SettingRow>
            <SettingRow name="Username">
              <AutoTextField label="Username" mono value={m.smtp.username} placeholder="None" save={(v) => saveField({ username: v })} />
            </SettingRow>
            <SettingRow name="Password">
              <AutoTextField
                label="Password"
                secret
                value=""
                placeholder={m.has_secret ? "Saved" : "None"}
                validate={(v) => (v.length > 512 ? "Use a password of at most 512 characters." : null)}
                save={(v) => saveField({ secret: v })}
              />
            </SettingRow>
          </>
        ) : null}
      </>
    );

  return (
    <Card>
      <Settings>
        {providerRow}
        {fields}
        {!isDraft && saved !== "off" ? <SendTest to={me.user.email} /> : null}
      </Settings>
      {isDraft ? (
        <div className="card-pad card-rule card-actions">
          <ErrorLine error={error} />
          <Button
            size="chip"
            onClick={() => {
              setChoice(saved);
              setDraft(draftOf(m));
              setServerErrors({});
              setError(null);
            }}
            disabled={busy}
          >
            Cancel
          </Button>
          <Button size="chip" tone="primary" busy={busy} disabled={!valid} onClick={() => void turnOn()}>
            {saved === "off" ? "Turn on" : "Switch"}
          </Button>
        </div>
      ) : null}
      <Modal
        open={confirmOff}
        onClose={() => !busy && setConfirmOff(false)}
        title="Turn email off?"
        line="The saved settings and secret are forgotten. Invites and resets then give links to pass on by hand."
        locked={busy}
        footer={
          <>
            <Button size="pill" block disabled={busy} onClick={() => setConfirmOff(false)}>
              Cancel
            </Button>
            <Button
              tone="danger"
              size="pill"
              block
              busy={busy}
              onClick={async () => {
                setBusy(true);
                setError(null);
                try {
                  await deleteMailSettings();
                  const next = await getMailSettings();
                  setM(next);
                  setChoice("off");
                  setDraft(draftOf(next));
                  setConfirmOff(false);
                } catch (e) {
                  setError(e);
                } finally {
                  setBusy(false);
                }
              }}
            >
              Turn off
            </Button>
          </>
        }
      >
        {error ? <ErrorLine error={error} /> : undefined}
      </Modal>
    </Card>
  );
}

export function EmailSettings() {
  const mail = useResource((signal) => getMailSettings({ signal }), []);
  return (
    <Section title="Email">
      {mail.error ? (
        <ErrorState error={mail.error} onRetry={() => void mail.reload()} />
      ) : !mail.data ? (
        <Card pad>
          <Bone w="100%" h={58} />
        </Card>
      ) : (
        <EmailCard key={`${mail.data.source}-${mail.data.provider ?? ""}`} initial={mail.data} />
      )}
    </Section>
  );
}

