import type { MediaItem, TransformAction } from "../types";

export interface MediaTransformState {
  rotation: number;
  flip_h: boolean;
  flip_v: boolean;
}

export function normalizeRotation(deg: number | undefined | null): number {
  const raw = Number.isFinite(Number(deg)) ? Math.round(Number(deg)) : 0;
  const rem = ((raw % 360) + 360) % 360;
  if (rem === 90 || rem === 180 || rem === 270) return rem;
  return 0;
}

export function getItemTransform(
  item: Pick<MediaItem, "rotation" | "flip_h" | "flip_v"> | null | undefined,
): MediaTransformState {
  return {
    rotation: normalizeRotation(item?.rotation ?? 0),
    flip_h: Boolean(item?.flip_h),
    flip_v: Boolean(item?.flip_v),
  };
}

export function hasCustomTransform(
  item: Pick<MediaItem, "rotation" | "flip_h" | "flip_v"> | null | undefined,
): boolean {
  if (!item) return false;
  return (
    normalizeRotation(item.rotation) !== 0 ||
    Boolean(item.flip_h) ||
    Boolean(item.flip_v)
  );
}

/**
 * Applies a rotate or flip action in visual display coordinates.
 * Canonical representation renders with CSS `rotate(Rdeg) scaleX(fx) scaleY(fy)`.
 */
export function applyTransformAction(
  current: Pick<MediaItem, "rotation" | "flip_h" | "flip_v"> | null | undefined,
  action: TransformAction,
): MediaTransformState {
  if (action === "reset") {
    return { rotation: 0, flip_h: false, flip_v: false };
  }

  let rotation = normalizeRotation(current?.rotation ?? 0);
  let flip_h = Boolean(current?.flip_h);
  let flip_v = Boolean(current?.flip_v);

  if (action === "cw90") {
    rotation = (rotation + 90) % 360;
  } else if (action === "ccw90") {
    rotation = (rotation + 270) % 360;
  } else if (action === "rot180") {
    rotation = (rotation + 180) % 360;
  } else if (action === "flipH") {
    if (rotation % 180 === 0) {
      flip_h = !flip_h;
    } else {
      flip_v = !flip_v;
    }
  } else if (action === "flipV") {
    if (rotation % 180 === 0) {
      flip_v = !flip_v;
    } else {
      flip_h = !flip_h;
    }
  }

  // Fold double-flip (180deg) into rotation so D4 identity checks stay canonical.
  if (flip_h && flip_v) {
    rotation = (rotation + 180) % 360;
    flip_h = false;
    flip_v = false;
  }

  return { rotation, flip_h, flip_v };
}

export function buildCssTransform(
  rotation?: number,
  flipH?: boolean,
  flipV?: boolean,
  extraScale = 1,
): string | undefined {
  const rot = normalizeRotation(rotation);
  const sx = (flipH ? -1 : 1) * extraScale;
  const sy = (flipV ? -1 : 1) * extraScale;
  const parts: string[] = [];
  if (rot !== 0) {
    parts.push(`rotate(${rot}deg)`);
  }
  if (sx !== 1 || sy !== 1) {
    if (sx === sy) {
      parts.push(`scale(${sx})`);
    } else {
      parts.push(`scale(${sx}, ${sy})`);
    }
  }
  return parts.length > 0 ? parts.join(" ") : undefined;
}
