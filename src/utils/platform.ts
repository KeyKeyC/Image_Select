export const IS_MAC =
  typeof navigator !== "undefined" &&
  /Mac|iPod|iPhone|iPad/i.test(navigator.platform || navigator.userAgent);

export const MOD_KEY = IS_MAC ? "⌘" : "Ctrl";

export function formatShortcut(shortcut: string): string {
  return shortcut.replace(/\bCtrl\b/g, MOD_KEY);
}
