//! Placement for a tray panel in the logical coordinate space of its own display.
use crate::tray::Anchor;
use gpui_kit::{App, Bounds, Pixels, WindowBounds, WindowKind, WindowOptions, point, px, size};

const WIDTH: f32 = 408.;
const HEIGHT: f32 = 322.;
const GAP: f32 = 8.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Edge {
    Left,
    Right,
    Top,
    Bottom,
}

fn center(icon: Anchor) -> (i32, i32) {
    (
        icon.x.saturating_add(icon.width / 2),
        icon.y.saturating_add(icon.height / 2),
    )
}

/// A notification icon can live inside Explorer's overflow panel. Prefer the
/// actual taskbar edge even when the icon is inside the work area.
fn placement(
    screen: Bounds<Pixels>,
    work: Bounds<Pixels>,
    anchor: Option<Anchor>,
    scale: f32,
) -> Bounds<Pixels> {
    let l = work.left().as_f32();
    let t = work.top().as_f32();
    let r = work.right().as_f32();
    let b = work.bottom().as_f32();
    let at = anchor.map(|icon| {
        let (x, y) = center(icon);
        (x as f32 / scale, y as f32 / scale)
    });
    let (x, y) = at.unwrap_or((r, b));
    let sides = [
        (Edge::Bottom, screen.bottom().as_f32() - b, (b - y).abs()),
        (Edge::Top, t - screen.top().as_f32(), (t - y).abs()),
        (Edge::Right, screen.right().as_f32() - r, (r - x).abs()),
        (Edge::Left, l - screen.left().as_f32(), (l - x).abs()),
    ];
    let edge = sides
        .iter()
        .filter(|(_, inset, _)| *inset > 0.5)
        .min_by(|a, b| a.2.total_cmp(&b.2))
        .or_else(|| sides.iter().min_by(|a, b| a.2.total_cmp(&b.2)))
        .map_or(Edge::Bottom, |side| side.0);
    let gap = GAP.min((r - l).min(b - t) * 0.1).max(0.);
    let (l, t, r, b) = (l + gap, t + gap, r - gap, b - gap);
    let w = WIDTH.min(r - l).max(1.);
    let h = HEIGHT.min(b - t).max(1.);
    let (left, top) = match edge {
        Edge::Top => (x - w / 2., t),
        Edge::Bottom => (x - w / 2., b - h),
        Edge::Right => (r - w, y - h / 2.),
        Edge::Left => (l, y - h / 2.),
    };
    Bounds::new(
        point(
            px(left.clamp(l, (r - w).max(l))),
            px(top.clamp(t, (b - h).max(t))),
        ),
        size(px(w), px(h)),
    )
}

#[cfg(windows)]
fn at_icon(cx: &App, anchor: Anchor) -> Option<(gpui_kit::DisplayId, Bounds<Pixels>)> {
    let (x, y) = center(anchor);
    let monitor = display_info::DisplayInfo::from_point(x, y).ok()?;
    let id = gpui_kit::DisplayId::new(monitor.raw_handle.0 as usize as u64);
    let display = cx.find_display(id)?;
    let screen = display.bounds();
    // GPUI divides the monitor's absolute origin and dimensions by its own DPI.
    // Derive the exact factor used by GPUI, including on negative-origin displays.
    let scale = monitor.width as f32 / screen.size.width.as_f32();
    if !scale.is_finite() || scale <= 0. {
        return None;
    }
    Some((
        id,
        placement(screen, display.visible_bounds(), Some(anchor), scale),
    ))
}

pub fn options(cx: &App, anchor: Option<Anchor>) -> WindowOptions {
    #[cfg(windows)]
    let monitor = anchor.and_then(|icon| at_icon(cx, icon));
    #[cfg(not(windows))]
    let monitor: Option<(gpui_kit::DisplayId, Bounds<Pixels>)> = {
        let _ = anchor;
        None
    };
    let (display_id, bounds) = monitor
        .or_else(|| {
            let display = cx.primary_display()?;
            Some((
                display.id(),
                placement(display.bounds(), display.visible_bounds(), None, 1.),
            ))
        })
        .map(|(id, b)| (Some(id), b))
        .unwrap_or_else(|| {
            (
                None,
                Bounds::centered(None, size(px(WIDTH), px(HEIGHT)), cx),
            )
        });
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        display_id,
        titlebar: None,
        kind: WindowKind::PopUp,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        app_id: Some("io.github.securitytrip.birchhub".into()),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }
    fn icon(x: i32, y: i32) -> Option<Anchor> {
        Some(Anchor {
            x,
            y,
            width: 20,
            height: 20,
        })
    }
    #[test]
    fn bottom_and_overflow_clamp_to_right_corner() {
        let work = rect(0., 0., 1920., 1032.);
        let screen = rect(0., 0., 1920., 1080.);
        for pos in [icon(1840, 1044), icon(1801, 903), None] {
            assert_eq!(
                placement(screen, work, pos, 1.),
                rect(1504., 702., WIDTH, HEIGHT)
            );
        }
    }
    #[test]
    fn aligns_to_left_right_and_top_bars() {
        let screen = rect(0., 0., 1200., 800.);
        assert_eq!(
            placement(screen, rect(0., 42., 1200., 758.), icon(590, 10), 1.).origin,
            point(px(396.), px(50.))
        );
        assert_eq!(
            placement(screen, rect(45., 0., 1155., 800.), icon(12, 760), 1.).origin,
            point(px(53.), px(470.))
        );
        assert_eq!(
            placement(screen, rect(0., 0., 1155., 800.), icon(1170, 12), 1.).origin,
            point(px(739.), px(8.))
        );
    }
    #[test]
    fn scaled_negative_monitor_and_auto_hide() {
        let work = rect(-1280., -220., 1280., 720.);
        assert_eq!(
            placement(work, work, icon(-970, 737), 1.5),
            rect(-844., 170., WIDTH, HEIGHT)
        );
    }
    #[test]
    fn small_workspace_always_fits() {
        let work = rect(0., 0., 340., 280.);
        assert_eq!(placement(work, work, None, 1.), rect(8., 8., 324., 264.));
    }
}
