/**
 * Navigation icons and the MuteScroll mark. Plain SVG components (Astryx
 * `IconType`), stroked in `currentColor`, so they follow the theme tokens.
 */
import type { SVGProps } from "react";

type Props = SVGProps<SVGSVGElement>;

function Stroke({ children, ...props }: Props) {
  return (
    <svg
      xmlns="http://www.w3.org/2000/svg"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth={1.6}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      focusable="false"
      {...props}
    >
      {children}
    </svg>
  );
}

export function HomeIcon(props: Props) {
  return (
    <Stroke {...props}>
      <path d="M3.5 10.5 12 4l8.5 6.5" />
      <path d="M5.5 9v10.5h13V9" />
      <path d="M10 19.5v-5h4v5" />
    </Stroke>
  );
}

export function AddIcon(props: Props) {
  return (
    <Stroke {...props}>
      <path d="M7 3.5h7l4 4v13H7z" />
      <path d="M14 3.5v4h4" />
      <path d="M12.5 11v6M9.5 14h6" />
    </Stroke>
  );
}

export function SearchIcon(props: Props) {
  return (
    <Stroke {...props}>
      <circle cx="10.5" cy="10.5" r="6" />
      <path d="m15 15 5 5" />
    </Stroke>
  );
}

export function AskIcon(props: Props) {
  return (
    <Stroke {...props}>
      <path d="M4.5 5.5h15v10h-8l-4.5 4v-4H4.5z" />
      <path d="M8.5 9.5h7M8.5 12h4.5" />
    </Stroke>
  );
}

export function ProfileIcon(props: Props) {
  return (
    <Stroke {...props}>
      <circle cx="12" cy="8.5" r="3.5" />
      <path d="M5 19.5c1.2-3.6 4-5.5 7-5.5s5.8 1.9 7 5.5" />
    </Stroke>
  );
}

export function LibraryIcon(props: Props) {
  return (
    <Stroke {...props}>
      <path d="M4.5 4.5h4v15h-4zM10 4.5h4v15h-4z" />
      <path d="m15.5 5.2 3.8-1 3 14.6-3.8 1z" />
    </Stroke>
  );
}

export function ConnectIcon(props: Props) {
  return (
    <Stroke {...props}>
      <path d="M9 3.5v4M15 3.5v4" />
      <path d="M6.5 7.5h11v3a5.5 5.5 0 0 1-11 0z" />
      <path d="M12 16v4.5" />
    </Stroke>
  );
}

export function DownloadIcon(props: Props) {
  return (
    <Stroke {...props}>
      <path d="M12 3.5v11" />
      <path d="m7.5 10 4.5 4.5 4.5-4.5" />
      <path d="M4.5 16.5v3h15v-3" />
    </Stroke>
  );
}

export function HelpIcon(props: Props) {
  return (
    <Stroke {...props}>
      <circle cx="12" cy="12" r="8.5" />
      <path d="M9.6 9.5a2.5 2.5 0 1 1 3.4 2.3c-.6.3-1 .8-1 1.5v.4" />
      <path d="M12 16.8v.2" />
    </Stroke>
  );
}

export function SettingsIcon(props: Props) {
  return (
    <Stroke {...props}>
      <path d="M4.5 7h9M17.5 7h2M4.5 17h2M10.5 17h9" />
      <circle cx="15.5" cy="7" r="2" />
      <circle cx="8.5" cy="17" r="2" />
    </Stroke>
  );
}

export function RepairIcon(props: Props) {
  return (
    <Stroke {...props}>
      <path d="M14.5 4.5a4 4 0 0 0-4.8 5.3L4 15.5 8.5 20l5.7-5.7a4 4 0 0 0 5.3-4.8l-2.7 2.7-2.6-.6-.6-2.6z" />
    </Stroke>
  );
}

/**
 * The three-bar mark from the site icon: ink tile, paper bars, the accent
 * middle bar. Colours come from theme tokens.
 */
export function MuteScrollMark({ size = 40, title }: { size?: number; title?: string }) {
  return (
    <svg
      xmlns="http://www.w3.org/2000/svg"
      viewBox="0 0 64 64"
      width={size}
      height={size}
      role={title ? "img" : undefined}
      aria-hidden={title ? undefined : true}
      aria-label={title}
      focusable="false"
    >
      <rect x="0" y="0" width="64" height="64" rx="14" style={{ fill: "var(--ms-stage)" }} />
      <rect x="14" y="17" width="36" height="6" rx="3" style={{ fill: "var(--ms-stage-text)" }} />
      <rect
        className="ms-mark-breath"
        x="14"
        y="29"
        width="28"
        height="6"
        rx="3"
        style={{ fill: "var(--ms-copy-hover-bg)" }}
      />
      <rect x="14" y="41" width="20" height="6" rx="3" style={{ fill: "var(--ms-stage-text)" }} />
    </svg>
  );
}
