// One repository: its tags (digest, platforms, size, pushed and pulled, whether work uses it), its
// retention rule as a small form, and deleting a tag or the whole repository. A tag in use can't be
// deleted; the server refuses and so does the menu.
import { useEffect, useState } from "react";
import { ApiError } from "../../api/client.ts";
import { deleteRepository, deleteTag, getRepository, listTags, setRetention } from "../../api/resource-endpoints.ts";
import type { ImageTag, Repository } from "../../api/resource-types.ts";
import { bytes, dateTime, plural } from "../../lib/format.ts";
import { useResource } from "../../lib/resource.ts";
import { retentionLine, toRetention, toValues, type RetentionValues } from "../../lib/retention.ts";
import { navigate, paths } from "../../router.ts";
import { useMe } from "../../session.tsx";
import { useTitle } from "../../shell/frame.tsx";
import { PartOff, isPartOff } from "../../ui/blocks.tsx";
import { Avatar, Badge, Button, Chip, IconButton, copyText } from "../../ui/controls.tsx";
import { TextField } from "../../ui/fields.tsx";
import { Menu, MenuRow, MenuSeparator, Modal, useMenu } from "../../ui/overlay.tsx";
import { Bone, Card, EmptyState, ErrorLine, ErrorState, Kv, Page, PageHeader, Row, Rows, RowsSkeleton, Section, SettingRow, Settings } from "../../ui/page.tsx";
import { RelativeTime } from "../../ui/RelativeTime.tsx";

function shortDigest(d: string): string {
  return d.replace(/^sha256:/, "").slice(0, 12);
}

function TagRow({ tag, canChange, onDelete }: { tag: ImageTag; canChange: boolean; onDelete: () => void }) {
  const menu = useMenu();
  const close = (fn: () => void) => () => {
    menu.close();
    fn();
  };
  return (
    <Row
      name={<span className="mono">{tag.tag}</span>}
      line={tag.in_use ? <Chip icon="player-play">In use by {plural(tag.in_use, "workload")}</Chip> : null}
      sub={
        <>
          <span className="mono">{shortDigest(tag.digest)}</span> · {tag.platforms.length ? tag.platforms.join(", ") : "no platform"} · pushed <RelativeTime at={tag.pushed_at} />
          {tag.pulled_at ? (
            <>
              {" "}
              · pulled <RelativeTime at={tag.pulled_at} />
            </>
          ) : null}
        </>
      }
      end={
        <>
          <span className="row-figure">{bytes(tag.size_bytes)}</span>
          <IconButton ref={menu.anchor} icon="dots" label={`Actions for ${tag.tag}`} aria-haspopup="menu" aria-expanded={menu.open} onClick={menu.toggle} />
          <Menu anchor={menu.anchor} open={menu.open} onClose={menu.close} label="Tag actions" align="end" width={240}>
            <MenuRow icon="copy" label="Copy image name" detail={<span className="mono">{tag.reference}</span>} onSelect={close(() => void copyText(tag.reference))} />
            <MenuRow icon="copy" label="Copy digest" onSelect={close(() => void copyText(tag.digest))} />
            {canChange ? (
              <>
                <MenuSeparator />
                <MenuRow icon="trash" label="Delete tag" danger detail={tag.in_use ? "In use" : undefined} onSelect={close(onDelete)} />
              </>
            ) : null}
          </Menu>
        </>
      }
    />
  );
}

function RetentionForm({ repo, onSaved }: { repo: Repository; onSaved: (r: Repository) => void }) {
  const [values, setValues] = useState<RetentionValues>(() => toValues(repo.retention));
  const [saving, setSaving] = useState<null | "save" | "reset">(null);
  const [error, setError] = useState<unknown>(null);
  const [saved, setSaved] = useState(false);
  useEffect(() => setValues(toValues(repo.retention)), [JSON.stringify(repo.retention)]); // eslint-disable-line react-hooks/exhaustive-deps
  const parsed = toRetention(values);
  const local = parsed.ok ? {} : parsed.errors;
  const server = error instanceof ApiError ? error : null;
  const fieldError = (k: keyof RetentionValues) => local[k] ?? server?.violationFor(k)?.message ?? null;
  const dirty = JSON.stringify(values) !== JSON.stringify(toValues(repo.retention));
  const bind = (k: keyof RetentionValues) => ({
    value: values[k],
    onChange: (v: string) => {
      setSaved(false);
      setValues((p) => ({ ...p, [k]: v }));
    },
    error: fieldError(k),
  });
  const send = async (what: "save" | "reset") => {
    setSaving(what);
    setError(null);
    try {
      const r = await setRetention(repo.name, what === "reset" ? null : parsed.ok ? parsed.value : null);
      onSaved(r);
      setSaved(true);
    } catch (e) {
      setError(e);
    } finally {
      setSaving(null);
    }
  };
  return (
    <Card>
      <Settings>
        <SettingRow name="Keep the newest" why="This many of the most recently pushed tags. Empty keeps no count.">
          <TextField aria-label="Keep the newest" mono inputMode="numeric" suffix="tags" placeholder="None" {...bind("keep_last")} />
        </SettingRow>
        <SettingRow name="Keep recent" why="Tags pushed or pulled within this long, like 14d. Empty keeps none for their age.">
          <TextField aria-label="Keep recent" mono placeholder="None" {...bind("keep_within")} />
        </SettingRow>
        <SettingRow name="Always keep" why="Tag patterns, separated by commas. * matches anything, as in v*.">
          <TextField aria-label="Always keep" mono placeholder="latest" {...bind("keep_tags")} />
        </SettingRow>
        <SettingRow name="Untagged images" why="Images no tag points to any more are removed after this long.">
          <TextField aria-label="Untagged images" mono {...bind("untagged_after")} />
        </SettingRow>
      </Settings>
      <div className="card-pad form-foot" style={{ paddingTop: 4 }}>
        <span className="soft" style={{ fontSize: 12.5 }}>
          {saved
            ? "Saved. The next cleanup applies it."
            : repo.retention
              ? "A tag is kept while any rule keeps it, and always while work uses it."
              : "The platform default applies until you change it."}
        </span>
        <div className="form-foot-actions">
          {repo.retention ? (
            <Button busy={saving === "reset"} disabled={!!saving} onClick={() => void send("reset")}>
              Use the default
            </Button>
          ) : null}
          <Button tone="primary" busy={saving === "save"} disabled={!dirty || !parsed.ok || !!saving} onClick={() => void send("save")}>
            Save
          </Button>
        </div>
      </div>
      {error && !server?.violations.length ? (
        <div className="card-pad" style={{ paddingTop: 0 }}>
          <ErrorLine error={error} />
        </div>
      ) : null}
    </Card>
  );
}

function DeleteDialog({
  open,
  onClose,
  title,
  line,
  confirm,
  blocked,
  run,
}: {
  open: boolean;
  onClose: () => void;
  title: string;
  line: string;
  confirm: string;
  blocked: boolean;
  run: () => Promise<void>;
}) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<unknown>(null);
  return (
    <Modal
      open={open}
      onClose={() => {
        setError(null);
        onClose();
      }}
      title={title}
      line={line}
      locked={busy}
      footer={
        <>
          <Button size="pill" block onClick={onClose} disabled={busy}>
            {blocked ? "Close" : "Keep it"}
          </Button>
          {blocked ? null : (
            <Button
              tone="danger"
              size="pill"
              block
              busy={busy}
              onClick={async () => {
                setBusy(true);
                setError(null);
                try {
                  await run();
                  onClose();
                } catch (e) {
                  setError(e);
                } finally {
                  setBusy(false);
                }
              }}
            >
              {confirm}
            </Button>
          )}
        </>
      }
    >
      {error ? <ErrorLine error={error} /> : null}
    </Modal>
  );
}

export function RepositoryPage({ repo }: { repo: string }) {
  useTitle(repo);
  const me = useMe();
  const info = useResource((signal) => getRepository(repo, { signal }), [repo], { live: { topics: ["image"] } });
  const tags = useResource((signal) => listTags(repo, { signal }), [repo], { live: { topics: ["image"] } });
  const menu = useMenu();
  const [del, setDel] = useState<{ open: boolean; tag: ImageTag | null; all: boolean }>({ open: false, tag: null, all: false });
  const back = { href: paths.images(), label: "Images" };

  if (info.loading) {
    return (
      <Page>
        <PageHeader title={<Bone w={200} h={22} />} back={back} />
        <Card>
          <RowsSkeleton rows={4} />
        </Card>
      </Page>
    );
  }
  if (info.error || !info.data) {
    const missing = info.error instanceof ApiError && info.error.status === 404;
    return (
      <Page>
        <PageHeader title={repo} back={back} />
        <Card>
          {isPartOff(info.error) ? (
            <PartOff title="The image registry is off" error={info.error} />
          ) : missing ? (
            <EmptyState icon="search" title="No such repository" line={`Nothing has been pushed to ${repo}.`} action={<Button onClick={() => navigate(paths.images())}>All images</Button>} />
          ) : (
            <ErrorState error={info.error} onRetry={() => void info.reload()} />
          )}
        </Card>
      </Page>
    );
  }
  const r = info.data;
  const canChange = r.owner === me.user.username || me.user.role === "admin";
  const list = tags.data ?? [];
  const inUse = list.filter((t) => t.in_use > 0);
  return (
    <Page>
      <PageHeader title={<span className="mono">{r.name}</span>} back={back} lead={r.owner !== me.user.username ? <Badge tone="grey">{r.owner.toUpperCase()}</Badge> : null}>
        <IconButton ref={menu.anchor} icon="dots" label="More actions" aria-haspopup="menu" aria-expanded={menu.open} onClick={menu.toggle} />
        <Menu anchor={menu.anchor} open={menu.open} onClose={menu.close} label="Repository actions" align="end" width={230}>
          <MenuRow
            icon="copy"
            label="Copy name"
            onSelect={() => {
              menu.close();
              void copyText(r.name);
            }}
          />
          {canChange ? (
            <>
              <MenuSeparator />
              <MenuRow
                icon="trash"
                label="Delete repository"
                danger
                detail={inUse.length ? "A tag is in use" : undefined}
                onSelect={() => {
                  menu.close();
                  setDel({ open: true, tag: null, all: true });
                }}
              />
            </>
          ) : null}
        </Menu>
      </PageHeader>

      <Card pad>
        <Kv
          items={[
            [
              "Owner",
              <>
                <Avatar name={r.owner} seed={r.owner} size={18} /> {r.owner}
              </>,
            ],
            ["Size", `${bytes(r.size_bytes)}, each shared layer once`],
            ["Tags", String(r.tags)],
            ["Last push", r.pushed_at ? dateTime(r.pushed_at) : "Never"],
            ["Last pull", r.pulled_at ? dateTime(r.pulled_at) : "Never"],
          ]}
        />
      </Card>

      <Section title="Tags">
        <Card clip>
          {tags.loading ? (
            <RowsSkeleton rows={4} lead={false} />
          ) : tags.error ? (
            <ErrorState error={tags.error} onRetry={() => void tags.reload()} />
          ) : list.length === 0 ? (
            <EmptyState compact icon="tag" title="No tags" line="Every tag was deleted or pruned. Its layers go at the next cleanup." />
          ) : (
            <Rows label="Tags">
              {list.map((t) => (
                <TagRow key={t.tag} tag={t} canChange={canChange} onDelete={() => setDel({ open: true, tag: t, all: false })} />
              ))}
            </Rows>
          )}
        </Card>
      </Section>

      <Section title="Retention">
        {canChange ? (
          <RetentionForm repo={r} onSaved={(x) => info.set(() => x)} />
        ) : (
          <Card pad>
            <p>{retentionLine(r.retention)}</p>
          </Card>
        )}
      </Section>

      <DeleteDialog
        open={del.open}
        onClose={() => setDel((d) => ({ ...d, open: false }))}
        title={del.all ? `Delete ${r.name}?` : `Delete ${r.name}:${del.tag?.tag ?? ""}?`}
        line={
          del.all
            ? inUse.length
              ? `It can't go while work uses ${inUse.map((t) => t.tag).join(", ")}.`
              : `Its ${plural(r.tags, "tag")} go now and its layers at the next cleanup. Work can't pull it after that.`
            : del.tag?.in_use
              ? `It can't go while ${plural(del.tag.in_use, "workload")} ${del.tag.in_use === 1 ? "uses" : "use"} it.`
              : "The tag goes now and its layers at the next cleanup, unless another tag shares them."
        }
        confirm={del.all ? "Delete repository" : "Delete tag"}
        blocked={del.all ? inUse.length > 0 : !!del.tag?.in_use}
        run={async () => {
          if (del.all) {
            await deleteRepository(r.name);
            navigate(paths.images(), { replace: true });
          } else if (del.tag) {
            await deleteTag(r.name, del.tag.tag);
            const gone = del.tag.tag;
            tags.set((p) => (p ?? []).filter((t) => t.tag !== gone));
          }
        }}
      />
    </Page>
  );
}
