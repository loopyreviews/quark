// Choosing and cropping a profile picture. The file is chosen with the operating system's picker
// behind our own button, opened in the browser, and cropped here: drag to move, the slider, the
// wheel or +/- to zoom, the arrow keys to move, a circle showing what stays. What is saved is a
// 512×512 WebP (a JPEG where the browser cannot encode WebP), small enough for the server's limit,
// so the server never decodes a picture. Modelled on Qubit's avatar-crop.tsx.
import { useCallback, useEffect, useRef, useState, type KeyboardEvent as ReactKeyboardEvent, type PointerEvent as ReactPointerEvent } from "react";
import { ApiError } from "../api/client.ts";
import { AVATAR_MAX_BYTES } from "../api/types.ts";
import { Button } from "./controls.tsx";
import { Icon } from "./icons/Icon.tsx";
import { Modal } from "./overlay.tsx";
import { ErrorLine } from "./page.tsx";
import "./crop.css";

/** The side of the saved picture, in pixels. */
export const CROP_OUT = 512;
/** The most the picture can be zoomed past filling the circle. */
export const CROP_MAX_ZOOM = 4;
/** What the file picker offers. GIFs are cropped to their first frame. */
export const PICTURE_ACCEPT = "image/png,image/jpeg,image/webp,image/gif";
/** The largest file opened for cropping. The saved crop is far smaller. */
export const PICTURE_SOURCE_MAX = 20 * 1024 * 1024;

/** Where the picture sits on the stage: its zoom (1 fills the stage) and its top-left corner. */
export interface CropView {
  zoom: number;
  x: number;
  y: number;
}

export interface Size {
  w: number;
  h: number;
}

/** The scale at zoom 1: the picture's shorter side fills the stage. */
export function baseScale(img: Size, stage: number): number {
  return stage / Math.min(img.w, img.h);
}

/** The picture centred and filling the stage. */
export function initialView(img: Size, stage: number): CropView {
  const s = baseScale(img, stage);
  return { zoom: 1, x: (stage - img.w * s) / 2, y: (stage - img.h * s) / 2 };
}

/** Keeps the picture covering the whole stage, whatever the zoom and position asked for. */
export function clampView(v: CropView, img: Size, stage: number): CropView {
  const zoom = Math.min(CROP_MAX_ZOOM, Math.max(1, v.zoom));
  const s = baseScale(img, stage) * zoom;
  const w = img.w * s;
  const h = img.h * s;
  return { zoom, x: Math.min(0, Math.max(stage - w, v.x)), y: Math.min(0, Math.max(stage - h, v.y)) };
}

/** Zooms to `zoom` about the stage point (cx, cy), so what is under it stays there. */
export function zoomAbout(v: CropView, zoom: number, cx: number, cy: number, img: Size, stage: number): CropView {
  const z = Math.min(CROP_MAX_ZOOM, Math.max(1, zoom));
  const k = z / v.zoom;
  return clampView({ zoom: z, x: cx - (cx - v.x) * k, y: cy - (cy - v.y) * k }, img, stage);
}

/** The square of the source picture, in its own pixels, that the stage shows. */
export function cropRect(v: CropView, img: Size, stage: number): { sx: number; sy: number; side: number } {
  const s = baseScale(img, stage) * v.zoom;
  return { sx: -v.x / s, sy: -v.y / s, side: stage / s };
}

/** A chosen file, opened: its object URL and the decoded image. Call `release` when done. */
export interface OpenedPicture {
  url: string;
  image: HTMLImageElement;
  release: () => void;
}

/** Opens a chosen file for cropping, or rejects with one sentence saying why it can't be used. */
export function openPicture(file: File): Promise<OpenedPicture> {
  if (file.type && !file.type.startsWith("image/")) {
    return Promise.reject(new Error("Choose a picture: a PNG, JPEG, WebP or GIF."));
  }
  if (file.size > PICTURE_SOURCE_MAX) {
    return Promise.reject(new Error(`That file is over ${PICTURE_SOURCE_MAX / 1024 / 1024} MB. Choose a smaller one.`));
  }
  const url = URL.createObjectURL(file);
  return new Promise((resolve, reject) => {
    const image = new Image();
    image.onload = () => {
      if (!image.naturalWidth || !image.naturalHeight) {
        URL.revokeObjectURL(url);
        reject(new Error("That picture is empty. Choose another."));
        return;
      }
      resolve({ url, image, release: () => URL.revokeObjectURL(url) });
    };
    image.onerror = () => {
      URL.revokeObjectURL(url);
      reject(new Error("That file isn't a picture this browser can open. Choose a PNG, JPEG or WebP."));
    };
    image.src = url;
  });
}

/** The hidden file input behind our own button: `choose()` opens the system picker. */
export function usePictureFile(onOpened: (p: OpenedPicture) => void, onError: (message: string) => void) {
  const input = useRef<HTMLInputElement>(null);
  const element = (
    <input
      ref={input}
      type="file"
      accept={PICTURE_ACCEPT}
      hidden
      onChange={(e) => {
        const file = e.target.files?.[0];
        // Choosing the same file again must fire again.
        e.target.value = "";
        if (file) {
          openPicture(file).then(onOpened, (err: Error) => onError(err.message));
        }
      }}
    />
  );
  return { choose: () => input.current?.click(), element };
}

/** The stage's side: 300 pixels, less on a narrow phone. */
function stageSide(): number {
  return Math.max(200, Math.min(300, Math.floor(window.innerWidth - 72)));
}

export function AvatarCrop({
  picture,
  onClose,
  onSave,
}: {
  /** The opened file; the dialog is open while there is one. */
  picture: OpenedPicture | null;
  onClose: () => void;
  /** Saves the cropped picture. A rejection is shown under the slider and the dialog stays. */
  onSave: (blob: Blob) => Promise<void>;
}) {
  const [stage] = useState(stageSide);
  const img: Size | null = picture ? { w: picture.image.naturalWidth, h: picture.image.naturalHeight } : null;
  const [view, setView] = useState<CropView>({ zoom: 1, x: 0, y: 0 });
  const [error, setError] = useState<unknown>(null);
  const [saving, setSaving] = useState(false);
  // The stage takes focus as the dialog opens, so the arrow keys move the picture at once. Its
  // ring waits for a key: a picture chosen with the mouse should not open inside a focus ring.
  const [keys, setKeys] = useState(false);
  const drag = useRef<{ id: number; x: number; y: number } | null>(null);
  const stageEl = useRef<HTMLDivElement>(null);
  const w = img?.w ?? 0;
  const h = img?.h ?? 0;

  useEffect(() => {
    if (w && h) {
      setView(initialView({ w, h }, stage));
      setError(null);
    }
  }, [picture, w, h, stage]);

  const clamp = useCallback((v: CropView) => (w && h ? clampView(v, { w, h }, stage) : v), [w, h, stage]);
  const zoomTo = useCallback(
    (z: number, cx = stage / 2, cy = stage / 2) => setView((v) => (w && h ? zoomAbout(v, z, cx, cy, { w, h }, stage) : v)),
    [w, h, stage],
  );

  // Not React's onWheel: that listener is passive, so it could not stop the page scrolling.
  useEffect(() => {
    const el = stageEl.current;
    if (!el || !picture) {
      return;
    }
    const wheel = (e: WheelEvent) => {
      e.preventDefault();
      const r = el.getBoundingClientRect();
      setView((v) => (w && h ? zoomAbout(v, v.zoom * Math.exp(-e.deltaY * 0.002), e.clientX - r.left, e.clientY - r.top, { w, h }, stage) : v));
    };
    el.addEventListener("wheel", wheel, { passive: false });
    return () => el.removeEventListener("wheel", wheel);
  }, [picture, w, h, stage]);

  const onPointerDown = (e: ReactPointerEvent<HTMLDivElement>) => {
    setKeys(false);
    e.currentTarget.setPointerCapture(e.pointerId);
    drag.current = { id: e.pointerId, x: e.clientX, y: e.clientY };
  };
  const onPointerMove = (e: ReactPointerEvent<HTMLDivElement>) => {
    const d = drag.current;
    if (!d || d.id !== e.pointerId) {
      return;
    }
    const dx = e.clientX - d.x;
    const dy = e.clientY - d.y;
    drag.current = { id: d.id, x: e.clientX, y: e.clientY };
    setView((v) => clamp({ ...v, x: v.x + dx, y: v.y + dy }));
  };
  const onPointerUp = () => {
    drag.current = null;
  };

  const onKey = (e: ReactKeyboardEvent) => {
    setKeys(true);
    const step = e.shiftKey ? 24 : 6;
    const moves: Record<string, [number, number]> = { ArrowLeft: [step, 0], ArrowRight: [-step, 0], ArrowUp: [0, step], ArrowDown: [0, -step] };
    const m = moves[e.key];
    if (m) {
      e.preventDefault();
      setView((v) => clamp({ ...v, x: v.x + m[0], y: v.y + m[1] }));
    } else if (e.key === "+" || e.key === "=") {
      e.preventDefault();
      zoomTo(view.zoom * 1.1);
    } else if (e.key === "-" || e.key === "_") {
      e.preventDefault();
      zoomTo(view.zoom / 1.1);
    }
  };

  const save = async () => {
    if (!picture || !img) {
      return;
    }
    setSaving(true);
    setError(null);
    try {
      const blob = await encodeCrop(picture.image, cropRect(view, img, stage));
      await onSave(blob);
    } catch (e) {
      // The server's refusal keeps its hint; anything else is shown by its message.
      setError(e instanceof ApiError || !(e instanceof Error) ? e : e.message);
    } finally {
      setSaving(false);
    }
  };

  const s = img ? baseScale(img, stage) * view.zoom : 1;
  return (
    <Modal
      open={!!picture}
      onClose={onClose}
      locked={saving}
      title="Crop picture"
      width={stage + 40}
      footer={
        <>
          <Button size="pill" block disabled={saving} onClick={onClose}>
            Cancel
          </Button>
          <Button tone="primary" size="pill" block busy={saving} disabled={!picture} onClick={() => void save()}>
            Save
          </Button>
        </>
      }
    >
      <div className="crop">
        <div
          ref={stageEl}
          className={keys ? "crop-stage is-keys" : "crop-stage"}
          style={{ width: stage, height: stage }}
          tabIndex={0}
          role="application"
          aria-label="Picture position"
          aria-roledescription="crop area"
          data-autofocus
          onPointerDown={onPointerDown}
          onPointerMove={onPointerMove}
          onPointerUp={onPointerUp}
          onPointerCancel={onPointerUp}
          onKeyDown={onKey}
          // Tab arriving here lets its key go on the stage; any key means the keyboard is in use.
          onKeyUp={() => setKeys(true)}
          onBlur={() => setKeys(false)}
        >
          {picture && img ? (
            <img
              src={picture.url}
              alt=""
              draggable={false}
              style={{ width: img.w * s, height: img.h * s, transform: `translate(${view.x}px, ${view.y}px)` }}
            />
          ) : null}
          <div className="crop-ring" aria-hidden="true" />
        </div>
        <div className="crop-zoom-row">
          <Icon name="photo" size={13} className="crop-zoom-mark" />
          <input
            className="crop-zoom"
            type="range"
            min={1}
            max={CROP_MAX_ZOOM}
            step={0.01}
            value={view.zoom}
            onChange={(e) => zoomTo(Number(e.target.value))}
            aria-label="Zoom"
            disabled={!picture}
            style={{ ["--fill" as string]: `${((view.zoom - 1) / (CROP_MAX_ZOOM - 1)) * 100}%` }}
          />
          <Icon name="photo" size={18} className="crop-zoom-mark" />
        </div>
        <ErrorLine error={error} />
      </div>
    </Modal>
  );
}

/** Draws the crop at 512×512 and encodes it under the server's limit: WebP, else JPEG. */
export async function encodeCrop(image: CanvasImageSource, r: { sx: number; sy: number; side: number }): Promise<Blob> {
  const canvas = document.createElement("canvas");
  canvas.width = CROP_OUT;
  canvas.height = CROP_OUT;
  const ctx = canvas.getContext("2d");
  if (!ctx) {
    throw new Error("This browser can't prepare the picture.");
  }
  ctx.imageSmoothingQuality = "high";
  ctx.drawImage(image, r.sx, r.sy, r.side, r.side, 0, 0, CROP_OUT, CROP_OUT);
  let flattened = false;
  for (const quality of [0.9, 0.8, 0.7, 0.55, 0.4]) {
    let blob = await toBlob(canvas, "image/webp", quality);
    // Safari answers a WebP request with a PNG, far larger: use JPEG there, on white, since JPEG
    // has no transparency.
    if (!blob || blob.type !== "image/webp") {
      if (!flattened) {
        ctx.globalCompositeOperation = "destination-over";
        ctx.fillStyle = "#ffffff";
        ctx.fillRect(0, 0, CROP_OUT, CROP_OUT);
        ctx.globalCompositeOperation = "source-over";
        flattened = true;
      }
      blob = await toBlob(canvas, "image/jpeg", quality);
    }
    if (blob && blob.size <= AVATAR_MAX_BYTES && (blob.type === "image/webp" || blob.type === "image/jpeg")) {
      return blob;
    }
  }
  throw new Error("That picture is too detailed to save small enough. Zoom in, or choose another.");
}

function toBlob(canvas: HTMLCanvasElement, type: string, quality: number): Promise<Blob | null> {
  return new Promise((resolve) => canvas.toBlob(resolve, type, quality));
}
