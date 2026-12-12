use super::*;
use photocraft_doc::{Adjustment, Color, Fill, LayerMask};

const CANVAS: Size = Size { width: 70, height: 50 };

fn px(fmt: PixelFormat, rgba: [f32; 4]) -> Vec<u8> {
    let mut out = vec![0; fmt.bytes_per_pixel()];
    photocraft_raster::encode_pixel(&fmt, &rgba, &mut out);
    out
}

/// A raster layer holding a `w`x`h` block at (`x`, `y`) of a colour ramp in `fmt`.
fn block(name: &str, fmt: PixelFormat, x: i32, y: i32, w: u32, h: u32, seed: u32) -> Layer {
    let mut s = Surface::new(fmt);
    let mut data = Vec::new();
    for j in 0..h {
        for i in 0..w {
            let v = |k: u32| ((i * 7 + j * 13 + k * 29 + seed * 31) % 256) as f32 / 255.0;
            data.extend(px(fmt, [v(0), v(1), v(2), 0.25 + 0.75 * v(3)]));
        }
    }
    s.write_interleaved(Rect::from_xywh(x, y, w, h), &data);
    Layer::new(name, LayerContent::Raster(s))
}

fn doc(depth: SampleType) -> Document {
    let fmt = PixelFormat::new(ColorMode::Rgb, depth, true);
    let mut d = Document::new("t.ora", CANVAS, ColorMode::Rgb, depth);
    let mut base = block("Base", fmt, 0, 0, 70, 50, 1);
    base.locks.transparency = true;
    let mut off = block("Off canvas", fmt, -12, 30, 40, 30, 2);
    off.blend = BlendMode::Multiply;
    off.opacity = 0.5;
    let mut hidden = block("Hidden", fmt, 10, 10, 5, 5, 3);
    hidden.visible = false;
    let mut inner = block("Inner screen", fmt, 20, 5, 30, 20, 4);
    inner.blend = BlendMode::Screen;
    let mut group = Layer::group("Isolated", vec![inner, block("Inner plain", fmt, 5, 5, 8, 8, 5)]);
    group.blend = BlendMode::Overlay;
    group.opacity = 0.75;
    let mut through_child = block("Through child", fmt, 40, 20, 25, 25, 6);
    through_child.blend = BlendMode::LinearLight;
    through_child.locks.all = true;
    let through = Layer::group("Pass <&> \"through\"", vec![through_child]);
    d.layers = vec![base, off, hidden, group, through];
    d
}

fn round_trip(d: &Document) -> (Document, Vec<String>, Vec<String>) {
    let out = export(d).unwrap();
    let back = crate::import("back.ora", &out.bytes).unwrap();
    (back.document, out.warnings, back.warnings)
}

/// Layer trees equal in what OpenRaster stores.
fn assert_same(a: &[Layer], b: &[Layer]) {
    assert_eq!(a.len(), b.len());
    for (a, b) in a.iter().zip(b) {
        assert_eq!(a.name, b.name);
        assert_eq!(a.visible, b.visible, "{}", a.name);
        assert_eq!(a.blend, b.blend, "{}", a.name);
        assert!((a.opacity - b.opacity).abs() < 1e-6, "{}", a.name);
        assert_eq!(a.locks.all, b.locks.all, "{}", a.name);
        assert_eq!(a.locks.transparency, b.locks.transparency, "{}", a.name);
        match (&a.content, &b.content) {
            (LayerContent::Raster(x), LayerContent::Raster(y)) => {
                let r = x.content_bounds();
                assert_eq!(r, y.content_bounds(), "{}", a.name);
                assert_eq!(x.to_interleaved(r), y.to_interleaved(r), "{}", a.name);
            }
            (LayerContent::Group(x), LayerContent::Group(y)) => assert_same(&x.children, &y.children),
            _ => panic!("layer kinds differ for {}", a.name),
        }
    }
}

#[test]
fn layers_groups_and_properties_round_trip_at_8_and_16_bit() {
    for depth in [SampleType::U8, SampleType::U16] {
        let d = doc(depth);
        let (back, export_warnings, import_warnings) = round_trip(&d);
        assert!(export_warnings.is_empty(), "{export_warnings:?}");
        assert!(import_warnings.is_empty(), "{import_warnings:?}");
        assert_eq!(back.size, d.size);
        assert_eq!(back.depth, depth);
        assert_same(&d.layers, &back.layers);
        assert_eq!(photocraft_compose::flatten(&d).px, photocraft_compose::flatten(&back).px);
    }
}

#[test]
fn float_documents_save_as_16_bit() {
    let mut d = doc(SampleType::U16);
    d.depth = SampleType::F32;
    let fmt = PixelFormat::RGBA32F;
    d.layers = vec![block("Float", fmt, 0, 0, 10, 10, 9)];
    let (back, warnings, _) = round_trip(&d);
    assert!(warnings.iter().any(|w| w.contains("16-bit")), "{warnings:?}");
    assert_eq!(back.depth, SampleType::U16);
    let (a, b) = (photocraft_compose::flatten(&d), photocraft_compose::flatten(&back));
    let err = a.px.iter().zip(&b.px).flat_map(|(p, q)| (0..4).map(move |c| (p[c] - q[c]).abs())).fold(0.0f32, f32::max);
    assert!(err < 1.0 / 65535.0 + 1e-6, "{err}");
}

#[test]
fn every_blend_mode_is_written_or_reported() {
    for mode in BlendMode::layer_modes() {
        let mut d = Document::new("m.ora", CANVAS, ColorMode::Rgb, SampleType::U8);
        let mut l = block("L", PixelFormat::RGBA8, 0, 0, 4, 4, 0);
        l.blend = mode;
        d.layers.push(l);
        let (back, warnings, import_warnings) = round_trip(&d);
        let got = back.layers.first().map(|l| l.blend);
        if op_name(mode).is_some() {
            assert_eq!(got, Some(mode), "{mode:?}");
            assert!(warnings.is_empty(), "{mode:?}: {warnings:?}");
        } else {
            assert_eq!(got, Some(BlendMode::Normal), "{mode:?}");
            assert!(warnings.iter().any(|w| w.contains("no OpenRaster equivalent")), "{mode:?}");
        }
        // Xor round-trips through nothing; the approximations only warn on import.
        let _ = import_warnings;
    }
}

#[test]
fn masks_are_applied_to_pixels_and_reported() {
    let mut d = Document::new("m.ora", CANVAS, ColorMode::Rgb, SampleType::U8);
    let mut l = block("Masked", PixelFormat::RGBA8, 0, 0, 20, 20, 0);
    let mut mask = LayerMask::hide_all();
    mask.surface.fill_rect(Rect::from_xywh(0, 0, 10, 20), &[1.0]);
    l.mask = Some(mask);
    d.layers.push(l);
    let (back, warnings, _) = round_trip(&d);
    assert!(warnings.iter().any(|w| w.contains("layer masks were applied")), "{warnings:?}");
    // NWG (Will 08/12): the mask comes back editable, over the unmasked pixels, and looks the same.
    let layer = back.layers.first().unwrap();
    assert_eq!(layer.surface().unwrap().content_bounds(), Rect::from_xywh(0, 0, 20, 20));
    let m = layer.mask.as_ref().unwrap();
    assert!(m.enabled && m.linked);
    assert_eq!((m.value(5, 5), m.value(15, 5), m.value(500, 500)), (1.0, 0.0, 0.0));
    assert_eq!(photocraft_compose::flatten(&d).px, photocraft_compose::flatten(&back).px);
    // A second save and reopen keeps it.
    let (again, _, _) = round_trip(&back);
    assert_eq!(again.layers.first().unwrap().mask.as_ref().map(|m| m.value(15, 5)), Some(0.0));
    // Readers that only know `src` (the Mac print step) still get the masked pixels.
    let bytes = export(&d).unwrap().bytes;
    let zip = ZipReader::new(&bytes).unwrap();
    let src = zip.read_by_name("data/layer0.png", 1 << 20).unwrap();
    assert_eq!(codecs::decode_with(&src, &Default::default()).unwrap().dimensions(), (10, 20));
}

#[test]
fn other_layer_kinds_are_rendered_or_left_out() {
    let mut d = Document::new("k.ora", CANVAS, ColorMode::Rgb, SampleType::U8);
    d.layers.push(block("Base", PixelFormat::RGBA8, 0, 0, 70, 50, 0));
    d.layers.push(Layer::new("Solid", LayerContent::Fill(Fill::Solid(Color::rgb(0.2, 0.4, 0.6)))));
    d.layers.push(Layer::new("Invert", LayerContent::Adjustment(Adjustment::Invert)));
    let (back, warnings, _) = round_trip(&d);
    assert_eq!(back.layers.len(), 2);
    // NWG: the fill layer is under the Invert, so it is saved already applied (as pixels).
    // NWG: the adjustment is applied to the layers beneath it instead of being dropped.
    assert!(warnings.iter().any(|w| w.contains("adjustment layers were applied")), "{warnings:?}");
    let solid = back.layers.get(1).and_then(Layer::surface).unwrap();
    assert_eq!(solid.content_bounds(), back.bounds());
}

#[test]
fn pixel_layer_stroke_is_baked_into_the_saved_pixels() {
    // NWG (Will 07/12): a Stroke around a cut-out face used to vanish on Save (ORA has no layer styles).
    let mut d = Document::new("s.ora", CANVAS, ColorMode::Rgb, SampleType::U8);
    let mut l = block("Face", PixelFormat::RGBA8, 20, 15, 20, 20, 0);
    l.effects.enabled = true;
    l.effects.items.push(photocraft_doc::Effect::Stroke(photocraft_doc::StrokeFx {
        common: photocraft_doc::FxCommon::new(BlendMode::Normal, 1.0),
        size: 4.0,
        position: photocraft_doc::StrokePosition::Outside,
        paint: photocraft_doc::FxPaint::Color(Color::rgb(1.0, 1.0, 1.0)),
        overprint: false,
    }));
    let before = l.surface().unwrap().content_bounds();
    d.layers.push(l);
    let (back, warnings, _) = round_trip(&d);
    assert!(!warnings.iter().any(|w| w.contains("layer styles are not saved")), "{warnings:?}");
    let after = back.layers.first().and_then(Layer::surface).unwrap().content_bounds();
    assert!(after.width() > before.width() && after.height() > before.height(), "{before:?} -> {after:?}");
    let (fd, fb) = (photocraft_compose::flatten(&d), photocraft_compose::flatten(&back));
    let (x, y) = (&fd.px, &fb.px);
    assert_eq!(x.len(), y.len());
    let worst = x.iter().zip(y.iter()).flat_map(|(p, q)| (0..4).map(move |k| (p[k] - q[k]).abs())).fold(0.0_f32, f32::max);
    assert!(worst < 0.02, "flattened look changed by {worst}");
}

#[test]
fn grayscale_saves_as_rgb_and_cmyk_is_refused() {
    let mut g = Document::new("g.ora", CANVAS, ColorMode::Grayscale, SampleType::U8);
    g.layers.push(block("Gray", PixelFormat::GRAYA8, 0, 0, 10, 10, 0));
    let (back, warnings, _) = round_trip(&g);
    assert!(warnings.iter().any(|w| w.contains("grayscale")), "{warnings:?}");
    assert_eq!(back.mode, ColorMode::Rgb);
    let c = Document::new("c.ora", CANVAS, ColorMode::Cmyk, SampleType::U8);
    assert!(matches!(export(&c), Err(IoError::Unsupported(_))));
}

#[test]
fn archive_layout_follows_the_specification() {
    let out = export(&doc(SampleType::U8)).unwrap();
    // A stored `mimetype` first, readable at a fixed offset.
    assert_eq!(out.bytes.get(30..38), Some(&b"mimetype"[..]));
    assert_eq!(out.bytes.get(38..54), Some(MIMETYPE));
    assert!(is_ora(&out.bytes));
    let zip = ZipReader::new(&out.bytes).unwrap();
    for entry in ["stack.xml", "mergedimage.png", "Thumbnails/thumbnail.png"] {
        assert!(zip.find(entry).is_some(), "{entry}");
    }
    let thumb = codecs::decode(&zip.read_by_name("Thumbnails/thumbnail.png", 1 << 20).unwrap()).unwrap();
    assert!(thumb.dimensions().0 <= 256 && thumb.dimensions().1 <= 256);
    let merged = codecs::decode(&zip.read_by_name("mergedimage.png", 1 << 20).unwrap()).unwrap();
    assert_eq!(merged.dimensions(), (70, 50));
    let xml = String::from_utf8(zip.read_by_name("stack.xml", 1 << 20).unwrap()).unwrap();
    assert!(xml.contains("name=\"Pass &lt;&amp;&gt; &quot;through&quot;\""), "{xml}");
    assert!(xml.contains("isolation=\"auto\""), "{xml}");
    assert!(xml.contains("composite-op=\"krita:linear light\""), "{xml}");
}

/// An ORA archive from a hand-written stack.xml and named PNG entries.
fn archive(stack: &str, images: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut z = ZipWriter::new();
    z.add("mimetype", MIMETYPE).unwrap();
    z.add("stack.xml", stack.as_bytes()).unwrap();
    for (name, data) in images {
        z.add(name, data).unwrap();
    }
    z.finish().unwrap()
}

/// A stack.xml nested 20 000 deep overflowed the XML parser's recursion (an abort nothing can
/// catch); it is an error now. The small stack makes a regression abort instead of passing.
#[test]
fn deeply_nested_stack_xml_is_an_error_not_a_stack_overflow() {
    let stack = format!("<image w=\"4\" h=\"4\">{}{}</image>", "<stack>".repeat(20_000), "</stack>".repeat(20_000));
    let bytes = archive(&stack, &[]);
    let e = std::thread::Builder::new().stack_size(512 * 1024).spawn(move || crate::import("deep.ora", &bytes).err()).unwrap().join().unwrap();
    assert!(matches!(&e, Some(IoError::Ora(m)) if m.contains("nested")), "{e:?}");
}

fn solid_png(w: u32, h: u32, rgba: [u8; 4]) -> Vec<u8> {
    let data = rgba.iter().copied().cycle().take((w * h * 4) as usize).collect();
    codecs::encode(&Image::from_raw(w, h, ChannelLayout::Rgba, CSample::U8, data).unwrap(), Format::Png, &Default::default()).unwrap()
}

fn gray16_png(w: u32, h: u32) -> Vec<u8> {
    let data = (0..w * h).flat_map(|i| ((i * 1000) as u16).to_ne_bytes()).collect();
    codecs::encode(&Image::from_raw(w, h, ChannelLayout::Gray, CSample::U16, data).unwrap(), Format::Png, &Default::default()).unwrap()
}

/// A green Multiply layer over a red backdrop distinguishes isolation (green) from
/// pass-through (black), even though both groups use Normal compositing by default.
fn group_isolation_document(version: Option<&str>, attributes: &str, depth: SampleType) -> Document {
    let version = version.map(|v| format!("version=\"{v}\"")).unwrap_or_default();
    let xml = format!(
        r#"<image {version} w="1" h="1"><stack>
          <stack name="Group" {attributes}>
            <layer name="Multiply" src="green.png" composite-op="svg:multiply"/>
          </stack>
          <layer name="Backdrop" src="red.png"/>
        </stack></image>"#
    );
    let fmt = PixelFormat::new(ColorMode::Rgb, depth, true);
    let png = |rgba| {
        let image = Image::from_raw(1, 1, ChannelLayout::Rgba, csample(depth), px(fmt, rgba)).unwrap();
        codecs::encode(&image, Format::Png, &Default::default()).unwrap()
    };
    let bytes = archive(&xml, &[("green.png", png([0.0, 1.0, 0.0, 1.0])), ("red.png", png([1.0, 0.0, 0.0, 1.0]))]);
    let result = crate::import("isolation.ora", &bytes).unwrap();
    assert!(result.warnings.is_empty(), "{:?}", result.warnings);
    assert_eq!(result.document.depth, depth);
    result.document
}

#[test]
fn omitted_group_isolation_defaults_to_isolated_since_version_0_0_6() {
    for depth in [SampleType::U8, SampleType::U16] {
        for version in ["0.0.6", " 0.0.6 ", "0.0.6+app.1", "0.0.6-rc.1", "0.0.10", "0.1.0", "1.0.0"] {
            let d = group_isolation_document(Some(version), "", depth);
            assert_eq!(d.layers[1].blend, BlendMode::Normal, "{version}, {depth:?}");
            assert_eq!(photocraft_compose::flatten(&d).px, [[0.0, 1.0, 0.0, 1.0]], "{version}, {depth:?}");
        }
    }
}

#[test]
fn explicit_group_isolation_preserves_isolate_and_auto() {
    for depth in [SampleType::U8, SampleType::U16] {
        for version in ["0.0.3", "0.0.5", "0.0.6"] {
            for (attributes, blend, expected) in [
                ("isolation=' isolate '", BlendMode::Normal, [0.0, 1.0, 0.0, 1.0]),
                ("isolation=' auto '", BlendMode::PassThrough, [0.0, 0.0, 0.0, 1.0]),
                ("isolation='isolate' composite-op='svg:multiply'", BlendMode::Multiply, [0.0, 0.0, 0.0, 1.0]),
            ] {
                let d = group_isolation_document(Some(version), attributes, depth);
                assert_eq!(d.layers[1].blend, blend, "{version}, {attributes}, {depth:?}");
                assert_eq!(photocraft_compose::flatten(&d).px, [expected], "{version}, {attributes}, {depth:?}");
            }
        }
    }
}

#[test]
fn auto_group_ignores_its_composite_op_since_version_0_0_6() {
    for depth in [SampleType::U8, SampleType::U16] {
        let d = group_isolation_document(Some("0.0.6"), "isolation='auto' composite-op='svg:screen'", depth);
        assert_eq!(d.layers[1].blend, BlendMode::PassThrough);
        assert_eq!(photocraft_compose::flatten(&d).px, [[0.0, 0.0, 0.0, 1.0]], "{depth:?}");
    }
}

#[test]
fn legacy_group_isolation_keeps_inference_from_blend_mode() {
    for depth in [SampleType::U8, SampleType::U16] {
        for version in [None, Some("0.0.3"), Some("0.0.5"), Some("unknown"), Some("0.0"), Some("0.0.6.0")] {
            for (attributes, blend, expected) in [
                ("", BlendMode::PassThrough, [0.0, 0.0, 0.0, 1.0]),
                ("composite-op='svg:screen'", BlendMode::Screen, [1.0, 1.0, 0.0, 1.0]),
                ("isolation='auto' composite-op='svg:screen'", BlendMode::Screen, [1.0, 1.0, 0.0, 1.0]),
            ] {
                let d = group_isolation_document(version, attributes, depth);
                assert_eq!(d.layers[1].blend, blend, "{version:?}, {attributes}, {depth:?}");
                assert_eq!(photocraft_compose::flatten(&d).px, [expected], "{version:?}, {attributes}, {depth:?}");
            }
        }
    }
}

#[test]
fn reads_other_applications_stacks() {
    // The shapes Krita, MyPaint and GIMP write: a root stack with attributes, `auto`
    // isolation, svg:plus, krita: ids, unknown elements, fractional positions.
    let xml = r#"<?xml version='1.0' encoding='UTF-8'?>
<image version="0.0.3" w="8" h="6" xres="150" yres="150">
 <stack opacity="1" name="root" isolation="isolate" composite-op="svg:src-over">
  <layer name="Plus" src="data/a.png" x="2.4" y="1" composite-op="svg:plus" opacity="0.5" selected="true"/>
  <stack name="Folder" isolation="auto" composite-op="krita:darker color">
   <layer name="Inside" src="data/b.png" composite-op="krita:hard mix" visibility="hidden" alpha-preserve="true"/>
  </stack>
  <stack name="Through"><layer src="data/b.png"/></stack>
  <text name="Caption">hello</text>
  <layer name="Gray16" src="data/g.png" composite-op="svg:soft-light" edit-locked="true"/>
  <layer name="Strange" src="data/a.png" composite-op="svg:dst-in"/>
  <layer name="Lost" src="data/missing.png"/>
 </stack>
</image>"#;
    let bytes =
        archive(xml, &[("data/a.png", solid_png(3, 2, [255, 0, 0, 255])), ("data/b.png", solid_png(8, 6, [0, 0, 255, 128])), ("data/g.png", gray16_png(4, 4))]);
    // Detected by content, whatever the name says.
    let r = crate::import("no extension", &bytes).unwrap();
    let d = &r.document;
    assert_eq!((d.size.width, d.size.height, d.depth), (8, 6, SampleType::U16));
    assert_eq!(d.resolution_dpi, 150.0);
    let names: Vec<&str> = d.layers.iter().map(|l| l.name.as_str()).collect();
    assert_eq!(names, ["Lost", "Strange", "Gray16", "Through", "Folder", "Plus"]);
    let get = |n: &str| d.layers.iter().find(|l| l.name == n).unwrap();
    let plus = get("Plus");
    assert_eq!((plus.blend, plus.opacity), (BlendMode::LinearDodge, 0.5));
    assert_eq!(plus.surface().unwrap().content_bounds(), Rect::from_xywh(2, 1, 3, 2));
    let folder = get("Folder");
    assert_eq!(folder.blend, BlendMode::DarkerColor, "a blend mode isolates an auto group");
    let inside = folder.children().unwrap().first().unwrap();
    assert!(!inside.visible && inside.locks.transparency);
    assert_eq!(inside.blend, BlendMode::HardMix);
    assert_eq!(get("Through").blend, BlendMode::PassThrough);
    let gray = get("Gray16");
    assert!(gray.locks.all);
    assert_eq!(gray.blend, BlendMode::SoftLight);
    assert_eq!(gray.surface().unwrap().format(), PixelFormat::RGBA16);
    assert_eq!(get("Strange").blend, BlendMode::Normal);
    assert!(get("Lost").surface().unwrap().content_bounds().is_empty());
    let all = r.warnings.join("\n");
    for needle in ["svg:dst-in", "<text>", "missing from the archive", "krita:hard mix"] {
        assert!(all.contains(needle), "{needle} not in {all}");
    }
    // svg:soft-light is the W3C curve, which is Photoshop's Soft Light (#8804): no warning.
    assert!(!all.contains("soft-light"), "{all}");
}

#[test]
fn krita_soft_light_ids_map_to_photoshop_soft_light() {
    // Krita's own soft_light keeps sqrt(cb) over dark backdrops, so it is the approximation;
    // soft_light_svg is the W3C curve Photoshop uses (#8804).
    assert_eq!(super::krita_blend("soft_light"), Some((BlendMode::SoftLight, true)));
    assert_eq!(super::krita_blend("soft_light_svg"), Some((BlendMode::SoftLight, false)));
    assert_eq!(super::krita_id(BlendMode::SoftLight), Some("soft_light_svg"));
    let xml = r#"<image w="2" h="2"><stack>
      <layer name="Own" src="a.png" composite-op="krita:soft_light"/>
      <layer name="W3C" src="a.png" composite-op="krita:soft_light_svg"/>
    </stack></image>"#;
    let r = crate::import("soft.ora", &archive(xml, &[("a.png", solid_png(2, 2, [40, 40, 40, 255]))])).unwrap();
    assert!(r.document.layers.iter().all(|l| l.blend == BlendMode::SoftLight));
    let all = r.warnings.join("\n");
    assert!(all.contains("krita:soft_light blend mode is approximated"), "{all}");
    assert!(!all.contains("soft_light_svg"), "{all}");
}

#[test]
fn soft_light_exports_as_svg_soft_light() {
    // The W3C id, not krita:soft_light_svg (which import also accepts): other applications read it.
    let mut d = doc(SampleType::U8);
    let mut soft = block("Soft", PixelFormat::RGBA8, 0, 0, 10, 10, 5);
    soft.blend = BlendMode::SoftLight;
    d.layers.push(soft);
    let out = export(&d).unwrap();
    let xml = String::from_utf8(ZipReader::new(&out.bytes).unwrap().read_by_name("stack.xml", 1 << 20).unwrap()).unwrap();
    assert!(xml.contains("name=\"Soft\"") && xml.contains("composite-op=\"svg:soft-light\""), "{xml}");
    assert!(!xml.contains("soft_light"), "{xml}");
    let (back, exported, imported) = round_trip(&d);
    assert!(back.layers.iter().any(|l| l.name == "Soft" && l.blend == BlendMode::SoftLight));
    assert!(!exported.iter().chain(&imported).any(|w| w.to_lowercase().contains("soft")), "{exported:?} {imported:?}");
}

#[test]
fn preserves_surrounding_whitespace_in_layer_and_group_names() {
    let xml = r#"<image w="2" h="2"><stack>
      <stack name=" Folder "><layer name=" Pixel " src="a.png"/></stack>
      <layer name="  " src="a.png"/>
    </stack></image>"#;
    let bytes = archive(xml, &[("a.png", solid_png(2, 2, [255, 0, 0, 255]))]);
    let result = crate::import("names.ora", &bytes).unwrap();
    let layers = &result.document.layers;

    let folder = layers.iter().find(|layer| layer.name == " Folder ").expect("group name is preserved");
    assert_eq!(folder.children().unwrap()[0].name, " Pixel ");
    assert!(layers.iter().any(|layer| layer.name == "Layer 3"), "blank names keep the fallback");
}

#[test]
fn malformed_archives_fail_cleanly() {
    let png = solid_png(2, 2, [1, 2, 3, 4]);
    let ok = |s: &str| archive(s, &[("a.png", png.clone())]);
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("not a zip", b"definitely not a zip archive at all".to_vec()),
        ("no stack", {
            let mut z = ZipWriter::new();
            z.add("mimetype", MIMETYPE).unwrap();
            z.finish().unwrap()
        }),
        ("wrong mimetype", {
            let mut z = ZipWriter::new();
            z.add("mimetype", b"image/png").unwrap();
            z.add("stack.xml", b"<image w='1' h='1'><stack/></image>").unwrap();
            z.finish().unwrap()
        }),
        ("bad xml", ok("<image w='2' h='2'><stack>")),
        ("wrong root", ok("<picture w='2' h='2'><stack/></picture>")),
        ("no root stack", ok("<image w='2' h='2'/>")),
        ("zero width", ok("<image w='0' h='2'><stack/></image>")),
        ("fractional width", ok("<image w='2.5' h='2'><stack/></image>")),
        ("huge canvas", ok("<image w='300000' h='300000'><stack/></image>")),
        ("bad opacity", ok("<image w='2' h='2'><stack><layer src='a.png' opacity='lots'/></stack></image>")),
        ("nan opacity", ok("<image w='2' h='2'><stack><layer src='a.png' opacity='NaN'/></stack></image>")),
        ("far offset", ok("<image w='2' h='2'><stack><layer src='a.png' x='99999999999'/></stack></image>")),
        ("not an image", archive("<image w='2' h='2'><stack><layer src='a.png'/></stack></image>", &[("a.png", b"garbage".to_vec())])),
        ("not utf-8", archive("", &[]).into_iter().chain([]).collect()),
    ];
    for (what, bytes) in cases {
        assert!(crate::import("x.ora", &bytes).is_err(), "{what}");
    }
    let deep = format!("<image w='2' h='2'><stack>{}{}</stack></image>", "<stack>".repeat(200), "</stack>".repeat(200));
    assert!(matches!(crate::import("x.ora", &ok(&deep)), Err(IoError::Unsupported(_))));
}

#[test]
fn layer_and_pixel_budgets_are_enforced() {
    let many = format!("<image w='2' h='2'><stack>{}</stack></image>", "<stack/>".repeat(MAX_NODES + 1));
    assert!(crate::import("x.ora", &archive(&many, &[])).is_err());
    // A tiny PNG claiming a vast size is refused by the decoder limits, not allocated.
    let big = solid_png(1, 1, [0; 4]);
    let mut forged = big.clone();
    if let Some(ihdr) = forged.get_mut(16..24) {
        ihdr.copy_from_slice(&[0, 0, 0x75, 0x30, 0, 0, 0x75, 0x30]);
    }
    let xml = "<image w='2' h='2'><stack><layer src='a.png'/></stack></image>";
    assert!(crate::import("x.ora", &archive(xml, &[("a.png", forged)])).is_err());
}

#[test]
fn truncated_and_corrupted_files_never_panic() {
    let bytes = export(&doc(SampleType::U8)).unwrap().bytes;
    let step = (bytes.len() / 300).max(1);
    for cut in (0..bytes.len()).step_by(step) {
        let _ = crate::import("x.ora", bytes.get(..cut).unwrap_or_default());
    }
    let mut state = 0x9e37_79b9_u32;
    for _ in 0..300 {
        let mut b = bytes.clone();
        for _ in 0..4 {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            let i = state as usize % b.len();
            if let Some(byte) = b.get_mut(i) {
                *byte ^= (state >> 24) as u8 | 1;
            }
        }
        let _ = crate::import("x.ora", &b);
    }
}

#[test]
fn zip_mimetype_reads_only_a_leading_stored_entry() {
    assert_eq!(zip_mimetype(&archive("<image/>", &[])), Some(MIMETYPE));
    assert_eq!(zip_mimetype(b"PK\x03\x04"), None);
    assert_eq!(zip_mimetype(&[]), None);
    let mut z = ZipWriter::new();
    z.add("stack.xml", b"x").unwrap();
    z.add("mimetype", MIMETYPE).unwrap();
    assert_eq!(zip_mimetype(&z.finish().unwrap()), None);
}

#[test]
fn export_names_route_through_the_crate_entry_point() {
    let d = doc(SampleType::U8);
    let out = crate::export(&d, "picture.ORA", &Default::default()).unwrap();
    assert!(is_ora(&out.bytes));
    let back = crate::import("picture.ora", &out.bytes).unwrap();
    assert!(!back.source_read_only);
}

#[test]
fn normal_group_fill_opacity_survives_openraster_export() {
    let mut d = Document::new("group.ora", Size { width: 8, height: 8 }, ColorMode::Rgb, SampleType::U8);
    let mut surface = Surface::new(PixelFormat::RGBA8);
    surface.write_interleaved(Rect::from_xywh(0, 0, 8, 8), &[255, 0, 0, 255].repeat(64));
    let mut group = Layer::group("Folder", vec![Layer::new("Red", LayerContent::Raster(surface))]);
    group.blend = BlendMode::Normal;
    group.opacity = 1.0;
    group.fill_opacity = 0.5;
    d.layers.push(group);

    let (back, warnings, _) = round_trip(&d);
    assert!(warnings.iter().any(|w| w.contains("fill opacity was combined")), "{warnings:?}");
    let imported_group = back.layers.first().unwrap();
    assert!((imported_group.opacity - 0.5).abs() < 1e-6);
    assert_eq!(imported_group.fill_opacity, 1.0);
    let before = photocraft_compose::flatten(&d);
    let after = photocraft_compose::flatten(&back);
    for (a, b) in before.px.iter().zip(&after.px) {
        assert!((a[3] - b[3]).abs() < 1.0 / 255.0 + 1e-6, "alpha: {a:?} vs {b:?}");
    }
}

#[test]
fn group_opacity_and_fill_are_combined_without_affecting_raster_opacity() {
    let mut d = Document::new("opacity.ora", Size { width: 8, height: 8 }, ColorMode::Rgb, SampleType::U8);
    let mut group = Layer::group("Folder", vec![block("Child", PixelFormat::RGBA8, 0, 0, 8, 8, 0)]);
    group.blend = BlendMode::Normal;
    group.opacity = 0.5;
    group.fill_opacity = 0.5;
    d.layers.push(group);
    let (back, _, _) = round_trip(&d);
    assert!((back.layers[0].opacity - 0.25).abs() < 1e-6);
    assert_eq!(back.layers[0].children().unwrap()[0].opacity, 1.0);
}

/// One document per thing OpenRaster can't hold, each also checked against the exporter.
fn lossy_documents() -> Vec<(&'static str, Document)> {
    let fmt = PixelFormat::new(ColorMode::Rgb, SampleType::U8, true);
    let with = |f: &dyn Fn(&mut Document)| {
        let mut d = doc(SampleType::U8);
        f(&mut d);
        d
    };
    vec![
        ("adjustment", with(&|d| d.layers.push(Layer::new("Curves", LayerContent::Adjustment(Adjustment::Invert))))),
        ("fill", with(&|d| d.layers.push(Layer::new("Fill", LayerContent::Fill(Fill::Solid(Color::rgba(1.0, 0.0, 0.0, 1.0))))))),
        ("mask", {
            let mut l = block("Masked", fmt, 0, 0, 20, 20, 9);
            l.mask = Some(LayerMask::reveal_all());
            with(&move |d| d.layers.push(l.clone()))
        }),
        ("clipped", with(&|d| d.layers[1].clipped = true)),
        ("fill opacity", with(&|d| d.layers[0].fill_opacity = 0.5)),
        ("pixel lock", with(&|d| d.layers[0].locks.pixels = true)),
        // Not the bottom layer: with its transparency lock, `Base` would become the Background.
        ("position lock", with(&|d| d.layers[1].locks.position = true)),
        ("float", doc(SampleType::F32)),
        ("profile", with(&|d| d.icc_profile = Some(photocraft_cms::Builtin::DisplayP3.profile().to_bytes()))),
        ("metadata", with(&|d| d.metadata.xmp = Some("<x/>".into()))),
    ]
}

/// The exporter's warnings and [`losses`] are one list, so they can't drift apart.
#[test]
fn losses_are_exactly_what_the_exporter_warns_about() {
    for (what, d) in lossy_documents() {
        let losses = losses(&d);
        assert!(!losses.is_empty(), "{what}: OpenRaster can't hold it");
        assert_eq!(losses, export(&d).unwrap().warnings, "{what}");
    }
}

/// A document of plain pixel layers and groups loses nothing, so its OpenRaster file can stay its
/// own; an sRGB profile isn't a loss, as readers assume sRGB.
#[test]
fn plain_documents_lose_nothing() {
    for depth in [SampleType::U8, SampleType::U16] {
        let mut d = doc(depth);
        assert_eq!(losses(&d), Vec::<String>::new(), "{depth:?}");
        d.icc_profile = Some(photocraft_cms::Builtin::Srgb.profile().to_bytes());
        assert_eq!(losses(&d), Vec::<String>::new(), "{depth:?} tagged sRGB");
        assert_eq!(export(&d).unwrap().warnings, Vec::<String>::new());
        // OpenRaster's edit-locked and alpha-preserve hold Lock All and Lock Transparent Pixels.
        d.layers[0].locks.all = true;
        d.layers[1].locks.transparency = true;
        assert_eq!(losses(&d), Vec::<String>::new(), "{depth:?} locked");
        // A Background (every new document's bottom layer) loses nothing for its position lock.
        d.layers[0].locks.all = false;
        d.layers[0].locks.position = true;
        assert!(d.background().is_some());
        assert_eq!(losses(&d), Vec::<String>::new(), "{depth:?} Background");
    }
    let mut cmyk = doc(SampleType::U8);
    cmyk.mode = ColorMode::Cmyk;
    assert_eq!(losses(&cmyk).len(), 1, "a document OpenRaster can't hold at all");
}

// ---- NWG (Will 10/12): customer photo layers keep their full-resolution original (nwg-smart) ----

/// A 400x800 photo-like source: 2-pixel vertical stripes (fine detail) over a vertical gradient.
fn photo_source() -> (Surface, Vec<u8>) {
    let (w, h) = (400u32, 800u32);
    let mut s = Surface::new(PixelFormat::RGBA8);
    let mut data = Vec::new();
    for y in 0..h {
        for x in 0..w {
            let stripe = if (x / 2) % 2 == 0 { 230u8 } else { 20u8 };
            data.extend([stripe, (y * 255 / h) as u8, (x * 255 / w) as u8, 255]);
        }
    }
    s.write_interleaved(Rect::from_xywh(0, 0, w, h), &data);
    let img = Image::from_raw(w, h, ChannelLayout::Rgba, CSample::U8, data).unwrap();
    let png = codecs::encode(&img, Format::Png, &codecs::EncodeOptions { embed_icc: false, ..Default::default() }).unwrap();
    (s, png)
}

fn smart_layer(name: &str, scale: f64, x: f64, y: f64) -> (Layer, Surface) {
    let (src, png) = photo_source();
    let t = photocraft_geom::Affine { m: [scale, 0.0, 0.0, scale, x, y] };
    let cache = photocraft_algo::warp::place_source(&src, Rect::from_xywh(0, 0, 400, 800), &t, None).unwrap();
    let sm = photocraft_doc::SmartObject::new(photocraft_doc::SmartSource::Embedded { file_name: "photo.png".into(), bytes: std::sync::Arc::new(png) }, t, Some(cache.clone()));
    (Layer::new(name, LayerContent::Smart(sm)), cache)
}

fn smart_of(l: &Layer) -> &photocraft_doc::SmartObject {
    let LayerContent::Smart(sm) = &l.content else { panic!("expected a smart object, got {}", l.content.kind_name()) };
    sm
}

#[test]
fn smart_photo_layer_round_trips_with_its_original() {
    let mut d = Document::new("a.ora", Size::new(120, 240), ColorMode::Rgb, SampleType::U8);
    let (mut l, _) = smart_layer("Ảnh #anh", 0.25, 10.0, 20.0);
    l.opacity = 0.5;
    l.blend = BlendMode::Multiply;
    let (orig_bytes, orig_m) = {
        let sm = smart_of(&l);
        let photocraft_doc::SmartSource::Embedded { bytes, .. } = &sm.source else { unreachable!() };
        (bytes.clone(), sm.transform.m)
    };
    d.layers.push(l);
    let (back, warnings, rwarn) = round_trip(&d);
    assert!(!warnings.iter().any(|w| w.contains("smart object")), "{warnings:?}");
    assert_eq!(losses(&d), Vec::<String>::new());
    let bl = back.layers.first().unwrap();
    let sm = smart_of(bl);
    let photocraft_doc::SmartSource::Embedded { bytes, .. } = &sm.source else { panic!("embedded") };
    assert_eq!(**bytes, *orig_bytes, "same source bytes");
    assert_eq!(sm.transform.m, orig_m);
    assert_eq!((bl.name.as_str(), bl.opacity, bl.blend), ("Ảnh #anh", 0.5, BlendMode::Multiply));
    // src keeps the rendered canvas-size look (100x200), not the 400x800 original.
    let out = export(&d).unwrap();
    let zip = ZipReader::new(&out.bytes).unwrap();
    let src = zip.read_by_name("data/layer0.png", 1 << 22).unwrap();
    assert_eq!(codecs::decode_with(&src, &Default::default()).unwrap().dimensions(), (100, 200));
    assert!(String::from_utf8(zip.read_by_name("stack.xml", 1 << 20).unwrap()).unwrap().contains("nwg-smart=\"data/nwg_anh0.png\""));
    assert_eq!(photocraft_compose::flatten(&d).px, photocraft_compose::flatten(&back).px, "same look");
    // A second save keeps it.
    let (again, _, _) = round_trip(&back);
    let sm2 = smart_of(again.layers.first().unwrap());
    assert_eq!(sm2.transform.m, orig_m);
    assert!(rwarn.iter().all(|w| !w.contains("smart")), "{rwarn:?}");
}

#[test]
fn enlarging_a_smart_photo_stays_sharper_than_enlarging_its_saved_pixels() {
    // Free Transform x2: the smart object re-renders from the 400x800 original; a pixel layer can only
    // stretch the 100x200 pixels it was saved with.
    let (src, _) = photo_source();
    let full = Rect::from_xywh(0, 0, 400, 800);
    let small = photocraft_algo::warp::place_source(&src, full, &photocraft_geom::Affine { m: [0.25, 0.0, 0.0, 0.25, 0.0, 0.0] }, None).unwrap();
    let up = photocraft_geom::Affine { m: [2.0, 0.0, 0.0, 2.0, 0.0, 0.0] };
    let from_pixels = photocraft_algo::warp::place_source(&small, Rect::from_xywh(0, 0, 100, 200), &up, None).unwrap();
    let from_original = photocraft_algo::warp::place_source(&src, full, &photocraft_geom::Affine { m: [0.5, 0.0, 0.0, 0.5, 0.0, 0.0] }, None).unwrap();
    // Mean absolute horizontal gradient of the red channel over the 200x400 result.
    let energy = |s: &Surface| {
        let px = photocraft_compose::surface_to_buffer(s, Rect::from_xywh(0, 0, 200, 400)).into_px();
        let sum: f32 = px.chunks(200).flat_map(|row| row.windows(2).map(|w| (w[1][0] - w[0][0]).abs())).sum();
        sum / (199.0 * 400.0)
    };
    let (e_px, e_orig) = (energy(&from_pixels), energy(&from_original));
    println!("NWG sharpness (mean |dR/dx|): from saved pixels {e_px:.4}, from original {e_orig:.4}");
    assert!(e_orig > e_px * 3.0, "original {e_orig} vs pixels {e_px}");
}

#[test]
fn smart_layer_without_its_original_file_opens_as_pixels() {
    let mut d = Document::new("m.ora", Size::new(120, 240), ColorMode::Rgb, SampleType::U8);
    d.layers.push(smart_layer("Photo", 0.25, 10.0, 20.0).0);
    let out = export(&d).unwrap();
    let zip = ZipReader::new(&out.bytes).unwrap();
    let mut w = ZipWriter::new();
    for name in ["mimetype", "stack.xml", "data/layer0.png", "mergedimage.png"] {
        let data = zip.read_by_name(name, 1 << 24).unwrap();
        w.add(name, &data).unwrap();
    }
    let missing = crate::import("x.ora", &w.finish().unwrap()).unwrap();
    assert_eq!(missing.document.layers.first().unwrap().content.kind_name(), "Pixel");
    assert_eq!(missing.document.layers.first().and_then(Layer::surface).unwrap().content_bounds(), Rect::from_xywh(10, 20, 100, 200));
    // A broken matrix (all zeros) is read as pixels too.
    let xml = String::from_utf8(zip.read_by_name("stack.xml", 1 << 20).unwrap()).unwrap();
    let bad = xml.replace("nwg-smart-m=\"0.25,0,0,0.25,10,20\"", "nwg-smart-m=\"0,0,0,0,0,0\"");
    assert_ne!(bad, xml, "{xml}");
    let mut w = ZipWriter::new();
    for name in ["mimetype", "data/layer0.png", "data/nwg_anh0.png", "mergedimage.png"] {
        w.add(name, &zip.read_by_name(name, 1 << 24).unwrap()).unwrap();
    }
    w.add("stack.xml", bad.as_bytes()).unwrap();
    let broken = crate::import("y.ora", &w.finish().unwrap()).unwrap();
    assert_eq!(broken.document.layers.first().unwrap().content.kind_name(), "Pixel");
}

#[test]
fn smart_layer_with_a_stroke_bakes_it_and_stays_pixels() {
    let mut d = Document::new("s.ora", Size::new(120, 240), ColorMode::Rgb, SampleType::U8);
    let (mut l, _) = smart_layer("Photo", 0.25, 10.0, 20.0);
    l.effects.enabled = true;
    l.effects.items.push(photocraft_doc::Effect::Stroke(photocraft_doc::StrokeFx {
        common: photocraft_doc::FxCommon::new(BlendMode::Normal, 1.0),
        size: 6.0,
        position: photocraft_doc::StrokePosition::Outside,
        paint: photocraft_doc::FxPaint::Color(Color::rgb(1.0, 1.0, 1.0)),
        overprint: false,
    }));
    d.layers.push(l);
    let (back, warnings, _) = round_trip(&d);
    assert!(!warnings.iter().any(|w| w.contains("layer styles are not saved")), "{warnings:?}");
    // The stroke is in the saved pixels (they grew past the 100x200 photo); the layer is plain pixels
    // because a re-render from the original would drop the stroke.
    let bl = back.layers.first().unwrap();
    assert_eq!(bl.content.kind_name(), "Pixel");
    let r = bl.surface().unwrap().content_bounds();
    assert!(r.width() > 100 && r.height() > 200, "{r:?}");
    let (fd, fb) = (photocraft_compose::flatten(&d), photocraft_compose::flatten(&back));
    let worst = fd.px.iter().zip(fb.px.iter()).flat_map(|(p, q)| (0..4).map(move |k| (p[k] - q[k]).abs())).fold(0.0_f32, f32::max);
    assert!(worst < 0.02, "flattened look changed by {worst}");
}


fn solid(name: &str, x: i32, w: u32, rgba: [f32; 4]) -> Layer {
    let mut s = Surface::new(PixelFormat::RGBA8);
    let data: Vec<u8> = (0..w * 50).flat_map(|_| px(PixelFormat::RGBA8, rgba)).collect();
    s.write_interleaved(Rect::from_xywh(x, 0, w, 50), &data);
    Layer::new(name, LayerContent::Raster(s))
}

fn at(l: &Layer, x: i32, y: i32) -> [u8; 4] {
    let s = l.surface().unwrap();
    let raw = s.read_region(Rect::from_xywh(x, y, 1, 1));
    let b = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    [b(raw[0]), b(raw[1]), b(raw[2]), b(raw[3])]
}

/// NWG (Will 12/12, đơn 5348327598): an adjustment seen in the app must reach the saved layers,
/// so a print built from them looks like the merged image.
#[test]
fn adjustment_layers_are_applied_to_the_saved_layers() {
    let mut d = Document::new("a.ora", CANVAS, ColorMode::Rgb, SampleType::U8);
    d.layers.push(solid("Text side", 0, 30, [1.0, 0.0, 0.0, 1.0]));
    d.layers.push(solid("Photo", 40, 30, [1.0, 0.0, 0.0, 1.0]));
    let mut inv = Layer::new("Invert photo", LayerContent::Adjustment(Adjustment::Invert));
    inv.clipped = true;
    d.layers.push(inv);
    let (back, warnings, _) = round_trip(&d);
    assert_eq!(back.layers.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(), ["Text side", "Photo"]);
    assert!(!warnings.iter().any(|w| w.contains("cannot be saved")), "{warnings:?}");
    assert_eq!(at(&back.layers[0], 5, 5), [255, 0, 0, 255], "clipped adjustment must not touch the layer below the chain");
    assert_eq!(at(&back.layers[1], 50, 5), [0, 255, 255, 255], "clipped adjustment applied to its base");

    // Unclipped: every visible pixel layer beneath it changes; hidden ones stay.
    let mut d = Document::new("b.ora", CANVAS, ColorMode::Rgb, SampleType::U8);
    d.layers.push(solid("Left", 0, 30, [1.0, 0.0, 0.0, 1.0]));
    let mut hid = solid("Hidden", 40, 30, [1.0, 0.0, 0.0, 1.0]);
    hid.visible = false;
    d.layers.push(hid);
    d.layers.push(Layer::new("Invert", LayerContent::Adjustment(Adjustment::Invert)));
    d.layers.push(solid("Above", 35, 3, [0.0, 0.0, 1.0, 1.0]));
    let (back, _, _) = round_trip(&d);
    assert_eq!(back.layers.len(), 3);
    assert_eq!(at(&back.layers[0], 5, 5), [0, 255, 255, 255]);
    assert_eq!(at(&back.layers[1], 50, 5), [255, 0, 0, 255]);
    assert_eq!(at(&back.layers[2], 36, 5), [0, 0, 255, 255], "layers above the adjustment are untouched");
    let merged = export(&d).unwrap();
    assert!(!merged.bytes.is_empty());
}
