//! Rendering is Rust too; JavaScript only wires DOM, browser I/O, and events.
use wasm_bindgen::{prelude::*, JsCast};
use web_sys::{CanvasRenderingContext2d as Context, HtmlCanvasElement};

fn context(canvas: &HtmlCanvasElement) -> Result<Context, JsValue> {
    Ok(canvas
        .get_context("2d")?
        .ok_or_else(|| JsValue::from_str("Canvas 2D недоступен"))?
        .dyn_into()?)
}

fn background(c: &Context, width: f64, height: f64) {
    c.set_fill_style_str("#0e1925");
    c.fill_rect(0.0, 0.0, width, height);
    c.set_font("13px monospace");
    c.set_line_width(1.0);
}

#[wasm_bindgen]
pub fn draw_trace(
    canvas: &HtmlCanvasElement,
    envelope: &[u16],
    auto_scale: bool,
) -> Result<(), JsValue> {
    let c = context(canvas)?;
    let (w, h) = (canvas.width() as f64, canvas.height() as f64);
    background(&c, w, h);
    if envelope.len() < 2 {
        return Ok(());
    }
    let min = *envelope.iter().min().unwrap() as f64;
    let max = *envelope.iter().max().unwrap() as f64;
    let padding = ((max - min) * 0.2).max(2.0);
    let (low, high) = if auto_scale {
        ((min - padding).max(0.0), (max + padding).min(4095.0))
    } else {
        (0.0, 4095.0)
    };
    let left = 62.0;
    let right = (w - 15.0).max(left + 1.0);
    let y = |v: f64| 15.0 + (high - v) / (high - low).max(1.0) * (h - 40.0);
    c.set_stroke_style_str("#243647");
    c.set_fill_style_str("#93a9bb");
    for i in 0..=4 {
        let value = low + (high - low) * i as f64 / 4.0;
        let yy = y(value);
        c.begin_path();
        c.move_to(left, yy);
        c.line_to(right, yy);
        c.stroke();
        c.fill_text(&format!("{value:.0}"), 8.0, yy + 4.0)?;
    }
    c.set_stroke_style_str("#57dec0");
    c.begin_path();
    let columns = envelope.len() / 2;
    for (i, pair) in envelope.chunks_exact(2).enumerate() {
        let x = left + i as f64 / columns.saturating_sub(1).max(1) as f64 * (right - left);
        c.move_to(x, y(pair[0] as f64));
        c.line_to(x, y(pair[1] as f64) + 1.0);
    }
    c.stroke();
    c.fill_text("старые отсчёты → новые", left, h - 5.0)?;
    Ok(())
}

#[wasm_bindgen]
pub fn draw_histogram(canvas: &HtmlCanvasElement, bins: &[u32]) -> Result<(), JsValue> {
    let c = context(canvas)?;
    let (w, h) = (canvas.width() as f64, canvas.height() as f64);
    background(&c, w, h);
    let Some(first) = bins.iter().position(|&n| n > 0) else {
        return Ok(());
    };
    let last = bins.iter().rposition(|&n| n > 0).unwrap();
    let first = first.saturating_sub(2);
    let last = (last + 2).min(bins.len() - 1);
    let peak = *bins[first..=last].iter().max().unwrap() as f64;
    let width = (w - 70.0) / (last - first + 1) as f64;
    c.set_fill_style_str("#68a8ff");
    for (i, &count) in bins[first..=last].iter().enumerate() {
        let height = count as f64 / peak * (h - 50.0);
        c.fill_rect(
            50.0 + i as f64 * width,
            h - 30.0 - height,
            width.max(1.0),
            height,
        );
    }
    c.set_fill_style_str("#93a9bb");
    c.fill_text(&format!("{first}"), 50.0, h - 8.0)?;
    c.fill_text(&format!("{last} код АЦП"), (w - 125.0).max(50.0), h - 8.0)?;
    Ok(())
}
