/** 统一把解析后的浅色/深色写到 <html>：同时维护 data-theme（HeroUI 主题变量）与 .dark/.light 类。 */
export function applyTheme(resolved: "light" | "dark"): void {
  const root = document.documentElement;
  root.dataset.theme = resolved;
  root.classList.toggle("dark", resolved === "dark");
  root.classList.toggle("light", resolved === "light");
  root.style.colorScheme = resolved;
}