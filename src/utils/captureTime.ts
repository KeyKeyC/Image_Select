// Preserve the day recorded by the camera, even if the timestamp includes an offset.
// Naive timestamps are local for the timeline and UTC for camera-to-camera burst deltas.
function parseCaptureTime(raw?: string | null, forBurst = false) {
  if (!raw) return null;
  const match = /^(\d{4})([-:])(\d{2})\2(\d{2})(?:[ T](\d{2}):(\d{2}):(\d{2})(?:[.,](\d+))?(Z|([+-])(\d{2})(?::?(\d{2}))?)?)?$/i.exec(raw.trim());
  if (!match) return null;
  const [, y, , mo, d, h, mi, s, fraction = "", zone, sign, zoneHour = "0", zoneMinute = "0"] = match;
  if (forBurst && !h) return null;
  const year = Number(y), month = Number(mo), day = Number(d);
  const hour = Number(h ?? 0), minute = Number(mi ?? 0), second = Number(s ?? 0);
  if (year < 1 || hour > 23 || minute > 59 || second > 59 ||
      Number(zoneHour) > 23 || Number(zoneMinute) > 59) return null;
  const part = Number(fraction.slice(0, 3).padEnd(3, "0"));
  const utc = new Date(0);
  utc.setUTCFullYear(year, month - 1, day);
  utc.setUTCHours(hour, minute, second, part);
  if (utc.getUTCFullYear() !== year || utc.getUTCMonth() !== month - 1 || utc.getUTCDate() !== day) return null;
  const offset = (sign === "-" ? -1 : 1) * (Number(zoneHour) * 60 + Number(zoneMinute));
  const ms = zone || forBurst ? utc.getTime() - offset * 60_000 :
    new Date(year, month - 1, day, hour, minute, second, part).getTime();
  return { day: `${y}-${mo}-${d}`, ms: year >= 100 && ms > 0 ? ms : null };
}

export function captureDay(raw?: string | null) {
  return parseCaptureTime(raw)?.day ?? "";
}

export function parseExifDateMs(raw?: string | null) {
  return parseCaptureTime(raw)?.ms ?? null;
}

export function parseExifTimestampMs(raw?: string | null) {
  return parseCaptureTime(raw, true)?.ms ?? null;
}
