//! 激光核心管线性能回归基准：覆盖光栅（R1 1000² / R2 2000²）、真图描边（O1）、
//! 复杂矢量填充与排程（V1）及系统字体加载与文字生成（T1）。

use std::fs;
use std::io::Cursor;
use std::path::PathBuf;
use std::time::Instant;

use image::{DynamicImage, Rgb, RgbImage};
use laser_core::engine::{TextFill, TextOrigin, TextTaskEngine, TextTaskSpec};
use laser_core::font::{find_system_font_for_text, system_font_candidates};
use laser_core::gcode::{
    CompactLayerBody, LayerBody, LayerKind, MotionProfile, RasterWriterOptions, WriterOptions,
    burn_hull, estimate_time_with, last_body_xy, motion_extents, preview_outline_rgba_with_options,
    write_layered_job, write_layered_job_compact, write_outline, write_raster,
    write_raster_with_analysis, write_steps_body, write_steps_body_with_analysis,
};
use laser_core::image_job::{ImageRasterOptions, ToneMode, flatten_on_white, prepare_raster};
use laser_core::path_opt::optimize_with_threshold;
use laser_core::raster::raster_plan_flat;
use laser_core::shapes::{Border, BorderShape};
use laser_core::trace::{TraceOptions, trace_grayscale_flat};
use laser_core::vector_plan::{
    FillGrouping, FillOptions, FillRule, PlanOptions, Unit, plan, scan_fill,
};

fn current_rss_mb() -> Option<f64> {
    let pid = std::process::id().to_string();
    let out = std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &pid])
        .output()
        .ok()?;
    let kb: f64 = String::from_utf8_lossy(&out.stdout).trim().parse().ok()?;
    Some(kb / 1024.0)
}

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

fn synthetic_photo_png(w: u32, h: u32) -> Vec<u8> {
    let mut img = RgbImage::new(w, h);
    let mut state: u64 = 0x1234_5678_9abc_def0;
    for y in 0..h {
        let fy = f64::from(y) / f64::from(h);
        for x in 0..w {
            let fx = f64::from(x) / f64::from(w);
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let noise = ((state & 0xff) as f64 / 255.0 - 0.5) * 40.0;
            let wave = ((fx * 18.0).sin() * (fy * 18.0).cos() * 0.5 + 0.5) * 180.0 + 35.0;
            let r = (wave + noise).clamp(0.0, 255.0) as u8;
            let g = (wave * 0.92 + fx * 30.0 + noise).clamp(0.0, 255.0) as u8;
            let b = (wave * 0.85 + fy * 30.0 + noise).clamp(0.0, 255.0) as u8;
            img.put_pixel(x, y, Rgb([r, g, b]));
        }
    }
    let mut out = Vec::new();
    DynamicImage::ImageRgb8(img)
        .write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
        .expect("encode benchmark PNG");
    out
}

fn bench_raster(label: &str, size: u32, target_mm: f64, mode: ToneMode) {
    let png = synthetic_photo_png(size, size);
    let t_total = Instant::now();

    let t = Instant::now();
    let decoded = image::load_from_memory(&png).expect("decode PNG");
    let t_dec = ms(t);

    let t = Instant::now();
    let luma = flatten_on_white(&decoded);
    let t_flat = ms(t);

    let opts = ImageRasterOptions {
        pixel_size_mm: 0.1,
        width_mm: Some(target_mm),
        height_mm: Some(target_mm),
        work_area_width_mm: target_mm + 40.0,
        work_area_height_mm: target_mm + 40.0,
        scan_overscan_mm: 2.0,
        mode,
        threshold: None,
        negative: false,
        halftone_cell_mm: None,
        halftone_angle_deg: 45.0,
        gray_levels: 16,
        pass_through: false,
    };
    let t = Instant::now();
    let prepared = prepare_raster(&luma, &opts).expect("prepare_raster");
    let t_prep = ms(t);

    let t = Instant::now();
    let plan = raster_plan_flat(&prepared.bitmap, "horizontal", "scanline").expect("raster_plan");
    let t_plan = ms(t);

    let wopts = RasterWriterOptions {
        pixel_size_mm: prepared.pixel_size_mm,
        overscan_mm: 2.0,
        work_area_width_mm: target_mm + 40.0,
        work_area_height_mm: target_mm + 40.0,
        power: 600,
        feed_rate: 3000,
        laser_mode: "M4",
        snake_scan: true,
        material: Some("椴木".into()),
        safety_note: None,
        power_scale: None,
        dot_width_mm: 0.0,
        scan_offset_mm: 0.0,
        origin_offset_mm: (0.0, 0.0),
        compact_modal: false,
    };
    let t = Instant::now();
    let gcode = write_raster(
        &plan,
        prepared.grid_width as usize,
        prepared.grid_height as usize,
        &wopts,
    )
    .expect("write_raster");
    let t_write = ms(t);

    let t = Instant::now();
    let est = estimate_time_with(&gcode, &MotionProfile::default());
    let t_est = ms(t);

    let t = Instant::now();
    let hull = burn_hull(&gcode);
    let t_hull = ms(t);

    let t = Instant::now();
    let ext = motion_extents(&gcode).expect("motion_extents");
    let t_ext = ms(t);

    let t_ir = Instant::now();
    let bundle = write_raster_with_analysis(
        &plan,
        prepared.grid_width as usize,
        prepared.grid_height as usize,
        &wopts,
        1,
        &MotionProfile::default(),
    )
    .expect("write_raster_with_analysis");
    let t_bundle = ms(t_ir);
    assert_eq!(bundle.gcode.len(), gcode.len());

    let t_png = Instant::now();
    let png_bytes = prepared.encode_preview_png().expect("encode_preview_png");
    let t_png = ms(t_png);

    println!(
        "[{label}] total_old_path={:.2}ms ir_e2e={:.2}ms | dec={:.2} flat={:.2} prep={:.2} plan={:.2} write={:.2} ir_w+an={:.2} png1b={:.2}({:.1}KB) | text_est={:.2} text_hull={:.2} text_ext={:.2} | lines={} bytes={:.2}MB est={:.1}s(ir={:.1}s) hull={}(ir={}) ext_ok={}",
        ms(t_total),
        t_dec + t_flat + t_prep + t_plan + t_bundle + t_png,
        t_dec,
        t_flat,
        t_prep,
        t_plan,
        t_write,
        t_bundle,
        t_png,
        png_bytes.len() as f64 / 1e3,
        t_est,
        t_hull,
        t_ext,
        bundle.gcode_lines,
        gcode.len() as f64 / 1e6,
        est.estimated_seconds,
        bundle.time_estimate.estimated_seconds,
        hull.as_ref().map_or(0, Vec::len),
        bundle.burn_hull.as_ref().map_or(0, Vec::len),
        ext.is_some() && bundle.extents.is_some(),
    );
}

fn bench_outline_fixture() {
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/images/打标机大全刻字图案-01 (20)_爱给网_aigei_com.bmp");
    let Ok(raw) = fs::read(&fixture) else {
        println!("[O1] skipped (fixture not found)");
        return;
    };
    let t = Instant::now();
    let luma = flatten_on_white(&image::load_from_memory(&raw).expect("decode bmp"));
    let t_dec = ms(t);

    let (w, h) = luma.dimensions();
    let t = Instant::now();
    let traced = trace_grayscale_flat(
        luma.as_raw(),
        w as usize,
        h as usize,
        &TraceOptions {
            size_mm: 100.0,
            width_mm: Some(100.0),
            height_mm: Some(76.6),
            lock_aspect_ratio: true,
            work_area_width_mm: 150.0,
            work_area_height_mm: 150.0,
            simplify_factor: 3.0,
        },
    )
    .expect("trace_grayscale");
    let t_trace = ms(t);

    let t = Instant::now();
    let opt = optimize_with_threshold(&traced.paths, 100.0).expect("path_opt");
    let t_opt = ms(t);

    let t = Instant::now();
    let gcode = write_outline(
        &opt.paths,
        &WriterOptions {
            width_mm: 100.0,
            height_mm: 76.6,
            power: 600,
            feed_rate: 1500,
            auto_close: true,
            laser_mode: "M4",
            power_scale: None,
        },
    )
    .expect("write_outline");
    let t_write = ms(t);

    println!(
        "[O1 1097x841 BMP] dec={t_dec:.2}ms trace={t_trace:.2}ms opt={t_opt:.2}ms write={t_write:.2}ms | contours={} lines={}",
        traced.contour_count,
        gcode.lines().count(),
    );
}

fn bench_vector_scene() {
    let mut contours = Vec::with_capacity(1600);
    for gy in 0..40 {
        for gx in 0..40 {
            let cx = 2.0 + f64::from(gx) * 2.4;
            let cy = 2.0 + f64::from(gy) * 2.4;
            let r = 0.9;
            let mut ring = Vec::with_capacity(33);
            for k in 0..32 {
                let a = f64::from(k) * std::f64::consts::TAU / 32.0;
                ring.push((cx + r * a.cos(), cy + r * a.sin()));
            }
            ring.push(ring[0]);
            contours.push(ring);
        }
    }
    let fill_opts = FillOptions {
        spacing: 0.08,
        rule: FillRule::EvenOdd,
        grouping: FillGrouping::AllAtOnce,
        angle_deg: 0.0,
        cross_hatch: false,
        bidirectional: true,
        overscan_mm: 2.0,
        scan_offset_mm: 0.0,
    };
    let t = Instant::now();
    let scan_units = scan_fill(&contours, &fill_opts).expect("scan_fill");
    let t_scan = ms(t);

    let t = Instant::now();
    let po = optimize_with_threshold(&contours, 100.0).expect("path_opt");
    let t_po = ms(t);

    let mut units = scan_units;
    for c in contours.iter().take(200) {
        units.push(Unit::Closed(c.clone()));
    }
    let t = Instant::now();
    let planned = plan(
        units,
        (0.0, 0.0),
        &PlanOptions {
            inside_first: false,
            prefer_corners: true,
            remove_overlaps: true,
        },
    )
    .expect("plan");
    let t_plan = ms(t);

    let t = Instant::now();
    let body = write_steps_body(
        &planned.steps,
        &WriterOptions {
            width_mm: 100.0,
            height_mm: 100.0,
            power: 600,
            feed_rate: 2400,
            auto_close: false,
            laser_mode: "M4",
            power_scale: None,
        },
    )
    .expect("write_steps_body");
    let t_body = ms(t);

    let t = Instant::now();
    let _last = last_body_xy(&body, (0.0, 0.0));
    let t_last = ms(t);

    let layer = LayerBody {
        kind: LayerKind::Engrave,
        power: 600,
        feed_rate: 2400,
        passes: 1,
        laser_mode: "M4",
        air: None,
        body,
    };
    let t = Instant::now();
    let (gcode, _) = write_layered_job(&[layer], Some(1000)).expect("write_layered_job");
    let t_layered = ms(t);

    let t = Instant::now();
    let body_ir = write_steps_body_with_analysis(
        &planned.steps,
        &WriterOptions {
            width_mm: 100.0,
            height_mm: 100.0,
            power: 600,
            feed_rate: 2400,
            auto_close: false,
            laser_mode: "M4",
            power_scale: None,
        },
        1,
        false,
        (0.0, 0.0),
        &MotionProfile::default(),
    )
    .expect("write_steps_body_with_analysis");
    let (gcode_compact, _, compact_lines) = write_layered_job_compact(
        &[CompactLayerBody {
            kind: LayerKind::Engrave,
            power: 600,
            feed_rate: 2400,
            passes: 1,
            laser_mode: "M4",
            air: None,
            body_bytes: body_ir.body_bytes,
            code_lines: body_ir.code_lines,
            ends_with_s0: body_ir.ends_with_s0,
            trusted_generated: true,
        }],
        Some(1000),
    )
    .expect("write_layered_job_compact");
    let t_compact = ms(t);
    assert_eq!(gcode_compact.len(), gcode.len());

    let t = Instant::now();
    let _prev = preview_outline_rgba_with_options(&planned.paths, 1024, 1024, 100.0, 100.0, false)
        .expect("preview_outline_rgba");
    let t_prev = ms(t);

    println!(
        "[V1 1600-poly] scan_fill={t_scan:.2}ms path_opt={t_po:.2}ms(travel={:.1}mm) plan={t_plan:.2}ms body={t_body:.2}ms last_xy={t_last:.2}ms layered={t_layered:.2}ms ir_compact={t_compact:.2}ms preview={t_prev:.2}ms | lines={}({compact_lines})",
        po.stats.travel_distance_after,
        gcode.lines().count(),
    );
}

fn bench_text_and_font() {
    let text = "MOSS 激光雕刻基准测试";
    let t_find1 = Instant::now();
    let font = find_system_font_for_text(text)
        .or_else(|| system_font_candidates().into_iter().find(|p| p.is_file()));
    let find1_ms = ms(t_find1);
    let Some(font_path) = font else {
        println!("[T1] skipped (no system font)");
        return;
    };
    let t_find10 = Instant::now();
    for _ in 0..10 {
        let _ = find_system_font_for_text(text);
    }
    let find10_ms = ms(t_find10);

    let font_str = font_path.to_string_lossy().into_owned();
    let make_spec = |border: Option<Border>| TextTaskSpec {
        text,
        font_path: &font_str,
        font_size_mm: 12.0,
        letter_spacing_mm: 0.5,
        power: 600,
        feed_rate: 1500,
        preview_width_px: 800,
        preview_height_px: 600,
        fill: TextFill::Outline,
        alignment: laser_core::engine::TextAlignment::Center,
        origin: TextOrigin::Center,
        board_width_mm: Some(80.0),
        board_height_mm: Some(30.0),
        margin_mm: 4.0,
        auto_size: true,
        pixel_size_mm: 0.1,
        scan: FillOptions::new(0.1, FillRule::NonZero),
        plan: PlanOptions::default(),
        cut: Default::default(),
        shapes: &[],
        border,
        text_box: None,
        weld: true,
        image: false,
    };

    let t_gen = Instant::now();
    for _ in 0..10 {
        let spec = make_spec(None);
        let _ = TextTaskEngine::generate(&spec).expect("text generate");
    }
    let gen10_ms = ms(t_gen);

    let border = Border {
        shape: BorderShape::Rounded,
        inset_mm: 2.0,
        double: false,
        gap_mm: 2.0,
        corner_radius_mm: Some(3.0),
    };
    let t_bcut = Instant::now();
    for _ in 0..10 {
        let spec = make_spec(Some(border));
        let _ = TextTaskEngine::generate_with_border_cut(&spec, 900, 300, Default::default())
            .expect("border cut generate");
    }
    let bcut10_ms = ms(t_bcut);

    println!(
        "[T1 CJK Font+Text] find_1st={find1_ms:.2}ms find_10x={find10_ms:.2}ms(avg {:.2}ms) gen_10x={gen10_ms:.2}ms(avg {:.2}ms) border_cut_10x={bcut10_ms:.2}ms(avg {:.2}ms)",
        find10_ms / 10.0,
        gen10_ms / 10.0,
        bcut10_ms / 10.0,
    );
}

fn main() {
    bench_raster("R1 1000x1000 FS", 1000, 100.0, ToneMode::Dither);
    bench_raster("R2 2000x2000 Jarvis", 2000, 200.0, ToneMode::Jarvis);
    bench_outline_fixture();
    bench_vector_scene();
    bench_text_and_font();
    if let Some(rss) = current_rss_mb() {
        println!("[Core Bench RSS] current={rss:.1}MB");
    }
}
