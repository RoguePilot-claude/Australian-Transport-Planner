// atp-feeds Worker: the front door. Checks the path against the app's own list (routes.json,
// printed by `atp-feeds --routes` from the core crate), sends open timetable zips to the
// agency, streams Sydney's keyed zips with our key, and hands live feeds to the one FeedHub.

import { FeedHub } from "./hub";
import { agencyHeaders } from "./config";
import { Env, ROUTES, keyFor, upstreamFor } from "./routes";

export { FeedHub };

// Rough per-address counts, in this Worker instance's memory only: cheap, not exact.
const seen = new Map<string, { start: number; n: number }>();
function tooMany(who: string, limit: number, window = 60_000): boolean {
  const now = Date.now();
  let s = seen.get(who);
  if (!s || now - s.start >= window) {
    if (seen.size > 10_000) seen.clear();
    s = { start: now, n: 0 };
    seen.set(who, s);
  }
  return ++s.n > limit;
}

const plain = (status: number, text: string, extra: Record<string, string> = {}) =>
  new Response(text, { status, headers: { "Cache-Control": "no-store", ...extra } });

function hub(env: Env) {
  return env.HUB.get(env.HUB.idFromName("all"), { locationHint: "oc" });
}

export default {
  async fetch(request: Request, env: Env): Promise<Response> {
    const url = new URL(request.url);
    if (request.method !== "GET" && request.method !== "HEAD") return plain(405, "GET only");
    if (url.pathname === "/healthz") return plain(200, "ok");
    if (url.pathname === "/status") {
      const token = env.STATUS_TOKEN;
      if (!token || request.headers.get("Authorization") !== `Bearer ${token}`) return plain(404, "not found");
      return hub(env).fetch(new Request("https://hub/status"));
    }
    const r = ROUTES.get(url.pathname);
    if (!r) return plain(404, "not one of the app's feeds");
    if (env.REQUIRE_CLIENT === "1" && !request.headers.get("X-ATP-Client")) return plain(403, "app only");
    const ip = request.headers.get("CF-Connecting-IP") ?? "local";
    if (tooMany(ip, Number(env.PER_IP_PER_MINUTE ?? "300"))) return plain(429, "slow down", { "Retry-After": "60" });

    if (r.kind !== "timetable") {
      // Only what the hub needs from the phone: the path and If-None-Match.
      const h = new Headers();
      const inm = request.headers.get("If-None-Match");
      if (inm) h.set("If-None-Match", inm);
      return hub(env).fetch(new Request(`https://hub${r.route}`, { method: request.method, headers: h }));
    }

    // Timetables. Open downloads: straight to the agency, none of our requests or bytes.
    if (!r.key) return new Response(null, { status: 302, headers: { Location: upstreamFor(env, r.url) } });
    // Keyed (Sydney): fetch with our key and stream the body through, Range passed on.
    const key = keyFor(env, r.city);
    if (!key) return plain(503, "timetable not available (no key configured)", { "Retry-After": "600" });
    // Every one of these is a call with our key: a phone needs a handful a week, so few an
    // hour from one address, and each counts against the agency's budget in the hub.
    if (tooMany(`tt ${ip}`, 60, 3_600_000)) return plain(429, "slow down", { "Retry-After": "3600" });
    const allowed = await hub(env).fetch(new Request(`https://hub/take-timetable?city=${r.city}`));
    if (!allowed.ok) return plain(429, "timetable downloads are used up for now", { "Retry-After": "3600" });
    const h = new Headers(agencyHeaders(r.city, key));
    const range = request.headers.get("Range");
    if (range) h.set("Range", range);
    let resp: Response;
    try {
      resp = await fetch(upstreamFor(env, r.url), { method: request.method, headers: h });
    } catch (e) {
      return plain(502, `agency unreachable: ${e instanceof Error ? e.message : "error"}`);
    }
    // Gone from the agency's site: said as such, so the app leaves that part out rather than
    // keep an old timetable waiting for it.
    if (resp.status === 404 || resp.status === 410) return plain(410, "the agency no longer has this timetable");
    if (!resp.ok) return plain(502, `agency answered HTTP ${resp.status}`, { "Retry-After": "600" });
    const out = new Headers({ "Content-Type": "application/zip", "Cache-Control": "no-store" });
    for (const n of ["Content-Length", "Content-Range", "Accept-Ranges", "ETag", "Last-Modified"]) {
      const v = resp.headers.get(n);
      if (v) out.set(n, v);
    }
    return new Response(resp.body, { status: resp.status, headers: out });
  },
} satisfies ExportedHandler<Env>;
