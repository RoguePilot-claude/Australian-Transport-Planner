//! Heights from a terrain grid: an ESRI .bil file (one band, 16-bit integers or 32-bit
//! floats, rows north to south) with its .hdr beside it, as `gdal_translate -of EHdr` writes.
//! The workflow makes one per city from the Copernicus DEM GLO-30 tiles.

use std::collections::HashMap;

pub struct Dem {
    rows: usize,
    cols: usize,
    /// Centre of the top-left cell, and cell size, in degrees.
    ul_lon: f64,
    ul_lat: f64,
    dx: f64,
    dy: f64,
    nodata: Option<f64>,
    data: Vec<f32>,
}

impl Dem {
    /// Opens `path` (the .bil; its .hdr is found beside it).
    pub fn open(path: &str) -> Result<Dem, String> {
        let hdr_path = std::path::Path::new(path).with_extension("hdr");
        let hdr = std::fs::read_to_string(&hdr_path).map_err(|e| format!("{}: {e}", hdr_path.display()))?;
        let mut h: HashMap<String, String> = HashMap::new();
        for line in hdr.lines() {
            let mut it = line.split_whitespace();
            if let (Some(k), Some(v)) = (it.next(), it.next()) {
                h.insert(k.to_ascii_uppercase(), v.to_string());
            }
        }
        let num = |k: &str| -> Result<f64, String> { h.get(k).and_then(|v| v.parse().ok()).ok_or(format!("no {k} in the header")) };
        let rows = num("NROWS")? as usize;
        let cols = num("NCOLS")? as usize;
        let bits = h.get("NBITS").and_then(|v| v.parse::<u32>().ok()).unwrap_or(8);
        let float = h.get("PIXELTYPE").is_some_and(|v| v.eq_ignore_ascii_case("FLOAT")) || bits == 32;
        let big = h.get("BYTEORDER").is_some_and(|v| v.eq_ignore_ascii_case("M"));
        let raw = std::fs::read(path).map_err(|e| e.to_string())?;
        let n = rows * cols;
        let data: Vec<f32> = match (bits, float) {
            (32, true) => {
                if raw.len() < n * 4 {
                    return Err("short file".into());
                }
                raw.chunks_exact(4).take(n).map(|c| if big { f32::from_be_bytes([c[0], c[1], c[2], c[3]]) } else { f32::from_le_bytes([c[0], c[1], c[2], c[3]]) }).collect()
            }
            (16, false) => {
                if raw.len() < n * 2 {
                    return Err("short file".into());
                }
                raw.chunks_exact(2).take(n).map(|c| if big { i16::from_be_bytes([c[0], c[1]]) } else { i16::from_le_bytes([c[0], c[1]]) } as f32).collect()
            }
            _ => return Err(format!("{bits}-bit cells not read")),
        };
        Ok(Dem {
            rows,
            cols,
            ul_lon: num("ULXMAP")?,
            ul_lat: num("ULYMAP")?,
            dx: num("XDIM")?,
            dy: num("YDIM")?,
            nodata: h.get("NODATA").and_then(|v| v.parse().ok()),
            data,
        })
    }

    fn cell(&self, r: usize, c: usize) -> Option<f64> {
        let v = *self.data.get(r * self.cols + c)? as f64;
        if !v.is_finite() || self.nodata.is_some_and(|nd| (v - nd).abs() < 1e-6) || v < -500.0 {
            None
        } else {
            Some(v)
        }
    }

    /// The height at a point, metres, by bilinear interpolation; None outside the grid.
    pub fn height(&self, lat: f64, lon: f64) -> Option<f64> {
        let x = (lon - self.ul_lon) / self.dx;
        let y = (self.ul_lat - lat) / self.dy;
        if x < 0.0 || y < 0.0 {
            return None;
        }
        let (c0, r0) = (x.floor() as usize, y.floor() as usize);
        if c0 + 1 >= self.cols || r0 + 1 >= self.rows {
            return None;
        }
        let (fx, fy) = (x - c0 as f64, y - r0 as f64);
        let mut sum = 0.0;
        let mut w = 0.0;
        for (r, c, k) in [(r0, c0, (1.0 - fx) * (1.0 - fy)), (r0, c0 + 1, fx * (1.0 - fy)), (r0 + 1, c0, (1.0 - fx) * fy), (r0 + 1, c0 + 1, fx * fy)] {
            if let Some(v) = self.cell(r, c) {
                sum += v * k;
                w += k;
            }
        }
        (w > 0.0).then(|| sum / w)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_small_grid() {
        let dir = std::env::temp_dir().join(format!("atp-dem-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let bil = dir.join("h.bil");
        // 3 x 3, 0.01 degree cells, heights 0..8 row by row.
        let vals: Vec<u8> = (0..9).flat_map(|v| (v as f32).to_le_bytes()).collect();
        std::fs::write(&bil, vals).unwrap();
        std::fs::write(
            dir.join("h.hdr"),
            "BYTEORDER I\nLAYOUT BIL\nNROWS 3\nNCOLS 3\nNBANDS 1\nNBITS 32\nPIXELTYPE FLOAT\nULXMAP 144.0\nULYMAP -37.0\nXDIM 0.01\nYDIM 0.01\nNODATA -9999\n",
        )
        .unwrap();
        let d = Dem::open(bil.to_str().unwrap()).unwrap();
        assert_eq!(d.height(-37.0, 144.0), Some(0.0));
        assert!((d.height(-37.005, 144.005).unwrap() - 2.0).abs() < 1e-6, "middle of the first four cells");
        assert_eq!(d.height(-36.9, 144.0), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
