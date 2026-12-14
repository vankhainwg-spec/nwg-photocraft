//! NWG (Will 10/12, "Edit in Photoshop"): the two cores behind `window.__nwgXuatPsd()` and
//! `window.__nwgNapPsd(bytes)` (the JS glue is in `nwg_bridge.rs`). Plain Rust, so they are tested
//! outside wasm.
//!
//! * [`xuat_psd`]: the open document as a PSD with `photocraft_io`'s PSD writer. Type layers are written
//!   as real type layers (`TySh`: text, font by PostScript name, size, colour, position), layer names
//!   (with the ` #id` tail), order, visibility and opacity are kept, and a smart object (the customer's
//!   picture) is embedded with its source file, so Photoshop opens it as a smart object, not as pixels.
//! * [`nap_psd`]: the PSD saved back from Photoshop goes into the open document as if it were dropped on
//!   the canvas and applied with Enter (`photocraft_ui_egui::transform_tool::nwg_nap_psd`): its `#id`
//!   layers replace the document's, one preview layer on top, one Undo step.

use photocraft_ui_egui::PhotocraftApp;
use photocraft_ui_egui::transform_tool::{NapPsd, nwg_nap_psd};

/// The open document as PSD bytes, and its file name with a `.psd` tail.
pub(crate) fn xuat_psd(app: &PhotocraftApp) -> Result<(Vec<u8>, String), String> {
    let st = app.session.active().ok_or("no document is open")?;
    let stem = st
        .path
        .as_deref()
        .and_then(|p| std::path::Path::new(p).file_stem())
        .map_or_else(|| "document".to_string(), |n| n.to_string_lossy().to_string());
    let name = format!("{stem}.psd");
    let r = photocraft_io::export(&st.doc, &name, &photocraft_io::ExportOptions::default()).map_err(|e| e.to_string())?;
    Ok((r.bytes, name))
}

/// The PSD's layers into the open document; see [`nwg_nap_psd`].
pub(crate) fn nap_psd(app: &mut PhotocraftApp, bytes: Vec<u8>) -> NapPsd {
    nwg_nap_psd(app, bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use photocraft_doc::LayerContent;
    use serde_json::{Value, json};

    const FONT_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/fonts/");

    fn new_app() -> PhotocraftApp {
        PhotocraftApp::new(photocraft_engine::Session::new(), photocraft_ui_egui::Services::default())
    }

    fn png(w: u32, h: u32) -> Vec<u8> {
        let mut s = photocraft_engine::Session::new();
        s.execute("file.new", json!({"width": w, "height": h, "background": "white"})).unwrap();
        photocraft_io::export(&s.active().unwrap().doc, "x.png", &Default::default()).unwrap().bytes
    }

    fn raster(app: &mut PhotocraftApp, name: &str) -> u64 {
        let id = app.run("layer.new.layer", json!({"name": name})).unwrap()["layer"].as_u64().unwrap();
        app.run("layer.setProps", json!({"layer": id, "name": name})).unwrap();
        app.run("select.rect", json!({"x": 2, "y": 2, "width": 20, "height": 20})).unwrap();
        app.run("edit.fill", json!({"contents": "color", "color": "#336699"})).unwrap();
        app.run("select.deselect", json!({})).unwrap();
        id
    }

    /// An NWG order as it opens: Back #chan, picture #anh (smart object), "Hello #ten" (type), Temp on top.
    fn order(w: u32, h: u32) -> PhotocraftApp {
        let mut app = new_app();
        app.run("file.new", json!({"width": w, "height": h, "background": "white"})).unwrap();
        raster(&mut app, "Back #chan");
        photocraft_engine::file_cmds::place_bytes(&mut app.session, "Anh.png", png(30, 30), None, &json!({})).unwrap();
        let st = app.session.active().unwrap();
        let anh = st.active_layer.unwrap();
        app.run("layer.setProps", json!({"layer": anh.0, "name": "Ảnh #anh"})).unwrap();
        raster(&mut app, "Line #ten");
        let font = std::fs::read(format!("{FONT_DIR}Inter-Regular.ttf")).unwrap();
        let spec = json!([{"id": "ten", "chu": "Hello", "font": "Inter", "size_pt": 40, "mau": [10, 20, 30], "x": 300, "y": 150}]);
        let c = crate::nwg_chu::convert(&mut app, vec![font], &[], &spec.to_string()).unwrap();
        assert_eq!((c.doi, c.loi.len()), (1, 0), "{:?}", c.loi);
        let temp = raster(&mut app, "Temp #xem_temp");
        app.run("layer.arrange.bringToFront", json!({"layer": temp})).unwrap();
        app.sync_views();
        app
    }

    /// (name, is type, visible) bottom to top, groups' children included.
    fn layers(app: &PhotocraftApp) -> Vec<(String, bool, bool)> {
        app.session.active().unwrap().doc.walk().into_iter().map(|(_, _, l)| (l.name.clone(), matches!(l.content, LayerContent::Text(_)), l.visible)).collect()
    }

    fn ids(app: &PhotocraftApp) -> Vec<u64> {
        app.session.active().unwrap().doc.walk().into_iter().map(|(_, _, l)| l.id.0).collect()
    }

    fn spec_of(app: &PhotocraftApp, id: &str) -> Value {
        let st = app.session.active().unwrap();
        crate::nwg_chu::text_specs(&st.doc).as_array().unwrap().iter().find(|s| s["id"] == id).cloned().expect("spec")
    }

    #[test]
    fn export_then_load_back_keeps_one_layer_per_id_the_type_layer_and_one_undo() {
        let mut app = order(700, 300);
        let (bytes, name) = xuat_psd(&app).unwrap();
        assert_eq!(name, "document.psd");
        assert_eq!(&bytes[..4], b"8BPS");
        let (before, before_ids, spec_before) = (layers(&app), ids(&app), spec_of(&app, "ten"));
        assert!(before.iter().any(|l| l.0.ends_with("#ten") && l.1), "#ten is a type layer to start with: {before:?}");

        let r = nap_psd(&mut app, bytes);
        assert!(r.ok && r.loi.is_none(), "{r:?}");
        assert_eq!(r.thay, 3, "#chan #anh #ten replaced: {r:?}");
        assert!(r.chu_thanh_hinh.is_empty(), "{r:?}");
        let after = layers(&app);
        for tag in ["#chan", "#anh", "#ten", "#xem_temp"] {
            assert_eq!(after.iter().filter(|l| l.0.ends_with(tag)).count(), 1, "one layer {tag}: {after:?}");
        }
        let ten = after.iter().find(|l| l.0.ends_with("#ten")).unwrap();
        assert!(ten.1, "#ten is still a type layer: {after:?}");
        assert!(after.last().unwrap().0.ends_with("#xem_temp"), "Temp is on top: {after:?}");
        let spec_after = spec_of(&app, "ten");
        for k in ["chu", "font", "size_pt", "mau"] {
            assert_eq!(spec_after[k], spec_before[k], "{k}: {spec_before} vs {spec_after}");
        }
        assert!(app.session.active().unwrap().doc.walk().iter().all(|(_, _, l)| !l.is_group()), "no group left");
        assert_ne!(ids(&app), before_ids, "the PSD's layers replaced the old ones");

        // One Undo: back to before the load.
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(ids(&app), before_ids);
        assert_eq!(layers(&app), before);
        // And it can be loaded again (every Cmd+S in Photoshop is one load).
        let (bytes, _) = xuat_psd(&app).unwrap();
        let r = nap_psd(&mut app, bytes);
        assert!(r.ok && r.thay == 3, "{r:?}");
    }

    #[test]
    fn a_psd_of_another_size_goes_in_at_the_corner_with_a_warning_and_no_document_fails() {
        let big = order(900, 400);
        let (bytes, _) = xuat_psd(&big).unwrap();
        let mut app = order(700, 300);
        let r = nap_psd(&mut app, bytes);
        assert!(r.ok && r.loi.as_deref().is_some_and(|l| l.contains("900x400")), "{r:?}");
        let st = app.session.active().unwrap();
        let (_, l) = st.doc.walk().into_iter().map(|(p, _, l)| (p, l)).find(|(_, l)| l.name.ends_with("#chan")).unwrap();
        let b = l.surface().map(photocraft_raster::Surface::content_bounds).unwrap();
        assert_eq!((b.x0, b.y0), (2, 2), "not shifted by the size difference: {b:?}");

        let mut empty = new_app();
        let r = nap_psd(&mut empty, vec![1, 2, 3]);
        assert!(!r.ok && r.loi.as_deref() == Some("no document is open"), "{r:?}");
        let r = nap_psd(&mut app, vec![1, 2, 3]);
        assert!(!r.ok, "{r:?}");
        assert!(xuat_psd(&empty).is_err());
    }
}
