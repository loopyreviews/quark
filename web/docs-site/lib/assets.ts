// Files the pages refer to (images, the favicon), copied into `_assets/` under a name that
// carries a hash of their bytes, so the server can let browsers keep them for good.
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { basename, extname } from "node:path";

export interface Asset {
  /** Its address on the site. */
  url: string;
  width?: number;
  height?: number;
}

export function hashName(name: string, bytes: Uint8Array): string {
  const hash = createHash("sha256").update(bytes).digest("hex").slice(0, 10);
  const ext = extname(name);
  return `${basename(name, ext)}-${hash}${ext}`;
}

/** The pixel size of a PNG, JPEG or WebP, read from its header; undefined for anything else. */
export function imageSize(b: Uint8Array): { width: number; height: number } | undefined {
  const buf = Buffer.from(b.buffer, b.byteOffset, b.byteLength);
  if (buf.length > 24 && buf.toString("ascii", 1, 4) === "PNG") {
    return { width: buf.readUInt32BE(16), height: buf.readUInt32BE(20) };
  }
  if (buf.length > 30 && buf.toString("ascii", 0, 4) === "RIFF" && buf.toString("ascii", 8, 12) === "WEBP") {
    const chunk = buf.toString("ascii", 12, 16);
    if (chunk === "VP8X") {
      return { width: 1 + buf.readUIntLE(24, 3), height: 1 + buf.readUIntLE(27, 3) };
    }
    if (chunk === "VP8 ") {
      return { width: buf.readUInt16LE(26) & 0x3fff, height: buf.readUInt16LE(28) & 0x3fff };
    }
    if (chunk === "VP8L") {
      const bits = buf.readUInt32LE(21);
      return { width: (bits & 0x3fff) + 1, height: ((bits >> 14) & 0x3fff) + 1 };
    }
  }
  if (buf.length > 4 && buf[0] === 0xff && buf[1] === 0xd8) {
    let i = 2;
    while (i + 9 < buf.length) {
      if (buf[i] !== 0xff) {
        return undefined;
      }
      const marker = buf[i + 1];
      const len = buf.readUInt16BE(i + 2);
      // Start-of-frame markers carry the size; 0xC4, 0xC8 and 0xCC are not frames.
      if (marker >= 0xc0 && marker <= 0xcf && marker !== 0xc4 && marker !== 0xc8 && marker !== 0xcc) {
        return { width: buf.readUInt16BE(i + 7), height: buf.readUInt16BE(i + 5) };
      }
      i += 2 + len;
    }
  }
  return undefined;
}

/** Collects the files to copy; each source file is copied once however often it is used. */
export class Assets {
  readonly files = new Map<string, Uint8Array>();
  private bySource = new Map<string, Asset>();

  add(sourcePath: string): Asset {
    const known = this.bySource.get(sourcePath);
    if (known) {
      return known;
    }
    const bytes = readFileSync(sourcePath);
    const name = hashName(basename(sourcePath), bytes);
    this.files.set(name, bytes);
    const asset: Asset = { url: `/docs/_assets/${name}`, ...imageSize(bytes) };
    this.bySource.set(sourcePath, asset);
    return asset;
  }

  /** A file made by the build (the search index), under a hashed name. */
  emit(name: string, bytes: Uint8Array): string {
    const hashed = hashName(name, bytes);
    this.files.set(hashed, bytes);
    return `/docs/_assets/${hashed}`;
  }
}
