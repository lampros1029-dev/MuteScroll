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
    // Warm status colours (6.1): info is the paper's own sunk tone with ink text (no cool
    // blue-slate, UX3-16), olive success, ochre warning; red stays the accent's brick for
    // errors. Pairs are checked in contrast.test.ts.
    "--color-info": ["#4b473d", "#bdb7a8"],
    "--color-info-muted": ["#ece6d9", "#221f19"],
    "--color-on-info-muted": ["#1d1b16", "#ece7dc"],
    "--color-text-info": ["#4b473d", "#bdb7a8"],
    "--color-success": ["#4f6b2e", "#9cbc6e"],
    "--color-success-muted": ["#e4e8d2", "#222a19"],
    "--color-on-success-muted": ["#2e4117", "#c9dba9"],
    "--color-text-success": ["#40592a", "#b5cf8f"],
    "--color-warning": ["#c98a1b", "#e0ab4a"],
    "--color-warning-muted": ["#f3e2bf", "#33281a"],
    "--color-on-warning-muted": ["#4a3305", "#efd29c"],
    "--color-text-warning": ["#7a5208", "#ebc27a"],
    // A 3 px ring (6.11).
    "--focus-outline-width": "3px",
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
