//! A pair of physical key legends for the verified example. Draw directly
//! in points so that the outlines and the type stay sharp on HiDPI screens.
use super::super::{heading_font, rgb, themed, Icon};
use eframe::egui::{
    emath::Rot2, epaint::TextShape, vec2, Color32, Mesh, Painter, Pos2, Rect, Shape, Stroke, Ui,
    Vec2,
};

fn outline(rect: Rect, radius: f32, tilt: Rot2) -> Vec<Pos2> {
    let c = rect.center();
    let inner = rect.shrink(radius);
    let mut points = Vec::with_capacity(28);
    for (i, corner) in [
        inner.right_bottom(),
        inner.left_bottom(),
        inner.left_top(),
        inner.right_top(),
    ]
    .into_iter()
    .enumerate()
    {
        for j in 0..=6 {
            let angle = std::f32::consts::FRAC_PI_2 * (i as f32 + j as f32 / 6.);
            points.push(c + tilt * (corner - c + Vec2::angled(angle) * radius));
        }
    }
    points
}

fn wash(points: Vec<Pos2>, colors: (Color32, Color32), value: impl Fn(Pos2) -> f32) -> Shape {
    let mut mesh = Mesh::default();
    for (i, point) in points.into_iter().enumerate() {
        mesh.colored_vertex(
            point,
            colors.0.lerp_to_gamma(colors.1, value(point).clamp(0., 1.)),
        );
        if i >= 2 {
            mesh.add_triangle(0, i as u32 - 1, i as u32);
        }
    }
    Shape::mesh(mesh)
}

pub(in crate::view) fn gradient(ui: &Ui) -> (Color32, Color32) {
    (
        themed(ui, 0x222c42, 0xeaf0ff),
        themed(ui, 0x293d68, 0xd7e6ff),
    )
}

pub(super) fn surface(ui: &Ui, rect: Rect, enabled: bool) -> Shape {
    if !enabled {
        return Shape::rect_filled(rect, 15, themed(ui, 0x242936, 0xe9edf5));
    }
    wash(outline(rect, 15., Rot2::IDENTITY), gradient(ui), |p| {
        (p.x - rect.left()) / rect.width()
    })
}

fn key(painter: &Painter, center: Pos2, angle: f32, label: Option<char>, front: bool, press: f32) {
    let tilt = Rot2::from_angle(angle);
    let center = center + vec2(0., press * 3.);
    let face = Rect::from_center_size(center, Vec2::splat(43.));
    let radius = 11.;
    let shadow_color = Color32::from_rgba_unmultiplied(14, 32, 89, 10);
    for spread in [0., 2., 4., 6., 8.] {
        let shadow = face.expand(spread).translate(vec2(0., 9.));
        painter.add(Shape::convex_polygon(
            outline(shadow, radius + spread, tilt),
            shadow_color,
            Stroke::NONE,
        ));
    }
    let (base, top, bottom, ink) = if front {
        let tint = |normal, active| rgb(normal).lerp_to_gamma(rgb(active), press);
        (
            tint(0x2347b0, 0x066151),
            tint(0x5287fb, 0x149775),
            tint(0x315de5, 0x087762),
            Color32::WHITE,
        )
    } else {
        (rgb(0x9bacd1), Color32::WHITE, rgb(0xdee7fc), rgb(0x3c517d))
    };
    let depth = vec2(0., 3. - press * 1.5);
    let side = face.expand2(depth).translate(tilt * depth);
    painter.add(Shape::convex_polygon(
        outline(side, radius, tilt),
        base,
        Stroke::NONE,
    ));
    let points = outline(face, radius, tilt);
    painter.add(wash(points.clone(), (top, bottom), |p| {
        (p.y - face.top()) / face.height()
    }));
    painter.add(Shape::closed_line(
        points,
        Stroke::new(1., Color32::from_white_alpha(120)),
    ));
    if let Some(ch) = label {
        let text = painter.layout_no_wrap(ch.to_uppercase().collect(), heading_font(24.), ink);
        let origin = center - tilt * (text.size() / 2.);
        painter.add(TextShape::new(origin, text, ink).with_angle(angle));
    } else {
        let symbol = if front { Icon::Arrows } else { Icon::Keyboard };
        symbol.draw(painter, center, 24., ink);
    }
}

/// Highlight one physical position whose character differs between layouts.
pub(super) fn draw(
    ui: &Ui,
    bounds: Rect,
    pair: Option<(&str, &str)>,
    enabled: bool,
    confirmed: bool,
) {
    let center = bounds.center();
    let mut painter = ui.painter().clone();
    if !enabled {
        painter.set_fade_to_color(Some(ui.visuals().window_fill));
    }
    let p = &painter;
    let press = ui
        .ctx()
        .animate_bool(ui.id().with("example-key"), confirmed);
    let dot = themed(ui, 0x90b3fe, 0x5b80d0);
    for i in -7i32..=7 {
        for j in -2i32..=2 {
            let weight = 1. - i.abs() as f32 / 9. - j.abs() as f32 / 7.;
            if weight > 0. {
                p.circle_filled(
                    center + vec2(i as f32 * 11., j as f32 * 11.),
                    1.1,
                    dot.gamma_multiply(weight * 0.52),
                );
            }
        }
    }
    let letters = pair.and_then(|(a, b)| a.chars().zip(b.chars()).find(|(a, b)| a != b));
    key(
        p,
        center - vec2(20., 6.),
        -0.18,
        letters.map(|(a, _)| a),
        false,
        0.,
    );
    key(
        p,
        center + vec2(20., 1.),
        0.15,
        letters.map(|(_, b)| b),
        true,
        press,
    );
}
