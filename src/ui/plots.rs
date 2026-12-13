use eframe::egui::{RichText, Ui};
use egui_plot::{HLine, Line, LineStyle, Plot, PlotResponse};

use crate::{
    domain::{diff::Threshold, stats::SecondWindow, time::Rate},
    jobs::{ExportMode, Measurements, ReadyAnalysis},
};

use super::{export, queue::Entry, theme};

pub(super) fn time(seconds: f64) -> String {
    let ms = (seconds.abs() * 1000.0).round() as u64;
    let sign = if seconds < 0.0 { "−" } else { "" };
    format!(
        "{sign}{:02}:{:02}:{:02},{:03}",
        ms / 3_600_000,
        ms / 60_000 % 60,
        ms / 1000 % 60,
        ms % 1000
    )
}

pub(super) fn rate_value(rate: Rate) -> f64 {
    let (n, d) = rate.parts();
    n as f64 / d as f64
}

pub(super) fn charts(ui: &mut Ui, row: &Entry, ready: &ReadyAnalysis, stream: Option<Rate>) {
    let Some(metrics) = &ready.metrics else {
        return;
    };
    let target = export::preview_key(row).and_then(|(_, mode)| match mode {
        ExportMode::Cfr(rate) => Some(rate_value(rate)),
        _ => None,
    });
    let group = ui.scope_id().with(("zeitachse", row.id.0));
    let duration = metrics.duration_seconds;
    let mut reset = false;
    let mut zoom = 1.0;
    ui.horizontal_wrapped(|ui| {
        ui.heading("Bildwechsel pro Sekunde");
        if ui
            .button("−")
            .on_hover_text("Zeitachse verkleinern")
            .clicked()
        {
            zoom = 1.5;
        }
        if ui
            .button("+")
            .on_hover_text("Zeitachse vergrößern")
            .clicked()
        {
            zoom = 2.0 / 3.0;
        }
        reset = ui.button("Ansicht zurücksetzen").clicked();
    });
    let reset_pending = ui
        .ctx()
        .data_mut(|data| data.remove_temp::<bool>(group))
        .unwrap_or(false);
    let common = |name| {
        let plot = Plot::new((row.id.0, name))
            .height(136.0)
            .default_x_bounds(0.0, duration.max(0.001))
            .link_axis(group, [true, false])
            .link_cursor(group, [true, false])
            .allow_drag([true, false])
            .allow_zoom([true, false])
            .allow_scroll(false)
            .allow_axis_zoom_drag([true, false])
            .allow_boxed_zoom(false)
            .allow_double_click_reset(false)
            .show_y(false)
            .y_axis_min_width(44.0)
            .y_grid_spacer(egui_plot::log_grid_spacer(4))
            .include_y(0.0)
            .x_axis_formatter(|mark, _| time(mark.value))
            .y_axis_formatter(|mark, _| theme::decimal(mark.value, 1));
        if reset || reset_pending {
            plot.reset()
        } else {
            plot
        }
    };
    let pixels = (ui.available_width() * ui.ctx().pixels_per_point())
        .ceil()
        .max(1.0) as usize;
    let step = common("fps").show(ui, |plot| {
        let bounds = plot.plot_bounds();
        let (mut left, mut right) = (bounds.min()[0], bounds.max()[0]);
        if zoom != 1.0 && left.is_finite() && right.is_finite() {
            let center = f64::midpoint(left, right);
            let half = ((right - left) * zoom / 2.0).clamp(0.0005, duration.max(0.001) * 4.0);
            left = center - half;
            right = center + half;
            plot.set_plot_bounds_x(left..=right);
            plot.ctx().request_repaint();
        }
        let data = fps(&metrics.windows, duration, left, right, pixels);
        plot.line(
            Line::new("Fenster-FPS", data)
                .color(theme::ACCENT)
                .width(2.0)
                .allow_hover(false),
        );
        if let Some(stream) = stream {
            plot.hline(
                HLine::new("Stream Ø", rate_value(stream))
                    .color(theme::REF)
                    .style(LineStyle::Dashed { length: 7.0 })
                    .allow_hover(false),
            );
        }
        if let Some(target) = target {
            plot.hline(
                HLine::new("CFR-Ziel", target)
                    .color(theme::TEXT)
                    .style(LineStyle::Dotted { spacing: 5.0 })
                    .allow_hover(false),
            );
        }
    });
    ui.horizontal_wrapped(|ui| {
        if let Some(stream) = stream {
            ui.label(
                RichText::new(format!(
                    "Stream-Referenz · {} fps",
                    theme::decimal(rate_value(stream), 2)
                ))
                .color(theme::REF),
            );
        }
        if let Some(target) = target {
            ui.label(format!("CFR-Ziel · {} fps", theme::decimal(target, 3)));
        }
        let number = |n: Option<usize>| n.map_or("—".into(), |n| n.to_string());
        let dominant = match &metrics.dominant {
            crate::domain::stats::Dominant::Unique(n) => n.to_string(),
            crate::domain::stats::Dominant::Tie(modes) => modes
                .iter()
                .map(usize::to_string)
                .collect::<Vec<_>>()
                .join(" / "),
            crate::domain::stats::Dominant::None => "—".into(),
        };
        ui.label(format!(
            "Min {} · Modus {} · Max {}",
            number(metrics.min_fps),
            dominant,
            number(metrics.max_fps)
        ));
    });

    ui.heading("Bilddifferenz · MAD");
    let threshold = row.threshold as f64 / 100.0;
    let difference = common("mad").show(ui, |plot| {
        let bounds = plot.plot_bounds();
        let data = mad(
            &ready.measurements,
            bounds.min()[0],
            bounds.max()[0],
            pixels,
        );
        plot.line(
            Line::new("MAD", data)
                .color(theme::REF)
                .width(1.5)
                .allow_hover(false),
        );
        plot.hline(
            HLine::new("Schwelle", threshold)
                .color(theme::WARN)
                .style(LineStyle::Dashed { length: 7.0 })
                .allow_hover(false),
        );
    });
    ui.label(
        RichText::new(format!(
            "Schwelle · {} Graustufen pro Pixel",
            theme::decimal(threshold, 2)
        ))
        .color(theme::WARN),
    );
    if step.response.double_clicked() || difference.response.double_clicked() {
        ui.ctx().data_mut(|data| data.insert_temp(group, true));
        ui.ctx().request_repaint();
    }
    let threshold = Threshold::from_hundredths(row.threshold);
    hover(step, ready, threshold);
    hover(difference, ready, threshold);
}

fn hover(plot: PlotResponse<()>, ready: &ReadyAnalysis, threshold: Threshold) {
    if !plot.response.hovered() {
        return;
    }
    let Some(position) = plot.response.hover_pos() else {
        return;
    };
    let x = plot.transform.value_from_position(position).x;
    let Some(metrics) = &ready.metrics else {
        return;
    };
    if !(0.0..metrics.duration_seconds).contains(&x) {
        return;
    }
    let points = &ready.measurements.points;
    let index = points
        .partition_point(|point| point.seconds <= x)
        .saturating_sub(1);
    let Some(point) = points.get(index) else {
        return;
    };
    let decision = if ready.measurements.keeps(index, threshold) == Some(true) {
        "Bild behalten"
    } else {
        "Duplikat"
    };
    let fps = metrics
        .windows
        .get(x as usize)
        .map(|w| w.fps)
        .unwrap_or_default();
    plot.response.on_hover_ui(|ui| {
        ui.monospace(format!("Zeit        {}", time(x)));
        ui.monospace(format!("Fenster-FPS {}", theme::decimal(fps, 2)));
        ui.monospace(format!("Frame-PTS   {} Ticks", point.pts.pts()));
        ui.monospace(format!(
            "MAD         {}",
            point
                .mad
                .map_or("—".into(), |value| theme::decimal(value, 3))
        ));
        ui.label(decision);
    });
}

fn visible(left: f64, right: f64, last: f64) -> (f64, f64) {
    if left.is_finite() && right.is_finite() && left < right {
        (left, right)
    } else {
        (0.0, last)
    }
}

fn mad(data: &Measurements, left: f64, right: f64, pixels: usize) -> Vec<[f64; 2]> {
    let points = &data.points;
    let (left, right) = visible(left, right, points.last().map_or(1.0, |p| p.seconds));
    let mut index = points.partition_point(|point| point.seconds < left);
    let mut result = Vec::new();
    let mut push = |index: usize| {
        let point = points[index];
        if let Some(value) = point.mad {
            result.push([point.seconds, value]);
        }
    };
    if index > 0 {
        push(index - 1);
    }
    for column in 1..=pixels {
        let edge = left + (right - left) * column as f64 / pixels as f64;
        let end = index + points[index..].partition_point(|point| point.seconds <= edge);
        if let Some((min, max)) = data.mad_extrema(index..end) {
            push(min.min(max));
            if min != max {
                push(min.max(max));
            }
        }
        index = end;
    }
    if index < points.len() {
        push(index);
    }
    result
}

fn fps(
    windows: &[SecondWindow],
    duration: f64,
    left: f64,
    right: f64,
    pixels: usize,
) -> Vec<[f64; 2]> {
    let (left, right) = visible(left, right, duration);
    let first = (left.floor() as usize).min(windows.len());
    let last = (right.ceil() as usize).min(windows.len());
    let mut result = Vec::new();
    if first >= last {
        return result;
    }
    let mut start = first;
    let width = (right - left) / pixels as f64;
    let mut emit = |i: usize| {
        if let Some(&[_, previous]) = result.last() {
            result.push([i as f64, previous]);
        }
        result.push([i as f64, windows[i].fps]);
    };
    emit(first);
    for column in 1..=pixels {
        let end = ((left + column as f64 * width).ceil() as usize).min(last);
        if end <= start {
            continue;
        }
        let mut min = start;
        let mut max = start;
        for i in start + 1..end {
            if windows[i].fps < windows[min].fps {
                min = i;
            }
            if windows[i].fps > windows[max].fps {
                max = i;
            }
        }
        emit(min.min(max));
        if min != max {
            emit(min.max(max));
        }
        start = end;
    }
    emit(last - 1);
    result.push([(last as f64).min(duration), windows[last - 1].fps]);
    result
}
