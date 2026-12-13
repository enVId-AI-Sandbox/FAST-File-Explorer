// Built-in themes. Each id has a matching [data-theme="id"] block in
// src/styles/tokens.css; `swatch` is only used for the preview in Settings.

export interface ThemeInfo {
  id: string;
  name: string;
  dark: boolean;
  /** background, surface, text, accent: for the preview card. */
  swatch: [string, string, string, string];
}

export const THEMES: ThemeInfo[] = [
  { id: "dark", name: "Glass Dark", dark: true, swatch: ["#1c1c1c", "#272727", "#f2f2f2", "#4cc2ff"] },
  { id: "light", name: "Glass Light", dark: false, swatch: ["#eef1f5", "#ffffff", "#1b1b1b", "#0067c0"] },
  { id: "midnight", name: "Midnight", dark: true, swatch: ["#0b1220", "#111a2e", "#e6edf7", "#5aa9ff"] },
  { id: "graphite", name: "Graphite", dark: true, swatch: ["#121212", "#1b1b1b", "#e8e8e8", "#b8b8b8"] },
  { id: "nord", name: "Nord", dark: true, swatch: ["#2e3440", "#3b4252", "#eceff4", "#88c0d0"] },
  { id: "dracula", name: "Dracula", dark: true, swatch: ["#21222c", "#282a36", "#f8f8f2", "#bd93f9"] },
  { id: "solarized-dark", name: "Solarized Dark", dark: true, swatch: ["#002b36", "#073642", "#eee8d5", "#2aa198"] },
  { id: "forest", name: "Forest", dark: true, swatch: ["#10190f", "#182518", "#e3efe0", "#6fcf7a"] },
  { id: "solarized-light", name: "Solarized Light", dark: false, swatch: ["#eee8d5", "#fdf6e3", "#073642", "#1d78bd"] },
  { id: "sepia", name: "Sepia", dark: false, swatch: ["#e9dfcc", "#f6efe0", "#3b2f1e", "#a8631a"] },
  { id: "rose", name: "Rose", dark: false, swatch: ["#f6e8ee", "#fff7fa", "#3a1d2a", "#d6336c"] },
  { id: "win11-dark", name: "Windows 11 Dark", dark: true, swatch: ["#202020", "#2b2b2b", "#ffffff", "#4cc2ff"] },
  { id: "win11-light", name: "Windows 11 Light", dark: false, swatch: ["#f3f3f3", "#ffffff", "#1a1a1a", "#005fb8"] },
  { id: "win10-dark", name: "Windows 10 Dark", dark: true, swatch: ["#191919", "#202020", "#ffffff", "#0074d1"] },
  { id: "win10-light", name: "Windows 10 Light", dark: false, swatch: ["#f0f0f0", "#ffffff", "#000000", "#0074d1"] },
  { id: "win10-slate", name: "Windows 10 Slate", dark: true, swatch: ["#141a21", "#1b232c", "#eef3f8", "#2899f5"] },
  { id: "win7-light", name: "Windows 7 Aero Light", dark: false, swatch: ["#e9f1f9", "#ffffff", "#0e1520", "#136bb8"] },
  { id: "win7-dark", name: "Windows 7 Aero Night", dark: true, swatch: ["#141e2b", "#1b2736", "#f2f7fc", "#52b2ff"] },
  { id: "winxp-light", name: "Windows XP Light", dark: false, swatch: ["#ece9d8", "#ffffff", "#111111", "#0054e3"] },
  { id: "winxp-dark", name: "Windows XP Slate Dark", dark: true, swatch: ["#1e2636", "#252f42", "#f3f6fc", "#4c9dff"] },
  { id: "win95-light", name: "Windows 95 Classic", dark: false, swatch: ["#c0c0c0", "#ffffff", "#000000", "#000080"] },
  { id: "win95-dark", name: "Windows 95 Dark", dark: true, swatch: ["#262626", "#1e1e1e", "#f5f5f5", "#5cb8ff"] },
  { id: "mac-glass-dark", name: "macOS Liquid Glass Dark", dark: true, swatch: ["#141820", "#1c222e", "#f5f7fb", "#52a8ff"] },
  { id: "mac-glass-light", name: "macOS Liquid Glass Light", dark: false, swatch: ["#e8eef6", "#f8fbff", "#101620", "#0066d6"] },
  { id: "mac-dark", name: "macOS Dark", dark: true, swatch: ["#1e1e1e", "#2a2a2c", "#f5f5f7", "#0071e3"] },
  { id: "mac-light", name: "macOS Light", dark: false, swatch: ["#ececec", "#ffffff", "#1d1d1f", "#0066d6"] },
  { id: "mac-classic-light", name: "Classic Mac OS", dark: false, swatch: ["#dddddd", "#ffffff", "#000000", "#3355aa"] },
  { id: "mac-classic-dark", name: "Classic Mac OS Dark", dark: true, swatch: ["#242428", "#1c1c20", "#f4f4f6", "#7ea6ff"] },
  { id: "adwaita-dark", name: "GNOME Dark", dark: true, swatch: ["#1e1e1e", "#2e2e32", "#ffffff", "#78aeed"] },
  { id: "adwaita-light", name: "GNOME Light", dark: false, swatch: ["#fafafb", "#ffffff", "#2e3436", "#1c71d8"] },
  { id: "breeze-dark", name: "KDE Breeze Dark", dark: true, swatch: ["#232629", "#1b1e20", "#eff0f1", "#3daee9"] },
  { id: "breeze-light", name: "KDE Breeze Light", dark: false, swatch: ["#eff0f1", "#fcfcfc", "#232629", "#166fa3"] },
  { id: "xfce-dark", name: "XFCE Dark", dark: true, swatch: ["#24272b", "#2d3136", "#f1f3f5", "#69a7f5"] },
  { id: "xfce-light", name: "XFCE Light", dark: false, swatch: ["#e8e8e8", "#ffffff", "#1c1e21", "#2d6ec2"] },
  { id: "material-dark", name: "Google Dark", dark: true, swatch: ["#131314", "#1e1f20", "#e3e3e3", "#a8c7fa"] },
  { id: "material-light", name: "Google Light", dark: false, swatch: ["#ffffff", "#f0f4f9", "#1f1f1f", "#0b57d0"] },
  { id: "oneui-dark", name: "Samsung Dark", dark: true, swatch: ["#000000", "#171717", "#fafafa", "#1f6fe0"] },
  { id: "oneui-light", name: "Samsung Light", dark: false, swatch: ["#f2f2f2", "#fcfcfc", "#252525", "#0068d9"] },
  { id: "ios-dark", name: "iOS Dark", dark: true, swatch: ["#000000", "#1c1c1e", "#ffffff", "#0071e3"] },
  { id: "ios-light", name: "iOS Light", dark: false, swatch: ["#f2f2f7", "#ffffff", "#000000", "#0066d6"] },
  { id: "contrast-dark", name: "High contrast (dark)", dark: true, swatch: ["#000000", "#000000", "#ffffff", "#ffff00"] },
  { id: "contrast-light", name: "High contrast (light)", dark: false, swatch: ["#ffffff", "#ffffff", "#000000", "#0000cc"] },
];

/** The theme to apply for a saved id; "system" follows the OS color scheme. */
export function resolveTheme(id: string, systemDark: boolean): string {
  if (id === "system") return systemDark ? "dark" : "light";
  return THEMES.some((t) => t.id === id) ? id : "dark";
}
