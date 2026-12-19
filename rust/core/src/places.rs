//! Searching the map for a place that isn't a stop (an address, a street, a shop), with
//! OpenStreetMap's Nominatim search. Its usage policy allows an app like this one: one
//! search when you tap Search (never as you type), no more than one a second, a User-Agent
//! naming the app, results kept rather than asked for again, and OpenStreetMap credited.
//! Stops are searched in the app itself (see [crate::stops]), with no internet.

use crate::map::LatLon;

pub const SEARCH_URL: &str = "https://nominatim.openstreetmap.org/search";
/// Greater Melbourne and around, which results are biased to (not limited to).
const VIEWBOX: &str = "144.3,-37.3,145.7,-38.6";

/// A place found by a search.
#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    /// The first part of the place's name, such as "Melbourne Central" or "123 Smith Street".
    pub name: String,
    /// The rest, such as "Melbourne, Victoria, 3000, Australia".
    pub detail: String,
    pub at: LatLon,
}

/// The web address that searches for `query` in Australia, Melbourne first.
pub fn search_url(query: &str) -> String {
    search_url_in(query, "au", VIEWBOX)
}

/// The web address that searches for `query` in a country ("au", "nz"), places in
/// `viewbox` (west,north,east,south) first.
pub fn search_url_in(query: &str, country: &str, viewbox: &str) -> String {
    format!(
        "{SEARCH_URL}?q={}&format=jsonv2&limit=6&countrycodes={country}&viewbox={viewbox}&accept-language=en",
        url_encode(query.trim())
    )
}

/// The last line of the Trip tab's station list, which searches addresses for what's typed.
pub fn address_row(query: &str) -> String {
    format!("Search addresses for “{}”", query.trim())
}

/// The search behind an [address_row] line, or None for a station's name.
pub fn address_query(row: &str) -> Option<&str> {
    row.strip_prefix("Search addresses for “")?.strip_suffix('”').filter(|q| !q.trim().is_empty())
}

/// Whether to offer an address search for what's typed: three letters or more.
pub fn offer_address(query: &str) -> bool {
    query.trim().chars().count() >= 3
}

fn url_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Reads Nominatim's answer: a list of places, each with "lat", "lon" (as text) and
/// "display_name". Anything else in it is skipped; a place without a position is left out.
pub fn parse_results(json: &str) -> Result<Vec<Place>, String> {
    let value = Json::parse(json)?;
    let Json::Array(items) = value else { return Err("Unexpected answer from the place search".into()) };
    let mut out = Vec::new();
    for item in items {
        let Json::Object(fields) = item else { continue };
        let text = |key: &str| {
            fields.iter().find(|(k, _)| k == key).and_then(|(_, v)| match v {
                Json::String(s) => Some(s.clone()),
                Json::Number(n) => Some(n.to_string()),
                _ => None,
            })
        };
        let (Some(lat), Some(lon)) = (text("lat").and_then(|s| s.parse::<f64>().ok()), text("lon").and_then(|s| s.parse::<f64>().ok()))
        else {
            continue;
        };
        let full = text("display_name").unwrap_or_default();
        let (name, detail) = match full.split_once(", ") {
            Some((a, b)) => (a.to_string(), b.to_string()),
            None => (full.clone(), String::new()),
        };
        out.push(Place { name, detail, at: LatLon::new(lat, lon) });
    }
    Ok(out)
}

/// Just enough JSON to read the search's answer.
#[derive(Debug, PartialEq)]
enum Json {
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Array(Vec<Json>),
    Object(Vec<(String, Json)>),
}

impl Json {
    fn parse(text: &str) -> Result<Json, String> {
        let mut p = Parser { s: text.as_bytes(), i: 0 };
        let v = p.value(0)?;
        p.ws();
        if p.i != p.s.len() {
            return Err("Unexpected text after the place search's answer".into());
        }
        Ok(v)
    }
}

struct Parser<'a> {
    s: &'a [u8],
    i: usize,
}

impl Parser<'_> {
    fn ws(&mut self) {
        while self.i < self.s.len() && self.s[self.i].is_ascii_whitespace() {
            self.i += 1;
        }
    }

    fn err<T>(&self) -> Result<T, String> {
        Err(format!("Couldn't read the place search's answer (at {})", self.i))
    }

    fn eat(&mut self, word: &str) -> bool {
        if self.s[self.i..].starts_with(word.as_bytes()) {
            self.i += word.len();
            true
        } else {
            false
        }
    }

    fn value(&mut self, depth: usize) -> Result<Json, String> {
        if depth > 32 {
            return self.err();
        }
        self.ws();
        match self.s.get(self.i) {
            Some(b'{') => {
                self.i += 1;
                let mut fields = Vec::new();
                self.ws();
                if self.eat("}") {
                    return Ok(Json::Object(fields));
                }
                loop {
                    self.ws();
                    let Json::String(k) = self.string()? else { return self.err() };
                    self.ws();
                    if !self.eat(":") {
                        return self.err();
                    }
                    let v = self.value(depth + 1)?;
                    fields.push((k, v));
                    self.ws();
                    if self.eat(",") {
                        continue;
                    }
                    if self.eat("}") {
                        return Ok(Json::Object(fields));
                    }
                    return self.err();
                }
            }
            Some(b'[') => {
                self.i += 1;
                let mut items = Vec::new();
                self.ws();
                if self.eat("]") {
                    return Ok(Json::Array(items));
                }
                loop {
                    items.push(self.value(depth + 1)?);
                    self.ws();
                    if self.eat(",") {
                        continue;
                    }
                    if self.eat("]") {
                        return Ok(Json::Array(items));
                    }
                    return self.err();
                }
            }
            Some(b'"') => self.string(),
            Some(_) if self.eat("true") => Ok(Json::Bool(true)),
            Some(_) if self.eat("false") => Ok(Json::Bool(false)),
            Some(_) if self.eat("null") => Ok(Json::Null),
            Some(_) => {
                let start = self.i;
                while self.i < self.s.len() && matches!(self.s[self.i], b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9') {
                    self.i += 1;
                }
                std::str::from_utf8(&self.s[start..self.i]).ok().and_then(|n| n.parse().ok()).map(Json::Number).map_or_else(|| self.err(), Ok)
            }
            None => self.err(),
        }
    }

    fn string(&mut self) -> Result<Json, String> {
        if !self.eat("\"") {
            return self.err();
        }
        let mut out: Vec<u8> = Vec::new();
        while self.i < self.s.len() {
            let c = self.s[self.i];
            self.i += 1;
            match c {
                b'"' => return String::from_utf8(out).map(Json::String).map_err(|_| "Bad text in the place search's answer".into()),
                b'\\' => {
                    let Some(&e) = self.s.get(self.i) else { return self.err() };
                    self.i += 1;
                    let ch = match e {
                        b'n' => '\n',
                        b't' => '\t',
                        b'r' => '\r',
                        b'b' => '\u{8}',
                        b'f' => '\u{c}',
                        b'u' => {
                            let mut code = self.hex4()?;
                            // A surrogate pair: two \u escapes make one character.
                            if (0xD800..0xDC00).contains(&code) && self.eat("\\u") {
                                let low = self.hex4()?;
                                code = 0x10000 + ((code - 0xD800) << 10) + (low.wrapping_sub(0xDC00) & 0x3FF);
                            }
                            char::from_u32(code).unwrap_or('\u{FFFD}')
                        }
                        other => other as char,
                    };
                    let mut buf = [0u8; 4];
                    out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                }
                _ => out.push(c),
            }
        }
        self.err()
    }

    fn hex4(&mut self) -> Result<u32, String> {
        let h = self.s.get(self.i..self.i + 4).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u32::from_str_radix(h, 16).ok());
        match h {
            Some(v) => {
                self.i += 4;
                Ok(v)
            }
            None => self.err(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_search_address_is_encoded_and_biased_to_melbourne() {
        let u = search_url(" 1 Smith St & café ");
        assert!(u.starts_with("https://nominatim.openstreetmap.org/search?q=1+Smith+St+%26+caf%C3%A9&format=jsonv2"));
        assert!(u.contains("countrycodes=au") && u.contains("viewbox=144.3,-37.3,145.7,-38.6"));
    }

    #[test]
    fn results_are_read_with_their_names_split_and_bad_ones_skipped() {
        let json = r#"[
            {"place_id": 1, "lat": "-37.8102", "lon": "144.9628", "display_name": "Melbourne Central, La Trobe Street, Melbourne, Victoria, 3000, Australia", "importance": 0.5, "boundingbox": ["-37.81", "-37.80"], "extra": {"a": [true, false, null]}},
            {"lat": "x", "lon": "144.9", "display_name": "No position"},
            {"lat": "-37.9", "lon": "145.1", "display_name": "Café \"Lane\""}
        ]"#;
        let places = parse_results(json).unwrap();
        assert_eq!(places.len(), 2);
        assert_eq!(places[0].name, "Melbourne Central");
        assert_eq!(places[0].detail, "La Trobe Street, Melbourne, Victoria, 3000, Australia");
        assert_eq!(places[0].at, LatLon::new(-37.8102, 144.9628));
        assert_eq!(places[1].name, "Café \"Lane\"");
        assert!(parse_results("[]").unwrap().is_empty());
        assert!(parse_results("{\"error\": 1}").is_err());
        assert!(parse_results("[{").is_err());
    }

    #[test]
    fn address_row_reads_back_its_search() {
        let row = address_row(" 12 Smith St ");
        assert_eq!(row, "Search addresses for “12 Smith St”");
        assert_eq!(address_query(&row), Some("12 Smith St"));
        assert_eq!(address_query("Flinders Street"), None);
        assert!(offer_address("12 S") && !offer_address(" ab "));
    }
}
