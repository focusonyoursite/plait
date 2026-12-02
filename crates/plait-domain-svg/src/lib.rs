//! plait-domain-svg: Minimal, pure-Rust 2D vector engine implementing `DomainKernel`.
//! Demonstrates how a heavy desktop app (e.g. Inkscape/Illustrator subset) reduces
//! to one self-contained crate with zero extra dependencies.

use plait_kernel::{DomainItem, DomainKernel, EvalCtx, ExportOpts, Session, Val};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fmt::Write;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Style {
    pub fill: String,
    pub stroke: String,
    pub stroke_width: f64,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            fill: "#3b82f6".into(),
            stroke: "#0f172a".into(),
            stroke_width: 1.5,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Shape {
    Rect { x: f64, y: f64, w: f64, h: f64, style: Style },
    Circle { cx: f64, cy: f64, r: f64, style: Style },
    Line { x1: f64, y1: f64, x2: f64, y2: f64, style: Style },
    Polygon { points: Vec<[f64; 2]>, style: Style },
    Text { x: f64, y: f64, content: String, size: f64, style: Style },
}

impl Shape {
    fn style_mut(&mut self) -> &mut Style {
        match self {
            Shape::Rect { style, .. }
            | Shape::Circle { style, .. }
            | Shape::Line { style, .. }
            | Shape::Polygon { style, .. }
            | Shape::Text { style, .. } => style,
        }
    }

    fn bounds(&self) -> ([f64; 2], [f64; 2]) {
        match self {
            Shape::Rect { x, y, w, h, .. } => ([*x, *y], [x + w, y + h]),
            Shape::Circle { cx, cy, r, .. } => ([cx - r, cy - r], [cx + r, cy + r]),
            Shape::Line { x1, y1, x2, y2, .. } => ([x1.min(*x2), y1.min(*y2)], [x1.max(*x2), y1.max(*y2)]),
            Shape::Polygon { points, .. } => {
                let mut mn = [f64::INFINITY, f64::INFINITY];
                let mut mx = [f64::NEG_INFINITY, f64::NEG_INFINITY];
                for p in points {
                    mn[0] = mn[0].min(p[0]);
                    mn[1] = mn[1].min(p[1]);
                    mx[0] = mx[0].max(p[0]);
                    mx[1] = mx[1].max(p[1]);
                }
                (mn, mx)
            }
            Shape::Text { x, y, content, size, .. } => {
                let est_w = (content.chars().count() as f64) * size * 0.55;
                ([*x, y - size], [x + est_w, *y])
            }
        }
    }

    fn translate(&mut self, dx: f64, dy: f64) {
        match self {
            Shape::Rect { x, y, .. } | Shape::Text { x, y, .. } => {
                *x += dx;
                *y += dy;
            }
            Shape::Circle { cx, cy, .. } => {
                *cx += dx;
                *cy += dy;
            }
            Shape::Line { x1, y1, x2, y2, .. } => {
                *x1 += dx;
                *y1 += dy;
                *x2 += dx;
                *y2 += dy;
            }
            Shape::Polygon { points, .. } => {
                for p in points {
                    p[0] += dx;
                    p[1] += dy;
                }
            }
        }
    }

    fn scale(&mut self, sx: f64, sy: f64) {
        match self {
            Shape::Rect { x, y, w, h, .. } => {
                *x *= sx;
                *y *= sy;
                *w *= sx.abs();
                *h *= sy.abs();
            }
            Shape::Circle { cx, cy, r, .. } => {
                *cx *= sx;
                *cy *= sy;
                *r *= sx.abs().min(sy.abs());
            }
            Shape::Line { x1, y1, x2, y2, .. } => {
                *x1 *= sx;
                *y1 *= sy;
                *x2 *= sx;
                *y2 *= sy;
            }
            Shape::Polygon { points, .. } => {
                for p in points {
                    p[0] *= sx;
                    p[1] *= sy;
                }
            }
            Shape::Text { x, y, size, .. } => {
                *x *= sx;
                *y *= sy;
                *size *= sy.abs();
            }
        }
    }

    fn is_valid(&self) -> bool {
        match self {
            Shape::Rect { x, y, w, h, .. } => x.is_finite() && y.is_finite() && *w > 0.0 && *h > 0.0,
            Shape::Circle { cx, cy, r, .. } => cx.is_finite() && cy.is_finite() && *r > 0.0,
            Shape::Line { x1, y1, x2, y2, .. } => {
                x1.is_finite() && y1.is_finite() && x2.is_finite() && y2.is_finite()
            }
            Shape::Polygon { points, .. } => {
                points.len() >= 3 && points.iter().all(|p| p[0].is_finite() && p[1].is_finite())
            }
            Shape::Text { x, y, size, .. } => x.is_finite() && y.is_finite() && *size > 0.0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CanvasItem {
    pub shapes: Vec<Shape>,
    pub padding: f64,
}

impl CanvasItem {
    pub fn bbox(&self) -> ([f64; 2], [f64; 2]) {
        if self.shapes.is_empty() {
            return ([0.0, 0.0], [0.0, 0.0]);
        }
        let mut mn = [f64::INFINITY, f64::INFINITY];
        let mut mx = [f64::NEG_INFINITY, f64::NEG_INFINITY];
        for s in &self.shapes {
            let (a, b) = s.bounds();
            mn[0] = mn[0].min(a[0]);
            mn[1] = mn[1].min(a[1]);
            mx[0] = mx[0].max(b[0]);
            mx[1] = mx[1].max(b[1]);
        }
        (mn, mx)
    }

    pub fn size(&self) -> [f64; 2] {
        let (mn, mx) = self.bbox();
        [(mx[0] - mn[0]).max(0.0), (mx[1] - mn[1]).max(0.0)]
    }
}

impl DomainItem for CanvasItem {
    fn invariants(&self) -> Value {
        let (mn, mx) = self.bbox();
        let sz = self.size();
        json!({
            "shapes": self.shapes.len(),
            "valid": self.is_valid(),
            "bbox": [mn, mx],
            "size": sz,
            "padding": self.padding,
        })
    }

    fn summary(&self) -> String {
        let (mn, mx) = self.bbox();
        let sz = self.size();
        format!(
            "shapes={} valid={} bbox=[{:.2},{:.2}]..[{:.2},{:.2}] size=[{:.2},{:.2}]",
            self.shapes.len(),
            self.is_valid(),
            mn[0],
            mn[1],
            mx[0],
            mx[1],
            sz[0],
            sz[1]
        )
    }

    fn is_valid(&self) -> bool {
        !self.shapes.is_empty() && self.padding.is_finite() && self.padding >= 0.0 && self.shapes.iter().all(Shape::is_valid)
    }
}

pub struct SvgKernel;

const SPEC_SVG: &str = r#"Plait-SVG (2D vector pipeline, pixels/units):
`name = expr | op | op` (multi-line `|`, math `+ - * / sqrt sin cos abs min max round pi`).
Ctors:
- `rect(w, h, at=(x,y), fill=, stroke=)` | `circle(r, at=(x,y), fill=, stroke=)`
- `line(x1, y1, x2, y2, stroke=, width=)` | `polygon([(x,y),...], fill=, stroke=)`
- `text("label", at=(x,y), size=16, fill=)` | `bounds(item)`
Ops (`|` or `op(item,...)`):
- `add(other)` | `move(dx, dy)` | `scale(sx, sy=)` | `fill(color)` | `stroke(color, width=)`
- `align(x|y, min|center|max, val)` | `pad(amount)`
Tx: `checkpoint(tag=)` | `rollback(tag=)` | `undo()` | `del(name)`"#;

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(c),
        }
    }
    out
}

fn push_shape_svg(out: &mut String, s: &Shape) {
    match s {
        Shape::Rect { x, y, w, h, style } => {
            let _ = writeln!(
                out,
                "  <rect x=\"{x:.3}\" y=\"{y:.3}\" width=\"{w:.3}\" height=\"{h:.3}\" fill=\"{}\" stroke=\"{}\" stroke-width=\"{:.3}\" />",
                xml_escape(&style.fill),
                xml_escape(&style.stroke),
                style.stroke_width
            );
        }
        Shape::Circle { cx, cy, r, style } => {
            let _ = writeln!(
                out,
                "  <circle cx=\"{cx:.3}\" cy=\"{cy:.3}\" r=\"{r:.3}\" fill=\"{}\" stroke=\"{}\" stroke-width=\"{:.3}\" />",
                xml_escape(&style.fill),
                xml_escape(&style.stroke),
                style.stroke_width
            );
        }
        Shape::Line { x1, y1, x2, y2, style } => {
            let _ = writeln!(
                out,
                "  <line x1=\"{x1:.3}\" y1=\"{y1:.3}\" x2=\"{x2:.3}\" y2=\"{y2:.3}\" stroke=\"{}\" stroke-width=\"{:.3}\" />",
                xml_escape(&style.stroke),
                style.stroke_width
            );
        }
        Shape::Polygon { points, style } => {
            let pts: Vec<String> = points.iter().map(|p| format!("{:.3},{:.3}", p[0], p[1])).collect();
            let _ = writeln!(
                out,
                "  <polygon points=\"{}\" fill=\"{}\" stroke=\"{}\" stroke-width=\"{:.3}\" />",
                pts.join(" "),
                xml_escape(&style.fill),
                xml_escape(&style.stroke),
                style.stroke_width
            );
        }
        Shape::Text { x, y, content, size, style } => {
            let _ = writeln!(
                out,
                "  <text x=\"{x:.3}\" y=\"{y:.3}\" font-size=\"{size:.3}\" font-family=\"sans-serif\" fill=\"{}\">{}</text>",
                xml_escape(&style.fill),
                xml_escape(content)
            );
        }
    }
}

fn render_svg(groups: &[(&str, &CanvasItem)]) -> Result<Vec<u8>, String> {
    if groups.is_empty() {
        return Err("cannot export empty session".into());
    }
    let mut mn = [f64::INFINITY, f64::INFINITY];
    let mut mx = [f64::NEG_INFINITY, f64::NEG_INFINITY];
    let mut pad = 0.0f64;
    for (_, item) in groups {
        let (a, b) = item.bbox();
        mn[0] = mn[0].min(a[0]);
        mn[1] = mn[1].min(a[1]);
        mx[0] = mx[0].max(b[0]);
        mx[1] = mx[1].max(b[1]);
        pad = pad.max(item.padding);
    }
    if !mn[0].is_finite() {
        mn = [0.0, 0.0];
        mx = [100.0, 100.0];
    }
    let vx = mn[0] - pad;
    let vy = mn[1] - pad;
    let vw = (mx[0] - mn[0] + 2.0 * pad).max(1.0);
    let vh = (mx[1] - mn[1] + 2.0 * pad).max(1.0);

    let mut out = String::new();
    let _ = writeln!(
        out,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"{vx:.3} {vy:.3} {vw:.3} {vh:.3}\" width=\"{vw:.0}\" height=\"{vh:.0}\">"
    );
    if groups.len() == 1 {
        for s in &groups[0].1.shapes {
            push_shape_svg(&mut out, s);
        }
    } else {
        for (name, item) in groups {
            let _ = writeln!(out, " <g id=\"{}\">", xml_escape(name));
            for s in &item.shapes {
                push_shape_svg(&mut out, s);
            }
            let _ = writeln!(out, " </g>");
        }
    }
    out.push_str("</svg>\n");
    Ok(out.into_bytes())
}

fn style_from_kw(kw: &HashMap<String, Val<CanvasItem>>, ctx: &str) -> Result<Style, String> {
    let mut st = Style::default();
    if let Some(v) = kw.get("fill") {
        st.fill = v.as_str(ctx)?.to_string();
    }
    if let Some(v) = kw.get("stroke") {
        st.stroke = v.as_str(ctx)?.to_string();
    }
    if let Some(v) = kw.get("width") {
        let w = v.as_num(ctx)?;
        if !w.is_finite() || w < 0.0 {
            return Err(format!("{ctx}: stroke width must be >= 0"));
        }
        st.stroke_width = w;
    }
    Ok(st)
}

impl DomainKernel for SvgKernel {
    type Item = CanvasItem;

    fn name(&self) -> &'static str {
        "plait-svg"
    }

    fn spec(&self) -> &'static str {
        SPEC_SVG
    }

    fn spec_gbnf(&self) -> &'static str {
        include_str!("../../../grammar/plait_svg.gbnf")
    }

    fn spec_topic(&self, topic: &str) -> Result<&'static str, String> {
        match topic.trim().to_ascii_lowercase().as_str() {
            "style" => Ok("Plait-SVG // Style:\n- `fill(\"#hex\")` | `stroke(\"#hex\", width=2.0)`"),
            "layout" => Ok("Plait-SVG // Layout:\n- `align(x|y, min|center|max, val)` | `move(dx, dy)` | `pad(10)`"),
            "export" => Ok("Plait-SVG // Export:\n- Formats: `svg`, `json`. Set `bundle: true` (or `--bundle`) to combine all named items into `<g id=\"...\">` groups."),
            other => Err(format!("unknown spec topic '{other}' (valid: style, layout, export)")),
        }
    }

    fn is_op(&self, name: &str) -> bool {
        matches!(name, "add" | "move" | "scale" | "fill" | "stroke" | "align" | "pad")
    }

    fn is_keyword(&self, id: &str) -> bool {
        matches!(id, "x" | "y" | "min" | "center" | "max")
    }

    fn eval_ctor(
        &self,
        name: &str,
        pos: &[Val<Self::Item>],
        kw: &HashMap<String, Val<Self::Item>>,
        ctx: &mut EvalCtx<'_, Self::Item>,
    ) -> Result<Val<Self::Item>, String> {
        let label = format!("line {}: {name}()", ctx.line);
        let num = |idx: usize, key: &str, def: Option<f64>| -> Result<f64, String> {
            if let Some(v) = kw.get(key) {
                return v.as_num(&label);
            }
            if let Some(v) = pos.get(idx) {
                return v.as_num(&label);
            }
            def.ok_or_else(|| format!("{label}: missing '{key}'"))
        };
        let at_xy = || -> Result<[f64; 2], String> {
            if let Some(v) = kw.get("at") {
                return v.as_vec2(&label);
            }
            Ok([0.0, 0.0])
        };

        match name {
            "rect" => {
                let w = num(0, "w", None)?;
                let h = num(1, "h", None)?;
                let [x, y] = at_xy()?;
                let style = style_from_kw(kw, &label)?;
                Ok(Val::Item(CanvasItem {
                    shapes: vec![Shape::Rect { x, y, w, h, style }],
                    padding: 8.0,
                }))
            }
            "circle" => {
                let r = num(0, "r", None)?;
                let [cx, cy] = at_xy()?;
                let style = style_from_kw(kw, &label)?;
                Ok(Val::Item(CanvasItem {
                    shapes: vec![Shape::Circle { cx, cy, r, style }],
                    padding: 8.0,
                }))
            }
            "line" => {
                let x1 = num(0, "x1", None)?;
                let y1 = num(1, "y1", None)?;
                let x2 = num(2, "x2", None)?;
                let y2 = num(3, "y2", None)?;
                let style = style_from_kw(kw, &label)?;
                Ok(Val::Item(CanvasItem {
                    shapes: vec![Shape::Line { x1, y1, x2, y2, style }],
                    padding: 8.0,
                }))
            }
            "polygon" => {
                let pts = kw
                    .get("points")
                    .or_else(|| pos.first())
                    .ok_or_else(|| format!("{label}: missing points"))?
                    .as_vec2_list(&label)?;
                let style = style_from_kw(kw, &label)?;
                Ok(Val::Item(CanvasItem {
                    shapes: vec![Shape::Polygon { points: pts, style }],
                    padding: 8.0,
                }))
            }
            "text" => {
                let content = kw
                    .get("text")
                    .or_else(|| pos.first())
                    .ok_or_else(|| format!("{label}: missing string"))?
                    .as_str(&label)?
                    .to_string();
                let [x, y] = at_xy()?;
                let size = num(1, "size", Some(16.0))?;
                let style = style_from_kw(kw, &label)?;
                Ok(Val::Item(CanvasItem {
                    shapes: vec![Shape::Text { x, y, content, size, style }],
                    padding: 8.0,
                }))
            }
            "bounds" => {
                let item = pos
                    .first()
                    .ok_or_else(|| format!("{label}: missing item"))?
                    .as_item(&label)?;
                let (mn, mx) = item.bbox();
                let sz = item.size();
                ctx.session.push_note(format!(
                    "bounds: [{:.2},{:.2}]..[{:.2},{:.2}] size=[{:.2},{:.2}]",
                    mn[0], mn[1], mx[0], mx[1], sz[0], sz[1]
                ));
                Ok(Val::Num(sz[0]))
            }
            _ => Err(format!("{label}: unknown function '{name}'")),
        }
    }

    fn apply_op(
        &self,
        mut item: Self::Item,
        op: &str,
        pos: &[Val<Self::Item>],
        kw: &HashMap<String, Val<Self::Item>>,
        ctx: &mut EvalCtx<'_, Self::Item>,
    ) -> Result<Self::Item, String> {
        let label = format!("line {}: {op}()", ctx.line);
        match op {
            "add" => {
                let other = kw
                    .get("other")
                    .or_else(|| pos.first())
                    .ok_or_else(|| format!("{label}: missing item"))?
                    .as_item(&label)?;
                item.shapes.extend(other.shapes);
                Ok(item)
            }
            "move" => {
                let dx = kw.get("dx").or_else(|| pos.first()).ok_or_else(|| format!("{label}: missing dx"))?.as_num(&label)?;
                let dy = kw.get("dy").or_else(|| pos.get(1)).ok_or_else(|| format!("{label}: missing dy"))?.as_num(&label)?;
                for s in &mut item.shapes {
                    s.translate(dx, dy);
                }
                Ok(item)
            }
            "scale" => {
                let sx = kw.get("sx").or_else(|| pos.first()).ok_or_else(|| format!("{label}: missing sx"))?.as_num(&label)?;
                let sy = match kw.get("sy").or_else(|| pos.get(1)) {
                    Some(v) => v.as_num(&label)?,
                    None => sx,
                };
                for s in &mut item.shapes {
                    s.scale(sx, sy);
                }
                Ok(item)
            }
            "fill" => {
                let col = kw
                    .get("color")
                    .or_else(|| pos.first())
                    .ok_or_else(|| format!("{label}: missing color"))?
                    .as_str(&label)?
                    .to_string();
                for s in &mut item.shapes {
                    s.style_mut().fill = col.clone();
                }
                Ok(item)
            }
            "stroke" => {
                let col = kw
                    .get("color")
                    .or_else(|| pos.first())
                    .ok_or_else(|| format!("{label}: missing color"))?
                    .as_str(&label)?
                    .to_string();
                let w = match kw.get("width").or_else(|| pos.get(1)) {
                    Some(v) => Some(v.as_num(&label)?),
                    None => None,
                };
                for s in &mut item.shapes {
                    let st = s.style_mut();
                    st.stroke = col.clone();
                    if let Some(width) = w {
                        st.stroke_width = width;
                    }
                }
                Ok(item)
            }
            "align" => {
                let axis = kw.get("axis").or_else(|| pos.first()).ok_or_else(|| format!("{label}: missing axis"))?.as_str(&label)?;
                let mode = kw.get("mode").or_else(|| pos.get(1)).ok_or_else(|| format!("{label}: missing mode"))?.as_str(&label)?;
                let val = kw.get("val").or_else(|| pos.get(2)).ok_or_else(|| format!("{label}: missing val"))?.as_num(&label)?;
                let (mn, mx) = item.bbox();
                let idx = match axis {
                    "x" => 0,
                    "y" => 1,
                    other => return Err(format!("{label}: invalid axis '{other}'")),
                };
                let cur = match mode {
                    "min" => mn[idx],
                    "center" => 0.5 * (mn[idx] + mx[idx]),
                    "max" => mx[idx],
                    other => return Err(format!("{label}: invalid mode '{other}'")),
                };
                let delta = val - cur;
                let (dx, dy) = if idx == 0 { (delta, 0.0) } else { (0.0, delta) };
                for s in &mut item.shapes {
                    s.translate(dx, dy);
                }
                Ok(item)
            }
            "pad" => {
                let p = kw.get("pad").or_else(|| pos.first()).ok_or_else(|| format!("{label}: missing padding"))?.as_num(&label)?;
                if !p.is_finite() || p < 0.0 {
                    return Err(format!("{label}: padding must be >= 0"));
                }
                item.padding = p;
                Ok(item)
            }
            _ => Err(format!("{label}: unknown op '{op}'")),
        }
    }

    fn export_bytes(
        &self,
        session: &Session<Self::Item>,
        format: &str,
        target: Option<&str>,
        opts: &ExportOpts,
    ) -> Result<Vec<u8>, String> {
        let fmt = format.trim_start_matches('.').to_ascii_lowercase();
        let names = session.item_names();
        if names.is_empty() {
            return Err("cannot export empty session".into());
        }

        match fmt.as_str() {
            "svg" => {
                if opts.bundle {
                    let mut groups = Vec::with_capacity(names.len());
                    for n in &names {
                        let it = session.get_item(n).map_err(|e| e.to_string())?;
                        groups.push((n.as_str(), it.as_ref()));
                    }
                    render_svg(&groups)
                } else {
                    let (name, it) = session.resolve_target(target).map_err(|e| e.to_string())?;
                    render_svg(&[(name, it.as_ref())])
                }
            }
            "json" => {
                if opts.bundle {
                    let mut map = serde_json::Map::new();
                    for n in &names {
                        let it = session.get_item(n).map_err(|e| e.to_string())?;
                        map.insert(n.clone(), serde_json::to_value(it.as_ref()).map_err(|e| e.to_string())?);
                    }
                    serde_json::to_vec_pretty(&Value::Object(map)).map_err(|e| e.to_string())
                } else {
                    let (_, it) = session.resolve_target(target).map_err(|e| e.to_string())?;
                    serde_json::to_vec_pretty(it.as_ref()).map_err(|e| e.to_string())
                }
            }
            other => Err(format!("unsupported export format '{other}' (use svg or json)")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use plait_lang::eval_script;

    #[test]
    fn test_svg_pipeline_bounds_and_exports() {
        let mut session = Session::new();
        let script = r##"
            card = rect(120, 60)
              | fill("#1e293b")
              | stroke("#38bdf8", width=2)
              | add(circle(14, at=(24, 30), fill="#f43f5e"))
              | add(text("Plait <SVG>", at=(48, 35), size=16, fill="#f8fafc"))
              | pad(10)
            badge = rect(40, 20) | align(x, min, 150)
            bounds(card)
        "##;
        let obs = eval_script(&SvgKernel, &mut session, script).unwrap();
        assert!(obs.ok);
        assert!(obs.text.contains("bounds:"));

        let single = SvgKernel
            .export_bytes(&session, "svg", Some("card"), &ExportOpts::default())
            .unwrap();
        let single_str = String::from_utf8(single).unwrap();
        assert!(single_str.starts_with("<svg"));
        assert!(single_str.contains("Plait &lt;SVG&gt;"));

        let bundled = SvgKernel
            .export_bytes(&session, "svg", None, &ExportOpts { size: 0, bundle: true })
            .unwrap();
        let bundled_str = String::from_utf8(bundled).unwrap();
        assert!(bundled_str.contains("<g id=\"card\">"));
        assert!(bundled_str.contains("<g id=\"badge\">"));

        let json_bytes = SvgKernel
            .export_bytes(&session, "json", None, &ExportOpts::default())
            .unwrap();
        let v: Value = serde_json::from_slice(&json_bytes).unwrap();
        assert!(v["shapes"].is_array());
    }

    #[test]
    fn test_svg_strict_validation_and_specs() {
        let mut session = Session::new();
        assert!(eval_script(&SvgKernel, &mut session, "bad = rect(-5, 10)").is_err());
        assert!(SvgKernel.spec_gbnf().contains("pipe-op"));
        assert!(SvgKernel.spec_topic("style").is_ok());
        assert!(SvgKernel.spec_topic("missing").is_err());
    }
}
