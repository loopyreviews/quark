// Profile pictures in the mock: `PUT`, `DELETE` and `GET /users/{username}/avatar` as docs/api.md
// describes them, and a picture URL on every person a response names. A few invented people start
// with generated flat pictures: a colour and a shape, drawn here as PNGs. Never a photo.
import type { IncomingMessage, ServerResponse } from "node:http";
import { createHash } from "node:crypto";
import { deflateSync } from "node:zlib";
import { AVATAR_MAX_BYTES } from "../src/api/types.ts";
import type { World } from "./world.ts";

type Account = NonNullable<ReturnType<World["user"]>>;

interface Picture {
  version: string;
  type: string;
  bytes: Buffer;
}

/** Each world's pictures, kept by account so a deleted person's picture goes with them. */
const pictures = new WeakMap<World, WeakMap<Account, Picture>>();

function of(world: World): WeakMap<Account, Picture> {
  let m = pictures.get(world);
  if (!m) {
    m = new WeakMap();
    pictures.set(world, m);
    seed(world, m);
  }
  return m;
}

/** The picture's URL for `username`, or undefined when they have none. */
export function pictureUrl(world: World, username: string): string | undefined {
  const u = world.user(username);
  const p = u ? of(world).get(u) : undefined;
  return p ? `/api/v1/users/${encodeURIComponent(username)}/avatar?v=${p.version}` : undefined;
}

/**
 * A JSON replacer that adds the picture of each person a response names: `avatar_url` beside a
 * `username`, `owner_avatar_url` beside an `owner`, `actor_avatar_url` beside an `actor`.
 */
export function withPictures(world: World) {
  return function (this: unknown, _key: string, value: unknown): unknown {
    if (!value || typeof value !== "object" || Array.isArray(value)) {
      return value;
    }
    const o = value as Record<string, unknown>;
    const add: Record<string, string | undefined> = {};
    if (typeof o.username === "string") {
      add.avatar_url = pictureUrl(world, o.username);
    }
    if (typeof o.owner === "string") {
      add.owner_avatar_url = pictureUrl(world, o.owner);
    }
    if (typeof o.actor === "string") {
      add.actor_avatar_url = pictureUrl(world, o.actor);
    }
    if (!Object.keys(add).length) {
      return value;
    }
    const out: Record<string, unknown> = { ...o };
    for (const [k, v] of Object.entries(add)) {
      if (v) {
        out[k] = v;
      } else {
        delete out[k];
      }
    }
    return out;
  };
}

/** The kind of picture, from its first bytes alone; null for anything else. */
function sniff(b: Buffer): string | null {
  if (b.length >= 8 && b.subarray(0, 8).equals(Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]))) {
    return "image/png";
  }
  if (b.length >= 3 && b[0] === 0xff && b[1] === 0xd8 && b[2] === 0xff) {
    return "image/jpeg";
  }
  if (b.length >= 12 && b.toString("latin1", 0, 4) === "RIFF" && b.toString("latin1", 8, 12) === "WEBP") {
    return "image/webp";
  }
  return null;
}

const version = (b: Buffer) => createHash("sha256").update(b).digest("hex").slice(0, 16);

export interface PictureContext {
  world: World;
  method: string;
  path: string;
  query: URLSearchParams;
  req: IncomingMessage;
  res: ServerResponse;
  me: () => Account;
  send: (status: number, body?: unknown) => void;
  error: (status: number, code: string, message: string, hint?: string) => void;
  audit: (actor: string, action: string, target: string, summary: string, outcome?: "ok" | "denied") => void;
}

/** Answers the picture routes; false for any other path. Runs before the body is read as JSON. */
export async function pictureRoute(c: PictureContext): Promise<boolean> {
  const m = /^\/users\/([\w-]+)\/avatar$/.exec(c.path);
  if (!m) {
    return false;
  }
  const name = m[1];
  const { world, method } = c;
  const actor = c.me();
  const target = world.user(name);
  const store = of(world);

  if (method === "GET" || method === "HEAD") {
    if (!target) {
      return (c.error(404, "not_found", `There is no user ${name}.`), true);
    }
    const p = store.get(target);
    if (!p) {
      return (c.error(404, "not_found", `There is no picture of ${name}.`), true);
    }
    const current = c.query.get("v") === p.version;
    c.res.statusCode = c.req.headers["if-none-match"] === `"${p.version}"` ? 304 : 200;
    c.res.setHeader("Content-Type", p.type);
    c.res.setHeader("Cache-Control", current ? "private, max-age=31536000, immutable" : "private, no-cache");
    c.res.setHeader("ETag", `"${p.version}"`);
    c.res.setHeader("X-Content-Type-Options", "nosniff");
    c.res.setHeader("Content-Security-Policy", "default-src 'none'; sandbox");
    c.res.end(c.res.statusCode === 304 || method === "HEAD" ? undefined : p.bytes);
    return true;
  }

  if (method !== "PUT" && method !== "DELETE") {
    return (c.error(405, "invalid_request", `${method} is not allowed here.`), true);
  }
  const verb = method === "PUT" ? "change" : "remove";
  if (actor.username !== name && actor.role !== "admin") {
    c.audit(actor.username, "access.denied", `${method} /api/v1/users/${name}/avatar`, `${actor.username} was refused ${method} /api/v1/users/${name}/avatar.`, "denied");
    return (c.error(403, "forbidden", "Only admins can change other people's pictures.", `You can ${verb} your own.`), true);
  }
  if (!target) {
    return (c.error(404, "not_found", `There is no user ${name}.`), true);
  }
  const whose = actor.username === name ? "their" : `${name}'s`;

  if (method === "DELETE") {
    if (store.delete(target)) {
      c.audit(actor.username, "user.avatar_delete", name, `${actor.username} removed ${whose} picture.`);
      world.changed({ topic: "user", id: target.id, owner: name }, null);
    }
    return (c.send(204), true);
  }

  const declared = Number(c.req.headers["content-length"] ?? NaN);
  if (declared > AVATAR_MAX_BYTES) {
    return (c.error(413, "invalid_request", "The picture is larger than 512 KiB.", "Crop it smaller, or choose a smaller picture."), true);
  }
  const chunks: Buffer[] = [];
  let size = 0;
  for await (const chunk of c.req) {
    size += (chunk as Buffer).length;
    if (size > AVATAR_MAX_BYTES) {
      return (c.error(413, "invalid_request", "The picture is larger than 512 KiB.", "Crop it smaller, or choose a smaller picture."), true);
    }
    chunks.push(chunk as Buffer);
  }
  const bytes = Buffer.concat(chunks);
  if (!bytes.length) {
    return (c.error(400, "invalid_request", "The request has no picture."), true);
  }
  const type = sniff(bytes);
  if (!type) {
    return (c.error(415, "invalid_request", "The picture must be a PNG, JPEG or WebP file."), true);
  }
  store.set(target, { version: version(bytes), type, bytes });
  c.audit(actor.username, "user.avatar_set", name, `${actor.username} changed ${whose} picture.`);
  world.changed({ topic: "user", id: target.id, owner: name }, null);
  c.send(200, world.publicUser(target));
  return true;
}

// ------------------------------------------------------------------------------ Generated art

/** grace, linus and noor start with pictures; ada and tomas show their initials. */
function seed(world: World, m: WeakMap<Account, Picture>) {
  const art: [string, () => Buffer][] = [
    ["grace", () => png(128, [0x2f, 0x6f, 0x5e], (x, y) => (Math.hypot(x - 64, y - 64) < 34 ? [0xe9, 0xc4, 0x6a] : null))],
    ["linus", () => png(128, [0x6d, 0x3f, 0x8c], (x, y) => (Math.abs(x - 64) + Math.abs(y - 64) < 40 ? [0xf2, 0xf2, 0xf1] : null))],
    ["noor", () => png(128, [0xc2, 0x5b, 0x3f], (x, y) => (Math.floor(y / 32) % 2 === 0 && x > 24 && x < 104 ? [0xf6, 0xd8, 0xc8] : null))],
  ];
  for (const [username, draw] of art) {
    const u = world.user(username);
    if (u) {
      const bytes = draw();
      m.set(u, { version: version(bytes), type: "image/png", bytes });
    }
  }
}

/** A square PNG: one colour, with `shape` choosing a second colour pixel by pixel. */
function png(side: number, ground: number[], shape: (x: number, y: number) => number[] | null): Buffer {
  const raw = Buffer.alloc((side * 3 + 1) * side);
  for (let y = 0; y < side; y++) {
    const row = y * (side * 3 + 1);
    raw[row] = 0;
    for (let x = 0; x < side; x++) {
      const c = shape(x, y) ?? ground;
      raw.set(c, row + 1 + x * 3);
    }
  }
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(side, 0);
  ihdr.writeUInt32BE(side, 4);
  ihdr.set([8, 2, 0, 0, 0], 8);
  return Buffer.concat([Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]), chunk("IHDR", ihdr), chunk("IDAT", deflateSync(raw)), chunk("IEND", Buffer.alloc(0))]);
}

function chunk(type: string, data: Buffer): Buffer {
  const head = Buffer.alloc(8);
  head.writeUInt32BE(data.length, 0);
  head.write(type, 4, "latin1");
  const crc = Buffer.alloc(4);
  crc.writeUInt32BE(crc32(Buffer.concat([head.subarray(4), data])), 0);
  return Buffer.concat([head, data, crc]);
}

const CRC_TABLE = Array.from({ length: 256 }, (_, n) => {
  let c = n;
  for (let k = 0; k < 8; k++) {
    c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
  }
  return c >>> 0;
});

function crc32(b: Buffer): number {
  let c = 0xffffffff;
  for (const byte of b) {
    c = CRC_TABLE[(c ^ byte) & 0xff] ^ (c >>> 8);
  }
  return (c ^ 0xffffffff) >>> 0;
}
