// FeedHub: the one Durable Object behind every phone. It holds each city's live feeds as the
// agency's own bytes, fetches a feed only when a phone asks and it's due, and keeps every
// agency within its limits. One instance for all cities (see docs/SERVER.md for why).

import { DurableObject } from "cloudflare:workers";
import { CITIES, MAX_STALE_S, WAIT_FOR_FETCH_MS, agencyHeaders } from "./config";
import { Env, Route, LIVE, keyFor, upstreamFor } from "./routes";

interface FeedState {
  bytes?: ArrayBuffer;
  etag: string;
  fetchedAt?: number; // ms
  feedTime?: number; // the feed header's own timestamp
  failStreak: number;
  retryAt?: number;
  polls: number;
  fails: number;
  served: number;
  notModified: number;
  lastError?: string;
  inflight?: Promise<void>;
}

interface Budget {
  recent: number[];
  lastCall: number;
  day: number;
  usedToday: number;
  timetablesToday: number;
  refused: number;
}

type Saved = { day: number; usedToday: number; timetablesToday?: number };

const utcDay = (ms: number) => Math.floor(ms / 86_400_000);
const dayFrac = (ms: number) => (ms % 86_400_000) / 86_400_000;
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

export class FeedHub extends DurableObject<Env> {
  private feeds = new Map<string, FeedState>();
  private budgets = new Map<string, Budget>();

  constructor(ctx: DurableObjectState, env: Env) {
    super(ctx, env);
    const today = utcDay(Date.now());
    for (const city of Object.keys(CITIES)) {
      this.budgets.set(city, { recent: [], lastCall: 0, day: today, usedToday: 0, timetablesToday: 0, refused: 0 });
    }
    ctx.blockConcurrencyWhile(async () => {
      const saved = await ctx.storage.get<Record<string, Saved>>("budgets");
      for (const [city, s] of Object.entries(saved ?? {})) {
        const b = this.budgets.get(city);
        if (b && s.day === today) {
          b.usedToday = s.usedToday;
          b.timetablesToday = s.timetablesToday ?? 0;
        }
      }
    });
  }

  private feed(route: string): FeedState {
    let f = this.feeds.get(route);
    if (!f) {
      f = { etag: "", failStreak: 0, polls: 0, fails: 0, served: 0, notModified: 0 };
      this.feeds.set(route, f);
    }
    return f;
  }

  private interval(r: Route): number {
    const c = CITIES[r.city];
    const s = r.kind === "trips" ? c.trips : r.kind === "positions" ? c.positions : c.alerts;
    return Math.max(5, s) * 1000;
  }

  /// 1 while today's calls keep pace with the clock (plus 5%), up to 8 when ahead.
  private stretch(city: string): number {
    const perDay = CITIES[city].perDay;
    const b = this.budgets.get(city)!;
    if (!perDay) return 1;
    const allowed = Math.max(1, perDay * (dayFrac(Date.now()) + 0.05));
    return Math.min(8, Math.max(1, b.usedToday / allowed));
  }

  /// Takes one call from the city's budget, waiting out the least gap; false if this
  /// minute's or today's calls are used up.
  private async take(city: string): Promise<boolean> {
    const c = CITIES[city];
    const b = this.budgets.get(city)!;
    for (;;) {
      const now = Date.now();
      if (utcDay(now) !== b.day) {
        b.day = utcDay(now);
        b.usedToday = 0;
        b.timetablesToday = 0;
      }
      b.recent = b.recent.filter((t) => now - t < 60_000);
      if ((c.perDay !== undefined && b.usedToday >= c.perDay) || b.recent.length >= c.perMinute) {
        b.refused++;
        return false;
      }
      const wait = b.lastCall + c.gapMs - now;
      if (wait > 0) {
        await sleep(wait);
        continue;
      }
      b.recent.push(now);
      b.lastCall = now;
      b.usedToday++;
      // Kept at once where there's a daily limit: this object is dropped from memory when
      // idle, and calls not yet saved would be forgotten. At most the daily limits' sum of
      // writes, inside the free plan's 100,000 a day.
      if (c.perDay !== undefined) this.save();
      return true;
    }
  }

  private save() {
    const out: Record<string, Saved> = {};
    for (const [k, v] of this.budgets) out[k] = { day: v.day, usedToday: v.usedToday, timetablesToday: v.timetablesToday };
    this.ctx.storage.put("budgets", out);
  }

  /// Takes one call for a keyed timetable download: from the city's budget, and from the
  /// smaller daily share timetables may have of it, so downloads can't starve live data.
  private async takeTimetable(city: string): Promise<boolean> {
    const c = CITIES[city];
    const b = this.budgets.get(city);
    if (!c || !b) return false;
    const today = utcDay(Date.now());
    if (b.day === today && b.timetablesToday >= (c.timetablesPerDay ?? 0)) {
      b.refused++;
      return false;
    }
    if (!(await this.take(city))) return false;
    b.timetablesToday++;
    if (c.perDay !== undefined) this.save();
    return true;
  }

  private failed(f: FeedState, why: string, waitMs: number) {
    f.fails++;
    f.failStreak++;
    f.retryAt = Date.now() + waitMs;
    f.lastError = why;
  }

  /// One fetch at a time per feed; everyone who asks meanwhile waits for the same one.
  private refresh(r: Route, freshFor: number): Promise<void> {
    const f = this.feed(r.route);
    if (!f.inflight) {
      f.inflight = this.fetchFeed(r, f, freshFor).finally(() => {
        f.inflight = undefined;
      });
    }
    return f.inflight;
  }

  private async fetchFeed(r: Route, f: FeedState, freshFor: number): Promise<void> {
    const now = Date.now();
    if (f.fetchedAt !== undefined && now - f.fetchedAt < freshFor) return;
    if (f.retryAt !== undefined && now < f.retryAt) return;
    const key = keyFor(this.env, r.city) ?? "";
    // Open feeds (Translink, Adelaide Metro) have key: false and need none.
    if (!key && r.key) return this.failed(f, "no key configured", 600_000);
    if (!(await this.take(r.city))) return this.failed(f, "skipped: our call budget is used up for now", 5_000);
    f.polls++;
    let bytes: ArrayBuffer;
    try {
      const resp = await fetch(upstreamFor(this.env, r.url), {
        headers: agencyHeaders(r.city, key),
        signal: AbortSignal.timeout(15_000),
      });
      if (!resp.ok) throw new Error(`agency answered HTTP ${resp.status}`);
      bytes = await resp.arrayBuffer();
      const first = new Uint8Array(bytes, 0, Math.min(1, bytes.byteLength));
      // A GTFS-R FeedMessage starts with its header (field 1). An HTML error page or a JSON
      // answer doesn't, and must not replace good data.
      if (first[0] !== 0x0a) {
        const start = new TextDecoder().decode(new Uint8Array(bytes, 0, Math.min(40, bytes.byteLength)));
        throw new Error(`not a GTFS-R feed (${bytes.byteLength} bytes, starts ${JSON.stringify(start)})`);
      }
    } catch (e) {
      // Error text only: never the request (it holds the key).
      const why = e instanceof Error ? e.message : String(e);
      console.log(`${r.route}: ${why}`);
      const streak = Math.min(f.failStreak, 10);
      return this.failed(f, why, Math.min(this.interval(r) * 2 ** streak, 600_000));
    }
    f.bytes = bytes;
    f.etag = `"${fnv(new Uint8Array(bytes))}-${bytes.byteLength}"`;
    f.fetchedAt = Date.now();
    f.feedTime = headerTimestamp(new Uint8Array(bytes));
    f.failStreak = 0;
    f.retryAt = undefined;
    f.lastError = undefined;
  }

  async fetch(request: Request): Promise<Response> {
    const path = new URL(request.url).pathname;
    if (path === "/status") return Response.json(this.status());
    if (path === "/take-timetable") {
      const city = new URL(request.url).searchParams.get("city") ?? "";
      return new Response(null, { status: (await this.takeTimetable(city)) ? 204 : 429 });
    }
    const r = LIVE.get(path);
    if (!r) return new Response("not one of the app's feeds", { status: 404 });
    const f = this.feed(r.route);
    const freshFor = this.interval(r) * this.stretch(r.city);
    const age = () => (f.fetchedAt === undefined ? Infinity : Date.now() - f.fetchedAt);
    if (age() > freshFor) {
      await Promise.race([this.refresh(r, freshFor), sleep(WAIT_FOR_FETCH_MS)]);
    }
    const a = age();
    // A feed paced slower than the usual limit (alerts, while ahead of the day's budget)
    // isn't out of date until its next fetch is overdue.
    if (!f.bytes || a > Math.max(MAX_STALE_S * 1000, freshFor + 60_000)) {
      const msg = f.bytes ? "live feed is out of date" : "live feed not available yet";
      return new Response(msg, { status: 503, headers: { "Retry-After": "30", "Cache-Control": "no-store" } });
    }
    const headers: Record<string, string> = {
      "Content-Type": "application/x-protobuf",
      ETag: f.etag,
      "Cache-Control": `public, max-age=${Math.max(1, Math.floor((freshFor - a) / 1000))}`,
      "X-Feed-Age": String(Math.floor(a / 1000)),
    };
    if (f.feedTime !== undefined) headers["X-Feed-Timestamp"] = String(f.feedTime);
    if (request.headers.get("If-None-Match") === f.etag) {
      f.notModified++;
      return new Response(null, { status: 304, headers });
    }
    f.served++;
    return new Response(request.method === "HEAD" ? null : f.bytes, { headers });
  }

  private status() {
    const now = Date.now();
    const cities = Object.keys(CITIES).map((city) => {
      const b = this.budgets.get(city)!;
      return {
        city,
        key: !!keyFor(this.env, city),
        budget: {
          per_minute: CITIES[city].perMinute,
          last_minute: b.recent.filter((t) => now - t < 60_000).length,
          per_day: CITIES[city].perDay ?? null,
          used_today_utc: b.usedToday,
          timetables_today_utc: b.timetablesToday,
          refused: b.refused,
          stretch: Math.round(this.stretch(city) * 100) / 100,
        },
        feeds: [...LIVE.values()]
          .filter((r) => r.city === city && this.feeds.has(r.route))
          .map((r) => {
            const f = this.feeds.get(r.route)!;
            return {
              route: r.route,
              kind: r.kind,
              age_s: f.fetchedAt === undefined ? null : Math.floor((now - f.fetchedAt) / 1000),
              bytes: f.bytes?.byteLength ?? null,
              feed_time: f.feedTime ?? null,
              polls: f.polls,
              fails: f.fails,
              served: f.served,
              not_modified: f.notModified,
              last_error: f.lastError ?? null,
              retry_in_s: f.retryAt && f.retryAt > now ? Math.ceil((f.retryAt - now) / 1000) : null,
            };
          }),
      };
    });
    return { cities };
  }
}

function fnv(b: Uint8Array): string {
  let h = 0x811c9dc5;
  for (const x of b) h = Math.imul(h ^ x, 0x01000193) >>> 0;
  return h.toString(16).padStart(8, "0");
}

function varint(b: Uint8Array, i: number): [number, number] | undefined {
  let v = 0;
  for (let n = 0; n < 10 && i < b.length; n++, i++) {
    v += (b[i] & 0x7f) * 2 ** (7 * n);
    if ((b[i] & 0x80) === 0) return [v, i + 1];
  }
  return undefined;
}

/// FeedMessage.header (1) .timestamp (3).
function headerTimestamp(b: Uint8Array): number | undefined {
  let t = varint(b, 0);
  if (!t || t[0] !== ((1 << 3) | 2)) return undefined;
  const len = varint(b, t[1]);
  if (!len) return undefined;
  let i = len[1];
  const end = Math.min(b.length, i + len[0]);
  while (i < end) {
    const tag = varint(b, i);
    if (!tag) return undefined;
    i = tag[1];
    const wire = tag[0] % 8;
    if (wire === 0) {
      const v = varint(b, i);
      if (!v) return undefined;
      if (Math.floor(tag[0] / 8) === 3) return v[0];
      i = v[1];
    } else if (wire === 2) {
      const l = varint(b, i);
      if (!l) return undefined;
      i = l[1] + l[0];
    } else return undefined;
  }
  return undefined;
}
