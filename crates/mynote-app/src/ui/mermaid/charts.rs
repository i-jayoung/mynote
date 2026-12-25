//! Static, bounded subset of Chart.js / ECharts and Markdown chart YAML.
//! Never execute Javascript, formatters or user supplied SVG.
use serde_json::Value;
use std::fmt::Write;

const COLORS: [&str; 8] = [
    "#f2ba61", "#70c9ba", "#82b6fa", "#c5a0e8", "#f18e87", "#9bc974", "#ef99c2", "#87cedc",
];
fn label(v: &Value) -> Option<String> {
    if v.is_number() {
        Some(v.to_string())
    } else {
        Some(v.as_str()?.to_string())
    }
}
fn text(s: &str, limit: usize) -> String {
    let mut t = s.chars().take(limit).collect::<String>();
    if t.len() < s.len() {
        t.push('…');
    }
    super::super::markdown_ext::escape(&t)
}

struct Series {
    name: String,
    kind: String,
    values: Vec<f64>,
}

pub(super) fn svg(source: &str) -> Option<String> {
    let v: Value = serde_json::from_str(source)
        .ok()
        .or_else(|| serde_saphyr::from_str(source).ok())?;
    let root = v.get("data").filter(|a| a.is_object()).unwrap_or(&v);
    let series = root.get("datasets").or_else(|| root.get("series"))?;
    let items = series
        .as_array()
        .map_or_else(|| std::slice::from_ref(series), Vec::as_slice);
    if !(1..=8).contains(&items.len()) {
        return None;
    }
    let mut labels = root
        .get("labels")
        .or_else(|| v.pointer("/xAxis/data"))
        .or_else(|| v.pointer("/xAxis/0/data"))
        .and_then(Value::as_array)
        .map(|a| a.iter().map(label).collect::<Option<Vec<_>>>())
        .unwrap_or(Some(vec![]))?;
    let mut data = vec![];
    for item in items {
        let kind = item
            .get("type")
            .or_else(|| v.get("type"))?
            .as_str()?
            .to_ascii_lowercase();
        if !matches!(&*kind, "bar" | "line" | "pie" | "doughnut" | "donut") {
            return None;
        }
        let a = item["data"].as_array()?;
        if !(1..=80).contains(&a.len()) {
            return None;
        }
        if labels.is_empty() {
            labels = a
                .iter()
                .enumerate()
                .map(|(i, d)| label(&d["name"]).unwrap_or_else(|| (i + 1).to_string()))
                .collect();
        }
        if labels.len() != a.len() {
            return None;
        }
        let values = a
            .iter()
            .map(|d| {
                d.get("value")
                    .unwrap_or(d)
                    .as_f64()
                    .filter(|x| x.is_finite() && x.abs() <= 1e12)
            })
            .collect::<Option<Vec<_>>>()?;
        let name = item["label"]
            .as_str()
            .or_else(|| item["name"].as_str())
            .unwrap_or_default()
            .to_owned();
        data.push(Series { name, kind, values });
    }
    let title = v["title"]
        .as_str()
        .or_else(|| v.pointer("/title/text").and_then(Value::as_str))
        .or_else(|| {
            v.pointer("/options/plugins/title/text")
                .and_then(Value::as_str)
        })
        .unwrap_or_default();
    let mut s = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="720" height="388"><rect width="720" height="388" fill="#15161b"/><g font-family="Microsoft YaHei, PingFang SC, Arial, sans-serif" font-size="14" fill="#dedfe5"><text x="24" y="29" font-size="18">{}</text>"##,
        text(title, 36)
    );
    if data
        .iter()
        .any(|d| matches!(&*d.kind, "pie" | "doughnut" | "donut"))
    {
        let d = &data[0];
        let sum: f64 = d.values.iter().sum();
        if data.len() != 1 || sum <= 0. || labels.len() > 12 || d.values.iter().any(|x| *x < 0.) {
            return None;
        }
        let mut angle = -std::f64::consts::FRAC_PI_2;
        for (i, &val) in d.values.iter().enumerate() {
            let color = COLORS[i % 8];
            let frac = val / sum;
            let x = 204. + 142. * angle.cos();
            let y = 203. + 142. * angle.sin();
            angle += std::f64::consts::TAU * frac;
            if frac == 1. {
                write!(s, r#"<circle cx="204" cy="203" r="142" fill="{color}"/>"#).ok()?;
            } else if val > 0. {
                write!(
                    s,
                    r#"<path d="M204 203 L{x} {y} A142 142 0 {} 1 {} {} Z" fill="{color}"/>"#,
                    u8::from(frac > 0.5),
                    204. + 142. * angle.cos(),
                    203. + 142. * angle.sin()
                )
                .ok()?;
            }
            let y = 203. + (i as f64 - (labels.len() - 1) as f64 / 2.) * 26.;
            write!(s,r#"<text x="400" y="{y}" fill="{color}">● {}</text><text x="694" y="{y}" text-anchor="end">{:.1}%</text>"#,text(&labels[i],14),100.*frac).ok()?;
        }
        if d.kind != "pie" || items[0]["radius"].is_array() {
            s.push_str(r##"<circle cx="204" cy="203" r="78" fill="#15161b"/>"##);
        }
    } else {
        let (lo, hi) = data
            .iter()
            .flat_map(|d| &d.values)
            .fold((0_f64, 0_f64), |(a, b), &v| (a.min(v), b.max(v)));
        let span = if hi == lo { 1. } else { hi - lo };
        let y = |v: f64| 326. - (v - lo) / span * 242.;
        let dx = 606. / labels.len() as f64;
        let x = |i: usize| 90. + (i as f64 + 0.5) * dx;
        for k in 0..=4 {
            let val = lo + span * k as f64 / 4.;
            let h = y(val);
            let tick = if val.abs() >= 1e6 || (val != 0. && val.abs() < 0.01) {
                format!("{val:.1e}")
            } else {
                format!("{val:.2}")
                    .trim_end_matches('0')
                    .trim_end_matches('.')
                    .to_owned()
            };
            write!(s,r##"<path d="M90 {h} H696" stroke="#353845"/><text x="81" y="{}" text-anchor="end" fill="#aaadba">{tick}</text>"##,h+5.).ok()?;
        }
        for (i, l) in labels.iter().enumerate().step_by(labels.len().div_ceil(10)) {
            write!(
                s,
                r#"<text x="{}" y="356" text-anchor="middle">{}</text>"#,
                x(i),
                text(l, 4)
            )
            .ok()?;
        }
        let bars = data.iter().filter(|d| d.kind == "bar").count().max(1);
        let bw = dx * 0.72 / bars as f64;
        let mut bar = 0;
        for (i, d) in data.iter().enumerate() {
            let color = COLORS[i];
            if !d.name.is_empty() {
                write!(
                    s,
                    r#"<text x="{}" y="58" fill="{color}">● {}</text>"#,
                    24 + 680 * i / data.len(),
                    text(&d.name, 40 / data.len() - 1)
                )
                .ok()?;
            }
            let mut points = String::new();
            for (j, &val) in d.values.iter().enumerate() {
                let (cx, cy) = (x(j), y(val));
                if d.kind == "bar" {
                    write!(
                        s,
                        r#"<rect x="{}" y="{}" width="{}" height="{}" rx="2" fill="{color}"/>"#,
                        cx - dx * 0.36 + bw * bar as f64,
                        cy.min(y(0.)),
                        bw * 0.94,
                        (cy - y(0.)).abs()
                    )
                    .ok()?;
                } else {
                    write!(points, "{cx},{cy} ").ok()?;
                    write!(s, r#"<circle cx="{cx}" cy="{cy}" r="3.5" fill="{color}"/>"#).ok()?;
                }
            }
            if d.kind == "bar" {
                bar += 1;
            } else {
                write!(s,r#"<polyline points="{points}" stroke="{color}" stroke-width="2.5" fill="none"/>"#).ok()?;
            }
        }
    }
    s.push_str("</g></svg>");
    Some(s)
}
