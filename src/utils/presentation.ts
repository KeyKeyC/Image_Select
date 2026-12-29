export interface Presentation {
  ids: string[];
  index: number;
  selectionOnly: boolean;
}

// Freeze the visible scope when presenting. A pick may change the underlying
// "pending" filter, but must never substitute a photo from outside the show.
export function presentation(visible: string[], selected: string[], active: string | null): Presentation | null {
  const chosen = new Set(selected);
  const ids = chosen.size > 1 ? visible.filter(id => chosen.has(id)) : visible;
  if (!ids.length) return null;
  return { ids, index: active ? Math.max(0, ids.indexOf(active)) : 0, selectionOnly: chosen.size > 1 };
}

export function nextSlide(index: number, count: number, loop: boolean) {
  if (count < 2 || index < 0 || index >= count) return null;
  if (index + 1 < count) return index + 1;
  return loop ? 0 : null;
}
