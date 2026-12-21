// The nodes, usage, dashboards and admin pages for scripts/shots.mjs, in every state the mock can
// put them in. Kept apart so shots.mjs gains one call. `h` carries shots.mjs's own helpers.

export async function part2(h, theme, size, tag) {
  const { open, signIn, visit, scenario } = h;
  let page = await open(theme, size);
  await signIn(page, "ada");
  const builtin = await page.evaluate(async () => (await (await fetch("/api/v1/dashboards")).json()).find((d) => d.id.startsWith("j-"))?.id);
  await visit(page, "/nodes", `nodes-${tag}`);
  await visit(page, "/nodes?pool=gpu", `nodes-gpu-${tag}`);
  await visit(page, "/nodes/gpu-a", `node-${tag}`);
  await visit(page, "/nodes/gpu-a", `node-reserve-error-${tag}`, {
    act: async (p) => {
      await p.click("input[aria-label='Reserved CPU']", { clickCount: 3 });
      await p.type("input[aria-label='Reserved CPU']", "lots");
    },
  });
  await visit(page, "/nodes/nope", `node-missing-${tag}`);
  await visit(page, "/usage", `usage-${tag}`, { wait: 900 });
  await visit(page, "/usage?group=workload&range=30d&step=week", `usage-workloads-${tag}`, { wait: 900 });
  await visit(page, "/admin/users", `people-${tag}`);
  await visit(page, "/admin/users", `people-add-${tag}`, {
    full: false,
    act: async (p) => {
      await p.click(".page-actions .btn-primary");
      await new Promise((r) => setTimeout(r, 300));
      await p.type(".modal input[placeholder=grace]", "Bad Name");
      await p.type(".modal input[placeholder='grace@example.com']", "nope");
    },
  });
  await visit(page, "/admin/users", `people-invite-${tag}`, {
    full: false,
    act: async (p) => {
      await p.click(".page-actions .btn-primary");
      await new Promise((r) => setTimeout(r, 300));
      await p.type(".modal input[placeholder=grace]", "mira");
      const add = (await p.$$(".modal-foot button"))[1];
      await add?.click();
      await new Promise((r) => setTimeout(r, 600));
    },
  });
  await visit(page, "/admin/users/tomas", `person-${tag}`);
  await visit(page, "/admin/users/linus", `person-delete-${tag}`, {
    full: false,
    act: async (p) => {
      await p.click(".page-actions .icon-btn");
      await new Promise((r) => setTimeout(r, 200));
      const rows = await p.$$(".menu button");
      await rows[rows.length - 1]?.click();
      await new Promise((r) => setTimeout(r, 300));
      const del = (await p.$$(".modal-foot button"))[1];
      await del?.click();
      await new Promise((r) => setTimeout(r, 600));
    },
  });
  await visit(page, "/admin/settings", `settings-${tag}`);
  await visit(page, "/admin/audit", `audit-${tag}`);
  await visit(page, "/admin/audit?actor=tomas", `audit-tomas-${tag}`);
  await visit(page, "/dashboards", `dashboards-${tag}`);
  await visit(page, "/dashboards/d-7ka2m1", `dashboard-${tag}`, { wait: 1200 });
  await visit(page, "/dashboards/d-3pq9x0?view=grafana", `dashboard-grafana-${tag}`, { wait: 800 });
  await visit(page, `/dashboards/new?from=${builtin}`, `dashboard-copy-${tag}`, { wait: 1500 });
  await visit(page, "/dashboards/new", `dashboard-new-errors-${tag}`, {
    full: false,
    act: async (p) => {
      await p.click(".page-actions .btn-primary");
    },
  });
  await visit(page, "/dashboards/explore?q=sum%20by%20(quark_owner)%20(quark_owner_cu_rate%7Bjob%3D%22quark%22%7D)", `explore-${tag}`, { wait: 1200 });
  await page.close();

  // A member: their own usage, and the admin pages closed to them.
  page = await open(theme, size);
  await signIn(page, "linus");
  await visit(page, "/usage", `usage-linus-${tag}`, { wait: 900 });
  await visit(page, "/admin/users", `people-denied-${tag}`);
  await visit(page, "/dashboards", `dashboards-linus-${tag}`);
  await page.close();

  // Metrics switched off, and an empty platform.
  await scenario("off");
  page = await open(theme, size);
  await signIn(page, "ada");
  await visit(page, "/dashboards", `dashboards-off-${tag}`);
  await visit(page, "/dashboards/d-7ka2m1", `dashboard-off-${tag}`);
  await page.close();
  await scenario("empty");
  page = await open(theme, size);
  await signIn(page, "ada");
  await visit(page, "/nodes", `nodes-empty-${tag}`);
  await visit(page, "/usage", `usage-empty-${tag}`, { wait: 900 });
  await page.close();
  await scenario("default");
}
