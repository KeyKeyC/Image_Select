import { invoke } from "@tauri-apps/api/core";
import type { MediaItem } from "../types";
import { mediaTarget } from "./matches";
import { fileName, type ProofStyle } from "./proofs";
import { normalizeRotation } from "./transform";

export interface ExportResult {
  code: string;
  files: number;
  bytes: number;
  path: string;
  count: number;
  format: ProofStyle["format"];
}
export interface ExportStep { done: number; committing: boolean }

export function pageCapacity(style: ProofStyle) {
  return style.format === "album" ? 1 : style.columns * (style.columns + 1);
}

function newCode() {
  const bytes = crypto.getRandomValues(new Uint8Array(5));
  return Array.from(bytes, b => b.toString(16).padStart(2, "0")).join("").toUpperCase();
}

function canvas(w: number, h: number) {
  const surface = document.createElement("canvas");
  surface.width = w;
  surface.height = h;
  const context = surface.getContext("2d", { alpha: false });
  if (!context) throw new Error("没有可用的画布。");
  context.imageSmoothingQuality = "high";
  return context;
}

function renderPhoto(
  ctx: CanvasRenderingContext2D, image: ImageBitmap, item: MediaItem, watermark: string,
  x: number, y: number, width: number, height: number
) {
  const rotation = normalizeRotation(item.rotation);
  const sideways = rotation % 180 !== 0;
  const w = sideways ? image.height : image.width;
  const h = sideways ? image.width : image.height;
  const scale = Math.min(width / w, height / h);
  ctx.save();
  ctx.translate(x + width / 2, y + height / 2);
  ctx.save();
  ctx.rotate(rotation * Math.PI / 180);
  ctx.scale(item.flip_h ? -scale : scale, item.flip_v ? -scale : scale);
  ctx.drawImage(image, -image.width / 2, -image.height / 2);
  ctx.restore();
  if (watermark) {
    // Bake the mark into the shared pixels, not into a removable HTML overlay.
    const font = Math.min(w * scale * .085, h * scale * .10);
    ctx.font = "600 " + font + "px system-ui, sans-serif";
    ctx.textAlign = "center";
    ctx.textBaseline = "middle";
    ctx.fillStyle = "rgba(255,255,255,.65)";
    ctx.shadowColor = "rgba(0,0,0,.65)";
    ctx.shadowBlur = font * .18;
    ctx.shadowOffsetY = font * .05;
    ctx.fillText(watermark, 0, 0, w * scale * .84);
  }
  ctx.restore();
}

function truncated(ctx: CanvasRenderingContext2D, text: string, width: number) {
  if (ctx.measureText(text).width <= width) return text;
  const chars = Array.from(text);
  for (let n = Math.min(22, Math.floor(chars.length / 2)); n > 0; n--) {
    const short = chars.slice(0, n).join("") + "…" + chars.slice(-n).join("");
    if (ctx.measureText(short).width <= width) return short;
  }
  return "…";
}

function sheet(style: ProofStyle, code: string, page: number, count: number) {
  const margin = 64, gap = 26, width = 2160;
  const capacity = pageCapacity(style);
  const rows = Math.ceil(Math.min(count - page * capacity, capacity) / style.columns);
  const cell = Math.floor((width - margin * 2 - (style.columns - 1) * gap) / style.columns);
  const picture = Math.floor(cell * .78);
  const stride = picture + 92;
  const height = 244 + rows * stride;
  const ctx = canvas(width, height);
  const [paper, text, muted, tile, accent] = style.dark ?
    ["#191a19", "#f6f4ea", "#b5b7ae", "#252624", "#efbd77"] :
    ["#f8f7f3", "#21241e", "#60645c", "#ecebe6", "#8c5114"];
  ctx.fillStyle = paper;
  ctx.fillRect(0, 0, width, height);
  ctx.fillStyle = accent;
  ctx.font = "600 29px monospace";
  ctx.fillText("PHOTO PROOFS    /    IS-" + code, margin, 62);
  ctx.fillStyle = text;
  ctx.font = '600 60px Georgia, "Songti SC", serif';
  ctx.fillText(truncated(ctx, style.title, width - margin * 2 - 400), margin, 146);
  ctx.textAlign = "right";
  ctx.font = "500 38px monospace";
  ctx.fillText(String(page + 1).padStart(2, "0") + " / " + String(Math.ceil(count / capacity)).padStart(2, "0"),
    width - margin, 142);
  ctx.fillStyle = muted;
  ctx.font = "30px system-ui, sans-serif";
  ctx.fillText("共 " + count + " 张", width - margin, height - 39);
  ctx.textAlign = "left";
  ctx.fillText("请回复册号 IS-" + code + " 和选中的照片编号", margin, height - 39);
  return {
    ctx,
    draw(image: ImageBitmap, item: MediaItem, i: number) {
      const offset = i % capacity;
      const x = margin + offset % style.columns * (cell + gap);
      const y = 190 + Math.floor(offset / style.columns) * stride;
      ctx.fillStyle = tile;
      ctx.fillRect(x, y, cell, picture);
      renderPhoto(ctx, image, item, style.watermark, x, y, cell, picture);
      ctx.fillStyle = text;
      ctx.font = "600 34px monospace";
      ctx.fillText(String(i + 1).padStart(4, "0"), x, y + picture + 45);
      if (style.names) {
        ctx.fillStyle = muted;
        ctx.font = "27px system-ui, sans-serif";
        ctx.fillText(truncated(ctx, fileName(item), cell - 108), x + 108, y + picture + 44);
      }
    }
  };
}

async function append(code: string, part: number, ctx: CanvasRenderingContext2D) {
  try {
    const blob = await new Promise<Blob>((resolve, reject) => {
      ctx.canvas.toBlob(data => data ? resolve(data) : reject(new Error("JPEG 编码失败。")), "image/jpeg", .88);
    });
    await invoke("append_proof", new Uint8Array(await blob.arrayBuffer()), {
      headers: { "x-proof-code": code, "x-proof-part": String(part) },
    });
  } finally {
    ctx.canvas.width = ctx.canvas.height = 0;
  }
}

export async function exportProof(
  dest: string, items: MediaItem[], style: ProofStyle, signal: AbortSignal,
  report: (step: ExportStep) => void
): Promise<ExportResult> {
  const code = newCode();
  const perPage = pageCapacity(style);
  const options = {
    title: style.title, code, dark: style.dark, names: style.names, per_page: perPage,
    quota: style.format === "album" ? style.quota : 0,
  };
  await invoke("start_proof", { dest, options, targets: items.map(mediaTarget) });
  try {
    for (let start = 0; start < items.length; start += perPage) {
      signal.throwIfAborted();
      const part = start / perPage;
      const page = perPage === 1 ? null : sheet(style, code, part, items.length);
      for (let i = start; i < Math.min(items.length, start + perPage); i++) {
        signal.throwIfAborted();
        const bytes = await invoke<ArrayBuffer>("proof_preview", { code, index: i });
        signal.throwIfAborted();
        const image = await createImageBitmap(new Blob([bytes], { type: "image/jpeg" }));
        try {
          const item = items[i];
          if (page) page.draw(image, item, i);
          else {
            const swap = normalizeRotation(item.rotation) % 180 !== 0;
            const w = swap ? image.height : image.width;
            const h = swap ? image.width : image.height;
            const ctx = canvas(w, h);
            renderPhoto(ctx, image, item, style.watermark, 0, 0, w, h);
            await append(code, part, ctx);
          }
        } finally {
          image.close();
        }
        report({ done: i + 1, committing: false });
      }
      signal.throwIfAborted();
      if (page) await append(code, part, page.ctx);
    }
    signal.throwIfAborted();
    report({ done: items.length, committing: true });
    const receipt = await invoke<Pick<ExportResult, "files" | "bytes" | "path">>("finish_proof", { code, commit: true });
    return { ...receipt, code, count: items.length, format: style.format };
  } catch (err) {
    await invoke("finish_proof", { code, commit: false }).catch(() => {});
    throw err;
  }
}
