use super::begin::{fold_made, moves_kind, moving_layers, rect_to_quad_affine, take_back_made, warps_type};
use super::options_bar::{rotate_about_pivot, scale_about_pivot};
use super::{
    Arc, DocId, JobEvent, JobId, JobOutcome, LayerContent, LayerId, MadeLayer, PhotocraftApp, Several, Step, Steps, TransformPreview, TransformSession,
    corners, json,
};

/// Undo and Redo while the commit runs in the background (Free Transform, or Warp).
const STILL_APPLYING: &str = "Free Transform is still being applied";

const STILL_WARPING: &str = "Warp is still being applied";

pub fn commit(app: &mut PhotocraftApp) {
    if committing(app).is_some() {
        return;
    }
    let document = app.transform_preview.as_ref().map(|pv| pv.doc.id);
    if document.is_some_and(|id| app.session.active().is_none_or(|st| st.doc.id != id)) {
        cancel(app);
        return;
    }
    let type_layer = warps_type(app);
    let Some(t) = app.ui.transform.take() else { return };
    let mut preview = app.transform_preview.take();
    if crate::frame_tool::frame_transform(&t) {
        app.frame_preview = None;
        if t.quad != corners(t.rect) {
            let result = crate::frame_tool::transformed_frame(app, &t)
                .and_then(|transform| app.run("layer.frame.set", json!({"layer": t.layer, "transform": transform.m})));
            if let Err(error) = result {
                keep_open(app, t, preview, error);
            }
        }
        return;
    }
    if let Some(options) = &t.content_aware {
        crate::cas_transform::commit(app, &t, options);
        return;
    }
    if t.selection {
        let mut p = json!({"rect": t.rect, "interpolation": t.interpolation});
        match &t.warp {
            Some(w) if !w.is_identity() => p["warp"] = json!(w),
            Some(_) => return,
            None if t.quad == corners(t.rect) => return,
            None => p["quad"] = json!(t.quad),
        }
        if let Err(e) = app.run("select.transformSelection", p) {
            keep_open(app, t, preview, e);
        }
        return;
    }
    if let Some(target) = &t.path {
        let mut p = target.clone();
        match &t.warp {
            Some(w) if w.is_identity() => return,
            Some(w) => p["warp"] = json!(w),
            None if t.quad == corners(t.rect) => return,
            // Distort and Perspective map the path through the box (#3027).
            None => match rect_to_quad_affine(t.rect, t.quad) {
                Some(a) => p["matrix"] = json!(a.m),
                None => {
                    p["rect"] = json!(t.rect);
                    p["quad"] = json!(t.quad);
                }
            },
        }
        if let Err(e) = app.run("path.transform", p) {
            keep_open(app, t, preview, e);
        }
        return;
    }
    let made = t.made;
    let r = if let Some(w) = &t.warp {
        // Type with a Warp Text can be warped back to None; the engine skips an unchanged style.
        if w.is_identity() && !type_layer {
            return;
        }
        app.run("edit.transform.warp", json!({"layer": t.layer, "rect": t.rect, "warp": w, "interpolation": t.interpolation}))
    } else {
        if t.quad == corners(t.rect) {
            // untouched: nothing to do and no history step; a ⌥⌘T copy or a place stays.
            // NWG: a placed PSD still unpacks into its layers (↩ without moving it).
            if made == Some(MadeLayer::Place)
                && let Some(document) = document
            {
                unpack_placed_psd(app, document, LayerId(t.layer));
            }
            return;
        }
        let mut p = json!({"rect": t.rect, "quad": t.quad, "interpolation": t.interpolation});
        if t.layers.is_empty() {
            p["layer"] = json!(t.layer);
        } else {
            p["layers"] = json!(t.layers);
        }
        if let Some(target) = &t.target {
            p["target"] = target.clone();
        }
        app.run("edit.transform", p)
    };
    // A large layer's warp runs in the background: the session stays until the job ends.
    if let Ok(v) = &r
        && let Some(job) = v.get("pending").and_then(serde_json::Value::as_bool).filter(|p| *p).and(v.get("job")).and_then(serde_json::Value::as_u64)
        && let Some(pv) = preview.as_mut()
    {
        pv.committing = Some(JobId(job));
        app.ui.transform = Some(t);
        app.transform_preview = preview;
        return;
    }
    match r {
        // Nothing changed (an untouched cylinder or Warp Text): no step to fold a copy into, so
        // it stays its own step, as for an untouched box.
        Ok(v) if v.get("changed") == Some(&json!(false)) => {}
        Ok(_) => finish(app, document, LayerId(t.layer), made, true),
        Err(e) => keep_open(app, t, preview, e),
    }
}

/// After the transform landed or not: fold the layer the session made into its step, or take it
/// back.
fn finish(app: &mut PhotocraftApp, document: Option<DocId>, layer: LayerId, made: Option<MadeLayer>, landed: bool) {
    let (Some(made), Some(document)) = (made, document) else { return };
    if landed {
        fold_made(app, document, layer, made);
        if made == MadeLayer::Place {
            unpack_placed_psd(app, document, layer);
        }
    } else {
        take_back_made(app, document, layer);
    }
}

/// Whether `file_name` is a Photoshop document (`.psd` / `.psb`), whose layers a place can unpack.
pub(crate) fn is_psd_name(file_name: &str) -> bool {
    let lower = file_name.to_ascii_lowercase();
    lower.ends_with(".psd") || lower.ends_with(".psb")
}

/// NWG (Will 09/12): a PSD dropped on the canvas becomes its layers once its Free Transform is
/// applied (Layer › Smart Objects › Convert to Layers, its own undo step). OpenRaster can't hold a
/// smart object, so Save would otherwise bake the whole PSD into one pixel layer and its layers
/// would be lost when the order is reopened. Other placed files stay smart objects.
pub(crate) fn unpack_placed_psd(app: &mut PhotocraftApp, document: DocId, layer: LayerId) {
    let Some(index) = app.session.documents().iter().position(|st| st.doc.id == document) else { return };
    let is_psd = app.session.documents().get(index).and_then(|st| st.doc.layer(layer)).is_some_and(|l| {
        matches!(&l.content, LayerContent::Smart(sm) if matches!(&sm.source, photocraft_doc::SmartSource::Embedded { file_name, .. } if is_psd_name(file_name)))
    });
    if !is_psd {
        return;
    }
    let active = app.session.active_index();
    app.session.set_active(index);
    let r = app.run("layer.smartObjects.convertToLayers", json!({"layer": layer.0}));
    if let Ok(v) = &r
        && v.get("group").and_then(serde_json::Value::as_bool) == Some(true)
        && let Some(group) = v.get("layer").and_then(serde_json::Value::as_u64)
    {
        replace_by_tags(app, LayerId(group));
    }
    if let Some(active) = active
        && active != index
    {
        app.session.set_active(active);
    }
    app.sync_views();
    if let Err(e) = r {
        crate::notices::error(app, format!("Could not unpack the PSD into layers: {e}"));
    }
}

/// The `#id` a layer name ends with (NWG order files tag their layers ` #<id>`).
fn tag_of(name: &str) -> Option<&str> {
    name.rsplit_once(" #").map(|(_, t)| t).filter(|t| !t.is_empty())
}

/// The tag NWG gives the preview layer, of which an order keeps exactly one.
const TEMP_TAG: &str = "xem_temp";

/// Every layer under `layers` (depth first): its id and its `#id`, if any.
fn tagged_in(layers: &[photocraft_doc::Layer], out: &mut Vec<(LayerId, Option<String>)>) {
    for l in layers {
        out.push((l.id, tag_of(&l.name).map(str::to_string)));
        if let Some(children) = l.children() {
            tagged_in(children, out);
        }
    }
}

/// The edit behind [`replace_by_tags`]: `group` (what Convert to Layers made) stands in for the
/// order's own layers. Returns the layer to select, or `None` (document untouched) when the group
/// has no `#id` layer, so a plain PSD keeps its group.
fn replace_with_group_contents(doc: &mut photocraft_doc::Document, group: LayerId) -> Option<LayerId> {
    let inside = {
        let mut v = Vec::new();
        tagged_in(doc.layer(group)?.children()?, &mut v);
        v
    };
    let wanted: std::collections::HashSet<&str> = inside.iter().filter_map(|(_, t)| t.as_deref()).collect();
    if wanted.is_empty() {
        return None;
    }
    let inside_ids: std::collections::HashSet<LayerId> = inside.iter().map(|(id, _)| *id).collect();
    let mut all = Vec::new();
    tagged_in(&doc.layers, &mut all);
    // The old layer of a tag the PSD brings back goes: the PSD's one (what was edited) replaces it.
    let stale: Vec<LayerId> = all
        .iter()
        .filter(|(id, t)| *id != group && !inside_ids.contains(id) && t.as_deref().is_some_and(|t| t != TEMP_TAG && wanted.contains(t)))
        .map(|(id, _)| *id)
        .collect();
    // The preview layer: one only, the PSD's if it has one.
    let temps = |inner: bool| -> Vec<LayerId> {
        all.iter().filter(|(id, t)| t.as_deref() == Some(TEMP_TAG) && inside_ids.contains(id) == inner).map(|(id, _)| *id).collect()
    };
    let (temp_in, temp_out) = (temps(true), temps(false));
    let keep_temp = temp_in.first().or_else(|| temp_out.first()).copied();
    let extra_temps: Vec<LayerId> = temp_in.into_iter().chain(temp_out).filter(|id| Some(*id) != keep_temp).collect();
    for id in stale.into_iter().chain(extra_temps) {
        if doc.layer(id).is_some() {
            doc.remove(id);
        }
    }
    // Ungroup: the children take the group's place, in the PSD's order.
    let path = doc.path_of(group)?;
    let (&at, parent) = path.split_last()?;
    let children = doc.layer(group)?.children()?.to_vec();
    let top = children.last().map(|l| l.id);
    let siblings = if parent.is_empty() { &mut doc.layers } else { doc.layer_at_mut(parent)?.children_mut()? };
    siblings.remove(at);
    for (k, l) in children.into_iter().enumerate() {
        siblings.insert(at + k, l);
    }
    // And the preview layer goes back on top, as the order file keeps it.
    if let Some(t) = keep_temp
        && let Some(l) = doc.remove(t)
    {
        doc.layers.push(l);
    }
    top.or(keep_temp) // select the PSD's top layer, not the locked preview layer
}

/// NWG: an order's file keeps one layer per ` #<id>` tag (the page and the type-layer bridge find
/// them by it). A PSD from that order dropped back on it must REPLACE those layers, not sit beside
/// them as a group of copies: each old layer whose tag the PSD brings back goes, the PSD's layers
/// come out of their group at the root, and the preview layer stays single and on top. All in the
/// "Convert to Layers" step: one Undo goes back to before the unpack. A PSD without `#id` layers
/// keeps the group.
fn replace_by_tags(app: &mut PhotocraftApp, group: LayerId) {
    let Some(st) = app.session.active() else { return };
    let mut probe = (*st.doc).clone();
    if replace_with_group_contents(&mut probe, group).is_none() {
        return;
    }
    let done = app.session.edit("Convert to Layers", |doc, active| {
        let top = replace_with_group_contents(doc, group);
        if top.is_some() {
            *active = top;
        }
        Ok(())
    });
    if done.is_ok()
        && let Some(st) = app.session.active_mut()
    {
        // The unpack and the replacement are one step: drop the state between them.
        st.history.purge_last();
    }
    app.sync_views();
}

/// What [`nwg_nap_psd`] did.
#[derive(Debug, Default, Clone)]
pub struct NapPsd {
    pub ok: bool,
    /// Distinct `#id`s of the PSD whose layer replaced the document's own.
    pub thay: usize,
    /// The reason it failed, or a warning when it went through (the PSD's size differs from the canvas).
    pub loi: Option<String>,
    /// `#id`s that were type layers and came back from the PSD as pictures (Photoshop rasterized them).
    pub chu_thanh_hinh: Vec<String>,
}

/// Width and height from a PSD / PSB header (`8BPS`, version, 6 reserved, channels, height, width).
fn psd_size(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 26 || &bytes[..4] != b"8BPS" {
        return None;
    }
    let be = |at: usize| u32::from_be_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
    Some((be(18), be(14)))
}

/// Each `#id` of `layers` (the preview layer excluded) and whether any layer carrying it is type.
fn tag_kinds(doc: &photocraft_doc::Document) -> std::collections::BTreeMap<String, bool> {
    let mut all = Vec::new();
    tagged_in(&doc.layers, &mut all);
    let mut out = std::collections::BTreeMap::new();
    for (id, tag) in all {
        if let Some(tag) = tag.filter(|t| t != TEMP_TAG) {
            let text = doc.layer(id).is_some_and(|l| matches!(l.content, LayerContent::Text(_)));
            *out.entry(tag).or_insert(false) |= text;
        }
    }
    out
}

/// NWG (Will 10/12, edit in Photoshop): the PSD saved back from Photoshop goes into the OPEN document
/// exactly as if dropped on the canvas and applied with ↩ ([`unpack_placed_psd`]): its `#id` layers
/// replace the document's, type layers stay type, one preview layer on top, and the whole thing is
/// one Undo step. The PSD is placed at (0, 0), unscaled (its size is the canvas's). Pure Rust, no JS.
pub fn nwg_nap_psd(app: &mut PhotocraftApp, bytes: Vec<u8>) -> NapPsd {
    let fail = |m: &str| NapPsd { loi: Some(m.to_string()), ..NapPsd::default() };
    let Some(st) = app.session.active() else { return fail("no document is open") };
    if app.ui.transform.is_some() {
        return fail("Free Transform is open: apply or cancel it first");
    }
    let Some((w, h)) = psd_size(&bytes) else { return fail("not a PSD file") };
    let (cw, ch) = (st.doc.size.width, st.doc.size.height);
    let before = tag_kinds(&st.doc);
    let past0 = st.history.past_len();
    let params = json!({"fit": false, "scale": 100, "center": [f64::from(w) / 2.0, f64::from(h) / 2.0], "smartObject": true, "frame": false});
    let placed = photocraft_engine::file_cmds::place_bytes(&mut app.session, "photoshop.psd", bytes, None, &params).map_err(|e| e.to_string());
    app.sync_views();
    let Some(layer) = placed.as_ref().ok().and_then(|v| v.get("layer")).and_then(serde_json::Value::as_u64) else {
        return fail(&format!("could not place the PSD: {}", placed.err().unwrap_or_default()));
    };
    let converted = app.run("layer.smartObjects.convertToLayers", json!({"layer": layer}));
    let group = converted.as_ref().ok().filter(|v| v.get("group").and_then(serde_json::Value::as_bool) == Some(true)).and_then(|v| v.get("layer")).and_then(serde_json::Value::as_u64);
    let mut thay = 0;
    let mut kept_group = false;
    if let Some(group) = group {
        let psd_tags: std::collections::BTreeSet<String> = app
            .session
            .active()
            .and_then(|st| st.doc.layer(LayerId(group)).and_then(photocraft_doc::Layer::children).map(|c| {
                let mut v = Vec::new();
                tagged_in(c, &mut v);
                v.into_iter().filter_map(|(_, t)| t).filter(|t| t != TEMP_TAG).collect()
            }))
            .unwrap_or_default();
        thay = psd_tags.iter().filter(|t| before.contains_key(*t)).count();
        kept_group = psd_tags.is_empty() && app.session.active().is_some_and(|st| st.doc.layer(LayerId(group)).is_some());
        replace_by_tags(app, LayerId(group));
    }
    if let Err(e) = converted {
        // Back to before the place: one Undo, and nothing left to redo.
        let _ = app.run("edit.undo", json!({}));
        if let Some(st) = app.session.active_mut() {
            st.history.clear_redo();
        }
        app.sync_views();
        return fail(&format!("could not unpack the PSD into layers: {e}"));
    }
    // Place, Convert to Layers and the replacement are one step.
    if let Some(st) = app.session.active_mut() {
        while st.history.past_len() > past0 + 1 && st.history.purge_last() {}
        st.history.set_current_label("Open from Photoshop");
    }
    app.sync_views();
    let mut loi = Vec::new();
    if (w, h) != (cw, ch) {
        loi.push(format!("PSD is {w}x{h} but the canvas is {cw}x{ch}: placed at (0, 0), not scaled"));
    }
    if kept_group || group.is_none() {
        loi.push("the PSD has no #id layers: its layers were added as they are".to_string());
    }
    let after = app.session.active().map(|st| tag_kinds(&st.doc)).unwrap_or_default();
    let chu_thanh_hinh = before.iter().filter(|(t, was_text)| **was_text && after.get(*t) == Some(&false)).map(|(t, _)| t.clone()).collect();
    NapPsd { ok: true, thay, loi: (!loi.is_empty()).then(|| loi.join("; ")), chu_thanh_hinh }
}

/// The job applying the transform, while it runs.
pub(crate) fn committing(app: &PhotocraftApp) -> Option<JobId> {
    app.transform_preview.as_ref().and_then(|pv| pv.committing)
}

/// A job ended (see [`crate::jobs_ui`]): when it was the commit, the session ends with it. Its
/// status and errors are reported like any job's.
pub fn on_job_event(app: &mut PhotocraftApp, e: &JobEvent) {
    if super::begin::on_prepared(app, e) {
        return;
    }
    if committing(app) != Some(e.id) {
        return;
    }
    let after = app.after_transform_commit.take();
    let (Some(t), Some(mut pv)) = (app.ui.transform.take(), app.transform_preview.take()) else { return };
    // A refused commit (a result over the pixel budget, #3773) keeps the box open, as inline,
    // unless picking another tool or layer started it: then the box ends, as Esc would.
    if let JobOutcome::Failed(msg) = &e.outcome {
        pv.committing = None;
        keep_open(app, t, Some(pv), msg.clone());
        if switched_away(app) {
            cancel(app);
        }
        return;
    }
    let document = pv.doc.id;
    let landed = matches!(e.outcome, JobOutcome::Done(_));
    finish(app, Some(document), LayerId(t.layer), t.made, landed);
    // Not in another tab, which the click wasn't meant for.
    if let Some((id, params)) = after.filter(|_| landed && app.session.active().is_some_and(|st| st.doc.id == document))
        && let Err(e) = app.run(&id, params)
    {
        // A notice, as the commit's own status replaces the status bar's text next (jobs_ui).
        crate::notices::error(app, e);
    }
}

/// A commit the engine refused (a result over the pixel budget, #3773): the box stays open as it
/// was, with the reason in the status bar, so the transform can be changed or cancelled. A copy or
/// a placed layer it made goes only when it is cancelled.
fn keep_open(app: &mut PhotocraftApp, t: TransformSession, preview: Option<TransformPreview>, e: String) {
    app.ui.transform = Some(t);
    app.transform_preview = preview;
    app.ui.status = e;
}

/// A transform whose layer or document went away (undo, close) ends silently; picking another tool
/// or selecting another layer (Layers panel, ⌘-click, the control channel) applies it, so the box
/// never stays on a layer that is no longer the active one (#1400). Checked every frame and before
/// each pointer event, so a press with a tool chosen just before it (`ui.pointer`'s `tool`) goes to
/// that tool.
pub fn end_if_left(app: &mut PhotocraftApp) {
    let Some(t) = &app.ui.transform else { return };
    if committing(app).is_some() {
        return;
    }
    let Some(st) = app.session.active() else { return cancel(app) };

    let layer = LayerId(t.layer);
    let made = t.made;
    let preview_doc_id = app.transform_preview.as_ref().map(|pv| pv.doc.id);
    let switched_document = preview_doc_id.is_some_and(|id| id != st.doc.id);

    let editing_placed_smart_object = switched_document
        && made == Some(MadeLayer::Place)
        && preview_doc_id
            .is_some_and(|parent_id| app.session.smart_links.iter().any(|link| link.parent == parent_id && link.child == st.doc.id && link.layer == layer));

    if editing_placed_smart_object {
        app.ui.transform = None;
        app.transform_preview = None;
    } else if switched_document || moving_layers(t).iter().any(|id| st.doc.layer(*id).is_none()) || st.doc.layer(layer).is_none() {
        cancel(app);
    } else if switched_away(app) {
        commit(app);
        // Picking another tool or layer can't leave a refused transform open: it ends, as Esc would.
        // A commit still running in the background isn't refused: cancelling it would throw the
        // transform away (and a dropped file with it, #5665). It ends the session when it lands,
        // or ends it as Esc would if it is refused then (`on_job_event`).
        if app.ui.transform.is_some() && committing(app).is_none() {
            cancel(app);
        }
    }
}

/// Another tool picked, or (outside Transform Selection) another layer selected or the selected
/// layers changed, since the box opened: the session ends ([`end_if_left`], #1400, #11101).
fn switched_away(app: &PhotocraftApp) -> bool {
    let (Some(t), Some(st)) = (&app.ui.transform, app.session.active()) else { return false };
    let opened = app.transform_preview.as_ref().and_then(|pv| pv.follow.as_ref()).and_then(|f| f.selected.as_deref());
    app.transform_preview.as_ref().is_some_and(|pv| pv.tool != app.ui.tool)
        || (!t.selection && st.active_layer.is_some_and(|active| active.0 != t.layer))
        || selected_layers_changed(st, t, opened)
}

/// A layer's box no longer matches the Layers panel's selection it opened with (`opened`): a layer
/// was added to the selection or taken out of it, a group's child included. Photoshop applies the
/// box first, to the layers it moves, and doesn't open it again (#11101). The selection itself is
/// compared, not the layers the box moves: those also hold the layers linked to it (#11217) and
/// leave out the children of a selected group. Boxes over a selection, a mask or channel, a path,
/// a placed file or Content-Aware Scale don't follow the selection.
fn selected_layers_changed(st: &photocraft_engine::DocState, t: &TransformSession, opened: Option<&[LayerId]>) -> bool {
    if t.selection || t.target.is_some() || t.path.is_some() || t.made == Some(MadeLayer::Place) || t.content_aware.is_some() {
        return false;
    }
    let Some(opened) = opened else { return false };
    let mut now = st.selected_layers();
    now.sort_unstable();
    now != opened
}

/// Edits made while the box is open show in the preview at once, not only after the commit
/// (#1384): the moving layer's opacity, fill and visibility tint the moving pixels, and the
/// document under them (other layers, and the part of the layer a selection leaves behind) is
/// rebuilt from the current one. The moving pixels keep the session's. Called before the canvas
/// reads the preview, so it never caches a revision with the old preview.
pub fn follow_edits(app: &mut PhotocraftApp) {
    let (Some(t), Some(pv)) = (&app.ui.transform, app.transform_preview.as_mut()) else { return };
    let Some(follow) = pv.follow.as_mut() else { return };
    let Some(st) = app.session.active().filter(|st| st.doc.id == pv.doc.id && st.revision != follow.revision) else { return };
    let ids = moving_layers(t);
    let mut pd = (*st.doc).clone();
    for id in &ids {
        let (Some(_), Some(moving)) = (st.doc.layer(*id), pv.doc.layer(*id)) else { return };
        if let Some(l) = pd.layer_mut(*id) {
            l.content = moving.content.clone();
            l.visible = l.visible && !follow.hidden.contains(id);
        }
    }
    if let (Some(a), Some(top)) = (pv.above.as_mut(), ids.last()) {
        a.rebuild(&st.doc, *top);
        a.hide_in(&mut pd.layers);
    }
    // Several layers' opacity, fill, visibility and styles are in their composite: composite them
    // again when an edit changed how they look.
    if let Some(sv) = pv.several.as_mut() {
        let now = Several::shown(&st.doc, &sv.ids, &sv.lifted);
        if now.layers != sv.moving.layers {
            sv.moving = now;
            pv.texture = sv.render();
        }
    }
    if t.layers.is_empty()
        && let Some(live) = st.doc.layer(LayerId(t.layer))
    {
        pv.opacity = if live.visible { live.opacity * live.fill_opacity } else { 0.0 };
    }
    follow.revision = st.revision;
    pv.doc = Arc::new(pd);
}

pub fn cancel(app: &mut PhotocraftApp) {
    if app.ui.transform.as_ref().is_some_and(crate::frame_tool::frame_transform) {
        app.frame_preview = None;
    }
    // A frame drag's session (frame or content) ends here; a later one must not commit on release.
    app.ui.frame_tool.auto_transform = false;
    // Esc while the commit runs cancels the job; the session ends when it does.
    if let Some(job) = committing(app) {
        crate::jobs_ui::cancel(app, job);
        return;
    }
    let transform = app.ui.transform.take();
    let preview = app.transform_preview.take();
    if let (Some(t), Some(pv)) = (transform, preview)
        && t.made.is_some()
    {
        take_back_made(app, pv.doc.id, LayerId(t.layer));
    }
}

/// The session's starting box: where Undo stops.
pub(super) fn start_steps(app: &mut PhotocraftApp) {
    if let (Some(t), Some(pv)) = (&app.ui.transform, app.transform_preview.as_mut()) {
        pv.steps = Steps { settled: Some(Step::of(t)), ..Steps::default() };
    }
}

/// Record the box as an undo step whenever it comes to rest in a new state: once per drag (on
/// release), nudge or option edit (once typing in its field ends). Call once per frame.
pub fn track_steps(app: &mut PhotocraftApp, ctx: &egui::Context) {
    let (Some(t), Some(pv)) = (&app.ui.transform, app.transform_preview.as_mut()) else { return };
    if pv.gesture.is_some() || pv.warp_drag.is_some() || ctx.input(|i| i.pointer.any_down()) || ctx.text_edit_focused() {
        // Whatever comes to rest after this is more than the nudge.
        pv.steps.fold = false;
        return;
    }
    pv.steps.settle(Step::of(t));
}

/// Arrow keys while Free Transform is active: move the box (and its pivot) by `(dx, dy)`.
/// Nudges that follow each other closely are one Undo step of the session (`nudge_bundle`).
pub(crate) fn nudge(app: &mut PhotocraftApp, dx: f64, dy: f64) {
    let (pause, now) = (crate::nudge_bundle::pause(app), app.nudge_bundle.now);
    let Some(t) = app.ui.transform.as_mut().filter(|t| t.warp.is_none()) else { return };
    let before = Step::of(t);
    t.quad = t.quad.map(|q| [q[0] + dx, q[1] + dy]);
    t.pivot = [t.pivot[0] + dx, t.pivot[1] + dy];
    if let Some(pv) = app.transform_preview.as_mut() {
        pv.steps.nudged(&before, Step::of(t), now, pause);
    }
}

/// Save for Web (Legacy): refused under an open box, as it would export without the preview (#6737).
pub(crate) const SAVE_FOR_WEB: &str = "file.export.saveForWebLegacy";

/// Layer › Copy CSS: refused under an open box too, as it would copy the bounds from before it.
const COPY_CSS: &str = photocraft_engine::layer_css_cmds::ID;

/// While transforming, Undo and Redo apply to the box: `Some(enabled)` for those commands (and
/// Toggle Last State, which would change the document under the box), `None` for the rest.
pub fn is_enabled(app: &PhotocraftApp, id: &str) -> Option<bool> {
    if (matches!(id, "edit.freeTransform" | "edit.freeTransformCopy") || id.starts_with("edit.transform."))
        && crate::vector_ui::free_transform_path(app).is_none()
        && crate::canvas::multiple_color_target(app)
    {
        return Some(false);
    }
    let t = app.ui.transform.as_ref()?;
    if committing(app).is_some() {
        return box_command(id).then_some(false);
    }
    let steps = app.transform_preview.as_ref().map(|pv| &pv.steps);
    match id {
        // Content-Aware Scale's box only scales: no switching it to another transform or Warp.
        "edit.freeTransform" | "edit.freeTransformCopy" if t.content_aware.is_some() => Some(false),
        i if i.starts_with("edit.transform.") && t.content_aware.is_some() => Some(false),
        "edit.undo" => Some(steps.is_some_and(|s| s.can_undo(&Step::of(t)))),
        "edit.redo" => Some(steps.is_some_and(|s| !s.redo.is_empty())),
        // No Toggle Last State or history jump under the box, and one box at a time.
        "edit.toggleLastState" | "history.selectState" | "edit.contentAwareScale" | "edit.puppetWarp" => Some(false),
        // Save for Web exports the committed document and would ignore the pending box (#6737).
        // Copy CSS, likewise, would copy the layers' bounds from before the box.
        SAVE_FOR_WEB | COPY_CSS => Some(false),
        // Rotate and Flip turn the box (not while warping, where the mesh is the box).
        _ if box_preset(id).is_some() => Some(t.warp.is_none()),
        // One box over several layers doesn't warp (#6501).
        "edit.transform.warp"
        | "layer.smartObjects.warp"
        | "edit.transform.splitWarpCrosswise"
        | "edit.transform.splitWarpHorizontally"
        | "edit.transform.splitWarpVertically"
        | "edit.transform.removeWarpSplit"
            if !t.layers.is_empty() =>
        {
            Some(false)
        }
        // Editable type can't be distorted (#2630, as #2701 rules for the menus outside a box).
        "edit.transform.distort" | "edit.transform.perspective" if moves_type(app, t) => Some(false),
        _ => None,
    }
}

/// Does the box move an editable type layer (not its selection outline, a lone mask or a path)?
pub(super) fn moves_type(app: &PhotocraftApp, t: &TransformSession) -> bool {
    !t.selection && t.target.is_none() && t.path.is_none() && moves_kind(app, t, |c| matches!(c, LayerContent::Text(_)))
}

/// Edit › Transform's Rotate and Flip presets while a box is open: what they do to the box, as
/// `(kx, ky, angle)`: a scale along the box's own axes, then a rotation (radians, clockwise on
/// screen), both about the reference point.
fn box_preset(id: &str) -> Option<(f64, f64, f64)> {
    use std::f64::consts::{FRAC_PI_2, PI};
    Some(match id {
        "edit.transform.rotate180" => (1.0, 1.0, PI),
        "edit.transform.rotate90Cw" => (1.0, 1.0, FRAC_PI_2),
        "edit.transform.rotate90Ccw" => (1.0, 1.0, -FRAC_PI_2),
        "edit.transform.flipHorizontal" => (-1.0, 1.0, 0.0),
        "edit.transform.flipVertical" => (1.0, -1.0, 0.0),
        _ => return None,
    })
}

/// While transforming, the box owns the history for every caller (menus, shortcuts, the control
/// channel, MCP): Undo and Redo step through it, and Toggle Last State and History state jumps,
/// which would change the document under the box, are refused. Edit › Transform's Rotate and
/// Flip turn the box itself, as in Photoshop, instead of the layer under it; committing stays
/// with ↩ and the options bar.
/// `None` for other commands or when not transforming.
/// The commands the open box answers itself ([`is_enabled`], [`intercept`]).
fn box_command(id: &str) -> bool {
    matches!(id, "edit.undo" | "edit.redo" | "edit.toggleLastState" | "edit.contentAwareScale" | "edit.puppetWarp" | SAVE_FOR_WEB | COPY_CSS)
        || box_preset(id).is_some()
}

pub fn intercept(app: &mut PhotocraftApp, id: &str) -> Option<Result<serde_json::Value, String>> {
    let warping = app.ui.transform.as_ref()?.warp.is_some();
    if committing(app).is_some() {
        return box_command(id).then(|| Err(if warping { STILL_WARPING } else { STILL_APPLYING }.into()));
    }
    match id {
        "edit.undo" => Some(Ok(step(app, false))),
        "edit.redo" => Some(Ok(step(app, true))),
        "edit.toggleLastState" | "history.selectState" | "edit.contentAwareScale" | "edit.puppetWarp" | SAVE_FOR_WEB | COPY_CSS => {
            Some(Err("Commit or cancel the transform first".into()))
        }
        _ => {
            let (kx, ky, angle) = box_preset(id)?;
            if warping {
                return Some(Err("Commit or cancel the transform first".into()));
            }
            scale_about_pivot(app, kx, ky);
            rotate_about_pivot(app, angle);
            Some(Ok(json!({"transform": app.ui.transform})))
        }
    }
}

/// Undo (or redo) one step of the open session; nothing mid-drag or with no step to take.
fn step(app: &mut PhotocraftApp, redo: bool) -> serde_json::Value {
    let Some(t) = app.ui.transform.as_mut() else { return serde_json::Value::Null };
    let Some(pv) = app.transform_preview.as_mut().filter(|pv| pv.gesture.is_none() && pv.warp_drag.is_none()) else {
        return serde_json::Value::Null;
    };
    let s = &mut pv.steps;
    s.settle(Step::of(t));
    let (from, to) = if redo { (&mut s.redo, &mut s.undo) } else { (&mut s.undo, &mut s.redo) };
    let Some(step) = from.pop() else { return serde_json::Value::Null };
    to.push(Step::of(t));
    s.settled = Some(step.clone());
    let (had_warp, rect, quad) = (t.warp.is_some(), t.rect, t.quad);
    step.restore(t);
    // Across the Warp boundary, a stored warp's edit shows other texels (begin.rs): the step
    // brings its own box, so only the texels swap, and the other mode keeps the box it left.
    if had_warp != t.warp.is_some()
        && let Some(o) = pv.other_texels.as_mut()
    {
        std::mem::swap(&mut pv.texture, &mut o.texture);
        (o.rect, o.quad) = (rect, quad);
    }
    json!({"transform": t})
}
