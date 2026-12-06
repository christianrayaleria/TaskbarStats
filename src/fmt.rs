// Text for each value, matching 1.5.2.
pub fn temp(v: Option<f32>) -> String { v.map_or("—".into(), |f| format!("{:.0}°C", f)) }
pub fn pct(v: Option<f32>) -> String { v.map_or("—".into(), |f| format!("{:.0}%", f)) }
pub fn watt(v: Option<f32>) -> String { v.map_or("—".into(), |f| format!("{:.0} W", f)) }
pub fn speed(b: f64) -> String { if b < 1_048_576.0 { format!("{:.1} KB/s", b / 1024.0) } else { format!("{:.1} MB/s", b / 1_048_576.0) } }
