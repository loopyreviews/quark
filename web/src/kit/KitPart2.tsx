// The kit pieces the nodes, usage, dashboards and admin pages added: the "part is off" state, the
// sortable table, the autosaving controls, the link card and the worked-sum receipt. Kept in its
// own file so Kit.tsx only gains one line.
import { useState, type CSSProperties } from "react";
import { ApiError } from "../api/client.ts";
import { Chip } from "../ui/controls.tsx";
import { AutoPicker, AutoSwitch, AutoTextField } from "../ui/AutoSave.tsx";
import { Icon } from "../ui/icons/Icon.tsx";
import { Card, Section, SettingRow, Settings } from "../ui/page.tsx";
import { PartOff } from "../ui/PartOff.tsx";
import { SortTable, type Column } from "../ui/SortTable.tsx";

interface Person {
  name: string;
  week: number;
  month: number;
  over?: boolean;
}

const PEOPLE: Person[] = [
  { name: "ada", week: 312, month: 980 },
  { name: "grace", week: 433, month: 1126 },
  { name: "linus", week: 120, month: 1542, over: true },
];

const COLUMNS: Column<Person>[] = [
  { key: "name", label: "Person", wide: true, sort: (p) => p.name, render: (p) => p.name },
  { key: "week", label: "Week", num: true, sort: (p) => p.week, render: (p) => p.week },
  { key: "month", label: "Month", num: true, sort: (p) => p.month, render: (p) => <span className={p.over ? "over" : undefined}>{p.month}</span> },
];

const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));

export function KitPart2() {
  const [name, setName] = useState("gpu");
  const [on, setOn] = useState(true);
  const [mode, setMode] = useState<"max" | "sum">("max");
  const off = new ApiError(501, { code: "not_configured", message: "This server does not offer metrics.", hint: "Whoever runs the server switches its parts on in its configuration.", retryable: false, request_id: "req-kit" });
  return (
    <>
      <Section title="Part is off">
        <Card>
          <PartOff title="Metrics are off" error={off} detail={<>Set <code>QUARK_PROMETHEUS_URL</code> to the Prometheus address.</>} />
        </Card>
      </Section>
      <Section title="Sortable table">
        <Card clip>
          <SortTable label="Usage" columns={COLUMNS} rows={PEOPLE} rowKey={(p) => p.name} initial={{ key: "month", dir: "desc" }} mine={(p) => p.name === "ada"} />
        </Card>
      </Section>
      <Section title="Autosaving settings">
        <Card>
          <Settings>
            <SettingRow name="Pool" why="Saves on blur or Enter; a wrong value never leaves the field.">
              <AutoTextField
                label="Pool"
                mono
                value={name}
                validate={(v) => (/^[a-z0-9-]+$/.test(v) ? null : "Use lowercase letters, numbers and hyphens.")}
                save={async (v) => {
                  await wait(700);
                  if (v === "taken") {
                    throw new Error("That pool is taken.");
                  }
                  setName(v);
                }}
              />
            </SettingRow>
            <SettingRow name="Schedulable">
              <AutoSwitch
                label="Schedulable"
                checked={on}
                save={async (v) => {
                  await wait(500);
                  setOn(v);
                }}
              />
            </SettingRow>
            <SettingRow name="Mode">
              <AutoPicker
                label="Mode"
                value={mode}
                options={[
                  { value: "max", title: "Largest", desc: "Pay for the resource used most", icon: "arrow-narrow-up" },
                  { value: "sum", title: "Sum", desc: "Pay for every resource", icon: "plus" },
                ]}
                save={async (v) => {
                  await wait(600);
                  setMode(v);
                }}
              />
            </SettingRow>
            <SettingRow name="Origin">
              <div className="control-line">
                <span className="origin">Role</span>
                <span className="origin is-own">Own</span>
              </div>
            </SettingRow>
          </Settings>
        </Card>
      </Section>
      <Section title="Link cards and receipt">
        <div className="chart-grid-24">
          <a href="#kit" className="link-card" style={{ "--span": 12 } as CSSProperties}>
            <div className="link-card-head">
              <span className="link-card-title mono">gpu-a</span>
              <Chip icon="stack-2">gpu</Chip>
              <Icon name="chevron-right" size={14} className="row-chev" />
            </div>
            <div className="figure">
              34 <span className="soft">cores free</span>
            </div>
            <div className="link-card-foot">2 workloads · 72 CU/h of 240 CU/h</div>
          </a>
          <Card pad style={{ "--span": 12 } as CSSProperties}>
            <div className="receipt">
              <div className="receipt-line">
                <span>4 cores</span>
                <span className="soft">× 1</span>
                <span className="receipt-figure">4 CU/h</span>
              </div>
              <div className="receipt-line is-picked">
                <span>1 GPU</span>
                <span className="soft">× 10</span>
                <span className="receipt-figure">10 CU/h</span>
              </div>
              <div className="receipt-line is-total">
                <span>A job of this size</span>
                <span className="soft">largest</span>
                <span className="receipt-figure">10 CU/h</span>
              </div>
            </div>
          </Card>
        </div>
      </Section>
    </>
  );
}
