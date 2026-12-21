// The kit's blocks for the resource pages (ui/blocks.tsx), in every state, for the kit page.
import { useState } from "react";
import { ApiError } from "../api/client.ts";
import { AnnotatedCode, Chain, ChoiceList, Notice, PartOff, PersonChips, ValueLine, ValueLines, type Choice } from "../ui/blocks.tsx";
import { Button, CopyButton, StatePill } from "../ui/controls.tsx";
import { TextField } from "../ui/fields.tsx";
import { Icon } from "../ui/icons/Icon.tsx";
import { Card, Row, Rows, Section } from "../ui/page.tsx";

const OFF = new ApiError(501, {
  code: "not_configured",
  message: "This server does not offer control pages.",
  hint: "Whoever runs it switches them on in its configuration.",
});

const MANIFEST = `pipeline: moons
jobs:
  - name: train
    image: ada/moons:1
    resources: { cpu: "64", memory: 2Gi }
services:
  - name: status
    image: ada/status:1
    port: 8080`;

type Exposure = "private" | "quark" | "password" | "open";

export function ResourceBlocks() {
  const [choice, setChoice] = useState<Exposure>("quark");
  const [people, setPeople] = useState(["grace", "linus"]);
  const options: Choice<Exposure>[] = [
    { value: "private", icon: "lock", title: "Private", desc: "Only people signed in to Quark, at its private address." },
    { value: "quark", icon: "lock-access", title: "Public, behind Quark sign-in", desc: "People sign in with their Quark account first." },
    { value: "password", icon: "password", title: "Public, behind a password", desc: "One shared password, kept in a secret." },
    { value: "open", icon: "world", title: "Public and open", desc: "Anyone with the link.", disabled: "Your role can't publish open services." },
  ];
  return (
    <>
      <Section title="A part that is off">
        <div className="grid-2 is-top">
          <Card>
            <PartOff title="Control pages are off" error={OFF} />
          </Card>
          <Card>
            <PartOff compact title="Integrations are off" error={null} />
          </Card>
        </div>
      </Section>
      <Section title="One clear choice">
        <Card pad>
          <ChoiceList label="Who can open it" value={choice} options={options} onChange={setChoice}>
            {choice === "quark" ? (
              <PersonChips people={people} onRemove={(u) => setPeople((p) => p.filter((x) => x !== u))} />
            ) : choice === "password" ? (
              <TextField label="Secret" mono value="demo-password" onChange={() => undefined} />
            ) : null}
          </ChoiceList>
        </Card>
      </Section>
      <Section title="Notices">
        <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
          <Notice>Your role uses the domains above. An admin can allow you to connect your own.</Notice>
          <Notice tone="wait" action={<Button size="chip">Services</Button>}>
            You have 5 services, the most your role allows.
          </Notice>
        </div>
      </Section>
      <Section title="Values on their own line">
        <Card pad>
          <ValueLines>
            <ValueLine icon="lock" actions={<CopyButton text="https://notebook-ada.internal.example.com" size="chip" />}>
              https://notebook-ada.internal.example.com
            </ValueLine>
            <ValueLine icon="world-www" actions={<CopyButton text="https://a-very-long-service-name-for-wrapping-ada.example.com" size="chip" />}>
              https://a-very-long-service-name-for-wrapping-ada.example.com
            </ValueLine>
          </ValueLines>
        </Card>
      </Section>
      <Section title="A chain of stages">
        <Card>
          <Chain
            label="Jobs in order"
            stages={[
              {
                key: "1",
                dot: "var(--ok-dot)",
                items: (
                  <Rows>
                    <Row name="prepare" sub="j-4k2x9a · 2 CPU · 4 GiB" end={<StatePill tone="ok" label="Succeeded" />} />
                  </Rows>
                ),
              },
              {
                key: "2",
                dot: "var(--info-dot)",
                items: (
                  <Rows>
                    <Row name="run-lr-001" sub="j-7q1m2b" end={<StatePill tone="info" label="Running" live />} />
                    <Row name="run-lr-003" sub="j-9z8y7c" end={<StatePill tone="info" label="Running" live />} />
                  </Rows>
                ),
              },
              {
                key: "3",
                dot: "var(--wait-dot)",
                items: (
                  <Rows>
                    <Row name="summarize" sub="j-2n3p4d" end={<StatePill tone="wait" label="Queued" />} />
                  </Rows>
                ),
              },
            ]}
          />
        </Card>
      </Section>
      <Section title="Code with notes on its lines">
        <AnnotatedCode
          label="A manifest with problems"
          code={MANIFEST}
          notes={[
            { line: 5, message: "Your limit is 16 CPU per worker." },
            { line: 7, message: "status needs resources: cpu and memory.", tone: "warn" },
          ]}
        />
      </Section>
      <Section title="Row icons and links">
        <Card clip>
          <Rows>
            <Row
              lead={
                <span className="row-icon">
                  <Icon name="key" size={15} />
                </span>
              }
              name={<span className="mono">hf-token</span>}
              sub={
                <>
                  Used by{" "}
                  <a className="link" href="#kit">
                    model-api
                  </a>{" "}
                  · set 12 days ago
                </>
              }
            />
          </Rows>
        </Card>
      </Section>
    </>
  );
}
