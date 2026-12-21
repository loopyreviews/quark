// The page body: the hast that lib/markdown.ts made, as React elements. Our own elements (x-code,
// x-callout, x-picture, x-tabs, x-card) become the components below; plain Markdown stays plain
// HTML. Everything renders to static markup; the few interactive parts (copy, tabs) are wired up
// by the client bundle through data attributes.
import type { Root } from "hast";
import { toJsxRuntime } from "hast-util-to-jsx-runtime";
import { Children, isValidElement, type ComponentPropsWithoutRef, type ReactElement, type ReactNode } from "react";
import { Fragment, jsx, jsxs } from "react/jsx-runtime";
import type { Picture as PictureData } from "../lib/markdown.ts";
import { Icon } from "./icon.tsx";

type Kids = { children?: ReactNode };

/** The copy button of a code block: the copy icon, and the check it turns into. */
export function CopyIcons() {
  return (
    <>
      <Icon name="copy" size={14} className="i-copy" />
      <Icon name="check" size={14} stroke={2} className="i-done" />
    </>
  );
}

interface CodeProps {
  lang?: string;
  label?: string;
  lines?: number;
  children?: ReactNode;
  /** Inside a code group the tabs are the header. */
  bare?: boolean;
}

function Code({ lang, label, lines, children, bare }: CodeProps) {
  const titled = Boolean(label) && !bare;
  return (
    <div className={`code${titled ? " code-titled" : ""}`} data-lang={lang} data-lines={lines}>
      {titled ? (
        <div className="code-head">
          <span className="code-title">{label}</span>
        </div>
      ) : null}
      <pre tabIndex={0}>
        <code>{children}</code>
      </pre>
      <button type="button" className="code-copy" data-copy aria-label="Copy">
        <CopyIcons />
      </button>
    </div>
  );
}

let groups = 0;

/** Resets the ids of code groups for a new page, so a build is the same every time. */
export function resetIds() {
  groups = 0;
}

function Tabs({ children }: Kids) {
  const codes = Children.toArray(children).filter((c): c is ReactElement<CodeProps> => isValidElement(c));
  const id = `tabs-${++groups}`;
  return (
    <div className="code code-group" data-tabs>
      <div className="code-head tab-list" role="tablist">
        <span className="tab-pill" aria-hidden="true" />
        {codes.map((c, i) => (
          <button
            key={i}
            type="button"
            role="tab"
            className="tab"
            id={`${id}-tab-${i}`}
            aria-controls={`${id}-panel-${i}`}
            aria-selected={i === 0}
            tabIndex={i === 0 ? 0 : -1}
          >
            {c.props.label}
          </button>
        ))}
      </div>
      {codes.map((c, i) => (
        <div key={i} className="tab-panel" role="tabpanel" id={`${id}-panel-${i}`} aria-labelledby={`${id}-tab-${i}`} hidden={i !== 0}>
          <Code {...c.props} bare />
        </div>
      ))}
    </div>
  );
}

const CALLOUT: Record<string, { icon: string; label: string }> = {
  note: { icon: "info-circle", label: "Note" },
  tip: { icon: "bulb", label: "Tip" },
  important: { icon: "message-report", label: "Important" },
  warning: { icon: "alert-triangle", label: "Warning" },
  caution: { icon: "alert-octagon", label: "Caution" },
};

function Callout({ kind = "note", children }: Kids & { kind?: string }) {
  const c = CALLOUT[kind] ?? CALLOUT.note;
  return (
    <div className={`callout callout-${kind}`} role="note" aria-label={c.label}>
      <Icon name={c.icon} size={16} className="callout-icon" />
      <div className="callout-body">{children}</div>
    </div>
  );
}

/** A picture in both themes. The theme script keeps the dark source in step with the switch. */
export function Picture({ pic, eager, className = "" }: { pic: PictureData; eager?: boolean; className?: string }) {
  const { light, dark, alt, kind } = pic;
  return (
    <div className={`pic pic-${kind} ${className}`.trim()}>
      <picture>
        {dark ? <source media="(prefers-color-scheme: dark)" srcSet={dark.url} width={dark.width} height={dark.height} data-dark="" /> : null}
        <img src={light.url} alt={alt} width={light.width} height={light.height} loading={eager ? "eager" : "lazy"} decoding="async" fetchPriority={eager ? "high" : undefined} />
      </picture>
    </div>
  );
}

function XPicture({ pic }: { pic?: string }) {
  return pic ? <Picture pic={JSON.parse(pic) as PictureData} /> : null;
}

function Card({ to = "#", icon = "file-text", children }: Kids & { to?: string; icon?: string }) {
  return (
    <a className="card" href={to}>
      <Icon name={icon} size={18} className="card-icon" />
      {children}
    </a>
  );
}

function Heading({ as: Tag, id, children }: Kids & { as: "h2" | "h3" | "h4"; id?: string }) {
  if (!id) {
    return <Tag>{children}</Tag>;
  }
  return (
    <Tag id={id}>
      <a href={`#${id}`} className="anchor">
        {children}
      </a>
    </Tag>
  );
}

function A({ href = "", children }: ComponentPropsWithoutRef<"a">) {
  const external = /^[a-z][a-z0-9+.-]*:/i.test(href);
  return (
    <a href={href} rel={external ? "noopener" : undefined}>
      {children}
    </a>
  );
}

function Table(props: ComponentPropsWithoutRef<"table">) {
  return (
    <div className="table-wrap" tabIndex={0}>
      <table {...props} />
    </div>
  );
}

const components = {
  "x-code": Code,
  "x-tabs": Tabs,
  "x-callout": Callout,
  "x-picture": XPicture,
  "x-card": Card,
  h2: (p: Kids & { id?: string }) => <Heading as="h2" {...p} />,
  h3: (p: Kids & { id?: string }) => <Heading as="h3" {...p} />,
  h4: (p: Kids & { id?: string }) => <Heading as="h4" {...p} />,
  a: A,
  table: Table,
};

export function Prose({ tree }: { tree: Root }) {
  return toJsxRuntime(tree, { Fragment, jsx, jsxs, components: components as never, passKeys: true });
}
