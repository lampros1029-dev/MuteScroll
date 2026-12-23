import { defineTheme } from "@astryxdesign/core/theme";
import { neutralTheme } from "@astryxdesign/theme-neutral";

export const mutescrollTheme = defineTheme({
  name: "mutescroll",
  extends: neutralTheme,
  typography: {
    heading: {
      family: "Iowan Old Style",
      fallbacks: '"Palatino Linotype", Palatino, "Book Antiqua", Georgia, serif',
    },
    body: {
      family: "ui-sans-serif",
      fallbacks: 'system-ui, "Segoe UI", Roboto, Arial, sans-serif',
    },
    code: {
      family: "ui-monospace",
      fallbacks: '"Cascadia Mono", Consolas, monospace',
    },
  },
  motion: { fast: 175, medium: 410, slow: 975, ratio: 0.75 },
  tokens: {
    "--color-background-body": ["#f6f2ea", "#14130f"],
    "--color-background-surface": ["#fbf9f4", "#1c1a15"],
    "--color-background-card": ["#fbf9f4", "#1c1a15"],
    "--color-background-muted": ["#ece6d9", "#221f19"],
    "--color-text-primary": ["#1d1b16", "#ece7dc"],
    "--color-text-secondary": ["#4b473d", "#bdb7a8"],
    "--color-border": ["#d6cebe", "#3a372f"],
    "--color-accent": ["#b3361b", "#ff8a5c"],
    "--color-text-accent": ["#b3361b", "#ff8a5c"],
    "--color-on-accent": ["#fffaf4", "#1d1b16"],
    "--color-accent-muted": ["rgba(179,54,27,0.12)", "rgba(255,138,92,0.16)"],
    "--radius-element": "8px",
    "--radius-container": "12px",
  },
  localTokens: {
    "--ms-stage": "#100e0c",
    "--ms-stage-text": "#f3efe6",
    "--ms-inset-bar": "inset 0 -3px 0 #b3361b",
    "--ms-copy-hover-bg": "#ff8a5c",
    "--ms-copy-hover-fg": "#1d1b16",
    "--ms-reading-size": "1.0625rem",
    "--ms-reading-leading": "1.62",
  },
});
