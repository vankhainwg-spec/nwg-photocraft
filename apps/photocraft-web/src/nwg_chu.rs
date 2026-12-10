//! NWG: the type-layer core behind `window.__nwgChuSua` / `__nwgXuatOra` (see `nwg_bridge.rs` for the
//! JS glue). Plain Rust with no browser types, so `cargo test` runs it natively.
//!
//! v1 specs (no `v`): `{id, chu, font:"script"|"serif"|<family>, size_pt, mau, x, y, h_scale, v_scale,
//! leading_pt, goc?, tracking?}`, centred. Unchanged since 28/11.
//!
//! v2 specs (Will 30/11, `HOP_DONG_LOP_CHU_v2.md`): `{v:2, id, chu, font:"<file name in fonts/>", size_pt,
//! mau, x, y, canh:"center|left|right", goc, tracking, leading_pt, h_scale, v_scale, dam_px, vien:{px,mau},
//! bong:{dx,dy,mo,mau,do_mo}, cung:{style?,bend}}`.
//! - Font: chosen by FILE, not by family name. Each embedded file is registered under its own family
//!   `nwgf-<file stem>` (`register_font_data_as`), so two files of one family at different weights stay
//!   distinct.
//! - `canh` + `x`: with `goc` 0, `x` is the INK edge/centre (left / right / centre of the ink), `y` the
//!   first baseline. With `goc` not 0, `x, y` is the ink centre (as v1).
//! - `dam_px` (the Mac draws faux bold as a Pillow stroke of that many px on every side) = an outside
//!   Stroke layer style in the text colour of exactly `dam_px`; `vien` = an outside Stroke beyond the bold
//!   edge in `vien.mau`; `bong` = Drop Shadow (offset from `dx,dy`, blur size `mo`, opacity `do_mo`);
//!   `cung` = Warp Text arc.
//! - Anything the engine cannot do is returned in `loi` and the raster layer is kept: no near-copy.
//! - Layer styles are baked into the layer's pixels by the OpenRaster export (`io/src/ora.rs`, type layers).

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use serde_json::{Value, json};

thread_local! {
    /// Layers built from a v2 spec: `text_specs` reads these back in the v2 shape.
    static V2: RefCell<HashSet<u64>> = RefCell::new(HashSet::new());
    /// Family registered for an embedded file -> the file's name in `fonts/`.
    static FILES: RefCell<HashMap<String, String>> = RefCell::new(HashMap::new());
    /// PostScript name of an embedded file's face -> the file's name in `fonts/`. A PSD that went through Photoshop (or our own
    /// PSD export) names a layer's font by PostScript name, and the import resolves it to the real family, not `nwgf-<stem>`.
    static PS_FILES: RefCell<HashMap<String, String>> = RefCell::new(HashMap::new());
}

/// Outcome of one `convert` call.
pub(crate) struct Converted {
    pub doi: u32,
    pub loi: Vec<String>,
    pub families: Vec<String>,
}

fn stem(name: &str) -> &str {
    name.rsplit_once('.').map_or(name, |(s, _)| s)
}

/// Registers the fonts; returns the family each file adds (empty when it adds none).
/// `names[i]` (v2) = file name in the ORA's `fonts/`: that file gets its own family `nwgf-<stem>`.
/// Without a name (v1) the family comes from the font's own name table.
pub(crate) fn register_fonts(files: Vec<Vec<u8>>, names: &[String]) -> Vec<String> {
    let mut eng = photocraft_text::shared().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    files
        .into_iter()
        .enumerate()
        .map(|(i, b)| {
            if b.is_empty() {
                return String::new();
            }
            match names.get(i).filter(|n| !n.is_empty()) {
                Some(n) => {
                    let fam = format!("nwgf-{}", stem(n));
                    if eng.fonts.register_font_data_as(b, &fam).is_empty() {
                        return String::new();
                    }
                    FILES.with(|f| f.borrow_mut().insert(fam.clone(), n.clone()));
                    for face in eng.fonts.faces(&fam) {
                        if let Some(ps) = face.postscript_name {
                            PS_FILES.with(|m| m.borrow_mut().insert(ps, n.clone()));
                        }
                    }
                    fam
                }
                None => eng.fonts.register_font_data(b).into_iter().next().unwrap_or_default(),
            }
        })
        .collect()
}

fn hex(c: &[f64]) -> String {
    let b = |i: usize| c.get(i).copied().unwrap_or(0.0).round().clamp(0.0, 255.0) as u8;
    format!("#{:02x}{:02x}{:02x}", b(0), b(1), b(2))
}

fn rgb_of(v: Option<&Value>) -> Result<Vec<f64>, String> {
    let a = v.and_then(Value::as_array).ok_or("no colour")?;
    let c: Vec<f64> = a.iter().filter_map(Value::as_f64).filter(|x| x.is_finite()).collect();
    if c.len() < 3 { Err("colour needs 3 numbers".into()) } else { Ok(c) }
}

/// The type.create parameters for one spec (pure, so it is tested without a browser).
pub(crate) fn create_params(spec: &Value, families: &[String], name: &str) -> Result<Value, String> {
    let num = |k: &str| spec.get(k).and_then(Value::as_f64).filter(|v| v.is_finite());
    let text = spec.get("chu").and_then(Value::as_str).filter(|t| !t.trim().is_empty()).ok_or("no text")?;
    let family = match spec.get("font").and_then(Value::as_str).unwrap_or_default() {
        "script" => families.first().cloned().unwrap_or_default(),
        "serif" => families.get(1).cloned().unwrap_or_default(),
        f => f.to_string(),
    };
    let size = num("size_pt").filter(|v| *v > 0.0).ok_or("no size")?;
    let (x, y) = (num("x").ok_or("no x")?, num("y").ok_or("no y")?);
    let mau = spec.get("mau").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_f64).map(|c| (c / 255.0).clamp(0.0, 1.0)).collect::<Vec<_>>()).unwrap_or_default();
    let color = if mau.len() >= 3 { json!([mau[0], mau[1], mau[2], 1.0]) } else { json!([0.0, 0.0, 0.0, 1.0]) };
    let align = match spec.get("canh").and_then(Value::as_str) {
        None | Some("center") => "center",
        Some("left") => "left",
        Some("right") => "right",
        Some(o) => return Err(format!("canh \"{o}\" is not center|left|right")),
    };
    let mut p = json!({"x": x, "y": y, "text": text.replace("\r\n", "\r").replace('\n', "\r"), "name": name, "align": align, "size": size.min(1296.0), "color": color,
        "horizontalScale": num("h_scale").unwrap_or(100.0).clamp(1.0, 1000.0), "verticalScale": num("v_scale").unwrap_or(100.0).clamp(1.0, 1000.0)});
    if !family.is_empty() {
        p["font"] = json!(family);
    }
    if let Some(l) = num("leading_pt").filter(|v| *v > 0.0) {
        p["leading"] = json!(l);
    }
    if spec.get("fauxBold").and_then(Value::as_bool) == Some(true) {
        p["fauxBold"] = json!(true);
    }
    if let Some(t) = num("tracking").filter(|v| *v != 0.0) {
        p["tracking"] = json!(t.clamp(-1000.0, 10000.0));
    }
    Ok(p)
}

/// The spec's rotation in degrees (clockwise), when it is a real turn.
fn spec_angle(spec: &Value) -> Option<f64> {
    spec.get("goc").and_then(Value::as_f64).filter(|g| g.is_finite() && g.abs() >= 0.05)
}

/// Ink box of a type layer in document pixels: (x0, y0, x1, y1).
fn ink_box(app: &photocraft_ui_egui::PhotocraftApp, id: u64) -> Option<(f64, f64, f64, f64)> {
    let st = app.session.active()?;
    let photocraft_doc::LayerContent::Text(t) = &st.doc.layer(photocraft_doc::LayerId(id))?.content else { return None };
    let b = t.cache.as_ref()?.content_bounds();
    (b.x1 > b.x0 && b.y1 > b.y0).then(|| (f64::from(b.x0), f64::from(b.y0), f64::from(b.x1), f64::from(b.y1)))
}

/// Box of a layer's drawn pixels (alpha > 0.5) in document pixels, whatever its kind: (x0, y0, x1, y1).
fn drawn_box(app: &photocraft_ui_egui::PhotocraftApp, id: u64) -> Option<(f64, f64, f64, f64)> {
    let st = app.session.active()?;
    let l = st.doc.layer(photocraft_doc::LayerId(id))?;
    let (w, h) = (st.doc.size.width as i32, st.doc.size.height as i32);
    let canvas = photocraft_geom::Rect::new(0, 0, w, h);
    let r = photocraft_compose::composite_bounds(l, canvas).unwrap_or(canvas).intersect(&canvas);
    let rw = usize::try_from(r.x1 - r.x0).ok().filter(|v| *v > 0)?;
    let px = photocraft_compose::render_layer(l, r).into_px();
    let mut b: Option<(i32, i32, i32, i32)> = None;
    for (i, p) in px.iter().enumerate() {
        if p[3] > 0.5 {
            let (x, y) = (r.x0 + (i % rw) as i32, r.y0 + (i / rw) as i32);
            b = Some(b.map_or((x, y, x + 1, y + 1), |o| (o.0.min(x), o.1.min(y), o.2.max(x + 1), o.3.max(y + 1))));
        }
    }
    b.map(|o| (f64::from(o.0), f64::from(o.1), f64::from(o.2), f64::from(o.3)))
}

/// The document's layer whose name ends with ` #<id>`: (layer id, name). When several carry the tag (a PSD
/// dropped on an order used to leave the old layers beside the PSD's), the one that SHOWS wins (visible itself
/// and in every group around it), then the topmost: that is the layer the user sees and edits.
fn layer_by_tag(doc: &photocraft_doc::Document, tag: &str) -> Option<(u64, String)> {
    let suffix = format!(" #{tag}");
    let hits: Vec<_> = doc.walk().into_iter().filter(|(_, _, l)| l.name.ends_with(&suffix)).collect();
    let shows = |path: &[usize], l: &photocraft_doc::Layer| l.visible && (1..path.len()).all(|n| doc.layer_at(&path[..n]).is_none_or(|a| a.visible));
    // `walk` goes bottom to top, parents before their children: the last hit is the topmost.
    let pick = hits.iter().rev().find(|(p, _, l)| shows(p, l)).or_else(|| hits.last())?;
    Some((pick.2.id.0, pick.2.name.clone()))
}

/// What a v2 spec asks for beyond the plain type layer, checked BEFORE anything changes in the document.
struct Fx {
    dam: f64,
    vien: Option<(f64, Vec<f64>)>,
    bong: Option<Value>,
    cung: Option<Value>,
}

fn parse_fx(spec: &Value) -> Result<Fx, String> {
    let num = |v: &Value, k: &str| v.get(k).and_then(Value::as_f64).filter(|x| x.is_finite());
    let dam = match spec.get("dam_px") {
        None | Some(Value::Null) => 0.0,
        Some(v) => v.as_f64().filter(|d| d.is_finite() && (0.0..=200.0).contains(d)).ok_or("dam_px is not a number 0..200")?,
    };
    let vien = match spec.get("vien") {
        None | Some(Value::Null) => None,
        Some(v) => {
            let px = num(v, "px").filter(|p| *p > 0.0 && *p <= 200.0).ok_or("vien.px is not a number 0..200")?;
            Some((px, rgb_of(v.get("mau")).map_err(|e| format!("vien.mau: {e}"))?))
        }
    };
    let bong = match spec.get("bong") {
        None | Some(Value::Null) => None,
        Some(v) => {
            let (dx, dy) = (num(v, "dx").ok_or("bong.dx missing")?, num(v, "dy").ok_or("bong.dy missing")?);
            let mo = num(v, "mo").filter(|m| (0.0..=250.0).contains(m)).ok_or("bong.mo is not a number 0..250")?;
            let mau = rgb_of(v.get("mau")).map_err(|e| format!("bong.mau: {e}"))?;
            // do_mo = opacity: a fraction 0..1 (values above 1 are read as percent).
            let o = num(v, "do_mo").filter(|o| (0.0..=100.0).contains(o)).ok_or("bong.do_mo is not a number 0..1")?;
            let opacity = if o <= 1.0 { o * 100.0 } else { o };
            let dist = dx.hypot(dy);
            // Engine offset = (-cos a, sin a) * distance (the shadow falls away from the light).
            let angle = if dist == 0.0 { 120.0 } else { dy.atan2(-dx).to_degrees() };
            Some(json!({"blend": "normal", "color": hex(&mau), "opacity": opacity, "angle": angle, "useGlobalLight": false, "distance": dist, "spread": 0, "size": mo, "knocksOut": false}))
        }
    };
    let cung = match spec.get("cung") {
        None | Some(Value::Null) => None,
        Some(v) => {
            let style = v.get("style").and_then(Value::as_str).unwrap_or("arc");
            if style != "arc" {
                return Err(format!("cung.style \"{style}\" is not supported (only arc)"));
            }
            let bend = num(v, "bend").filter(|b| (-100.0..=100.0).contains(b)).ok_or("cung.bend is not a number -100..100")?;
            Some(json!({"style": "arc", "bend": bend}))
        }
    };
    Ok(Fx { dam, vien, bong, cung })
}

/// Stroke / shadow layer styles of a v2 spec on layer `id` (the active layer).
fn apply_fx(app: &mut photocraft_ui_egui::PhotocraftApp, id: u64, fx: &Fx) -> Result<(), String> {
    app.run("layer.select", json!({"layer": id, "mode": "replace"}))?;
    let ring = |size: f64, color: String| json!({"size": size, "position": "outside", "color": color, "opacity": 100, "blend": "normal", "add": false});
    // The bold is in the glyphs themselves, so the outline starts at the bold edge.
    if let Some((px, vm)) = &fx.vien {
        app.run("layer.layerStyle.stroke", ring(*px, hex(vm)))?;
    }
    if let Some(b) = &fx.bong {
        app.run("layer.layerStyle.dropShadow", b.clone())?;
    }
    Ok(())
}

/// Turns the raster layers named by `specs` (` #<id>`) into type layers. `names` = file names parallel to `files` (v2).
pub(crate) fn convert(app: &mut photocraft_ui_egui::PhotocraftApp, files: Vec<Vec<u8>>, names: &[String], specs: &str) -> Result<Converted, String> {
    let specs: Vec<Value> = serde_json::from_str(specs).map_err(|e| format!("specs: {e}"))?;
    if app.session.active().is_none() {
        return Err("no document is open".into());
    }
    let bytes: HashMap<String, Vec<u8>> = names.iter().cloned().zip(files.iter().cloned()).collect();
    let dpi = app.session.active().map_or(300.0, |st| f64::from(st.doc.resolution_dpi));
    let families = register_fonts(files, names);
    let by_file: HashMap<&str, &String> = names.iter().zip(families.iter()).filter(|(n, f)| !n.is_empty() && !f.is_empty()).map(|(n, f)| (n.as_str(), f)).collect();
    let mut doi = 0;
    let mut loi = Vec::new();
    for spec in &specs {
        let tag = spec.get("id").and_then(Value::as_str).unwrap_or_default().to_string();
        let Some((raster, name)) = app.session.active().and_then(|st| layer_by_tag(&st.doc, &tag)) else {
            loi.push(format!("{tag}: no layer"));
            continue;
        };
        let is_raster = app.session.active().and_then(|st| st.doc.layer(photocraft_doc::LayerId(raster))).is_some_and(|l| matches!(l.content, photocraft_doc::LayerContent::Raster(_)));
        if !is_raster {
            continue; // already a type layer (reopened after a save)
        }
        let v2 = spec.get("v").and_then(Value::as_u64) == Some(2);
        let r = (|| -> Result<(), String> {
            let mut spec = spec.clone();
            let fx = if v2 {
                // v2: the font is a FILE in fonts/: its own family, or a clear error (never a look-alike).
                let file = spec.get("font").and_then(Value::as_str).unwrap_or_default().to_string();
                let fam = by_file.get(file.as_str()).ok_or_else(|| format!("font \"{file}\" is not in the file (fonts/)"))?;
                let fx = parse_fx(&spec)?;
                let size_px = spec.get("size_pt").and_then(Value::as_f64).unwrap_or_default() * dpi / 72.0;
                let n = if fx.dam > 0.0 && size_px > 0.0 { (fx.dam / size_px * 100_000.0).round().clamp(1.0, 99_999.0) as u32 } else { 0 };
                if n > 0 {
                    // Bold = the same face, outline grown by exactly dam_px (antialiased, follows the text colour).
                    let bold = format!("{fam}-d{n:05}");
                    let b = bytes.get(&file).cloned().ok_or("font bytes missing")?;
                    let mut eng = photocraft_text::shared().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                    if !eng.has_family(&bold) && eng.fonts.register_font_data_as(b, &bold).is_empty() {
                        return Err("the bold face could not be registered".into());
                    }
                    drop(eng);
                    FILES.with(|f| f.borrow_mut().insert(bold.clone(), file.clone()));
                    spec["font"] = json!(bold);
                    spec["fauxBold"] = json!(true);
                } else {
                    spec["font"] = json!(fam);
                }
                Some(fx)
            } else {
                None
            };
            let p = create_params(&spec, &families, &name)?;
            app.run("layer.select", json!({"layer": raster, "mode": "replace"}))?;
            let visible = app.session.active().and_then(|st| st.doc.layer(photocraft_doc::LayerId(raster))).is_none_or(|l| l.visible);
            let want_x = p["x"].as_f64().unwrap_or_default();
            let want_y = p["y"].as_f64().unwrap_or_default();
            let made = app.run("type.create", p)?;
            let id = made["layer"].as_u64().ok_or("type.create returned no layer")?;
            let fin = (|| -> Result<(), String> {
                let warped = if let Some(c) = fx.as_ref().and_then(|f| f.cung.clone()) {
                    app.run("type.warpText", json!({"layer": id, "style": "arc", "bend": c["bend"]}))?;
                    true
                } else {
                    false
                };
                if let Some(goc) = spec_angle(&spec) {
                    // Turned text (camp Bông names): rotate about the layer's centre, then put its ink centre on (x, y).
                    app.run("edit.transform", json!({"layer": id, "rotate": goc, "reference": "center"}))?;
                    if let Some((x0, y0, x1, y1)) = ink_box(app, id) {
                        let (dx, dy) = (want_x - (x0 + x1) / 2.0, want_y - (y0 + y1) / 2.0);
                        if dx.abs() >= 0.5 || dy.abs() >= 0.5 {
                            app.run("layer.translate", json!({"dx": dx, "dy": dy}))?;
                        }
                    }
                } else {
                    // Without a warp: the bounds type.create returns. The spec's x is where the INK edge / centre named by `canh`
                    // goes, which differs from the type anchor by the side bearings: move the new layer by that little.
                    let b: Option<(f64, f64)> = if warped {
                        ink_box(app, id).map(|(x0, _, x1, _)| (x0, x1))
                    } else {
                        made["bounds"].as_array().filter(|b| b.len() == 4).map(|b| (b[0].as_f64().unwrap_or_default(), b[2].as_f64().unwrap_or_default()))
                    };
                    if let Some((x0, x1)) = b {
                        let at = match spec.get("canh").and_then(Value::as_str) {
                            Some("left") => x0,
                            Some("right") => x1,
                            _ => (x0 + x1) / 2.0,
                        };
                        if (want_x - at).abs() >= 0.5 {
                            app.run("layer.translate", json!({"dx": want_x - at, "dy": 0.0}))?;
                        }
                    }
                }
                // `neo: "muc_anh"` (Mac, first open): the tool's own pixels say where the ink is. Put the ink centre there, so a
                // per-tool position formula can never shift the line. A shadow is not symmetric around the ink: then keep x, y.
                if spec.get("neo").and_then(Value::as_str) == Some("muc_anh") && fx.as_ref().is_some_and(|f| f.bong.is_none()) {
                    if let (Some(a), Some(b)) = (drawn_box(app, raster), drawn_box(app, id)) {
                        let (dx, dy) = (((a.0 + a.2) - (b.0 + b.2)) / 2.0, ((a.1 + a.3) - (b.1 + b.3)) / 2.0);
                        if dx.abs() >= 0.5 || dy.abs() >= 0.5 {
                            app.run("layer.translate", json!({"dx": dx, "dy": dy}))?;
                        }
                    }
                }
                if let Some(fx) = &fx {
                    apply_fx(app, id, fx)?;
                }
                if !visible {
                    app.run("layer.setProps", json!({"layer": id, "visible": false}))?;
                }
                app.run("layer.delete", json!({"layer": raster}))?;
                app.run("layer.select", json!({"layer": id, "mode": "replace"}))?;
                Ok(())
            })();
            if let Err(e) = fin {
                let _ = app.run("layer.delete", json!({"layer": id})); // keep the raster layer, drop the half-built type layer
                return Err(e);
            }
            if v2 {
                V2.with(|s| s.borrow_mut().insert(id));
            }
            Ok(())
        })();
        match r {
            Ok(()) => doi += 1,
            Err(e) => loi.push(format!("{tag}: {e}")),
        }
    }
    Ok(Converted { doi, loi, families })
}

fn num_or_null(v: Option<f32>) -> Value {
    v.map_or(Value::Null, |x| json!(x))
}

/// The v2 effect fields of a type layer, read back from its layer styles.
fn fx_back(l: &photocraft_doc::Layer) -> (Value, Value) {
    use photocraft_doc::effects::{Effect, FxPaint, StrokePosition};
    let mut vien_size = None;
    let mut vien_col = [0.0_f32; 3];
    let mut bong = Value::Null;
    for e in l.effects.items.iter().filter(|e| matches!(e, Effect::Stroke(s) if s.common.enabled) || matches!(e, Effect::DropShadow(s) if s.common.enabled)) {
        match e {
            Effect::Stroke(s) if s.position == StrokePosition::Outside => {
                if let FxPaint::Color(c) = &s.paint {
                    let c = c.to_rgb();
                    vien_size = Some(f64::from(s.size));
                    vien_col = c;
                }
            }
            Effect::DropShadow(s) => {
                let a = f64::from(s.angle).to_radians();
                let d = f64::from(s.distance);
                let c = s.color.to_rgb();
                bong = json!({"dx": (-a.cos() * d).round(), "dy": (a.sin() * d).round(), "mo": s.size, "mau": [(c[0] * 255.0).round(), (c[1] * 255.0).round(), (c[2] * 255.0).round()], "do_mo": s.common.opacity});
            }
            _ => {}
        }
    }
    let vien = vien_size.map_or(Value::Null, |sz| json!({"px": sz, "mau": [(vien_col[0] * 255.0).round(), (vien_col[1] * 255.0).round(), (vien_col[2] * 255.0).round()]}));
    (vien, bong)
}

/// dam_px of a type layer: the amount in its family's name, at its present size (0 when the bold is switched off).
fn dam_back(family: &str, faux_bold: bool, size_px: f64) -> f64 {
    let n = family.rsplit_once("-d").filter(|(_, n)| n.len() == 5).and_then(|(_, n)| n.parse::<u32>().ok()).unwrap_or(0);
    if faux_bold { (f64::from(n) / 100_000.0 * size_px * 1000.0).round() / 1000.0 } else { 0.0 }
}

/// The `fonts/` file name a type layer's font stands for: its `nwgf-` family, else its PostScript name (a layer that came back
/// from a PSD), else the PostScript name of the face its family/weight/italic picks. A font the ORA never embedded keeps its family.
fn font_file(t: &photocraft_doc::TextLayer, run: Option<&photocraft_doc::text::CharStyle>) -> String {
    if let Some(f) = FILES.with(|f| f.borrow().get(&t.font_family).cloned()) {
        return f;
    }
    let by_ps = |ps: &str| PS_FILES.with(|m| m.borrow().get(ps).cloned());
    if let Some(f) = run.and_then(|r| r.postscript_name.as_deref()).and_then(by_ps) {
        return f;
    }
    let mut eng = photocraft_text::shared().lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let faces = eng.fonts.faces(&t.font_family);
    let (weight, italic) = run.map_or((400.0, false), |r| (f64::from(r.weight), r.italic));
    let pick = faces.iter().filter(|f| f.italic == italic).min_by(|a, b| (f64::from(a.weight) - weight).abs().total_cmp(&(f64::from(b.weight) - weight).abs()));
    pick.and_then(|f| f.postscript_name.as_deref()).and_then(by_ps).unwrap_or_else(|| t.font_family.clone())
}

/// The specs of the document's type layers whose name carries a `#id`.
pub(crate) fn text_specs(doc: &photocraft_doc::Document) -> Value {
    let mut out: Vec<Value> = doc
        .walk()
        .into_iter()
        .filter_map(|(_, _, l)| {
            let photocraft_doc::LayerContent::Text(t) = &l.content else { return None };
            let tag = l.name.rsplit_once(" #").map(|(_, t)| t.to_string())?;
            // One spec per id: the layer `layer_by_tag` picks (the one that shows), not a hidden twin.
            if layer_by_tag(doc, &tag).is_none_or(|(id, _)| id != l.id.0) {
                return None;
            }
            let run = t.char_runs().into_iter().next().map(|r| r.style);
            let c = t.color.to_rgb();
            let m = t.transform.m;
            let goc = m[1].atan2(m[0]).to_degrees();
            // Free transform (dragging a corner handle) scales the layer MATRIX and leaves size_pt alone. The spec
            // must carry that scale, or Done sees "only moved" and prints the tool's old, unscaled pixels.
            let (sx, sy, _) = matrix_scale(m);
            let size_pt = if sy == 1.0 { json!(t.size_pt) } else { json!((f64::from(t.size_pt) * sy * 1000.0).round() / 1000.0) };
            let h_scale = run.as_ref().map_or(100.0, |r| f64::from(r.horizontal_scale) * 100.0) * (sx / sy);
            let v_scale = run.as_ref().map_or(100.0, |r| f64::from(r.vertical_scale) * 100.0);
            let ink = t.cache.as_ref().map(|c| c.content_bounds()).filter(|b| b.x1 > b.x0 && b.y1 > b.y0);
            // A layer that came back from a PSD has a new id but its font is still one of the ORA's files: still a v2 layer.
            let file = font_file(t, run.as_ref());
            let is_v2 = V2.with(|s| s.borrow().contains(&l.id.0)) || FILES.with(|f| f.borrow().values().any(|v| *v == file));
            if is_v2 {
                let canh = match t.paragraph_runs().into_iter().next().map(|p| p.style.align) {
                    Some(photocraft_doc::text::TextAlign::Left | photocraft_doc::text::TextAlign::JustifyLeft) => "left",
                    Some(photocraft_doc::text::TextAlign::Right | photocraft_doc::text::TextAlign::JustifyRight) => "right",
                    _ => "center",
                };
                let turned = goc.abs() >= 0.05;
                let (x, y) = match ink {
                    Some(b) if turned => ((f64::from(b.x0) + f64::from(b.x1)) / 2.0, (f64::from(b.y0) + f64::from(b.y1)) / 2.0),
                    Some(b) => (
                        match canh {
                            "left" => f64::from(b.x0),
                            "right" => f64::from(b.x1),
                            _ => (f64::from(b.x0) + f64::from(b.x1)) / 2.0,
                        },
                        m[5],
                    ),
                    None => (m[4], m[5]),
                };
                let (vien, bong) = fx_back(&l);
                let dam = dam_back(&t.font_family, run.as_ref().is_some_and(|r| r.faux_bold), f64::from(t.size_pt) * sy * f64::from(doc.resolution_dpi) / 72.0);
                let cung = t.warp.as_ref().filter(|w| w.style == "warpArc").map_or(Value::Null, |w| json!({"style": "arc", "bend": w.value}));
                let font = file;
                return Some(json!({"v": 2, "id": tag, "chu": t.text.replace('\r', "\n"), "font": font, "size_pt": size_pt,
                    "mau": [(c[0] * 255.0).round(), (c[1] * 255.0).round(), (c[2] * 255.0).round()], "x": x, "y": y, "canh": canh,
                    "goc": if turned { (goc * 100.0).round() / 100.0 } else { 0.0 },
                    "tracking": run.as_ref().map_or(0.0, |r| r.tracking), "leading_pt": run.as_ref().map_or(Value::Null, |r| num_or_null(r.leading_pt.map(|v| v * sy as f32))),
                    "h_scale": h_scale, "v_scale": v_scale,
                    "dam_px": dam, "vien": vien, "bong": bong, "cung": cung}));
            }
            if goc.abs() >= 0.05 {
                // Turned layer: x, y = ink centre, plus the angle (see the module doc).
                let (x, y) = ink.map_or((m[4], m[5]), |b| ((f64::from(b.x0) + f64::from(b.x1)) / 2.0, (f64::from(b.y0) + f64::from(b.y1)) / 2.0));
                return Some(json!({"id": tag, "chu": t.text.replace('\r', "\n"), "font": t.font_family, "size_pt": size_pt,
                    "mau": [(c[0] * 255.0).round(), (c[1] * 255.0).round(), (c[2] * 255.0).round()], "x": x, "y": y, "goc": (goc * 100.0).round() / 100.0,
                    "h_scale": h_scale, "v_scale": v_scale,
                    "leading_pt": run.as_ref().and_then(|r| r.leading_pt.map(|v| v * sy as f32)), "tracking": run.as_ref().map(|r| r.tracking)}));
            }
            Some(json!({"id": tag, "chu": t.text.replace('\r', "\n"), "font": t.font_family, "size_pt": size_pt,
                "mau": [(c[0] * 255.0).round(), (c[1] * 255.0).round(), (c[2] * 255.0).round()],
                // x = ink centre (what create_params + the recentring expect); y = baseline.
                "x": ink.map_or(t.transform.m[4], |b| (f64::from(b.x0) + f64::from(b.x1)) / 2.0), "y": t.transform.m[5],
                // The engine stores scales as fractions (0.8); the spec carries percent (80).
                "h_scale": h_scale, "v_scale": v_scale,
                "leading_pt": run.as_ref().and_then(|r| r.leading_pt.map(|v| v * sy as f32)), "tracking": run.as_ref().map(|r| r.tracking)}))
        })
        .collect();
    // A flip or a skew cannot be said with a size: mark the spec so Done prints PhotoCraft's own pixels.
    for (_, _, l) in doc.walk() {
        let photocraft_doc::LayerContent::Text(t) = &l.content else { continue };
        let Some((_, tag)) = l.name.rsplit_once(" #") else { continue };
        if layer_by_tag(doc, tag).is_none_or(|(id, _)| id != l.id.0) {
            continue;
        }
        if matrix_scale(t.transform.m).2 {
            out.iter_mut().filter(|s| s["id"] == tag).for_each(|s| s["lat_xien"] = json!(true));
        }
    }
    Value::Array(out)
}

/// (sx, sy, odd) of a layer matrix [a b c d tx ty]. Scales within 0.1% of 1 are exactly 1, so an untouched layer
/// reads back as before. `odd` = flipped or skewed.
fn matrix_scale(m: [f64; 6]) -> (f64, f64, bool) {
    let sx = m[0].hypot(m[1]);
    if !(sx.is_finite() && sx > 1e-6) {
        return (1.0, 1.0, false);
    }
    let det = m[0] * m[3] - m[1] * m[2];
    let sy = det.abs() / sx;
    if !(sy.is_finite() && sy > 1e-6) {
        return (1.0, 1.0, false);
    }
    let skew = (m[0] * m[2] + m[1] * m[3]) / (sx * m[2].hypot(m[3]));
    let snap = |v: f64| if (v - 1.0).abs() < 0.001 { 1.0 } else { v };
    (snap(sx), snap(sy), det < 0.0 || skew.abs() > 0.001)
}

#[cfg(test)]
mod tests {
    use super::*;
    use photocraft_ui_egui::PhotocraftApp;

    const FONT_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/fonts/");
    const W: u32 = 700;
    const H: u32 = 300;

    fn font(n: &str) -> Vec<u8> {
        std::fs::read(format!("{FONT_DIR}{n}")).expect("font file")
    }

    /// An app with a 700x300 document and one raster layer per tag ("Line #<tag>").
    fn app_with(tags: &[&str]) -> PhotocraftApp {
        let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), photocraft_ui_egui::Services::default());
        app.run("file.new", json!({"width": W, "height": H, "background": "white"})).unwrap();
        for t in tags {
            let r = app.run("layer.new.layer", json!({"name": format!("Line #{t}")})).unwrap();
            let id = r["layer"].as_u64().unwrap();
            app.run("layer.setProps", json!({"layer": id, "name": format!("Line #{t}")})).unwrap();
            app.run("select.rect", json!({"x": 1, "y": 1, "width": 4, "height": 4})).unwrap();
            app.run("edit.fill", json!({"contents": "color", "color": "#808080"})).unwrap();
            app.run("select.deselect", json!({})).unwrap();
        }
        app
    }

    fn convert_one(app: &mut PhotocraftApp, files: Vec<Vec<u8>>, names: &[&str], specs: &Value) -> Converted {
        let names: Vec<String> = names.iter().map(ToString::to_string).collect();
        convert(app, files, &names, &specs.to_string()).unwrap()
    }

    fn type_layer<'a>(app: &'a PhotocraftApp, tag: &str) -> Option<&'a photocraft_doc::Layer> {
        let st = app.session.active()?;
        let (id, _) = layer_by_tag(&st.doc, tag)?;
        let l = st.doc.layer(photocraft_doc::LayerId(id))?;
        matches!(l.content, photocraft_doc::LayerContent::Text(_)).then_some(l)
    }

    fn back(app: &PhotocraftApp, tag: &str) -> Value {
        let st = app.session.active().unwrap();
        text_specs(&st.doc).as_array().unwrap().iter().find(|s| s["id"] == tag).cloned().unwrap_or(Value::Null)
    }

    /// The layer's own pixels as it saves to OpenRaster (styles included): (rect x0, y0, width, pixels).
    fn pixels(app: &PhotocraftApp, tag: &str) -> (i32, i32, usize, Vec<[f32; 4]>) {
        let st = app.session.active().unwrap();
        let (id, _) = layer_by_tag(&st.doc, tag).unwrap();
        let l = st.doc.layer(photocraft_doc::LayerId(id)).unwrap();
        let r = photocraft_geom::Rect::new(0, 0, W as i32, H as i32);
        let b = photocraft_compose::render_layer(l, r);
        (0, 0, W as usize, b.into_px())
    }

    fn spec2(id: &str, file: &str, extra: Value) -> Value {
        let mut s = json!({"v": 2, "id": id, "chu": "HIL", "font": file, "size_pt": 60.0, "mau": [0, 0, 0], "x": 300.0, "y": 200.0, "canh": "center", "goc": 0, "tracking": 0, "h_scale": 100, "v_scale": 100});
        for (k, v) in extra.as_object().unwrap() {
            s[k] = v.clone();
        }
        s
    }

    #[test]
    fn v1_spec_gives_the_same_create_params_as_before() {
        let spec = json!({"id": "a", "chu": "Hi", "font": "script", "size_pt": 40, "mau": [255, 0, 0], "x": 100, "y": 50, "h_scale": 90, "v_scale": 100, "leading_pt": 30, "tracking": 25});
        let p = create_params(&spec, &["Fam".into(), "Ser".into()], "n #a").unwrap();
        assert_eq!(p, json!({"x": 100.0, "y": 50.0, "text": "Hi", "name": "n #a", "align": "center", "size": 40.0, "color": [1.0, 0.0, 0.0, 1.0],
            "horizontalScale": 90.0, "verticalScale": 100.0, "font": "Fam", "leading": 30.0, "tracking": 25.0}));
    }

    #[test]
    fn v1_layer_reads_back_in_the_v1_shape() {
        let mut app = app_with(&["a"]);
        let spec = json!([{"id": "a", "chu": "Hello", "font": "Inter", "size_pt": 40, "mau": [10, 20, 30], "x": 300, "y": 150}]);
        let c = convert_one(&mut app, vec![], &[], &spec);
        assert_eq!((c.doi, c.loi.len()), (1, 0), "{:?}", c.loi);
        let b = back(&app, "a");
        assert!(b.get("v").is_none() && b.get("canh").is_none() && b.get("dam_px").is_none(), "{b}");
        assert!((b["x"].as_f64().unwrap() - 300.0).abs() < 1.0, "{b}");
        assert_eq!(b["y"].as_f64().unwrap().round(), 150.0);
    }

    /// Layers named `Line #<tag>`, bottom to top, as (id, visible, is type).
    fn tagged(app: &PhotocraftApp, tag: &str) -> Vec<(u64, bool, bool)> {
        let suffix = format!(" #{tag}");
        let st = app.session.active().unwrap();
        st.doc.walk().into_iter().filter(|(_, _, l)| l.name.ends_with(&suffix)).map(|(_, _, l)| (l.id.0, l.visible, matches!(l.content, photocraft_doc::LayerContent::Text(_)))).collect()
    }

    #[test]
    fn twin_layers_with_one_id_convert_the_visible_one_and_read_back_once() {
        // An order saved after a PSD was dropped on it: the same #id twice. The hidden twin must not be the one changed.
        for hidden_is_top in [false, true] {
            let mut app = app_with(&["a", "a"]);
            let twins = tagged(&app, "a");
            assert_eq!(twins.len(), 2);
            let (hidden, shown) = if hidden_is_top { (twins[1].0, twins[0].0) } else { (twins[0].0, twins[1].0) };
            app.run("layer.setProps", json!({"layer": hidden, "visible": false})).unwrap();
            let spec = json!([{"id": "a", "chu": "Hello", "font": "Inter", "size_pt": 40, "mau": [10, 20, 30], "x": 300, "y": 150}]);
            let c = convert_one(&mut app, vec![], &[], &spec);
            assert_eq!((c.doi, c.loi.len()), (1, 0), "{:?}", c.loi);
            let after = tagged(&app, "a");
            let kind = |id: u64| after.iter().find(|t| t.0 == id).map(|t| t.2);
            assert_eq!(kind(shown), None, "the shown raster was replaced by the type layer (top is hidden: {hidden_is_top})");
            assert_eq!(kind(hidden), Some(false), "the hidden twin is untouched (top is hidden: {hidden_is_top})");
            assert_eq!(after.iter().filter(|t| t.2).count(), 1, "one type layer: {after:?}");
            // Opening it again changes nothing, and Save reads ONE spec.
            let c = convert_one(&mut app, vec![], &[], &spec);
            assert_eq!((c.doi, c.loi.len()), (0, 0), "{:?}", c.loi);
            let st = app.session.active().unwrap();
            assert_eq!(text_specs(&st.doc).as_array().unwrap().len(), 1);
        }
    }

    #[test]
    fn two_type_twins_read_back_as_one_spec_from_the_shown_one() {
        // Files already saved with both the old (hidden) and the PSD's (shown) type layer.
        let mut app = app_with(&["a", "a"]);
        let twins = tagged(&app, "a");
        let spec_of = |t: &str| json!([{"id": "a", "chu": t, "font": "Inter", "size_pt": 40, "mau": [10, 20, 30], "x": 300, "y": 150}]);
        app.run("layer.setProps", json!({"layer": twins[1].0, "visible": false})).unwrap();
        convert_one(&mut app, vec![], &[], &spec_of("OLD"));
        // The top twin is hidden, so the bottom one (shown) took the type layer. Make the hidden one a type layer too.
        let now = tagged(&app, "a");
        assert_eq!(now.len(), 2, "{now:?}");
        let (shown, other) = (now.iter().find(|t| t.1).unwrap().0, now.iter().find(|t| !t.1).unwrap().0);
        app.run("layer.setProps", json!({"layer": other, "visible": true})).unwrap();
        app.run("layer.setProps", json!({"layer": shown, "visible": false})).unwrap();
        convert_one(&mut app, vec![], &[], &spec_of("NEW"));
        let after = tagged(&app, "a");
        assert!(after.iter().all(|t| t.2), "both are type layers now: {after:?}");
        let st = app.session.active().unwrap();
        let specs = text_specs(&st.doc);
        let specs = specs.as_array().unwrap();
        assert_eq!(specs.len(), 1, "{specs:?}");
        assert_eq!(specs[0]["chu"], "NEW", "the shown layer speaks");
    }

    #[test]
    fn a_type_layer_keeps_its_font_file_through_a_psd_round_trip() {
        // ORA -> type layer -> PSD (Photoshop, or Export) -> PSD back in: the layer is still type and still names its font FILE.
        let mut app = app_with(&["a"]);
        let name = "7a7a7a7a.ttf";
        let spec = json!([spec2("a", name, json!({"chu": "Grimm"}))]);
        let c = convert_one(&mut app, vec![font("Inter-Regular.ttf")], &[name], &spec);
        assert_eq!((c.doi, c.loi.len()), (1, 0), "{:?}", c.loi);
        let before = back(&app, "a");
        let doc = (*app.session.active().unwrap().doc).clone();
        let psd = photocraft_io::export(&doc, "x.psd", &Default::default()).unwrap().bytes;
        let back_doc = photocraft_io::import("x.psd", &psd).unwrap().document;
        let l = back_doc.walk().into_iter().map(|(_, _, l)| l).find(|l| l.name.ends_with(" #a")).expect("layer #a in the PSD");
        let photocraft_doc::LayerContent::Text(t) = &l.content else { panic!("PSD import turned the type layer into pixels") };
        let read = text_specs(&back_doc);
        let read = read.as_array().unwrap().iter().find(|s| s["id"] == "a").cloned().expect("a spec for #a after the PSD");
        eprintln!("font after PSD: family={:?} spec.font={} run_ps={:?} ps_files={:?}", t.font_family, read["font"], t.char_runs().first().map(|r| r.style.postscript_name.clone()), PS_FILES.with(|m| m.borrow().clone()));
        assert_eq!(read["chu"], before["chu"]);
        assert_eq!(read["font"], before["font"], "the font file name survives (family {:?})", t.font_family);
    }

    #[test]
    fn each_font_file_is_its_own_face_even_inside_one_family() {
        let mut app = app_with(&["a", "b", "c"]);
        let files = vec![font("Inter-Regular.ttf"), font("Inter-Medium.ttf"), font("Inter-SemiBold.ttf")];
        let names = ["11111111.ttf", "22222222.ttf", "33333333.ttf"];
        let specs = json!([spec2("a", names[0], json!({})), spec2("b", names[1], json!({})), spec2("c", names[2], json!({}))]);
        let c = convert_one(&mut app, files, &names, &specs);
        assert_eq!((c.doi, c.loi.len()), (3, 0), "{:?}", c.loi);
        let fams: Vec<String> = ["a", "b", "c"].iter().map(|t| match &type_layer(&app, t).unwrap().content {
            photocraft_doc::LayerContent::Text(x) => x.font_family.clone(),
            _ => unreachable!(),
        }).collect();
        assert_eq!(fams, ["nwgf-11111111", "nwgf-22222222", "nwgf-33333333"]);
        for (t, n) in ["a", "b", "c"].iter().zip(names) {
            assert_eq!(back(&app, t)["font"], n, "font reads back as the file");
        }
        let width = |t: &str| ink_box(&app, layer_by_tag(&app.session.active().unwrap().doc, t).unwrap().0).map(|b| b.2 - b.0).unwrap();
        let (a, b, c3) = (width("a"), width("b"), width("c"));
        assert!(a < c3 && b <= c3, "regular narrower than semibold (distinct files): {a} {b} {c3}");
    }

    #[test]
    fn free_transform_scale_is_read_back_as_size() {
        let mut app = app_with(&["a"]);
        let n = ["11111111.ttf"];
        let c = convert_one(&mut app, vec![font("Inter-Regular.ttf")], &n, &json!([spec2("a", n[0], json!({"size_pt": 30.0}))]));
        assert_eq!(c.doi, 1, "{:?}", c.loi);
        let before = back(&app, "a");
        assert_eq!(before["size_pt"].as_f64().unwrap(), 30.0);
        let id = layer_by_tag(&app.session.active().unwrap().doc, "a").unwrap().0;
        let width = |app: &PhotocraftApp| ink_box(app, id).map(|b| b.2 - b.0).unwrap();
        let w0 = width(&app);
        app.run("layer.select", json!({"layer": id, "mode": "replace"})).unwrap();
        // Dragging a corner handle: 2x tall, 2.4x wide.
        app.run("edit.transform", json!({"layer": id, "matrix": [2.4, 0.0, 0.0, 2.0, 0.0, 0.0]})).unwrap();
        let b = back(&app, "a");
        assert!((b["size_pt"].as_f64().unwrap() - 60.0).abs() < 0.01, "{b}");
        assert!((b["h_scale"].as_f64().unwrap() - 120.0).abs() < 0.1, "{b}");
        assert!(b.get("lat_xien").is_none(), "{b}");
        assert!((width(&app) / w0 - 2.4).abs() < 0.1, "the layer really grew");
        // A flip is marked, so Done prints PhotoCraft's pixels.
        app.run("edit.transform", json!({"layer": id, "matrix": [-1.0, 0.0, 0.0, 1.0, 600.0, 0.0]})).unwrap();
        assert_eq!(back(&app, "a")["lat_xien"], true);
    }

    #[test]
    fn unknown_font_file_is_an_error_and_keeps_the_raster() {
        let mut app = app_with(&["a"]);
        let c = convert_one(&mut app, vec![font("Inter-Regular.ttf")], &["11111111.ttf"], &json!([spec2("a", "zzzzzzzz.ttf", json!({}))]));
        assert_eq!(c.doi, 0);
        assert!(c.loi[0].contains("zzzzzzzz.ttf"), "{:?}", c.loi);
        assert!(type_layer(&app, "a").is_none(), "the raster layer is kept");
    }

    #[test]
    fn canh_puts_the_left_right_or_centre_of_the_ink_on_x() {
        let mut app = app_with(&["l", "r", "c"]);
        let n = ["11111111.ttf"];
        let specs = json!([spec2("l", n[0], json!({"canh": "left", "x": 100.0})), spec2("r", n[0], json!({"canh": "right", "x": 600.0})), spec2("c", n[0], json!({"canh": "center", "x": 350.0, "h_scale": 80}))]);
        let c = convert_one(&mut app, vec![font("Inter-Regular.ttf")], &n, &specs);
        assert_eq!(c.doi, 3, "{:?}", c.loi);
        let id = |t: &str| layer_by_tag(&app.session.active().unwrap().doc, t).unwrap().0;
        let (l, r, m) = (ink_box(&app, id("l")).unwrap(), ink_box(&app, id("r")).unwrap(), ink_box(&app, id("c")).unwrap());
        assert!((l.0 - 100.0).abs() <= 1.0, "left ink edge {}", l.0);
        assert!((r.2 - 600.0).abs() <= 1.0, "right ink edge {}", r.2);
        assert!(((m.0 + m.2) / 2.0 - 350.0).abs() <= 1.0, "ink centre {}", (m.0 + m.2) / 2.0);
        for (t, canh, x) in [("l", "left", 100.0), ("r", "right", 600.0), ("c", "center", 350.0)] {
            let b = back(&app, t);
            assert_eq!(b["canh"], canh);
            assert!((b["x"].as_f64().unwrap() - x).abs() <= 1.0, "{t}: {b}");
            assert!((b["y"].as_f64().unwrap() - 200.0).abs() <= 1.0, "{t}: baseline {b}");
        }
    }

    /// The anchor is what a saved PSD carries and what Photoshop sets the line around: a stretched or squeezed line must keep
    /// it next to the spec's x (order 5326691472: 133% title, anchor 512 for x 591, so Photoshop drew it 79 px left).
    #[test]
    fn scaled_centred_line_keeps_its_anchor_on_x() {
        let n = ["11111111.ttf"];
        for hs in [60.0, 100.0, 133.36] {
            let mut app = app_with(&["a"]);
            let spec = spec2("a", n[0], json!({"chu": "HOHOHOH", "size_pt": 30.0, "x": 350.0, "h_scale": hs}));
            assert_eq!(convert_one(&mut app, vec![font("Inter-Regular.ttf")], &n, &json!([spec])).doi, 1);
            let l = type_layer(&app, "a").unwrap();
            let photocraft_doc::LayerContent::Text(t) = &l.content else { unreachable!() };
            assert!((t.transform.m[4] - 350.0).abs() <= 2.0, "{hs}%: anchor {}", t.transform.m[4]);
        }
    }

    /// Leftmost opaque run on the row `y`: the RGB of each pixel of the run, until the alpha drops.
    fn row_run(px: &[[f32; 4]], y: usize) -> Vec<[u8; 3]> {
        let row = &px[y * W as usize..(y + 1) * W as usize];
        let start = row.iter().position(|p| p[3] > 0.99).expect("opaque pixel");
        row[start..].iter().take_while(|p| p[3] > 0.99).map(|p| [(p[0] * 255.0).round() as u8, (p[1] * 255.0).round() as u8, (p[2] * 255.0).round() as u8]).collect()
    }

    #[test]
    fn bold_ring_and_outline_stack_in_the_right_order() {
        let mut app = app_with(&["a"]);
        let n = ["11111111.ttf"];
        // "I" is a plain vertical stem: along a row the colours go outline (red) -> bold ring (black) -> ink (black).
        let spec = spec2("a", n[0], json!({"chu": "I", "size_pt": 120.0, "dam_px": 4.0, "vien": {"px": 6.0, "mau": [255, 0, 0]}}));
        let c = convert_one(&mut app, vec![font("Inter-Regular.ttf")], &n, &json!([spec]));
        assert_eq!(c.doi, 1, "{:?}", c.loi);
        let (_, _, _, px) = pixels(&app, "a");
        let run = row_run(&px, 160);
        let red = run.iter().take_while(|c| c[0] > 200 && c[1] < 60).count();
        let black = run.iter().skip(red).filter(|c| c[0] < 40).count();
        assert!((5..=7).contains(&red), "outline 6 px wide: {red}");
        assert!(black >= 4 + 10, "ring 4 px + the stem: {black}");
        let b = back(&app, "a");
        assert_eq!(b["dam_px"], 4.0);
        assert_eq!(b["vien"]["px"], 6.0);
        assert_eq!(b["vien"]["mau"], json!([255.0, 0.0, 0.0]));
    }

    #[test]
    fn bold_only_grows_the_ink_by_exactly_dam_px_each_side() {
        let n = ["11111111.ttf"];
        let width = |extra: Value| {
            let mut app = app_with(&["a"]);
            let c = convert_one(&mut app, vec![font("Inter-Regular.ttf")], &n, &json!([spec2("a", n[0], json!({"chu": "I", "size_pt": 120.0}).as_object().unwrap().iter().chain(extra.as_object().unwrap()).fold(json!({}), |mut m, (k, v)| { m[k] = v.clone(); m }))]));
            assert_eq!(c.doi, 1, "{:?}", c.loi);
            let (_, _, _, px) = pixels(&app, "a");
            // coverage along the row: an antialiased edge counts for what it covers
            f64::from(px[160 * W as usize..161 * W as usize].iter().map(|p| p[3]).sum::<f32>())
        };
        let (plain, bold) = (width(json!({})), width(json!({"dam_px": 3.0})));
        assert!((bold - plain - 6.0).abs() <= 0.25, "{plain} -> {bold}");
    }

    #[test]
    fn drop_shadow_lands_dx_dy_away_with_the_colour_and_reads_back() {
        let mut app = app_with(&["a"]);
        let n = ["11111111.ttf"];
        let spec = spec2("a", n[0], json!({"chu": "I", "size_pt": 120.0, "bong": {"dx": 12, "dy": 9, "mo": 0, "mau": [0, 0, 255], "do_mo": 1.0}}));
        let c = convert_one(&mut app, vec![font("Inter-Regular.ttf")], &n, &json!([spec]));
        assert_eq!(c.doi, 1, "{:?}", c.loi);
        let (_, _, _, px) = pixels(&app, "a");
        let blue = px.iter().filter(|p| p[3] > 0.99 && p[2] > 0.9 && p[0] < 0.1).count();
        assert!(blue > 200, "shadow pixels: {blue}");
        let b = back(&app, "a");
        assert_eq!(b["bong"]["dx"], 12.0);
        assert_eq!(b["bong"]["dy"], 9.0);
        assert_eq!(b["bong"]["mau"], json!([0.0, 0.0, 255.0]));
        assert_eq!(b["bong"]["do_mo"], 1.0);
    }

    #[test]
    fn arc_warps_the_text_and_reads_back_and_bad_arc_is_an_error() {
        let n = ["11111111.ttf"];
        let mut app = app_with(&["a", "b"]);
        let specs = json!([spec2("a", n[0], json!({"chu": "HELLO WORLD", "cung": {"bend": 40}})), spec2("b", n[0], json!({"chu": "HELLO WORLD", "cung": {"style": "wave", "bend": 40}}))]);
        let c = convert_one(&mut app, vec![font("Inter-Regular.ttf")], &n, &specs);
        assert_eq!(c.doi, 1);
        assert!(c.loi[0].starts_with("b:") && c.loi[0].contains("wave"), "{:?}", c.loi);
        assert!(type_layer(&app, "b").is_none(), "bad arc keeps the raster");
        let b = back(&app, "a");
        assert_eq!(b["cung"], json!({"style": "arc", "bend": 40.0}));
        let id = layer_by_tag(&app.session.active().unwrap().doc, "a").unwrap().0;
        let bx = ink_box(&app, id).unwrap();
        assert!((bx.3 - bx.1) > 70.0, "an arc makes the line taller than flat text (60 pt ~ 83 px cap+desc): {bx:?}");
        assert!(((bx.0 + bx.2) / 2.0 - 300.0).abs() <= 1.0, "still centred on x: {bx:?}");
    }

    #[test]
    fn rotated_v2_text_is_placed_by_its_ink_centre() {
        let n = ["11111111.ttf"];
        let mut app = app_with(&["a"]);
        let c = convert_one(&mut app, vec![font("Inter-Regular.ttf")], &n, &json!([spec2("a", n[0], json!({"goc": -90.0, "x": 200.0, "y": 150.0, "canh": "left"}))]));
        assert_eq!(c.doi, 1, "{:?}", c.loi);
        let b = back(&app, "a");
        assert!((b["x"].as_f64().unwrap() - 200.0).abs() <= 1.0 && (b["y"].as_f64().unwrap() - 150.0).abs() <= 1.0, "{b}");
        assert!((b["goc"].as_f64().unwrap() + 90.0).abs() < 0.1, "{b}");
    }

    #[test]
    fn neo_muc_anh_puts_the_ink_where_the_raster_was_even_with_a_wrong_xy() {
        let n = ["11111111.ttf"];
        let mut app = app_with(&["a", "b"]);
        for (t, x) in [("a", 250), ("b", 310)] {
            let l = layer_by_tag(&app.session.active().unwrap().doc, t).unwrap().0;
            app.run("layer.select", json!({"layer": l, "mode": "replace"})).unwrap();
            app.run("edit.clear", json!({})).ok();
            app.run("select.rect", json!({"x": x, "y": 120, "width": 61, "height": 41})).unwrap();
            app.run("edit.fill", json!({"contents": "color", "color": "#808080"})).unwrap();
            app.run("select.deselect", json!({})).unwrap();
        }
        let id = |app: &PhotocraftApp, t: &str| layer_by_tag(&app.session.active().unwrap().doc, t).unwrap().0;
        let c = |b: (f64, f64, f64, f64)| ((b.0 + b.2) / 2.0, (b.1 + b.3) / 2.0);
        for (t, goc) in [("a", 0.0), ("b", 4.0)] {
            let want = c(drawn_box(&app, id(&app, t)).expect("the raster has ink"));
            let r = convert_one(&mut app, vec![font("Inter-Regular.ttf")], &n, &json!([spec2(t, n[0], json!({"neo": "muc_anh", "goc": goc, "x": 333.0, "y": 111.0, "dam_px": 2.0}))]));
            assert_eq!(r.doi, 1, "{:?}", r.loi);
            assert!(back(&app, t).get("neo").is_none(), "a save keeps x, y only");
            let got = c(drawn_box(&app, id(&app, t)).unwrap());
            assert!((got.0 - want.0).abs() <= 1.0 && (got.1 - want.1).abs() <= 1.0, "{t}: {got:?} / {want:?}");
        }
    }

    #[test]
    fn what_we_read_back_rebuilds_the_same_layer() {
        let n = ["11111111.ttf", "33333333.ttf"];
        let files = || vec![font("Inter-Regular.ttf"), font("Inter-SemiBold.ttf")];
        let mut app = app_with(&["a", "b"]);
        let specs = json!([
            spec2("a", n[0], json!({"chu": "Anna", "canh": "left", "x": 80.0, "y": 120.0, "dam_px": 2.0, "vien": {"px": 3.0, "mau": [200, 30, 30]}, "bong": {"dx": 4, "dy": 5, "mo": 3, "mau": [0, 0, 0], "do_mo": 0.5}})),
            spec2("b", n[1], json!({"chu": "Rolf", "canh": "right", "x": 640.0, "y": 250.0, "cung": {"bend": -25}, "tracking": 50}))]);
        assert_eq!(convert_one(&mut app, files(), &n, &specs).doi, 2);
        let first = [back(&app, "a"), back(&app, "b")];
        // A fresh document with the raster layers again (as when a saved ORA is reopened), fed with what we read back.
        let mut app2 = app_with(&["a", "b"]);
        let c = convert_one(&mut app2, files(), &n, &Value::Array(first.to_vec()));
        assert_eq!((c.doi, c.loi.len()), (2, 0), "{:?}", c.loi);
        let second = [back(&app2, "a"), back(&app2, "b")];
        for (x, y) in first.iter().zip(second.iter()) {
            for k in ["chu", "font", "canh", "goc", "tracking", "dam_px", "vien", "bong", "cung", "size_pt", "mau"] {
                assert_eq!(x[k], y[k], "{k}");
            }
            for k in ["x", "y"] {
                assert!((x[k].as_f64().unwrap() - y[k].as_f64().unwrap()).abs() <= 1.0, "{k}: {x} / {y}");
            }
        }
    }

    #[test]
    fn saved_ora_keeps_the_text_layers_styles_in_their_pixels() {
        let n = ["11111111.ttf"];
        let mut app = app_with(&["a"]);
        let spec = spec2("a", n[0], json!({"chu": "I", "size_pt": 120.0, "dam_px": 5.0}));
        assert_eq!(convert_one(&mut app, vec![font("Inter-Regular.ttf")], &n, &json!([spec])).doi, 1);
        let st = app.session.active().unwrap();
        let r = photocraft_io::export(&st.doc, "ora", &photocraft_io::ExportOptions::default()).unwrap();
        assert!(r.bytes.len() > 100);
        let text_warn = r.warnings.iter().any(|w| format!("{w:?}").contains("layer styles are not saved") && format!("{w:?}").contains("Line #a"));
        assert!(!text_warn, "no 'styles are not saved' warning for a type layer");
    }
}
