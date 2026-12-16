import type { NextConfig } from "next";
import {
  PHASE_DEVELOPMENT_SERVER,
  PHASE_EXPORT,
  PHASE_PRODUCTION_BUILD,
  PHASE_PRODUCTION_SERVER,
} from "next/constants";

/**
 * The browser only ever talks to same-origin `/api/v1/*`. `app/api/[...path]/route.ts` proxies
 * those calls at request time (so it can set X-Forwarded-For from the visitor Railway appended).
 * This rewrite is the fallback, applied after dynamic routes, for an `/api` path that handler
 * does not serve. Rewrites are compiled into the build, so this fallback sees `API_BASE_URL`
 * from `next build`.
 */
const apiBase = (process.env.API_BASE_URL ?? "http://localhost:8080").replace(/\/+$/, "");

/**
 * Short links for social profiles: mutescroll.xyz/ig and the rest send a visitor to /try with the
 * UTM tags the profiles used to carry in full, so analytics still see where the visit came from.
 * Temporary (307) redirects, so a target can change without browsers holding on to the old one.
 */
export const BIO_LINKS: ReadonlyArray<{ readonly path: string; readonly utmSource: string }> = [
  { path: "/ig", utmSource: "instagram" },
  { path: "/th", utmSource: "threads" },
  { path: "/bs", utmSource: "bluesky" },
  { path: "/fb", utmSource: "facebook" },
  { path: "/yt", utmSource: "youtube" },
  { path: "/li", utmSource: "linkedin" },
  { path: "/tt", utmSource: "tiktok" },
];

const paddleHosts = "https://cdn.paddle.com https://*.paddle.com";
const paddleCheckoutHosts = `${paddleHosts} https://buy.paddle.com https://sandbox-buy.paddle.com`;
/** script.js is served here. With no data-host-url, that file posts to gateway.umami.is/api/send. */
const umamiScriptHost = "https://cloud.umami.is";
const umamiCollectHost = "https://gateway.umami.is";

/**
 * React's development runtime calls eval(). Production builds do not.
 * Production phases never receive 'unsafe-eval', even if NODE_ENV was left as development.
 * `next dev` does, and so does any other non-production phase while NODE_ENV is development.
 */
function allowsUnsafeEval(phase: string): boolean {
  if (
    phase === PHASE_PRODUCTION_BUILD ||
    phase === PHASE_PRODUCTION_SERVER ||
    phase === PHASE_EXPORT
  ) {
    return false;
  }
  return phase === PHASE_DEVELOPMENT_SERVER || process.env.NODE_ENV === "development";
}

/** Next's own scripts are inline. Paddle checkout and the Umami cloud script may load from these hosts. */
function contentSecurityPolicy(phase: string): string {
  const scriptSrc = allowsUnsafeEval(phase)
    ? `script-src 'self' 'unsafe-inline' 'unsafe-eval' ${paddleCheckoutHosts} ${umamiScriptHost}`
    : `script-src 'self' 'unsafe-inline' ${paddleCheckoutHosts} ${umamiScriptHost}`;

  return [
    "default-src 'self'",
    "base-uri 'self'",
    "object-src 'none'",
    "frame-ancestors 'none'",
    scriptSrc,
    `style-src 'self' 'unsafe-inline' ${paddleHosts}`,
    `img-src 'self' data: blob: ${paddleHosts}`,
    "font-src 'self' data:",
    `connect-src 'self' ${paddleCheckoutHosts} ${umamiScriptHost} ${umamiCollectHost}`,
    `frame-src ${paddleCheckoutHosts}`,
    "form-action 'self' https://buy.paddle.com https://sandbox-buy.paddle.com",
  ].join("; ");
}

export default function nextConfig(phase: string): NextConfig {
  return {
    reactStrictMode: true,
    poweredByHeader: false,
    experimental: {
      agentUpgrade: "security",
    },
    async redirects() {
      return [
        // One host only: the campaign cookie and the Google sign-in cookie do not cross from www to the main site.
        {
          source: "/:path((?!api/).*)",
          has: [{ type: "host" as const, value: "www.mutescroll.xyz" }],
          destination: "https://mutescroll.xyz/:path",
          permanent: false,
        },
        ...BIO_LINKS.map(({ path, utmSource }) => ({
          source: path,
          destination: `/try?utm_source=${utmSource}&utm_medium=bio&utm_campaign=bio`,
          permanent: false,
        })),
      ];
    },
    async rewrites() {
      return {
        fallback: [
          {
            source: "/api/:path*",
            destination: `${apiBase}/:path*`,
          },
        ],
      };
    },
    async headers() {
      return [
        {
          source: "/:path*",
          headers: [
            { key: "X-Content-Type-Options", value: "nosniff" },
            { key: "Referrer-Policy", value: "strict-origin-when-cross-origin" },
            { key: "X-Frame-Options", value: "DENY" },
            { key: "Permissions-Policy", value: 'camera=(), microphone=(), geolocation=(), payment=(self "https://buy.paddle.com" "https://sandbox-buy.paddle.com")' },
            { key: "Content-Security-Policy", value: contentSecurityPolicy(phase) },
            { key: "Strict-Transport-Security", value: "max-age=31536000; includeSubDomains" },
          ],
        },
      ];
    },
  };
}
