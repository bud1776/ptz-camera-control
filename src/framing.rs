//! Click-to-frame: a wide still picture of the room per camera ("Set": the camera zoomed out
//! and centred), where dragging a box points the camera at that box.
//!
//! The picture is taken at a known pan, tilt and zoom (the reference). A spot `u` (fraction of
//! the picture's width from its centre, + right) and `v` (fraction of its height, + down) is
//!   pan  = ref pan  + u x pan_span      tilt = ref tilt + v x tilt_span
//! where the spans are pan/tilt units across the whole picture (signed). The lens is modelled as
//!   ln(magnification) = zoom_a x (zoom / 16384) ^ zoom_p
//! so a box 1/M of the picture wide needs magnification mag(ref zoom) x M.
//!
//! Before calibration the spans and lens are estimates (60.7 deg x 34.1 deg view when zoomed
//! out, 14.4 pan/tilt units per degree, 30x lens). "Calibrate" measures them: the camera pans
//! and tilts a little and zooms in twice; each time a picture is compared with the reference
//! (how far it shifted, how much it grew).

use crate::camera::{CamState, Cmd};
use crate::config::FrameRef;
use image::DynamicImage;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

/// Zoom position of full telephoto (VISCA `0x4000`).
pub const ZOOM_MAX: f32 = 16384.0;
/// Estimates used until calibrated.
const WIDE_HFOV_DEG: f32 = 60.7;
const WIDE_VFOV_DEG: f32 = 34.1;
const UNITS_PER_DEG: f32 = 14.4;

/// The lens and picture spans, measured or estimated.
#[derive(Clone, Debug, PartialEq)]
pub struct Model {
    pub pan_span: f32,
    pub tilt_span: f32,
    /// The zoom curve: (zoom position as 0..1, ln magnification), rising, from (0, 0) to
    /// (1, ln full zoom); joined by straight lines in between.
    curve: Vec<(f32, f32)>,
}

/// The lens's magnification at full zoom when nothing else is known (PT30X: 30x).
pub const DEFAULT_FULL_ZOOM: f32 = 30.0;
/// Shape of the estimated zoom curve: ln(mag) = ln(full) x position^1.6 (near the side
/// camera's measurements: 1.39x at 3000, 2.52x at 7000, 4.28x at 11000, 30x at 16384).
const DEFAULT_CURVE_POWER: f32 = 1.6;

impl Model {
    pub fn of(r: &FrameRef, reverse_pan: bool, reverse_tilt: bool) -> Model {
        let full = r.full_zoom.unwrap_or(DEFAULT_FULL_ZOOM).clamp(2.0, 100.0);
        let lf = full.ln();
        let mut pts: Vec<(f32, f32)> = vec![(0.0, 0.0)];
        match &r.zoom_curve {
            Some(c) if !c.is_empty() => pts.extend(c.iter().map(|(z, m)| ((*z as f32 / ZOOM_MAX).clamp(0.0, 1.0), m.max(1.0).ln()))),
            _ => pts.extend((1..16).map(|i| {
                let x = i as f32 / 16.0;
                (x, lf * x.powf(DEFAULT_CURVE_POWER))
            })),
        }
        pts.push((1.0, lf));
        pts.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
        pts.dedup_by(|b, a| (b.0 - a.0).abs() < 1e-4);
        // Never falling: more zoom is never less magnification.
        for i in 1..pts.len() {
            if pts[i].1 < pts[i - 1].1 {
                pts[i].1 = pts[i - 1].1;
            }
        }
        let mut model = Model { pan_span: 0.0, tilt_span: 0.0, curve: pts };
        let m = model.mag(r.zoom);
        model.pan_span = r.pan_span.unwrap_or(WIDE_HFOV_DEG / m * UNITS_PER_DEG * if reverse_pan { -1.0 } else { 1.0 });
        // A spot lower in the picture (v > 0) needs tilt down (VISCA: tilt up = +).
        model.tilt_span = r.tilt_span.unwrap_or(-WIDE_VFOV_DEG / m * UNITS_PER_DEG * if reverse_tilt { -1.0 } else { 1.0 });
        model
    }

    pub fn mag(&self, zoom: u16) -> f32 {
        let x = (zoom as f32 / ZOOM_MAX).clamp(0.0, 1.0);
        for w in self.curve.windows(2) {
            let ((x0, l0), (x1, l1)) = (w[0], w[1]);
            if x <= x1 {
                let t = if x1 > x0 { (x - x0) / (x1 - x0) } else { 0.0 };
                return (l0 + t * (l1 - l0)).exp();
            }
        }
        self.curve.last().map_or(1.0, |c| c.1.exp())
    }

    pub fn zoom_for_mag(&self, mag: f32) -> u16 {
        let l = mag.max(1.0).ln();
        for w in self.curve.windows(2) {
            let ((x0, l0), (x1, l1)) = (w[0], w[1]);
            if l <= l1 {
                let t = if l1 > l0 { (l - l0) / (l1 - l0) } else { 0.0 };
                return ((x0 + t * (x1 - x0)) * ZOOM_MAX).round().clamp(0.0, ZOOM_MAX) as u16;
            }
        }
        ZOOM_MAX as u16
    }
}

/// Where to point the camera for a box on the picture (corners as fractions 0..1 of the
/// picture). A tiny box (a click) only re-centres: the zoom stays where it is (None).
pub fn target_for_box(r: &FrameRef, m: &Model, a: (f32, f32), b: (f32, f32)) -> (Option<(i16, i16)>, Option<u16>) {
    let (x0, x1) = (a.0.min(b.0), a.0.max(b.0));
    let (y0, y1) = (a.1.min(b.1), a.1.max(b.1));
    let u = (x0 + x1) / 2.0 - 0.5;
    let v = (y0 + y1) / 2.0 - 0.5;
    let pt = r.pan_tilt.map(|(p, t)| {
        let np = (p as f32 + u * m.pan_span).round().clamp(i16::MIN as f32, i16::MAX as f32) as i16;
        let nt = (t as f32 + v * m.tilt_span).round().clamp(i16::MIN as f32, i16::MAX as f32) as i16;
        (np, nt)
    });
    let (w, h) = (x1 - x0, y1 - y0);
    let zoom = if w < 0.02 && h < 0.02 {
        None // a click: leave the zoom alone
    } else {
        // Show the whole box: the side that fills the picture first decides.
        let fit = (1.0 / w.max(1e-3)).min(1.0 / h.max(1e-3));
        Some(m.zoom_for_mag(m.mag(r.zoom) * fit))
    };
    (pt, zoom)
}

/// Where the camera points now, as a box on the picture (fractions 0..1), if it can be told.
pub fn current_box(r: &FrameRef, m: &Model, st: &CamState) -> Option<((f32, f32), (f32, f32))> {
    let z = st.zoom?;
    let (u, v) = match (r.pan_tilt, st.pan.zip(st.tilt)) {
        (Some((rp, rt)), Some((p, t))) if m.pan_span.abs() > 1e-3 && m.tilt_span.abs() > 1e-3 => {
            ((p as f32 - rp as f32) / m.pan_span, (t as f32 - rt as f32) / m.tilt_span)
        }
        (None, _) => (0.0, 0.0),
        _ => return None,
    };
    let size = m.mag(r.zoom) / m.mag(z);
    let (cx, cy) = (0.5 + u, 0.5 + v);
    Some(((cx - size / 2.0, cy - size / 2.0), (cx + size / 2.0, cy + size / 2.0)))
}

// ---- pictures -------------------------------------------------------------------------------

/// A small copy of a picture's edges (how fast the brightness changes), normalised (mean 0,
/// spread 1). Edges, not brightness: the room is often dark around a lit stage, and plain
/// brightness then barely changes with the view (measured on the side camera: no match).
#[derive(Clone)]
pub struct Gray {
    pub w: usize,
    pub h: usize,
    px: Vec<f32>,
}

impl Gray {
    pub fn from_image(img: &DynamicImage, w: u32) -> Gray {
        let h = (w as u64 * img.height() as u64 / img.width().max(1) as u64).max(1) as u32;
        let small = img.resize_exact(w, h, image::imageops::FilterType::Triangle).to_luma8();
        // Square root brightens dark parts, so a dim room's edges count too.
        let lum: Vec<f32> = small.pixels().map(|p| (p.0[0] as f32).sqrt()).collect();
        let (wu, hu) = (w as usize, h as usize);
        let l = |x: usize, y: usize| lum[y.min(hu - 1) * wu + x.min(wu - 1)];
        let mut edge = vec![0.0f32; wu * hu];
        for y in 0..hu {
            for x in 0..wu {
                let gx = l(x + 1, y) - l(x.saturating_sub(1), y);
                let gy = l(x, y + 1) - l(x, y.saturating_sub(1));
                edge[y * wu + x] = (gx * gx + gy * gy).sqrt();
            }
        }
        // A light blur (3 x 3), so slightly different sharpness still lines up.
        let mut px = vec![0.0f32; wu * hu];
        for y in 0..hu {
            for x in 0..wu {
                let mut sum = 0.0;
                for dy in 0..3 {
                    for dx in 0..3 {
                        let xx = (x + dx).saturating_sub(1).min(wu - 1);
                        let yy = (y + dy).saturating_sub(1).min(hu - 1);
                        sum += edge[yy * wu + xx];
                    }
                }
                px[y * wu + x] = sum / 9.0;
            }
        }
        let n = px.len() as f32;
        let mean = px.iter().sum::<f32>() / n;
        let sd = (px.iter().map(|x| (x - mean) * (x - mean)).sum::<f32>() / n).sqrt().max(1.0);
        for x in &mut px {
            *x = (*x - mean) / sd;
        }
        Gray { w: w as usize, h: h as usize, px }
    }

    fn at(&self, x: usize, y: usize) -> f32 {
        self.px[y * self.w + x]
    }

    fn bilinear(&self, x: f32, y: f32) -> f32 {
        let x = x.clamp(0.0, (self.w - 1) as f32);
        let y = y.clamp(0.0, (self.h - 1) as f32);
        let (x0, y0) = (x.floor() as usize, y.floor() as usize);
        let (x1, y1) = ((x0 + 1).min(self.w - 1), (y0 + 1).min(self.h - 1));
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let top = self.at(x0, y0) * (1.0 - fx) + self.at(x1, y0) * fx;
        let bot = self.at(x0, y1) * (1.0 - fx) + self.at(x1, y1) * fx;
        top * (1.0 - fy) + bot * fy
    }
}

/// How far `b` is shifted against `a` along one axis: `b(x) ~ a(x + s)` (the camera turned
/// towards +x by s). Returns s as a fraction of the picture's width (or height), or None when
/// the pictures don't clearly match.
pub fn find_shift(a: &Gray, b: &Gray, horizontal: bool) -> Option<f32> {
    let len = if horizontal { a.w } else { a.h } as i32;
    let max = len * 45 / 100;
    // Cost = 1 - correlation of the overlapping parts (0 = identical).
    let cost = |s: i32| -> f32 {
        let (mut ab, mut aa, mut bb) = (0.0f32, 0.0f32, 0.0f32);
        let mut n = 0u32;
        for y in (0..a.h).step_by(2) {
            for x in (0..a.w).step_by(2) {
                let (ax, ay) = if horizontal { (x as i32 + s, y as i32) } else { (x as i32, y as i32 + s) };
                if ax < 0 || ay < 0 || ax >= a.w as i32 || ay >= a.h as i32 {
                    continue;
                }
                let (va, vb) = (a.at(ax as usize, ay as usize), b.at(x, y));
                ab += va * vb;
                aa += va * va;
                bb += vb * vb;
                n += 1;
            }
        }
        if n < 200 || aa <= 0.0 || bb <= 0.0 { 1.0 } else { 1.0 - ab / (aa * bb).sqrt() }
    };
    let costs: Vec<(i32, f32)> = (-max..=max).map(|s| (s, cost(s))).collect();
    let (best_s, best) = costs.iter().copied().fold((0, f32::MAX), |acc, c| if c.1 < acc.1 { c } else { acc });
    let mut sorted: Vec<f32> = costs.iter().map(|c| c.1).collect();
    sorted.sort_by(|x, y| x.partial_cmp(y).unwrap());
    let median = sorted[sorted.len() / 2];
    // A clear match: well correlated, and clearly better than a typical wrong shift.
    if !(best < 0.75 && best < median - 0.15) {
        return None;
    }
    // Sub-pixel: a parabola through the best and its neighbours.
    let c = |s: i32| costs.iter().find(|c| c.0 == s).map(|c| c.1);
    let frac = match (c(best_s - 1), c(best_s + 1)) {
        (Some(l), Some(r)) if l + r - 2.0 * best > 1e-6 => 0.5 * (l - r) / (l + r - 2.0 * best),
        _ => 0.0,
    };
    Some((best_s as f32 + frac) / len as f32)
}

/// How much larger `d` shows things than `a` (zoomed in around the centre): the m with
/// `d(u) ~ a(u / m)` around the picture centre, or None when it doesn't clearly match.
pub fn find_scale(a: &Gray, d: &Gray) -> Option<f32> {
    let cost = |m: f32| -> f32 {
        let (mut ab, mut aa, mut bb) = (0.0f32, 0.0f32, 0.0f32);
        for y in (0..d.h).step_by(2) {
            for x in (0..d.w).step_by(2) {
                let u = (x as f32 + 0.5) / d.w as f32 - 0.5;
                let v = (y as f32 + 0.5) / d.h as f32 - 0.5;
                let ax = (0.5 + u / m) * a.w as f32 - 0.5;
                let ay = (0.5 + v / m) * a.h as f32 - 0.5;
                let (va, vb) = (a.bilinear(ax, ay), d.at(x, y));
                ab += va * vb;
                aa += va * va;
                bb += vb * vb;
            }
        }
        if aa <= 0.0 || bb <= 0.0 { 1.0 } else { 1.0 - ab / (aa * bb).sqrt() }
    };
    let mut steps = Vec::new();
    let mut m = 1.0f32;
    while m <= 12.0 {
        steps.push((m, cost(m)));
        m *= 1.02;
    }
    let (best_m, best) = steps.iter().copied().fold((1.0, f32::MAX), |acc, c| if c.1 < acc.1 { c } else { acc });
    let mut sorted: Vec<f32> = steps.iter().map(|c| c.1).collect();
    sorted.sort_by(|x, y| x.partial_cmp(y).unwrap());
    if !(best < 0.8 && best < sorted[sorted.len() / 2] - 0.1) {
        return None;
    }
    // Finer search around the best.
    let mut fine = (best_m, best);
    let mut m = best_m / 1.02;
    while m <= best_m * 1.02 {
        let c = cost(m);
        if c < fine.1 {
            fine = (m, c);
        }
        m *= 1.002;
    }
    Some(fine.0)
}

// ---- calibration ----------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
enum Shot {
    Reference,
    Pan(i16),
    Tilt(i16),
    Zoom(u16),
    Back,
}

/// The calibration run: one move after another, a picture after each.
pub struct Calibration {
    pub slot: usize,
    reference: FrameRef,
    shots: Vec<(Shot, Option<(i16, i16)>, u16)>,
    i: usize,
    sent_at: Option<Instant>,
    arrived_at: Option<Instant>,
    waiting_picture: Option<Receiver<Result<DynamicImage, String>>>,
    pictures: Vec<(Shot, u16, Gray, Gray)>,
    pub status: String,
}

/// What the calibration wants done this frame.
pub enum CalAction {
    Nothing,
    /// Send this move (pan/tilt, zoom; AF stays as it is).
    Move(Cmd),
    /// Finished: the measured model (fields left None weren't measurable).
    Done(FrameRef, String),
    Failed(String),
}

impl Calibration {
    pub fn start(slot: usize, reference: &FrameRef, model: &Model) -> Calibration {
        let mut shots = vec![(Shot::Reference, reference.pan_tilt, reference.zoom)];
        if let Some((p, t)) = reference.pan_tilt {
            // Turn about a fifth of the picture: enough to measure, plenty of overlap left.
            let dp = (model.pan_span.abs() * 0.2).clamp(20.0, 600.0) as i16;
            let dt = (model.tilt_span.abs() * 0.2).clamp(15.0, 400.0) as i16;
            shots.push((Shot::Pan(dp), Some((p.saturating_add(dp), t)), reference.zoom));
            shots.push((Shot::Tilt(dt), Some((p, t.saturating_add(dt))), reference.zoom));
        }
        // Three zoom levels up to near telephoto: this lens's curve is far from simple (measured:
        // 1.3x at 2500 and 1.8x at 5000 on the side camera, which has 30x at full zoom).
        for dz in [3000u16, 7000, 11000, 14000] {
            let z = (reference.zoom as u32 + dz as u32).min(ZOOM_MAX as u32 - 400) as u16;
            if z > reference.zoom + 500 {
                shots.push((Shot::Zoom(z), reference.pan_tilt, z));
            }
        }
        shots.push((Shot::Back, reference.pan_tilt, reference.zoom));
        Calibration {
            slot,
            reference: reference.clone(),
            shots,
            i: 0,
            sent_at: None,
            arrived_at: None,
            waiting_picture: None,
            pictures: Vec::new(),
            status: "Calibrating: going to the reference view…".into(),
        }
    }

    /// Run one step. `st` is the camera's current state, `address` its IP.
    pub fn tick(&mut self, st: &CamState, address: &str) -> CalAction {
        let Some(&(shot, pt, zoom)) = self.shots.get(self.i) else { return self.finish() };
        // 1. Send the move.
        let Some(sent) = self.sent_at else {
            self.sent_at = Some(Instant::now());
            self.arrived_at = None;
            self.status = match shot {
                Shot::Reference => "Calibrating: going to the reference view…".into(),
                Shot::Pan(_) => "Calibrating: panning a little…".into(),
                Shot::Tilt(_) => "Calibrating: tilting a little…".into(),
                Shot::Zoom(_) => "Calibrating: zooming in…".into(),
                Shot::Back => "Calibrating: going back…".into(),
            };
            return CalAction::Move(Cmd::FrameTo { pan_tilt: pt, zoom: Some(zoom), speed: 24, af: false });
        };
        // 2. Wait until the readings say it's there, then a moment more for the picture.
        if self.arrived_at.is_none() {
            let there = st.zoom.is_some_and(|z| z.abs_diff(zoom) <= 24)
                && match pt {
                    None => true,
                    Some((p, t)) => st.pan.zip(st.tilt).is_some_and(|(cp, ct)| (cp as i32 - p as i32).abs() <= 2 && (ct as i32 - t as i32).abs() <= 2),
                };
            if there && sent.elapsed() > Duration::from_millis(400) {
                self.arrived_at = Some(Instant::now());
            } else if sent.elapsed() > Duration::from_secs(20) {
                return CalAction::Failed("Calibration stopped: the camera didn't reach the position (is it moving, or live in OBS?)".into());
            }
            return CalAction::Nothing;
        }
        if shot == Shot::Back {
            self.i += 1;
            return CalAction::Nothing;
        }
        // 3. Take the picture (in the background).
        if self.waiting_picture.is_none() {
            if self.arrived_at.is_some_and(|t| t.elapsed() < Duration::from_millis(1200)) {
                return CalAction::Nothing;
            }
            let (tx, rx) = mpsc::channel();
            let addr = address.to_string();
            std::thread::spawn(move || {
                let _ = tx.send(crate::preview::snapshot(&addr));
            });
            self.waiting_picture = Some(rx);
            return CalAction::Nothing;
        }
        match self.waiting_picture.as_ref().unwrap().try_recv() {
            Ok(Ok(img)) => {
                self.waiting_picture = None;
                // Diagnostics (PTZ_FRAME_DEBUG_DIR): keep the calibration pictures.
                if let Some(dir) = std::env::var_os("PTZ_FRAME_DEBUG_DIR") {
                    let _ = img.save(std::path::Path::new(&dir).join(format!("cal-{}-{:?}.jpg", self.i, shot).replace(['(', ')'], "")));
                }
                self.pictures.push((shot, zoom, Gray::from_image(&img, 480), Gray::from_image(&img, 960)));
                self.i += 1;
                self.sent_at = None;
                CalAction::Nothing
            }
            Ok(Err(e)) => CalAction::Failed(format!("Calibration stopped: couldn't get the camera's picture ({e})")),
            Err(mpsc::TryRecvError::Empty) => CalAction::Nothing,
            Err(mpsc::TryRecvError::Disconnected) => CalAction::Failed("Calibration stopped: picture failed".into()),
        }
    }

    fn finish(&mut self) -> CalAction {
        let Some((_, _, ref_small, ref_big)) = self.pictures.iter().find(|p| p.0 == Shot::Reference).cloned() else {
            return CalAction::Failed("Calibration stopped: no reference picture".into());
        };
        let mut out = self.reference.clone();
        let mut notes = Vec::new();
        for (shot, _, small, _) in &self.pictures {
            match shot {
                Shot::Pan(dp) => match find_shift(&ref_small, small, true) {
                    Some(s) if s.abs() > 0.01 => out.pan_span = Some(*dp as f32 / s),
                    _ => notes.push("pan"),
                },
                Shot::Tilt(dt) => match find_shift(&ref_small, small, false) {
                    Some(s) if s.abs() > 0.01 => out.tilt_span = Some(*dt as f32 / s),
                    _ => notes.push("tilt"),
                },
                _ => {}
            }
        }
        // Zoom: magnification relative to the picture, made absolute with the estimate at the
        // picture's zoom (1x when it was taken zoomed out, as asked).
        let base = Model::of(&self.reference, false, false).mag(self.reference.zoom);
        let mut curve: Vec<(u16, f32)> = vec![(self.reference.zoom, base)];
        let mut last = 1.0f32;
        for (shot, z, small, _) in &self.pictures {
            if let Shot::Zoom(_) = shot {
                // Each level must magnify more than the one before; a picture that didn't match
                // (too little detail at high zoom) is left out.
                if let Some(m) = find_scale(&ref_big, small).filter(|m| *m > last * 1.05) {
                    curve.push((*z, base * m));
                    last = m;
                }
            }
        }
        if curve.len() > 1 {
            out.zoom_curve = Some(curve);
        } else {
            notes.push("zoom");
        }
        out.calibrated = true;
        let msg = if notes.is_empty() {
            "Calibrated.".to_string()
        } else {
            format!("Calibrated, but couldn't measure {} (the picture may be too plain or moving); estimates are used for that.", notes.join(", "))
        };
        CalAction::Done(out, msg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgb, RgbImage};

    /// A busy test scene (random blobs), big enough to crop and zoom into.
    fn scene(w: u32, h: u32) -> RgbImage {
        let mut img = RgbImage::new(w, h);
        let mut seed = 12345u32;
        let mut rnd = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            seed
        };
        let blobs: Vec<(f32, f32, f32, f32)> = (0..400)
            .map(|_| ((rnd() % w) as f32, (rnd() % h) as f32, 8.0 + (rnd() % 60) as f32, (rnd() % 255) as f32))
            .collect();
        for y in 0..h {
            for x in 0..w {
                let mut v = 60.0f32;
                for (bx, by, r, c) in &blobs {
                    let d2 = (x as f32 - bx).powi(2) + (y as f32 - by).powi(2);
                    if d2 < r * r {
                        v = *c;
                    }
                }
                img.put_pixel(x, y, Rgb([v as u8, v as u8, v as u8]));
            }
        }
        img
    }

    /// A camera view of the scene: centre (cx, cy) in scene pixels, `vw` scene pixels wide.
    fn view(s: &RgbImage, cx: f32, cy: f32, vw: f32) -> DynamicImage {
        let vh = vw * 9.0 / 16.0;
        let crop = image::imageops::crop_imm(s, (cx - vw / 2.0) as u32, (cy - vh / 2.0) as u32, vw as u32, vh as u32).to_image();
        DynamicImage::ImageRgb8(image::imageops::resize(&crop, 960, 540, image::imageops::FilterType::Triangle))
    }

    /// Against a real camera (PTZ_LIVE=ip): zoom out, take the reference picture, calibrate, then
    /// frame two boxes and measure (by comparing pictures) how far off the camera lands. The
    /// camera's pose, focus and AF are put back afterwards.
    #[test]
    #[ignore]
    fn live_framing_calibration() {
        use crate::camera::Camera;
        let Some(ip) = std::env::var_os("PTZ_LIVE") else { return };
        let ip = ip.to_str().unwrap().to_string();
        let cam = Camera::spawn(&ip, true);
        cam.send(Cmd::SetLockWhenAfOff(false));
        let state = || cam.state.lock().unwrap().clone();
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(5) && state().zoom.is_none() {
            std::thread::sleep(Duration::from_millis(50));
        }
        std::thread::sleep(Duration::from_millis(1500));
        let s0 = state();
        println!("start pan {:?} tilt {:?} zoom {:?} focus {:?} af {:?}", s0.pan, s0.tilt, s0.zoom, s0.focus, s0.af);
        // Zoomed out, same direction.
        cam.send(Cmd::FrameTo { pan_tilt: None, zoom: Some(0), speed: 24, af: false });
        std::thread::sleep(Duration::from_millis(5000));
        let sr = state();
        let reference = FrameRef { pan_tilt: sr.pan.zip(sr.tilt), zoom: sr.zoom.unwrap(), ..Default::default() };
        let ref_img = crate::preview::snapshot(&ip).expect("picture");
        let est = Model::of(&reference, false, false);
        println!("reference {:?}; estimate {:?}", reference, est);
        let mut cal = Calibration::start(0, &reference, &est);
        let measured = loop {
            match cal.tick(&state(), &ip) {
                CalAction::Nothing => std::thread::sleep(Duration::from_millis(40)),
                CalAction::Move(c) => cam.send(c),
                CalAction::Done(r, msg) => {
                    println!("{msg}");
                    break r;
                }
                CalAction::Failed(e) => panic!("{e}"),
            }
        };
        let m = Model::of(&measured, false, false);
        println!("measured pan_span {:?} tilt_span {:?} zoom curve {:?}", measured.pan_span, measured.tilt_span, measured.zoom_curve);
        // Frame two boxes; compare the camera's picture with that part of the reference.
        let ref_rgb = ref_img.to_rgb8();
        for (a, b) in [((0.55, 0.30), (0.80, 0.55)), ((0.20, 0.45), (0.50, 0.75)), ((0.58, 0.36), (0.68, 0.46))] {
            let (pt, z) = target_for_box(&measured, &m, a, b);
            cam.send(Cmd::FrameTo { pan_tilt: pt, zoom: z, speed: 24, af: true });
            std::thread::sleep(Duration::from_millis(6000));
            let view_img = crate::preview::snapshot(&ip).expect("picture");
            if let Some(dir) = std::env::var_os("PTZ_FRAME_DEBUG_DIR") {
                let _ = view_img.save(std::path::Path::new(&dir).join(format!("view-{:.2}-{:.2}.jpg", a.0, a.1)));
                let _ = ref_img.save(std::path::Path::new(&dir).join("reference.jpg"));
            }
            let view = Gray::from_image(&view_img, 480);
            // What the camera should show: the box widened to the picture's shape.
            let (cx, cy) = ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
            let fit = (1.0 / (b.0 - a.0)).min(1.0 / (b.1 - a.1));
            let (w, h) = (1.0 / fit, 1.0 / fit);
            let (rw, rh) = (ref_rgb.width() as f32, ref_rgb.height() as f32);
            let x0 = ((cx - w / 2.0) * rw).max(0.0) as u32;
            let y0 = ((cy - h / 2.0) * rh).max(0.0) as u32;
            let crop = image::imageops::crop_imm(&ref_rgb, x0, y0, (w * rw) as u32, (h * rh) as u32).to_image();
            let want = Gray::from_image(&DynamicImage::ImageRgb8(crop), 480);
            let dx = find_shift(&want, &view, true);
            let dy = find_shift(&want, &view, false);
            let sc = find_scale(&want, &view);
            println!("box {a:?}-{b:?}: camera off by x {:?} y {:?} of the view, scale {:?} (1.0 = right)", dx, dy, sc);
        }
        // Put everything back.
        cam.send(Cmd::FrameTo { pan_tilt: s0.pan.zip(s0.tilt), zoom: s0.zoom, speed: 24, af: s0.af == Some(true) });
        std::thread::sleep(Duration::from_millis(5000));
        if s0.af != Some(true) {
            cam.send(Cmd::SetAutoFocus(false));
            std::thread::sleep(Duration::from_millis(1500));
            cam.send(Cmd::Send(crate::visca::focus_direct(s0.focus.unwrap())));
            std::thread::sleep(Duration::from_millis(1500));
        }
        let s = state();
        println!("restored pan {:?} tilt {:?} zoom {:?} focus {:?} af {:?}", s.pan, s.tilt, s.zoom, s.focus, s.af);
    }
    /// Offline check on saved real pictures (PTZ_FRAME_DEBUG_DIR with cal-*.jpg from a run).
    #[test]
    #[ignore]
    fn saved_pictures_match() {
        let Some(dir) = std::env::var_os("PTZ_FRAME_DEBUG_DIR") else { return };
        let dir = std::path::PathBuf::from(dir);
        let load = |n: &str| image::open(dir.join(n)).ok();
        let a = load("cal-0-Reference.jpg").expect("reference");
        let (small, big) = (Gray::from_image(&a, 480), Gray::from_image(&a, 960));
        for e in std::fs::read_dir(&dir).unwrap().flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            let Some(img) = load(&name) else { continue };
            let g = Gray::from_image(&img, 480);
            if name.contains("Pan") {
                println!("{name}: shift x {:?}", find_shift(&small, &g, true));
            } else if name.contains("Tilt") {
                println!("{name}: shift y {:?}", find_shift(&small, &g, false));
            } else if name.contains("Zoom") || name.starts_with("view") {
                println!("{name}: scale {:?}", find_scale(&big, &g));
            }
        }
    }
    #[test]
    fn measures_shift_and_zoom_from_pictures() {
        let s = scene(1600, 1000);
        let a = view(&s, 800.0, 500.0, 1200.0);
        // Camera turned right by 10 % of the view, and down by 8 % of its height.
        let b = view(&s, 800.0 + 120.0, 500.0, 1200.0);
        let c = view(&s, 800.0, 500.0 + 0.08 * 675.0, 1200.0);
        let ga = Gray::from_image(&a, 480);
        let sx = find_shift(&ga, &Gray::from_image(&b, 480), true).unwrap();
        assert!((sx - 0.10).abs() < 0.006, "pan shift {sx}");
        let sy = find_shift(&ga, &Gray::from_image(&c, 480), false).unwrap();
        assert!((sy - 0.08).abs() < 0.008, "tilt shift {sy}");
        // Zoomed in 2.5x and 4x around the centre.
        let big = Gray::from_image(&a, 960);
        for m in [2.5f32, 4.0] {
            let d = view(&s, 800.0, 500.0, 1200.0 / m);
            let got = find_scale(&big, &Gray::from_image(&d, 480)).unwrap();
            assert!((got / m - 1.0).abs() < 0.03, "zoom {m}: got {got}");
        }
    }

    #[test]
    fn lens_curve_and_box_targets() {
        // Measured points as calibration stores them (the side camera's), and the 30x end.
        let r = FrameRef {
            pan_tilt: Some((100, -50)),
            zoom: 0,
            pan_span: Some(800.0),
            tilt_span: Some(-450.0),
            zoom_curve: Some(vec![(0, 1.0), (3000, 1.39), (7000, 2.52), (11000, 4.28)]),
            full_zoom: Some(30.0),
            calibrated: true,
        };
        let m = Model::of(&r, false, false);
        assert!((m.mag(7000) - 2.52).abs() < 0.01 && (m.mag(16384) - 30.0).abs() < 0.1);
        assert!((m.mag(9000) - (2.52f32.ln() + 0.5 * (4.28f32.ln() - 2.52f32.ln())).exp()).abs() < 0.01);
        for want in [1.2f32, 2.0, 4.0, 10.0, 25.0] {
            assert!((m.mag(m.zoom_for_mag(want)) / want - 1.0).abs() < 0.01, "{want}");
        }
        // Uncalibrated: the estimate starts at 1x and ends at the lens's full zoom.
        let est = Model::of(&FrameRef { pan_tilt: Some((0, 0)), ..Default::default() }, false, false);
        assert!((est.mag(16384) - DEFAULT_FULL_ZOOM).abs() < 0.1 && est.mag(0) == 1.0);
        // A box in the right half, upper part, a quarter of the picture wide.
        let (pt, z) = target_for_box(&r, &m, (0.6, 0.2), (0.85, 0.4));
        assert_eq!(pt, Some((100 + (0.225 * 800.0f32).round() as i16, -50 + (-0.2f32 * -450.0).round() as i16)));
        let want = m.zoom_for_mag(4.0);
        assert_eq!(z, Some(want));
        assert!((m.mag(want) - 4.0).abs() < 0.05);
        // A click only re-centres.
        let (pt, z) = target_for_box(&r, &m, (0.7, 0.5), (0.705, 0.505));
        assert_eq!(pt, Some((100 + (0.2025f32 * 800.0).round() as i16, -50 + (0.0025f32 * -450.0).round() as i16)));
        assert_eq!(z, None);
        // The current-view box at the reference is the whole picture.
        let st = CamState { pan: Some(100), tilt: Some(-50), zoom: Some(0), ..Default::default() };
        let ((x0, y0), (x1, y1)) = current_box(&r, &m, &st).unwrap();
        assert!(x0.abs() < 1e-4 && y0.abs() < 1e-4 && (x1 - 1.0).abs() < 1e-4 && (y1 - 1.0).abs() < 1e-4);
    }
}
