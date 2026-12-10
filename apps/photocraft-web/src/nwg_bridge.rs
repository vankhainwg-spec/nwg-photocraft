//! NWG (Will 25/11): bridge for the order-review page. `window.__nwgXuatOra()` returns a Promise of
//! `{ ten, bytes }`: the active document exported as OpenRaster (`ten` = its file name, `bytes` = a
//! Uint8Array), so the page's own "Done" button can send the edited layers back. The export runs on
//! the next frame, on the app's own state; with no document open the Promise rejects.
//!
//! NWG (Will 27/11 "layer chữ … đổi lại thành layer text để DS chỉnh sửa"): `window.__nwgChuSua(fonts, specs)`
//! turns the order's text layers (rasters the Mac drew) into editable type layers. `fonts` = an Array of
//! font files (Uint8Array; index 0 = the SKU's title font "script", 1 = its name font "serif"), `specs` =
//! JSON text, an array of `{id, chu, font, size_pt, mau:[r,g,b], x, y, h_scale, v_scale, leading_pt}`
//! (`id` = the `#id` suffix of the raster layer's name; `x, y` = centre / first baseline, document px;
//! `font` = "script" | "serif" | a family name). Each raster is replaced in place by a centred point type
//! layer with the same name, so the Mac still finds it by `#id` when it composes the saved file.
//! Resolves `{doi, loi}` (layers converted, problems). `__nwgXuatOra` also returns `chu`: the same specs
//! read back from the document's type layers, so the page can keep them in the saved file.
//!
//! NWG (Will 10/12, edit in Photoshop): `window.__nwgXuatPsd()` -> Promise `{bytes, ten}` (the document as a PSD,
//! type layers as real type layers, smart objects embedded) and `window.__nwgNapPsd(bytes)` -> Promise
//! `{ok, thay, loi?, chu_thanh_hinh}` (the PSD saved back goes in like a PSD dropped on the canvas and applied:
//! its `#id` layers replace the document's, one Undo). The cores are in `nwg_ps.rs` (native, tested).
//!
//! NWG (Will 28/11, camp Bông rK87d1Ej: names run bottom-to-top): a spec may also carry `goc` (degrees,
//! clockwise, as Free Transform's `rotate`) and `tracking` (1/1000 em). With `goc`, `x, y` is the ink
//! centre of the rotated layer: the layer is created, turned about its centre, then moved so its ink
//! centre lands there. `text_specs` reads `goc` back from the layer's transform the same way.
//!
//! NWG (Will 30/11, contract v2): `__nwgChuSua(fonts, specs, names?)` takes a third argument, `names` = the
//! file name (in the ORA's `fonts/`) of each font file, parallel to `fonts`. With it, v2 specs pick their font
//! by FILE. All the type logic is in `nwg_chu.rs` (native, tested); this file is only the JS glue.

use std::cell::RefCell;

use crate::nwg_chu::{convert, text_specs};
use wasm_bindgen::{JsCast, JsValue, closure::Closure};

type Waiting = Vec<(js_sys::Function, js_sys::Function)>;

/// A `__nwgChuSua` call waiting for the next frame: (font files, specs JSON, resolve, reject).
type ChuWaiting = Vec<(Vec<Vec<u8>>, String, Vec<String>, js_sys::Function, js_sys::Function)>;

/// A `__nwgNapPsd` call waiting for the next frame: (PSD bytes, resolve, reject).
type NapWaiting = Vec<(Vec<u8>, js_sys::Function, js_sys::Function)>;

thread_local! {
    static PSD: RefCell<Waiting> = const { RefCell::new(Vec::new()) };
    static NAP: RefCell<NapWaiting> = const { RefCell::new(Vec::new()) };
    static WAITING: RefCell<Waiting> = const { RefCell::new(Vec::new()) };
    static CHU: RefCell<ChuWaiting> = const { RefCell::new(Vec::new()) };
}

/// Puts `window.__nwgXuatOra` on the page. Called once, when the app is built.
pub(crate) fn install(ctx: egui::Context) {
    let Some(window) = web_sys::window() else { return };
    let ctx2 = ctx.clone();
    let f = Closure::<dyn FnMut() -> js_sys::Promise>::new(move || {
        let ctx = ctx.clone();
        js_sys::Promise::new(&mut |ok, fail| {
            WAITING.with(|w| w.borrow_mut().push((ok, fail)));
            ctx.request_repaint();
        })
    });
    let _ = js_sys::Reflect::set(&window, &JsValue::from_str("__nwgXuatOra"), f.as_ref());
    f.forget();
    let (ctx3, ctx4) = (ctx2.clone(), ctx2.clone());
    let g = Closure::<dyn FnMut(JsValue, JsValue, JsValue) -> js_sys::Promise>::new(move |fonts: JsValue, specs: JsValue, names: JsValue| {
        let ctx = ctx2.clone();
        let files: Vec<Vec<u8>> = js_sys::Array::from(&fonts).iter().map(|v| if v.is_instance_of::<js_sys::Uint8Array>() { js_sys::Uint8Array::new(&v).to_vec() } else { Vec::new() }).collect();
        let specs = specs.as_string().unwrap_or_default();
        let names: Vec<String> = if names.is_undefined() || names.is_null() { Vec::new() } else { js_sys::Array::from(&names).iter().map(|v| v.as_string().unwrap_or_default()).collect() };
        js_sys::Promise::new(&mut |ok, fail| {
            CHU.with(|w| w.borrow_mut().push((files.clone(), specs.clone(), names.clone(), ok, fail)));
            ctx.request_repaint();
        })
    });
    let _ = js_sys::Reflect::set(&window, &JsValue::from_str("__nwgChuSua"), g.as_ref());
    g.forget();
    // Edit in Photoshop: `__nwgXuatPsd()` -> Promise<{bytes, ten}>; `__nwgNapPsd(bytes)` -> Promise<{ok, thay, loi?, chu_thanh_hinh}>.
    let x = Closure::<dyn FnMut() -> js_sys::Promise>::new(move || {
        let ctx = ctx3.clone();
        js_sys::Promise::new(&mut |ok, fail| {
            PSD.with(|w| w.borrow_mut().push((ok, fail)));
            ctx.request_repaint();
        })
    });
    let _ = js_sys::Reflect::set(&window, &JsValue::from_str("__nwgXuatPsd"), x.as_ref());
    x.forget();
    let n = Closure::<dyn FnMut(JsValue) -> js_sys::Promise>::new(move |bytes: JsValue| {
        let ctx = ctx4.clone();
        let data: Vec<u8> = if bytes.is_instance_of::<js_sys::Uint8Array>() { js_sys::Uint8Array::new(&bytes).to_vec() } else { Vec::new() };
        js_sys::Promise::new(&mut |ok, fail| {
            NAP.with(|w| w.borrow_mut().push((data.clone(), ok, fail)));
            ctx.request_repaint();
        })
    });
    let _ = js_sys::Reflect::set(&window, &JsValue::from_str("__nwgNapPsd"), n.as_ref());
    n.forget();
}


/// Answers the waiting calls from the app's state (each frame; nothing to do almost always).
pub(crate) fn serve(app: &mut photocraft_ui_egui::PhotocraftApp) {
    let chu = CHU.with(|w| std::mem::take(&mut *w.borrow_mut()));
    for (files, specs, names, ok, fail) in chu {
        let _ = match convert(app, files, &names, &specs).map(|c| {
            let o = js_sys::Object::new();
            let _ = js_sys::Reflect::set(&o, &JsValue::from_str("doi"), &JsValue::from_f64(f64::from(c.doi)));
            let _ = js_sys::Reflect::set(&o, &JsValue::from_str("loi"), &JsValue::from_str(&serde_json::to_string(&c.loi).unwrap_or_default()));
            let _ = js_sys::Reflect::set(&o, &JsValue::from_str("font"), &JsValue::from_str(&serde_json::to_string(&c.families).unwrap_or_default()));
            // The specs read back right after the build (v2 `nwg_chu_goc.json`).
            let chu = app.session.active().map_or_else(|| "[]".to_string(), |st| text_specs(&st.doc).to_string());
            let _ = js_sys::Reflect::set(&o, &JsValue::from_str("chu"), &JsValue::from_str(&chu));
            JsValue::from(o)
        }) {
            Ok(v) => ok.call1(&JsValue::NULL, &v),
            Err(e) => fail.call1(&JsValue::NULL, &JsValue::from_str(&e)),
        };
    }
    let psd = PSD.with(|w| std::mem::take(&mut *w.borrow_mut()));
    if !psd.is_empty() {
        let r = crate::nwg_ps::xuat_psd(app);
        for (ok, fail) in psd {
            let _ = match &r {
                Ok((bytes, ten)) => {
                    let o = js_sys::Object::new();
                    let _ = js_sys::Reflect::set(&o, &JsValue::from_str("ten"), &JsValue::from_str(ten));
                    let _ = js_sys::Reflect::set(&o, &JsValue::from_str("bytes"), &js_sys::Uint8Array::from(bytes.as_slice()));
                    ok.call1(&JsValue::NULL, &o)
                }
                Err(e) => fail.call1(&JsValue::NULL, &JsValue::from_str(e)),
            };
        }
    }
    let nap = NAP.with(|w| std::mem::take(&mut *w.borrow_mut()));
    for (bytes, ok, _fail) in nap {
        let r = crate::nwg_ps::nap_psd(app, bytes);
        let o = js_sys::Object::new();
        let _ = js_sys::Reflect::set(&o, &JsValue::from_str("ok"), &JsValue::from_bool(r.ok));
        let _ = js_sys::Reflect::set(&o, &JsValue::from_str("thay"), &JsValue::from_f64(r.thay as f64));
        if let Some(loi) = &r.loi {
            let _ = js_sys::Reflect::set(&o, &JsValue::from_str("loi"), &JsValue::from_str(loi));
        }
        let ids = js_sys::Array::new();
        for id in &r.chu_thanh_hinh {
            ids.push(&JsValue::from_str(id));
        }
        let _ = js_sys::Reflect::set(&o, &JsValue::from_str("chu_thanh_hinh"), &ids);
        let _ = ok.call1(&JsValue::NULL, &o);
    }
    let waiting = WAITING.with(|w| std::mem::take(&mut *w.borrow_mut()));
    if waiting.is_empty() {
        return;
    }
    let result: Result<JsValue, String> = match app.session.active() {
        None => Err("no document is open".into()),
        Some(st) => photocraft_io::export(&st.doc, "ora", &photocraft_io::ExportOptions::default()).map_err(|e| e.to_string()).map(|r| {
            let name = st
                .path
                .as_deref()
                .and_then(|p| std::path::Path::new(p).file_name())
                .map_or_else(|| "document.ora".to_string(), |n| n.to_string_lossy().to_string());
            let o = js_sys::Object::new();
            let _ = js_sys::Reflect::set(&o, &JsValue::from_str("ten"), &JsValue::from_str(&name));
            let _ = js_sys::Reflect::set(&o, &JsValue::from_str("bytes"), &js_sys::Uint8Array::from(r.bytes.as_slice()));
            let _ = js_sys::Reflect::set(&o, &JsValue::from_str("chu"), &JsValue::from_str(&text_specs(&st.doc).to_string()));
            o.into()
        }),
    };
    for (ok, fail) in waiting {
        let _ = match &result {
            Ok(v) => ok.call1(&JsValue::NULL, v),
            Err(e) => fail.call1(&JsValue::NULL, &JsValue::from_str(e)),
        };
    }
}
