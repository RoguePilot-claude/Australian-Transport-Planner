# ATP's own feed server (atp-feeds)

19 December 2026 (Lin). Nothing is deployed yet and no real key has been used.

**The plan (Rogue, 19 Dec):** live data through a **Cloudflare Worker on the free plan** first;
**Rogue's Linux box** behind a Cloudflare Tunnel as the fallback; and people can still choose
**their own key** in Settings (the app already falls back to it when the server fails). The
big open timetable zips stay direct downloads from each agency.

Both servers are written and pass the same local test (`rust/feeds/test/e2e.py`, against
a fake agency, fake keys, loopback only):

- `rust/feeds/worker/`: the Cloudflare Worker and its Durable Object (TypeScript).
- `rust/feeds/src/`: the home-box server (Rust).

They serve the same paths and follow the same rules, so the app can't tell them apart.
**To deploy and add keys, see "Deploying" at the end.**

## Why

Today each person pastes their own free key per city into Settings, and each phone asks the
agency. A published app can't ship our keys in the APK, and can't ask every buyer to get
keys. So we run one small server that holds the keys, fetches each city's live feeds itself,
and hands the same cached bytes to every phone. The agency sees one client however many
people use the app: our calls to them do not grow with users, only our bandwidth does.

## What the app calls

Nothing new on the phone side. Every timetable and live request already goes through
`City::fetch_url` and `City::headers` (`rust/core/src/city.rs`). With
`city::PROXY = Access::Proxy("https://<server>")` a request for an agency address becomes
`<server>/<city id>/<agency host>/<path>`, with no key. So the server answers exactly:

| City | Live (GTFS-R, protobuf) | Timetable zips |
|---|---|---|
| melbourne | 3: `api.opendata.transport.vic.gov.au/.../v1/metro/{trip-updates,service-alerts,vehicle-positions}` | 1: the 263 MB `gtfs.zip` |
| sydney | 16: 6 trip updates, 4 alerts, 6 positions under `api.transport.nsw.gov.au/v1|v2/gtfs/...` | 7 bundles under `.../gtfs/schedule/...` |
| auckland | 3: `api.at.govt.nz/realtime/legacy/{tripupdates,servicealerts,vehiclelocations}` | 1: `gtfs.at.govt.nz/gtfs.zip` |

The server builds this list at start from the core crate (`trip_updates()`, `alerts()`,
`positions()`, `source()`), the same functions the app uses, so a feed added to `city.rs`
is served by the next server build with no second list to keep in step. Any other path is
a 404 and only GET and HEAD are answered: it is **not an open proxy**, so nobody can use it
to reach other places with our keys. Headers from phones are never passed on.

Two more paths: `/healthz` (public, "ok") and `/status` (JSON for us: every feed's age, size,
polls, failures, phones served, 304s, and each agency's calls this minute and today). Status
listens on a second address, `127.0.0.1:8788`, which is never published.

`atp-feeds --routes` prints all 31 paths as JSON (city, kind, our path, agency address,
whether the key is needed), straight from the core crate. The Worker ships that file, so it
gets the same allowlist without a hand-kept copy.

## First choice: a Cloudflare Worker

Cloudflare's limits below were read from developers.cloudflare.com on 19 Dec 2026 (pages
dated 13 Nov to 17 Dec 2026).

### Shape

```
phone ──> Worker (any Cloudflare data centre) ──> one Durable Object "feeds" (Oceania) ──> agency
          checks the path,                         holds every city's cached feeds,
          302s open timetable zips,                the per-agency budget, and the keys'
          streams Sydney's keyed zips              use; fetches only when a feed is due
```

- **Why a Durable Object and not only the cache.** Cloudflare's Cache API is per data centre:
  "the contents of the cache do not replicate outside of the originating data center". Phones
  across Australia and New Zealand land on several centres, each missing on its own, so the
  agency would get one fetch per centre per interval. Transport Victoria allows 24 calls a
  minute per key and our schedule already uses 11, so two centres would break it. A
  Durable Object is one instance that "does not currently change locations after [it is]
  created", so every phone's request meets the same cache and the same budget. It's
  created with the location hint `oc` (Oceania), close to the agencies.
- **One object for all three cities, not one each.** The free plan gives 13,000 GB-s of
  Durable Object time a day, and an object is billed at 128 MB while it's active. One object
  busy all day is 86,400 s × 0.125 GB = 10,800 GB-s, under the limit; three would be 32,400.
- **Fetch when asked, no timer.** Cron Triggers can't go below a minute, and an alarm every
  15 s would keep the object awake (and billed) all day even with no phones. Instead the
  object does what the home server does: a phone asks, and if the feed is older than its
  interval and the budget allows, one fetch goes to the agency while other phones wait for
  it. Nobody asking means no calls and no billed time.
- **The same rules as the Rust server:** intervals, per-minute, gap and daily budget with the
  same numbers, back-off after failures, refusing answers that aren't GTFS-R (here only the
  first-byte check, to stay inside the CPU limit), 503 when older than 5 minutes, ETag and 304.
  Today's call counts are saved in the object's own storage once a minute (1,440 rows a day,
  against 100,000 free).
- **Passthrough only.** The Worker never decodes a feed. Free Workers get 10 ms of CPU per
  request, but "waiting on network requests ... does not count", so passing bytes through
  is safe.

### Free plan against our load

| Limit (free plan) | Ours | Fits? |
|---|---|---|
| 100,000 Worker requests a day (reset 00:00 UTC) | one per phone request | **Tightest.** See below |
| 100,000 Durable Object requests a day | one per phone request | Same as above |
| 13,000 GB-s of Durable Object time a day | at most 10,800 with one object | Yes, only with one object |
| 10 ms CPU per request | passthrough, no decoding | Yes |
| 50 subrequests per request | 1 or 2 | Yes |
| 128 MB memory | the cached feeds (Sydney buses are left out) | Yes |
| Response size: "no enforced limit" | Sydney zips streamed | Yes, but see timetables |
| KV: 1,000 writes a day | — | Not usable for live caching (one write every 86 s) |
| Cron: shortest example is every minute | — | Can't drive 15 s polling; not needed |

Agency calls don't depend on the number of phones (the object's budget sets them), so the
agencies' limits fit exactly as in the table under "Live feeds". **Cloudflare's request
count is what grows with users.** From the app's own timings, an hour with the app open on
the map is about:

| City | Feeds | Phone requests an hour | + a train tapped |
|---|---|---|---|
| Melbourne | 2 every 120 s, positions every 20 s | 240 | +1,200 (every 3 s) |
| Sydney | 10 every 120 s, 6 positions every 30 s | 1,020 | +2,160 (6 every 10 s) |
| Auckland | 2 every 120 s, positions every 60 s | 120 | +120 |

So 100,000 a day is roughly 400 Melbourne or 100 Sydney map-hours a day, before widgets.
That covers testing and a small launch but not a selling app. Over the limit Cloudflare
answers Error 1027 until 00:00 UTC (10 or 11 am in Melbourne and Sydney); the app then
falls back to the person's own key if they have one, or shows no live info.

Three ways to stretch it, smallest first:
1. In server mode the app reads `Cache-Control: max-age` and doesn't ask again before it.
   Melbourne's 3 s tapped-train polling becomes 10 s: 1,200 becomes 360.
2. A bundle path per city and kind (`/sydney/_bundle/positions`): one request returns all
   six feeds, framed so the app can still give each its prefix. Sydney drops from 1,020 to
   about 180 an hour. Needs an app change.
3. Workers Paid, US$5 a month: 10 million requests a month included, then US$0.30 a million,
   no daily cap. The obvious step before selling.

### Timetables through the Worker

- **Melbourne and Auckland:** the Worker answers 302 to the agency (ureq follows it). The
  263 MB zip never passes through Cloudflare.
- **Sydney** (needs the key): the Worker fetches the bundle from Transport for NSW with the
  key and streams the body straight to the phone, passing `Range` on. Response size has no
  enforced limit and waiting on the network isn't CPU time, so this fits the free plan.
  Each phone's weekly update costs 7 NSW calls (a thousand Sydney users is about 1,000 a
  day, against 60,000).
  - Not yet known: the bundles' sizes (buses is the big one) and whether NSW honours `Range`.
  - If NSW turns out slow or strict, mirror into **R2** instead: a daily Cron Trigger copies
    the 7 bundles into a bucket and phones download from there. R2's free tier is 10 GB
    stored, 1 million writes and 10 million reads a month, with **no egress charge**; one
    upload can be up to 5 GiB. Whether a Worker can stream a body of unknown length into R2
    is not confirmed (it may need NSW's `Content-Length`). Note that the Cache API's 512 MB
    object limit applies only if we cache, which this design doesn't.

### Keys and safety

- Keys are Worker **secrets** (`wrangler secret put MELBOURNE_KEY`, and the same for Sydney
  and Auckland): encrypted at Cloudflare, never in `wrangler.toml` or git. For `wrangler dev`
  they go in `.dev.vars`, which is gitignored.
- Only the 31 paths in `routes.json`, GET and HEAD only, no phone headers passed on. Errors
  never echo the agency's response headers or our request headers.
- Cloudflare stands in front, so floods don't reach anything of ours. The real risk is
  someone burning the 100,000 free requests, which turns live info off for everyone until
  00:00 UTC (on the paid plan it costs money instead, so set a usage alert). Cheap guards:
  - The app sends an `X-ATP-Client: <build>` header and the Worker refuses requests
    without it. This keeps out casual use, not a determined copier.
  - A per-address limit in the Worker, by `CF-Connecting-IP`, counted in the isolate's
    memory (rough, but costs nothing). Cloudflare's own rate-limit rules need a domain on
    Cloudflare; not checked for the free plan.
- `/status` is answered only with a secret token header, so it's never public.
- Sydney's timetable streams go straight from the Worker to NSW, so the hub's budget
  doesn't count them (7 calls per phone per week, far inside 60,000 a day).
- **Uptime:** Workers run across Cloudflare's network. A Durable Object restart only loses
  the cache, which refills on the next request.

### One address for both servers

The app holds one server address and falls back to the person's own key. For the home box to
be a real fallback, the address should be a name on **a domain of Rogue's on Cloudflare**
(say `atp.<domain>`): routed to the Worker normally, switched to the tunnel if the Worker is
down or over quota. The `*.workers.dev` address works for testing, but it's tied to the
Worker. A custom domain also makes the Cache API usable as an optional edge layer, which
`workers.dev` may not be. The other way is a second server address in the app's Settings.

## Live feeds: polling and caching (both servers)

The Worker's Durable Object follows these rules too; the numbers are the home server's
`feeds.example.toml`, and the Worker uses the same ones.

- **Only while asked.** A feed is fetched only if a phone asked for it in the last 10
  minutes (`idle_after_secs`). The first phone after a quiet spell waits for one fresh
  fetch (up to 10 s); everyone after gets the cache. At 3 am nothing is fetched at all.
- **One fetch per feed at a time.** If ten phones and the poller want the same feed at
  once, one request goes to the agency.
- **Per-agency budget** (`budget.rs`): a 60 s window with our own ceiling below the agency's,
  a least gap between calls (Sydney 250 ms, as its 5 a second needs), and a daily allowance.
  When today's calls run ahead of the clock (more than the day's share so far plus 5%),
  every interval in that city is stretched, up to 8 times, until the clock catches up.
  Calls today are saved each minute and on stop, so a restart doesn't forget them.
- **Failures back off.** A failed fetch is retried after the feed's interval, then double,
  up to 10 minutes. (Found in testing: without this a broken feed was retried every second.)
- **Checked before it's kept.** An answer replaces the cache only if it is a GTFS-R feed:
  it must start like one and read with the app's own `live::read_feed`. An agency's HTML
  error page or a JSON answer (Auckland asked wrongly) is refused and the old data stays.
- **Not served when old.** Older than `max_stale_secs` (5 min): 503 with `Retry-After`, so
  the app shows no live info rather than old delays as if current.

Intervals in the example config, and the worst case if every feed is wanted all day:

| City | Agency limit | Trips / positions / alerts | Calls, all warm | Share |
|---|---|---|---|---|
| Melbourne | 24 a minute | 15 s / 10 s / 60 s | 11 a minute | 46% |
| Sydney | 5 a second, 60,000 a day | 30 s / 20 s / 120 s (16 feeds) | 46,080 a day | 77% |
| Auckland | 600 a minute, 35,000 a week | 40 s / 30 s / 300 s | 5,328 a day, paced to 4,571 | 91% of the week |

Auckland is the tight one. It may offer one combined feed (trip updates and positions
together) at `realtime/legacy`; if so that halves its calls. To check with a key.

The app asks for positions every 3 s while a train is tapped (Melbourne). Through the server
those are cache hits, fresh every 10 s; harmless, but the app could slow down to the
`Cache-Control: max-age` the server sends.

## Protobuf passthrough (both servers)

The server never decodes and re-encodes: phones get the agency's own bytes, so the app's
reader, id prefixes and tests stay exactly as they are. Each answer carries
`Content-Type: application/x-protobuf`, an `ETag` (a hash of the bytes),
`Cache-Control: public, max-age=<seconds to the next poll>`, `X-Feed-Age` and, when the feed
has one, `X-Feed-Timestamp` (the header's own time). A phone that sends `If-None-Match`
with the last ETag gets a bodyless 304 when nothing changed.

Not done yet: gzip. The phone's ureq is built without its `gzip` feature, so compressing
would gain nothing today. Turning it on in the app, and keeping one gzipped copy per poll on
the server, should shrink feeds several times.

## Timetable zips (home box)

The Worker's way is under "Timetables through the Worker" above.

- **Open downloads (Melbourne, Auckland): redirect.** The server answers 302 to the agency's
  address and the phone downloads from the agency (ureq follows redirects). The 263 MB
  Melbourne zip never touches our upload.
- **Keyed downloads (Sydney): mirror.** The server checks each bundle once a day with
  `If-None-Match` / `If-Modified-Since`, downloads a new one to a side file, opens it as a zip,
  keeps the previous copy as `.zip.prev` and swaps the new one in. Phones get it with range
  support (a broken download can resume). The server refuses to start if a keyed city is
  set to redirect, since that would need the key on the phone.
- Sydney's bundle sizes are unknown until we have a key; buses will be the big one. That
  is the server's main bandwidth cost.

## Keys out of git (home box)

- Keys live in one env file outside the repo, `~/.config/atp-feeds/keys.env`, mode 600
  (the server warns if anyone else can read it): `MELBOURNE_KEY=`, `SYDNEY_KEY=`,
  `AUCKLAND_KEY=`. An environment variable of the same name wins, for a service manager.
  `keys.env.example` in `rust/feeds` has the names and no values; `keys.env` and
  `*.local.toml` are in `rust/feeds/.gitignore`.
- Keys are only put into the agency request headers, built by the app's own
  `City::live_headers`. Error messages drop the URL and never include headers; nothing logs
  a key. A city without a key starts anyway and its feeds answer 503.
- The real settings file goes in `~/.config/atp-feeds/feeds.toml`, also outside git.

## Fallback: the home box

The Rust server in `rust/feeds`: one binary, a few MB of memory, idle almost all the time.
It keeps the same paths, and its own copy of everything (including Sydney's zips), so
it doesn't depend on Cloudflare's quotas.

Set up on Rogue's PC on 19 Dec 2026:

1. **Server:** `~/.local/bin/atp-feeds`, settings in `~/.config/atp-feeds/feeds.toml`,
   keys in `~/.config/atp-feeds/keys.env` (mode 600, empty until Rogue fills it in). It
   runs as the user service `atp-feeds` (`rust/feeds/atp-feeds.service`): two cores,
   nice 10, 512 MB cap, restart on failure, and linger starts it at boot. After adding or
   changing keys: `systemctl --user restart atp-feeds` (keys are read at start).
2. **Tunnel:** `~/.local/bin/cloudflared` (2026.12.2, checksum checked against the release
   notes) runs as the user service `atp-tunnel` (`rust/feeds/atp-tunnel.service`). It only
   connects outwards: no router port is open, and the home address stays hidden. It
   carries the phone port only, so `/status` stays on this PC.
   - **No domain yet, so it's a quick tunnel:** a random `https://<words>.trycloudflare.com`
     address that changes every time the tunnel restarts (a reboot included). Cloudflare
     offers quick tunnels for testing, with no uptime promise. Today's address:
     `journalctl --user -u atp-tunnel -o cat | grep -o 'https://[a-z0-9-]*\.trycloudflare\.com' | tail -1`
   - **With a domain on Cloudflare:** `cloudflared tunnel login`, `cloudflared tunnel create
     atp`, route `atp.<domain>` to it, and change the service to `tunnel run atp`. The
     address then stays the same.
3. **Checked from outside:** `/healthz` gives ok, an unknown path 404, `/status` 404, and
   live feeds 503 until the keys are in.
4. **Safety from outside:**
   - The same path allowlist, GET only, and phone headers dropped.
   - Agency calls are set by the budget whatever the traffic, so a flood can't get our
     keys blocked.
   - A per-address limit, `per_ip_per_minute` (300), by `CF-Connecting-IP`: behind the
     tunnel every request comes from loopback, so Cloudflare's header names the phone.
     The `X-ATP-Client` check is still Worker-only.
5. **Uptime:** systemd restarts it on a crash and linger starts it at boot. While the PC is
   off or rebooting the app falls back to the person's own key, or, with the shared domain,
   Rogue points the name at the Worker. A home PC isn't something to sell a service on; if
   the Worker plan falls through, the same binary and config move to a small VPS in Sydney
   (three files to copy).

## Still to do

On the servers:

- gzip: one gzipped copy per poll, sent to phones that ask for it.
- An `X-ATP-Client` check in the home server (the Worker has it as `REQUIRE_CLIENT`, off
  until the app sends the header). Both servers have a per-address limit.
- Try every path with real keys: the Sydney v2 light rail, alerts and positions paths, and
  whether Auckland's combined feed exists, are still unconfirmed (see DATA_SOURCES.md).
  Also Sydney's bundle sizes and whether NSW honours `Range`.

In the app (main already has the server address in Settings, `live_on()`, and falls back to
the person's own key when the server fails):

- Honour `Cache-Control: max-age` in server mode, at least for the 3 s tapped-train
  positions in Melbourne. This is the biggest saving on the free plan.
- Send `X-ATP-Client`, send `If-None-Match` for live feeds (as `tiles_store.rs` already does
  for map tiles), and turn on ureq's `gzip` feature.
- Maybe later: bundle paths (one request per city and kind), and a second server address.

Before selling:
- Each agency's terms for commercial use and passing data on. Victoria's is CC BY 4.0
  (credit "Transport Victoria"); Transport for NSW's and Auckland Transport's terms for a
  paid app aren't checked yet.
- Workers Paid (US$5 a month) with a usage alert.

## Testing both servers locally

```sh
cd rust/feeds
cargo test                       # budget, feed check, routes, and that worker/src/routes.json is current
python3 test/fake_agency.py &    # a stand-in agency on 127.0.0.1:9790 (its calls at /_calls)

# Fake keys for both: MELBOURNE_KEY=fake-vic, SYDNEY_KEY=fake-nsw,
# CANBERRA_KEY=fakeid:fakesecret, and none for Auckland (its feeds must answer 503).

# Home server: feeds.example.toml with upstream_override = "http://127.0.0.1:9790", test
# ports (8797/8798, so it doesn't clash with the installed service) and a test keys file
cargo run -- my-test.local.toml &
test/e2e.py http://127.0.0.1:8797 http://127.0.0.1:8798/status

# Worker: worker/.dev.vars (gitignored) holds the fake keys, STATUS_TOKEN=test-token and
# UPSTREAM_OVERRIDE=http://127.0.0.1:9790, one per line
cd worker && npm ci && npx wrangler dev --ip 127.0.0.1 --port 8790 &
../test/e2e.py http://127.0.0.1:8790 http://127.0.0.1:8790/status test-token
```

`e2e.py` reads the 46 routes from `worker/src/routes.json` and checks every city. It asks
the fake agency what it received, so it checks the headers too: Melbourne's two key headers,
Sydney's `apikey`, Canberra's Basic `id:secret`, and no key at all for Brisbane and Adelaide.

Results on 19 Dec 2026, main 5208fa9: the home server passes 35 checks and the Worker 36
(it has the extra status-token check). On the Worker, 50 phones asking at once for one
feed made 1 agency call, and a feed answering HTML was tried 2 times in 35 s, not 35. The
deployed Worker answered a real Brisbane feed (open, 89 KB) on 19 Dec.

When `city.rs` gains or changes a feed, redo the Worker's list
(`cargo run -- --routes > worker/src/routes.json`); `cargo test` fails until it is.

## Deploying

### Keys: the secret names

| Name | What | Where Rogue gets it |
|---|---|---|
| `MELBOURNE_KEY` | Transport Victoria API key | opendata.transport.vic.gov.au: sign in, My Account, Profile, API tokens |
| `SYDNEY_KEY` | Transport for NSW API key | opendata.transport.nsw.gov.au: sign in, add an application, copy its API key |
| `AUCKLAND_KEY` | Auckland Transport subscription key | dev-portal.at.govt.nz: sign up, subscribe to the realtime product, copy the key |

Brisbane (Translink) and Adelaide (Adelaide Metro) feeds are open, so they need no secret;
their routes have `"key": false` and the server fetches them without one. Perth and Hobart
are timetables only (open zips, redirected). Canberra is left out of the app for now (its
current timetable needs developer access Transport Canberra gives to businesses), so no
`CANBERRA_KEY` is needed.
| `STATUS_TOKEN` | Any long random text, for `/status` | make one: `openssl rand -hex 24` |

The bare key goes in, with nothing in front of it: no `apikey` (the server adds that for
Sydney). A city without its key still works for the others; its live feeds answer 503 and
the app falls back to the person's own key.

**Keys never go in chat, in git or in `wrangler.toml`.** Rogue adds them in one of two
places:

**In the Worker (Cloudflare dashboard), once the Worker exists:**
1. dash.cloudflare.com, then Workers & Pages, then `atp-feeds`.
2. Settings, then Variables and Secrets, then Add.
3. Type: **Secret**. Name: `MELBOURNE_KEY`. Value: the key. Save (or Deploy).
4. Same for `SYDNEY_KEY`, `AUCKLAND_KEY` and `STATUS_TOKEN`.

The Worker picks secrets up straight away; nothing else to redeploy. Alternatively, in a
terminal in `rust/feeds/worker`: `npx wrangler secret put SYDNEY_KEY`, which asks for the
value without showing it.

**On the home box:** `~/.config/atp-feeds/keys.env`, the same first three names, one
`NAME=value` a line, then `chmod 600 ~/.config/atp-feeds/keys.env`.

### The Worker (for whoever deploys)

```sh
cd rust/feeds/worker
npm ci
npx wrangler login        # Rogue's Cloudflare account
npx wrangler deploy       # creates the Worker and its Durable Object (first deploy runs migration v1)
```

1. Deploy prints the address: `https://atp-feeds.<account subdomain>.workers.dev`.
2. Rogue adds the secrets (above).
3. Check it: `curl https://atp-feeds.<…>.workers.dev/healthz` should answer `ok`, then
   `curl -H "Authorization: Bearer <STATUS_TOKEN>" https://atp-feeds.<…>.workers.dev/status`.
4. In the app: Settings, ATP server, that address.
5. Watch the Workers request count in the dashboard for the first days (free plan: 100,000
   a day).

Nothing in `wrangler.toml` is secret. `REQUIRE_CLIENT` is `"0"` until the app sends
`X-ATP-Client`. `PER_IP_PER_MINUTE` is 300.

### Getting a domain (Rogue asked how to get a free one)

- **For now none is needed.** The Worker's `workers.dev` address is free and is what the
  app will use.
- **Cloudflare doesn't give domains away.** It sells them at cost through Cloudflare
  Registrar (no markup). A `.com` is roughly US$10 to 11 a year, but check the current
  price there. It is then on Cloudflare already, ready for `atp.<domain>` to point at the
  Worker or the home box's tunnel.
- **Truly free domains:** the old Freenom free domains are gone. A few free subdomain
  services can be added to Cloudflare (eu.org, for one, though approval can take weeks).
  They're fine for tinkering but not for an app that's being sold: the service can
  withdraw the name.
- **The suggestion:** stay on `workers.dev` while testing, and buy a cheap domain through
  Cloudflare before launch, once the app has its final name.

## Running the home server


```sh
cd rust/feeds
cargo test                                   # budget, feed check, routes
cargo build --release
mkdir -p ~/.config/atp-feeds && cp feeds.example.toml ~/.config/atp-feeds/feeds.toml
cp keys.env.example ~/.config/atp-feeds/keys.env && chmod 600 ~/.config/atp-feeds/keys.env
target/release/atp-feeds ~/.config/atp-feeds/feeds.toml
curl -s 127.0.0.1:8788/status
```

`rust/feeds` is its own Cargo workspace (it depends on `../core` by path), so the app's
build and `Cargo.lock` are unchanged.
