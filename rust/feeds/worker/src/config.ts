// Polling and budgets per city: the same numbers as the home server's feeds.example.toml.
// Intervals are how often a feed is fetched while phones are asking for it. Budgets sit
// below each agency's published limit (docs/SERVER.md has the sums).

export interface CityConfig {
  trips: number; // seconds
  positions: number;
  alerts: number;
  perMinute: number;
  perDay?: number; // a weekly limit counts as a seventh of it a day
  gapMs: number;
  // Keyed timetable downloads we'll make in a day, part of perDay. A phone fetches each
  // part weekly, so this is far above real use and far below what would hurt live data.
  timetablesPerDay?: number;
}

export const CITIES: Record<string, CityConfig> = {
  // Transport Victoria: 20 to 27 calls a minute per feed. Trains, trams and buses (8 feeds):
  // all warm = 3 x 3 + 3 x 4 + 2 x 0.5 = 22 a minute, held to 22 overall.
  melbourne: { trips: 20, positions: 15, alerts: 120, perMinute: 22, gapMs: 0 },
  // Transport for NSW: 5 a second, 60,000 a day. All 19 feeds (buses too) warm all day = 54,000.
  sydney: { trips: 30, positions: 20, alerts: 120, perMinute: 240, perDay: 55000, gapMs: 250, timetablesPerDay: 1000 },
  // Auckland Transport: 600 a minute, 35,000 a week. Paced to 32,000 a week.
  auckland: { trips: 40, positions: 30, alerts: 300, perMinute: 500, perDay: Math.floor(32000 / 7), gapMs: 0 },
  // Translink (Brisbane, SEQ) and Adelaide Metro: open feeds, no key, no published limit.
  brisbane: { trips: 30, positions: 15, alerts: 120, perMinute: 60, gapMs: 0 },
  adelaide: { trips: 60, positions: 15, alerts: 120, perMinute: 30, gapMs: 0 },
};

export const MAX_STALE_S = 300; // older than this: 503, not shown as live
export const WAIT_FOR_FETCH_MS = 10_000; // a phone waits this long for a due fetch

/// The agency's headers for a city, with the key: as `City::live_headers` in the app.
export function agencyHeaders(city: string, key: string): Record<string, string> {
  switch (city) {
    case "melbourne":
      return { KeyID: key, "Ocp-Apim-Subscription-Key": key };
    case "sydney":
      return { Authorization: `apikey ${key}` };
    case "auckland":
      return { "Ocp-Apim-Subscription-Key": key, Accept: "application/x-protobuf" };
    case "canberra":
      // HTTP Basic: CANBERRA_KEY is "client id:client secret".
      return { Authorization: `Basic ${btoa(key)}` };
    default:
      return {};
  }
}
