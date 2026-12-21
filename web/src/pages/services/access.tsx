// Who may open a service or a control: the people picked from the directory, or the secret that
// holds a shared password (picked, or made in place). The password is typed once and never shown.
import { getDirectory } from "../../api/endpoints.ts";
import { listSecrets } from "../../api/resource-endpoints.ts";
import { useResource } from "../../lib/resource.ts";
import { PersonChips } from "../../ui/blocks.tsx";
import { PasswordField, Picker, TextField } from "../../ui/fields.tsx";
import type { FieldBinding } from "../../ui/form.ts";
import { ErrorLine } from "../../ui/page.tsx";

/** The secret picker's value for "make a new one here". Never a valid secret name. */
export const NEW_SECRET = "\u0000new";

export function PeopleField({ chosen, onChange, owner }: { chosen: string[]; onChange: (v: string[]) => void; owner: string }) {
  const people = useResource((signal) => getDirectory({ signal }), []);
  const others = (people.data ?? []).filter((p) => p.username !== owner && !chosen.includes(p.username));
  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
      <span className="soft" style={{ fontSize: 12.5 }}>
        {chosen.length ? "Only you and these people can open it." : "Anyone with an account here can open it. Add people to allow only them."}
      </span>
      {chosen.length ? <PersonChips people={chosen} onRemove={(u) => onChange(chosen.filter((x) => x !== u))} /> : null}
      {people.error ? (
        <ErrorLine error={people.error} />
      ) : others.length ? (
        <div>
          <Picker
            compact
            searchable
            label="Add a person"
            value={"" as string}
            onChange={(u) => u && onChange([...chosen, u])}
            options={[{ value: "", title: "Add a person" }, ...others.map((p) => ({ value: p.username, title: p.display_name || p.username, desc: p.username }))]}
          />
        </div>
      ) : null}
    </div>
  );
}

export function SecretField({ secret, name, value }: { secret: FieldBinding<string>; name: FieldBinding<string>; value: FieldBinding<string> }) {
  const secrets = useResource((signal) => listSecrets({ signal }), []);
  const options = [
    ...(secrets.data ?? []).map((s) => ({ value: s.name, title: s.name, icon: "key" as const })),
    { value: NEW_SECRET, title: "New secret", desc: "Set the password here; it is stored encrypted.", icon: "plus" as const },
  ];
  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
      <Picker
        label="Secret with the password"
        showLabel
        value={secret.value}
        onChange={secret.onChange}
        options={secret.value ? options : [{ value: "", title: secrets.loading ? "Loading secrets" : "Pick a secret" }, ...options]}
        error={secret.error}
      />
      {secrets.error ? <ErrorLine error={secrets.error} /> : null}
      {secret.value === NEW_SECRET ? (
        <div className="grid-2">
          <TextField label="Secret name" mono placeholder="demo-password" {...name} />
          <PasswordField label="Password" autoComplete="new-password" {...value} hint="Typed once, here. Nobody can read it back." />
        </div>
      ) : null}
    </div>
  );
}
