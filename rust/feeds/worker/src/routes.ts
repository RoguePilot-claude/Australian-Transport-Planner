// What the app may ask for, and the Worker's settings: shared by the front door and the hub.

import routesJson from "./routes.json";
import type { FeedHub } from "./hub";

export interface Env {
  HUB: DurableObjectNamespace<FeedHub>;
  MELBOURNE_KEY?: string;
  SYDNEY_KEY?: string;
  AUCKLAND_KEY?: string;
  CANBERRA_KEY?: string;
  STATUS_TOKEN?: string;
  REQUIRE_CLIENT?: string;
  PER_IP_PER_MINUTE?: string;
  /// Testing only (.dev.vars): send every agency request to `<this>/<agency host>/<path>`.
  UPSTREAM_OVERRIDE?: string;
}

export interface Route {
  city: string;
  kind: "trips" | "alerts" | "positions" | "timetable";
  route: string;
  url: string;
  key: boolean;
}

export const ROUTES = new Map<string, Route>((routesJson as Route[]).map((r) => [r.route, r]));
export const LIVE = new Map<string, Route>([...ROUTES].filter(([, r]) => r.kind !== "timetable"));

export function keyFor(env: Env, city: string): string | undefined {
  const k = (env as unknown as Record<string, string | undefined>)[`${city.toUpperCase()}_KEY`];
  return k && k.trim() ? k.trim() : undefined;
}

export function upstreamFor(env: Env, url: string): string {
  if (!env.UPSTREAM_OVERRIDE) return url;
  return `${env.UPSTREAM_OVERRIDE.replace(/\/+$/, "")}/${url.split("://")[1] ?? url}`;
}

