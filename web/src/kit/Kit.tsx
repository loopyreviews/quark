// The kit page (`/kit`, development builds only): every component in every state, on one page, in
// whichever theme is on. It is how a change to the kit is checked by eye, and the screenshots in
// the report are taken from it. app.tsx imports it lazily behind `import.meta.env.DEV`, so a
// production build never contains it.
import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { ApiError } from "../api/client.ts";
import { cu } from "../lib/format.ts";
import { Logo, Mark } from "../shell/Brand.tsx";
import { useTitle } from "../shell/frame.tsx";
import { BlockMap, type MapLane } from "../ui/blockmap.tsx";
import { BarChart, TimeSeries } from "../ui/charts.tsx";
import { CodeBlock } from "../ui/CodeBlock.tsx";
import { CommandPalette, type Command } from "../ui/CommandPalette.tsx";
import { Avatar, Badge, Button, Chips, CopyButton, Dot, IconButton, Kbd, MonoPill, Spinner, StatePill } from "../ui/controls.tsx";
import { CheckRow, PasswordField, Picker, SearchField, Segmented, Switch, TextArea, TextField } from "../ui/fields.tsx";
import { useForm } from "../ui/form.ts";
import { Icon } from "../ui/icons/Icon.tsx";
import { LogViewer } from "../ui/LogViewer.tsx";
import { Meter } from "../ui/Meter.tsx";
import { Menu, MenuHeading, MenuOption, MenuRow, MenuSeparator, Modal, Submenu, Tooltip, useMenu, useToast } from "../ui/overlay.tsx";
import { Card, EmptyState, ErrorLine, ErrorState, Kv, Page, PageHeader, Row, Rows, RowsSkeleton, Section, SettingRow, Settings, Stat, Stats, StatsSkeleton } from "../ui/page.tsx";
import { Elapsed, RelativeTime } from "../ui/RelativeTime.tsx";
import { StepActions, Steps } from "../ui/steps.tsx";
import { ResourceBlocks } from "./ResourceKit.tsx";
import { KitPart2 } from "./KitPart2.tsx";

/** A generated flat picture for the kit: a disc on a colour. */
const FLAT_PICTURE =
  "data:image/svg+xml," +
  encodeURIComponent('<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 8 8"><rect width="8" height="8" fill="#2f6f5e"/><circle cx="4" cy="4" r="2.2" fill="#e9c46a"/></svg>');

function Block({ title, children }: { title: string; children: ReactNode }) {
  return (
    <Section title={title}>
      <Card pad>
        <div style={{ display: "flex", flexDirection: "column", gap: 16 }}>{children}</div>
      </Card>
    </Section>
  );
}

function Line({ label, children }: { label?: string; children: ReactNode }) {
  return (
    <div style={{ display: "flex", flexWrap: "wrap", alignItems: "center", gap: 8 }}>
      {label ? <span className="soft" style={{ width: 110, fontSize: 12.5 }}>{label}</span> : null}
      {children}
    </div>
  );
}

const SWATCHES = [
  ["--ground", "Ground"],
  ["--pane", "Pane"],
  ["--card", "Card"],
  ["--ink", "Ink"],
  ["--ink-soft", "Ink soft"],
  ["--ink-faint", "Ink faint"],
  ["--night", "Night"],
  ["--select", "Select"],
  ["--green", "Green"],
  ["--red", "Red"],
  ["--orange", "Orange"],
  ["--yellow", "Yellow"],
  ["--violet", "Violet"],
  ["--series-1", "Series 1"],
  ["--series-2", "Series 2"],
  ["--series-3", "Series 3"],
  ["--series-4", "Series 4"],
  ["--series-5", "Series 5"],
  ["--series-6", "Series 6"],
  ["--series-7", "Series 7"],
];

const ESC = "\x1b";
function sampleLog(n: number, from = 0): string[] {
  const out: string[] = [];
  for (let i = from; i < from + n; i++) {
    const t = new Date(Date.UTC(2026, 11, 20, 9, 0, 0) + i * 1500).toISOString();
    if (i === 0) {
      out.push(`${t} ${ESC}[2mquark${ESC}[0m starting ${ESC}[1mtrain-resnet${ESC}[0m on gpu-a`);
    } else if (i % 53 === 0) {
      out.push(`${t} ${ESC}[33mWARN${ESC}[0m shard ${i % 48} read slower than expected; retrying with a larger buffer`);
    } else if (i % 89 === 0) {
      out.push(`${t} ${ESC}[31mERROR${ESC}[0m worker 3 lost its connection to the parameter server; reconnecting`);
    } else if (i % 31 === 0) {
      out.push(`${t} ${ESC}[36mcheckpoint${ESC}[0m wrote /checkpoints/step-${i * 25}.pt (1.8 GB)`);
    } else {
      out.push(`${t} step ${String(i * 25).padStart(6)}  loss ${ESC}[1m${(2.4 * Math.exp(-i / 300) + 0.2).toFixed(4)}${ESC}[0m  acc ${Math.min(0.99, 0.4 + i / 1500).toFixed(3)}  ${ESC}[2m${120 + (i % 17)} samples/s${ESC}[0m`);
    }
  }
  return out;
}

function Buttons() {
  return (
    <Block title="Buttons">
      <Line label="Row">
        <Button tone="primary" icon="plus">
          New job
        </Button>
        <Button icon="refresh">Retry</Button>
        <Button tone="danger" icon="trash">
          Delete
        </Button>
        <Button tone="primary" busy>
          Saving
        </Button>
        <Button disabled>Disabled</Button>
        <CopyButton text="qk_example" />
      </Line>
      <Line label="Pill">
        <Button tone="primary" size="pill">
          Sign in
        </Button>
        <Button size="pill">Cancel</Button>
        <Button tone="danger" size="pill">
          Revoke token
        </Button>
      </Line>
      <Line label="Chip">
        <Button tone="primary" size="chip" icon="plus">
          New token
        </Button>
        <Button size="chip">All jobs</Button>
        <Button tone="danger" size="chip">
          Revoke
        </Button>
      </Line>
      <Line label="Icon">
        <IconButton icon="dots" label="More actions" />
        <IconButton icon="moon" label="Dark mode" />
        <IconButton icon="copy" label="Copy" small />
      </Line>
    </Block>
  );
}

/** The brand: the lockup and the star, in the colour of the text around them on any ground. */
function Brand() {
  return (
    <Block title="Brand">
      <Line label="Logo">
        <Logo height={24} />
        <Logo height={32} />
      </Line>
      <Line label="Star">
        <Mark size={12} />
        <Mark size={16} />
        <Mark size={20} />
        <Mark size={24} />
        <Mark size={32} />
        <Mark size={48} />
      </Line>
    </Block>
  );
}

function Marks() {
  return (
    <Block title="Badges and marks">
      <Line label="Badges">
        <Badge tone="red">URGENT</Badge>
        <Badge tone="orange">HIGH</Badge>
        <Badge tone="grey">NORMAL</Badge>
        <Badge tone="grey">LOW</Badge>
        <Badge tone="yellow">P2</Badge>
        <Badge tone="green" icon="check">
          FREE
        </Badge>
        <Badge tone="violet">BETA</Badge>
        <Badge tone="red" icon="shield">
          ADMIN
        </Badge>
      </Line>
      <Line label="States">
        <StatePill tone="info" label="Running" live />
        <StatePill tone="wait" label="Queued" />
        <StatePill tone="ok" label="Succeeded" />
        <StatePill tone="err" label="Failed" />
        <StatePill tone="idle" label="Cancelled" />
        <StatePill tone="idle" label="On hold" icon="hand-stop" />
      </Line>
      <Line label="Chips">
        <Chips items={["read", "write", "registry", "admin", "metrics"]} />
        <MonoPill>src/train.py:58</MonoPill>
        <Kbd>⌘K</Kbd>
        <Kbd>g</Kbd>
        <Dot tone="ok" />
        <Dot tone="wait" />
        <Dot tone="err" />
      </Line>
      <Line label="People">
        <Avatar name="Ada" seed="ada" />
        <Avatar name="Grace" seed="grace" />
        <Avatar name="Linus" seed="linus" />
        <Avatar name="Tomás" seed="tomas" size={34} />
        <Avatar name="Grace" seed="grace" src={FLAT_PICTURE} size={34} />
        {/* A picture that fails to load keeps the initials. */}
        <Avatar name="Linus" seed="linus" src="/kit-missing-picture.png" size={34} />
        <Spinner />
        <Tooltip label="The exact time, on hover and keyboard focus.">
          <span className="mono-pill" tabIndex={0}>
            Hover me
          </span>
        </Tooltip>
      </Line>
    </Block>
  );
}

function Fields() {
  const [a, setA] = useState("train-resnet");
  const [b, setB] = useState("Train ResNet");
  const [c, setC] = useState("");
  const [d, setD] = useState("16Gi");
  const [q, setQ] = useState("");
  const [p, setP] = useState("normal");
  const [pool, setPool] = useState("gpu");
  const [seg, setSeg] = useState("active");
  const [seg2, setSeg2] = useState("week");
  const [on, setOn] = useState(true);
  const [check, setCheck] = useState(true);
  const [check2, setCheck2] = useState(false);
  return (
    <Block title="Inputs">
      <div className="grid-2">
        <TextField label="Name" value={a} onChange={setA} mark="saved" />
        <TextField label="Display name" value={b} onChange={setB} error="Use lowercase letters, numbers and hyphens." />
        <TextField label="Image" value={c} onChange={setC} mono placeholder="registry.example.com/ada/trainer:1.4" hint="From Quark's registry or any you can pull." />
        <TextField label="Memory" value={d} onChange={setD} mono suffix="per worker" mark="saving" />
        <PasswordField
          label="Password"
          value="correct-horse-battery"
          onChange={() => undefined}
          action={
            <a className="field-link" href="#kit">
              Forgot password?
            </a>
          }
        />
        <TextField label="Disabled" value="Your role can't use GPUs." onChange={() => undefined} disabled />
      </div>
      <TextArea label="Environment" value={"EPOCHS=20\nDATA_DIR=/data"} onChange={() => undefined} mono rows={2} />
      <Line label="Search">
        <SearchField value={q} onChange={setQ} label="Filter by name" shortcut="/" />
      </Line>
      <Line label="Pickers">
        <div style={{ width: 280 }}>
          <Picker
            label="Priority"
            value={p}
            onChange={setP}
            options={[
              { value: "low", title: "Low", icon: "arrow-down" },
              { value: "normal", title: "Normal", icon: "list" },
              { value: "high", title: "High", icon: "arrow-up" },
              { value: "urgent", title: "Urgent", icon: "alarm" },
            ]}
          />
        </div>
        <Picker
          compact
          searchable
          label="Pool"
          value={pool}
          onChange={setPool}
          options={["", "gpu", "cpu", "highmem", "arm64", "spot", "inference"].map((x) => ({ value: x, title: x || "All pools", icon: x ? "server" : "stack-2" }))}
        />
        <div style={{ width: 220 }}>
          <Picker label="Expires" value="30d" onChange={() => undefined} options={[{ value: "30d", title: "30 days" }]} error="Pick when it expires." />
        </div>
      </Line>
      <Line label="Switches">
        <Segmented
          label="Which jobs"
          value={seg}
          onChange={setSeg}
          options={[
            { value: "active", label: "Active", count: 4 },
            { value: "finished", label: "Finished" },
            { value: "all", label: "All" },
          ]}
        />
        <Segmented
          quiet
          label="Window"
          value={seg2}
          onChange={setSeg2}
          options={[
            { value: "week", label: "Week", icon: "clock" },
            { value: "month", label: "Month", icon: "history" },
          ]}
        />
        <Switch checked={on} onChange={setOn} label="Everyone" />
        <Switch checked={false} onChange={() => undefined} label="Off" />
        <Switch checked onChange={() => undefined} label="Disabled" disabled />
      </Line>
      <Line label="Checks">
        <CheckRow checked={check} onChange={setCheck} title="Read" desc="See jobs, services, logs and usage." />
        <CheckRow checked={check2} onChange={setCheck2} title="Write" desc="Submit, change and cancel work." />
        <CheckRow checked={false} onChange={() => undefined} title="Admin" desc="Only for admins." disabled />
      </Line>
    </Block>
  );
}

function Overlays() {
  const menu = useMenu();
  const toast = useToast();
  const [confirm, setConfirm] = useState(false);
  const [result, setResult] = useState(false);
  const [palette, setPalette] = useState(false);
  const commands: Command[] = useMemo(
    () => [
      { id: "a", group: "Go to", title: "Jobs", icon: "list-details", shortcut: ["g", "j"], run: () => undefined },
      { id: "b", group: "Go to", title: "Queue", icon: "stack-2", shortcut: ["g", "q"], run: () => undefined },
      { id: "c", group: "Actions", title: "New job", icon: "plus", shortcut: ["c"], run: () => undefined },
      { id: "d", group: "Actions", title: "Dark mode", icon: "moon", run: () => undefined },
    ],
    [],
  );
  return (
    <Block title="Menus, dialogs and toasts">
      <Line>
        <Button ref={menu.anchor} icon="dots" onClick={menu.toggle} aria-haspopup="menu" aria-expanded={menu.open}>
          Open menu
        </Button>
        <Menu anchor={menu.anchor} open={menu.open} onClose={menu.close} label="Example menu" width={240}>
          <MenuHeading>train-resnet</MenuHeading>
          <Submenu icon="flag" label="Priority" width={180}>
            <MenuOption icon="arrow-up" title="High" selected onSelect={menu.close} />
            <MenuOption icon="list" title="Normal" onSelect={menu.close} />
          </Submenu>
          <MenuRow icon="player-pause" label="Hold" onSelect={menu.close} />
          <MenuRow icon="copy" label="Copy ID" detail={<span className="handle">j-4k2x9a</span>} onSelect={menu.close} />
          <MenuSeparator />
          <MenuRow icon="ban" label="Cancel" danger onSelect={menu.close} />
        </Menu>
        <Button onClick={() => setConfirm(true)}>Confirm dialog</Button>
        <Button onClick={() => setResult(true)}>Result dialog</Button>
        <Button onClick={() => toast({ message: "Priority changed to high." })}>Toast</Button>
        <Button onClick={() => toast({ kind: "error", message: "The job wasn't cancelled. Try again.", action: { label: "Retry", onClick: () => undefined } })}>Error toast</Button>
        <Button icon="command" onClick={() => setPalette(true)}>
          Palette
        </Button>
      </Line>
      <Modal
        open={confirm}
        onClose={() => setConfirm(false)}
        title="Cancel train-resnet?"
        line="Its pods are stopped now. The units it used so far still count."
        footer={
          <>
            <Button size="pill" block onClick={() => setConfirm(false)}>
              Keep it
            </Button>
            <Button tone="danger" size="pill" block onClick={() => setConfirm(false)}>
              Cancel job
            </Button>
          </>
        }
      />
      <Modal
        open={result}
        onClose={() => setResult(false)}
        srTitle="Token created"
        width={460}
        footer={
          <Button tone="primary" size="pill" block onClick={() => setResult(false)}>
            Done
          </Button>
        }
      >
        <div style={{ display: "flex", flexDirection: "column", gap: 16 }}>
          <div className="result-head">
            <span className="result-pic">
              <Icon name="key" size={20} />
              <span className="result-check">
                <Icon name="check" size={10} stroke={3} />
              </span>
            </span>
            <div>
              <h2 className="result-title">Token created</h2>
              <p className="result-line">Copy it now. You won't see it again.</p>
            </div>
          </div>
          <div className="secret-row">
            <span className="secret-text">qk_8Hq2vLk3mN0pXr7tYc4aBd9eFg1hJs6</span>
            <CopyButton text="qk_8Hq2vLk3mN0pXr7tYc4aBd9eFg1hJs6" tone="primary" />
          </div>
        </div>
      </Modal>
      <CommandPalette open={palette} onClose={() => setPalette(false)} commands={commands} />
    </Block>
  );
}

function Lists() {
  return (
    <>
      <Section title="Rows">
        <Card clip>
          <Rows label="Example rows">
            <Row
              href="/kit"
              lead={<Avatar name="Ada" seed="ada" size={22} />}
              name="train-resnet"
              line={<Badge tone="orange">HIGH</Badge>}
              sub={
                <>
                  <span className="handle">j-4k2x9a</span> · ada · 2 × 16 cores · 128 GiB · 4 GPUs
                </>
              }
              end={
                <>
                  <span className="row-figure">3h 2m · 128 CU/h</span>
                  <StatePill tone="info" label="Running" live />
                </>
              }
            />
            <Row
              href="/kit"
              mine
              lead={<Avatar name="Grace" seed="grace" size={22} />}
              name={
                <>
                  <span className="soft">2. </span>eval-long-context
                </>
              }
              line={<span className="chip">Over limit</span>}
              sub="j-9p1c0d · grace · 8 cores · 16 GiB · 1 GPU · submitted 41m ago"
              end={<StatePill tone="wait" label="Queued" />}
            />
            <Row name="laptop-cli" line={<MonoPill>qk_ad10x7…</MonoPill>} sub="Created 30d ago · used 2h ago" end={<Button tone="danger" size="chip">Revoke</Button>} />
          </Rows>
        </Card>
      </Section>
      <Section title="Table">
        <Card clip>
          <div className="table-scroll">
            <table className="table">
              <thead>
                <tr>
                  <th>Node</th>
                  <th>Pool</th>
                  <th className="is-num is-sorted">CPU</th>
                  <th className="is-num">Memory</th>
                  <th className="is-num">Rate</th>
                </tr>
              </thead>
              <tbody>
                {[
                  ["gpu-a", "gpu", "38 / 62", "288 / 504 GiB", "64 CU/h"],
                  ["gpu-b", "gpu", "16 / 62", "128 / 504 GiB", "40 CU/h"],
                  ["cpu-1", "cpu", "8 / 30", "16 / 120 GiB", "8 CU/h"],
                ].map((r) => (
                  <tr key={r[0]} className="is-link">
                    <td className="mono">{r[0]}</td>
                    <td>{r[1]}</td>
                    <td className="is-num">{r[2]}</td>
                    <td className="is-num">{r[3]}</td>
                    <td className="is-num">{r[4]}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </Card>
      </Section>
      <Section title="Settings rows">
        <Card>
          <Settings>
            <SettingRow name="Time limit" why="It stops after this long, like 30m or 6h.">
              <TextField aria-label="Time limit" value="6h" onChange={() => undefined} mono />
            </SettingRow>
            <SettingRow name="Memory" why="Per worker, like 16Gi or 512Mi.">
              <TextField aria-label="Memory" value="16" onChange={() => undefined} mono error="Memory needs a unit, like 16Gi or 512Mi." />
            </SettingRow>
            <SettingRow name="Backfill" why="Small jobs may start ahead of a large one that waits, if they can't delay it." inline>
              <Switch checked onChange={() => undefined} label="Backfill" />
            </SettingRow>
          </Settings>
        </Card>
      </Section>
      <div className="grid-2">
        <Card pad>
          <Kv
            items={[
              ["ID", <span className="mono">j-4k2x9a</span>],
              ["Owner", "ada"],
              ["Resources", "2 × 16 cores · 128 GiB · 4 GPUs"],
              ["Exit code", <MonoPill>2</MonoPill>],
            ]}
          />
        </Card>
        <Card>
          <Stats count={2}>
            <Stat label="Running" value={4} />
            <Stat label="Burning now" value="186 CU/h" />
          </Stats>
        </Card>
      </div>
    </>
  );
}

function States() {
  return (
    <div className="grid-2">
      <Card>
        <EmptyState icon="terminal-2" title="Nothing running" line="Submit a job here or with quark run, and it shows up while it waits and runs." action={<Button tone="primary" icon="plus">New job</Button>} />
      </Card>
      <Card>
        <ErrorState error={new ApiError(503, { code: "unavailable", message: "Quark did not answer. It may be restarting.", hint: "Wait a moment, then try again.", retryable: true })} onRetry={() => undefined} />
      </Card>
      <Card>
        <RowsSkeleton rows={3} />
      </Card>
      <Card>
        <StatsSkeleton count={3} />
      </Card>
    </div>
  );
}

function Meters() {
  return (
    <Block title="Meters">
      <div className="grid-2">
        <Meter label="This week" aside="Resets in 3d" figure={<>1,284<span className="soft"> of 2,000 CU</span></>} segments={[{ label: "Used", value: 1284, color: "var(--ink)" }, { label: "Reserved", value: 210, color: "var(--series-3)" }]} limit={2000} format={(n) => `${cu(n)} CU`} legend />
        <Meter label="This week" aside="Resets in 3d" figure={<>463<span className="soft"> of 500 CU</span></>} segments={[{ label: "Used", value: 431, color: "var(--ink)" }, { label: "Reserved", value: 32, color: "var(--series-3)" }]} limit={500} format={(n) => `${cu(n)} CU`} legend />
        <Meter label="This month" aside="Resets in 11d" figure={<>1,544<span className="soft"> of 1,500 CU</span></>} segments={[{ label: "Used", value: 1544, color: "var(--red)" }, { label: "Reserved", value: 0, color: "var(--series-3)" }]} limit={1500} format={(n) => `${cu(n)} CU`} legend />
        <Meter label="This month" figure={<>3,920<span className="soft"> CU, no limit</span></>} segments={[{ label: "Used", value: 3920, color: "var(--ink)" }]} scale={5000} format={(n) => `${cu(n)} CU`} />
      </div>
      <div className="grid-3">
        <Meter compact label="CPU" aside="62 of 220 cores" segments={[{ label: "Allocated", value: 62, color: "var(--series-1)" }]} limit={220} />
        <Meter compact label="Memory" aside="448 of 1,392 GiB" segments={[{ label: "Allocated", value: 448, color: "var(--series-1)" }]} limit={1392} />
        <Meter compact label="GPUs" aside="13 of 16" segments={[{ label: "Allocated", value: 13, color: "var(--series-1)" }]} limit={16} />
      </div>
    </Block>
  );
}

const KIT_BLOCKS: { lane: string; name: string; gib: number }[] = [
  { lane: "gpu-a", name: "datasets", gib: 500 },
  { lane: "gpu-a", name: "tokenizer-cache", gib: 60 },
  { lane: "cpu-3", name: "scratch", gib: 20 },
  { lane: "cpu-3", name: "run-logs", gib: 8 },
  { lane: "Not placed", name: "checkpoints", gib: 200 },
];

/** Lanes of blocks to pick from, each as wide as what it holds: here, volumes by node. */
function BlockMapDemo() {
  const [picked, setPicked] = useState<ReadonlySet<string>>(new Set(["scratch"]));
  // What is picked on one node holds the other node's blocks, as a job runs where its volumes live.
  const home = KIT_BLOCKS.find((b) => picked.has(b.name) && b.lane !== "Not placed")?.lane;
  const lanes: MapLane[] = [...new Set(KIT_BLOCKS.map((b) => b.lane))].map((lane) => ({
    key: lane,
    label: lane,
    blocks: KIT_BLOCKS.filter((b) => b.lane === lane).map((b) => ({
      key: b.name,
      label: b.name,
      figure: `${b.gib} GiB`,
      weight: b.gib,
      selected: picked.has(b.name),
      off: home && b.lane !== home && b.lane !== "Not placed" && !picked.has(b.name) ? `It lives on ${b.lane}.` : undefined,
      hint: `${b.name} · ${b.gib} GiB`,
    })),
  }));
  return (
    <Block title="Block map">
      <BlockMap
        lanes={lanes}
        label="Example volumes"
        onToggle={(key) =>
          setPicked((p) => {
            const next = new Set(p);
            if (!next.delete(key)) {
              next.add(key);
            }
            return next;
          })
        }
      />
    </Block>
  );
}

function Charts() {
  const start = Date.UTC(2026, 11, 7);
  const days = 14;
  const wave = (k: number, amp: number) => Array.from({ length: days }, (_, i) => Math.round((amp * (1 + 0.45 * Math.sin(i / 1.6 + k)) + (i % 7 >= 5 ? -amp * 0.5 : 0)) * 10) / 10);
  const fmtDay = (ms: number) => new Date(ms).toLocaleDateString("en-US", { month: "short", day: "numeric" });
  return (
    <Block title="Charts">
      <TimeSeries
        title="Units per day"
        series={[
          { key: "ada", label: "ada", color: "var(--series-1)", values: wave(0, 160) },
          { key: "grace", label: "grace", color: "var(--series-2)", values: wave(2, 60) },
          { key: "linus", label: "linus", color: "var(--series-3)", values: wave(4, 50) },
        ]}
        start={start}
        step={86_400}
        format={(v) => cu(v)}
        formatTime={fmtDay}
      />
      <div className="grid-2">
        <BarChart title="Units per day" bars={wave(1, 80).map((v, i) => ({ key: String(i), label: fmtDay(start + i * 86_400_000).replace(/^\w+ /, ""), value: v }))} format={(v) => cu(v)} />
        <BarChart title="Units per day" bars={[]} format={(v) => cu(v)} empty="You haven't used any units in the last 14 days." />
      </div>
    </Block>
  );
}

function Logs() {
  const [lines, setLines] = useState(() => sampleLog(2400));
  const [live, setLive] = useState(false);
  const n = useRef(2400);
  useEffect(() => {
    if (!live) {
      return;
    }
    const t = window.setInterval(() => {
      setLines((l) => [...l, ...sampleLog(3, n.current)]);
      n.current += 3;
    }, 500);
    return () => window.clearInterval(t);
  }, [live]);
  return (
    <Section title="Log viewer" action={<Button size="chip" icon={live ? "player-pause" : "player-play"} onClick={() => setLive((v) => !v)}>{live ? "Stop" : "Stream"}</Button>}>
      <LogViewer
        name="train-resnet"
        lines={lines}
        height={340}
        status={
          live ? (
            <>
              <span className="state-dot is-following" /> Following
            </>
          ) : null
        }
      />
      <LogViewer name="queued-job" lines={[]} height={90} empty="It hasn't started, so there is nothing to read yet." />
    </Section>
  );
}

function Code() {
  return (
    <div className="grid-2">
      <CodeBlock lang="json" code={JSON.stringify({ name: "train-resnet", image: "registry.example.com/ada/trainer:1.4", resources: { cpu: "16", memory: "128Gi", gpu: 4 }, workers: 2, preemptible: false, after: null }, null, 2)} />
      <CodeBlock lang="shell" code={"$ quark login\n$ quark run --gpu 1 --memory 16Gi registry.example.com/ada/trainer:1.4 -- python train.py"} />
    </div>
  );
}

function Times() {
  const now = Date.now();
  return (
    <Block title="Times">
      <Line label="Ago">
        <RelativeTime at={new Date(now - 20_000).toISOString()} />
        <RelativeTime at={new Date(now - 5 * 60_000).toISOString()} />
        <RelativeTime at={new Date(now - 3 * 3_600_000).toISOString()} />
        <RelativeTime at={new Date(now - 4 * 86_400_000).toISOString()} />
      </Line>
      <Line label="Until">
        <RelativeTime at={new Date(now + 4 * 60_000).toISOString()} kind="until" />
        <RelativeTime at={new Date(now + 6 * 86_400_000 + 60_000).toISOString()} kind="left" />
      </Line>
      <Line label="Elapsed">
        <Elapsed from={new Date(now - 754_000).toISOString()} />
      </Line>
    </Block>
  );
}

function FormDemo() {
  const form = useForm({
    initial: { name: "", cpu: "2", memory: "64Gi" },
    required: { name: "Name the job." },
    rules: { name: (v: string) => (v && !/^[a-z0-9-]+$/.test(v) ? "Use lowercase letters, numbers and hyphens." : null) },
    paths: { cpu: "resources.cpu", memory: "resources.memory" },
  });
  return (
    <Block title="Form with server violations">
      <form
        noValidate
        style={{ display: "flex", flexDirection: "column", gap: 14 }}
        onSubmit={(e) => {
          e.preventDefault();
          void form.submit(async () => {
            throw new ApiError(403, {
              code: "policy_denied",
              message: "Your policy doesn't allow this job.",
              violations: [
                { field: "resources.memory", code: "memory_over_limit", message: "64Gi memory per worker is above your limit of 16Gi." },
                { field: "pool", code: "pool_not_allowed", message: 'You are not allowed to use the pool "gpu".' },
              ],
            });
          });
        }}
      >
        <div className="grid-3">
          <TextField label="Name" placeholder="train-resnet" {...form.field("name")} />
          <TextField label="CPU" mono {...form.field("cpu")} />
          <TextField label="Memory" mono {...form.field("memory")} />
        </div>
        <ErrorLine error={form.serverLine} />
        <div>
          <Button type="submit" tone="primary" busy={form.busy} disabled={!form.valid}>
            Submit
          </Button>
        </div>
      </form>
    </Block>
  );
}

const KIT_STEPS = [
  { key: "details", label: "Details" },
  { key: "resources", label: "Resources" },
  { key: "queue", label: "Queue" },
  { key: "review", label: "Review" },
] as const;
type KitStep = (typeof KIT_STEPS)[number]["key"];

/** A creation flow in steps: the rail, and the actions under each step. */
function StepsDemo() {
  const [step, setStep] = useState<KitStep>("resources");
  const [reached, setReached] = useState(1);
  const at = KIT_STEPS.findIndex((s) => s.key === step);
  const go = (to: KitStep) => {
    setStep(to);
    setReached((r) => Math.max(r, KIT_STEPS.findIndex((s) => s.key === to)));
  };
  return (
    <Block title="Steps">
      <form
        className="wizard"
        style={{ gridTemplateColumns: "152px minmax(0, 1fr)" }}
        onSubmit={(e) => {
          e.preventDefault();
          go(KIT_STEPS[Math.min(at + 1, KIT_STEPS.length - 1)].key);
        }}
      >
        <Steps steps={[...KIT_STEPS]} current={step} reached={reached} onGo={go} label="Example steps" />
        <div className="wizard-main">
          <p className="soft">A step is left with Next once its fields are right; a step ahead opens only once it has been reached.</p>
          <StepActions onCancel={() => go("details")} onPrevious={at > 0 ? () => go(KIT_STEPS[at - 1].key) : undefined} next={step === "review" ? "Submit" : "Next"} nextIcon={step === "review" ? "player-play" : undefined} />
        </div>
      </form>
    </Block>
  );
}

export default function Kit() {
  useTitle("Kit");
  return (
    <Page>
      <PageHeader title="Kit" />
      <Block title="Colour">
        <div style={{ display: "grid", gridTemplateColumns: "repeat(auto-fill, minmax(120px, 1fr))", gap: 10 }}>
          {SWATCHES.map(([v, label]) => (
            <div key={v} style={{ display: "flex", alignItems: "center", gap: 8, fontSize: 12.5 }}>
              <span style={{ width: 22, height: 22, borderRadius: 7, background: `var(${v})`, boxShadow: "inset 0 0 0 1px var(--line)" }} />
              {label}
            </div>
          ))}
        </div>
        <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
          <span style={{ fontSize: 22, letterSpacing: "-0.02em" }}>Page title, Geist 22</span>
          <span style={{ fontSize: 15 }}>Section title, Geist 15</span>
          <span>Body, Geist 13.5. Emphasis comes from ink level, not weight.</span>
          <span className="soft">Soft ink, for the line under a name.</span>
          <span className="mono">JetBrains Mono for images and commands: python train.py</span>
          <span>
            Geist 200 for usernames, ids and hosts in a line: <span className="handle">j-4k2x9a</span>
          </span>
        </div>
      </Block>
      <Brand />
      <Buttons />
      <Marks />
      <Fields />
      <FormDemo />
      <StepsDemo />
      <Overlays />
      <Lists />
      <Section title="Empty, error and loading">
        <States />
      </Section>
      <ResourceBlocks />
      <Meters />
      <BlockMapDemo />
      <Charts />
      <Logs />
      <Section title="Code">
        <Code />
      </Section>
      <Times />
      <KitPart2 />
    </Page>
  );
}
