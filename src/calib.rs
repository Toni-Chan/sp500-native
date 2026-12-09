//! Calibration sidecar (JSON) written next to each raw TIFF. Hand-rolled JSON, no deps.
#[derive(Debug, Clone, Default)]
pub struct Calibration {
    pub unit_serial: String,
    pub firmware_versions: Vec<(String, String)>,
    pub frame: u32,
    pub mode: String,
    pub width: u32,
    pub height: u32,
    pub bit_depth_source: u32,
    pub encoding: String,          // "linear" | "dsp_log12" | "unknown"
    pub byte_order: String,
    pub led_current: Option<[u32; 4]>,   // R,G,B,IR (unit_led_cur.csv style) [DATA prior]
    pub exposure: Option<[u32; 4]>,
    pub dark_level: Option<[f32; 3]>,
    pub white_level: Option<[f32; 3]>,
    pub input_matrix: Option<[[f32; 3]; 3]>,  // per-unit INPUT_MTX [DATA prior]
    pub notes: Vec<String>,
}

fn esc(s: &str) -> String { s.replace('\\', "\\\\").replace('"', "\\\"") }
fn arr<T: std::fmt::Display>(a: &[T]) -> String { format!("[{}]", a.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(", ")) }

impl Calibration {
    pub fn to_json(&self) -> String {
        let mut f = vec![
            format!("\"schema\": \"sp500-native/calib/v0\""),
            format!("\"unit_serial\": \"{}\"", esc(&self.unit_serial)),
            format!("\"firmware_versions\": {{{}}}", self.firmware_versions.iter().map(|(k, v)| format!("\"{}\": \"{}\"", esc(k), esc(v))).collect::<Vec<_>>().join(", ")),
            format!("\"frame\": {}", self.frame), format!("\"mode\": \"{}\"", esc(&self.mode)),
            format!("\"width\": {}", self.width), format!("\"height\": {}", self.height),
            format!("\"bit_depth_source\": {}", self.bit_depth_source),
            format!("\"encoding\": \"{}\"", esc(&self.encoding)), format!("\"byte_order\": \"{}\"", esc(&self.byte_order)),
        ];
        let opt4 = |n: &str, v: &Option<[u32; 4]>| format!("\"{n}\": {}", v.map(|a| arr(&a)).unwrap_or("null".into()));
        let opt3 = |n: &str, v: &Option<[f32; 3]>| format!("\"{n}\": {}", v.map(|a| arr(&a)).unwrap_or("null".into()));
        f.push(opt4("led_current_rgbi", &self.led_current)); f.push(opt4("exposure_rgbi", &self.exposure));
        f.push(opt3("dark_level", &self.dark_level)); f.push(opt3("white_level", &self.white_level));
        f.push(format!("\"input_matrix\": {}", self.input_matrix.map(|m| arr(&m.iter().map(|r| arr(r)).collect::<Vec<_>>())).unwrap_or("null".into())));
        f.push(format!("\"notes\": [{}]", self.notes.iter().map(|n| format!("\"{}\"", esc(n))).collect::<Vec<_>>().join(", ")));
        format!("{{\n  {}\n}}\n", f.join(",\n  "))
    }
}
