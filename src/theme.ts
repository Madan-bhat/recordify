import type { UiTheme } from "./api";

/** Resolve light/dark from preference (system follows OS). */
export function resolvedTheme(theme: UiTheme): "light" | "dark" {
  if (theme === "light" || theme === "dark") return theme;
  return window.matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light";
}

/** Apply `data-theme` on `<html>` so CSS tokens update immediately. */
export function applyTheme(theme: UiTheme) {
  document.documentElement.dataset.theme = resolvedTheme(theme);
}
