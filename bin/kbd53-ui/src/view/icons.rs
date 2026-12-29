//! Small line icons on a 20-point grid, independent of OS symbol fonts.
use eframe::egui::{
    self, vec2, Color32, Painter, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui,
};

#[derive(Clone, Copy)]
pub(super) enum Icon {
    Arrows,
    Keyboard,
    Book,
    Apps,
    Sliders,
    Globe,
    Play,
    Pause,
    ArrowRight,
    Down,
    Next,
    Undo,
    Letter,
    Check,
    Close,
}

pub(super) fn icon(ui: &mut Ui, shape: Icon, size: f32, ink: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    shape.draw(ui.painter(), rect.center(), size, ink);
}

impl Icon {
    pub(super) fn draw(self, painter: &Painter, center: Pos2, size: f32, ink: Color32) {
        let scale = size / 20.;
        let p = |x: f32, y: f32| center + vec2(x - 10., y - 10.) * scale;
        let pen = Stroke::new((1.65 * scale).max(1.35), ink);
        let path = |points: &[(f32, f32)]| {
            painter.add(Shape::line(
                points.iter().map(|&(x, y)| p(x, y)).collect(),
                pen,
            ));
        };
        let outline = |x, y, w, h, r| {
            painter.rect_stroke(
                Rect::from_min_size(p(x, y), vec2(w, h) * scale),
                r,
                pen,
                StrokeKind::Middle,
            );
        };
        match self {
            Self::Arrows => {
                path(&[(3., 6.), (17., 6.), (13.5, 2.5)]);
                path(&[(17., 6.), (13.5, 9.5)]);
                path(&[(17., 14.), (3., 14.), (6.5, 10.5)]);
                path(&[(3., 14.), (6.5, 17.5)]);
            }
            Self::Keyboard => {
                outline(1.5, 3.8, 17., 12.4, 2.5);
                for i in 0..5 {
                    for j in 0..2 {
                        painter.circle_filled(
                            p(4.4 + 2.8 * i as f32, 7. + 2.8 * j as f32),
                            0.83 * scale,
                            ink,
                        );
                    }
                }
                path(&[(6., 13.), (14., 13.)]);
            }
            Self::Book => {
                path(&[(5., 2.5), (16., 2.5), (16., 13.5), (5.5, 13.5)]);
                path(&[(16., 17.5), (5., 17.5)]);
                path(&[(3., 15.5), (3., 4.5), (3.4, 3.3), (4., 2.7), (5., 2.5)]);
                path(&[
                    (5.5, 13.5),
                    (4., 13.8),
                    (3., 15.),
                    (3., 16.),
                    (3.6, 17.),
                    (5., 17.5),
                ]);
                path(&[(15., 14.), (15., 17.)]);
                path(&[(7., 6.5), (12., 6.5)]);
            }
            Self::Apps => {
                for x in [2.4, 11.5] {
                    for y in [2.4, 11.5] {
                        outline(x, y, 6.1, 6.1, 1.5);
                    }
                }
            }
            Self::Sliders => {
                for (y, x) in [(5., 7.), (14.5, 13.)] {
                    path(&[(2., y), (x - 2.6, y)]);
                    path(&[(x + 2.6, y), (18., y)]);
                    painter.circle_stroke(p(x, y), 2.45 * scale, pen);
                }
            }
            Self::Globe => {
                painter.circle_stroke(center, 8. * scale, pen);
                painter.add(egui::epaint::EllipseShape::stroke(
                    center,
                    vec2(3.4, 8.) * scale,
                    pen,
                ));
                path(&[(2., 10.), (18., 10.)]);
            }
            Self::Play => {
                painter.add(Shape::convex_polygon(
                    vec![p(5., 3.), p(17., 10.), p(5., 17.)],
                    ink,
                    Stroke::new(1.25, ink),
                ));
            }
            Self::Pause => {
                for x in [6.8, 13.2] {
                    painter.rect_filled(
                        Rect::from_center_size(p(x, 10.), vec2(3.5, 13.) * scale),
                        1.2,
                        ink,
                    );
                }
            }
            Self::ArrowRight => {
                path(&[(2.5, 10.), (17., 10.)]);
                path(&[(11., 4.), (17., 10.), (11., 16.)]);
            }
            Self::Next => path(&[(7., 4.), (13., 10.), (7., 16.)]),
            Self::Down => path(&[(4., 7.), (10., 13.), (16., 7.)]),
            Self::Undo => {
                path(&[(7.5, 2.8), (3., 7.3), (7.5, 11.8)]);
                path(&[
                    (3., 7.3),
                    (12., 7.3),
                    (14., 7.6),
                    (15.6, 8.5),
                    (16.7, 10.),
                    (17., 12.),
                    (16.7, 14.),
                    (15.6, 15.5),
                    (14., 16.4),
                    (12., 16.7),
                    (6., 16.7),
                ]);
            }
            Self::Letter => {
                path(&[(1., 16.), (5.5, 4.), (10., 16.)]);
                path(&[(2.5, 12.), (8.5, 12.)]);
                path(&[
                    (12.6, 8.6),
                    (14., 8.),
                    (16., 8.),
                    (17.5, 9.),
                    (18., 10.4),
                    (18., 16.),
                ]);
                path(&[
                    (18., 11.3),
                    (15.5, 11.3),
                    (13., 12.),
                    (12., 13.4),
                    (12.3, 15.),
                    (13.5, 16.),
                    (15.5, 16.),
                    (18., 14.6),
                ]);
            }
            Self::Check => path(&[(2.5, 10.), (8., 15.), (17.5, 5.)]),
            Self::Close => {
                path(&[(5., 5.), (15., 15.)]);
                path(&[(5., 15.), (15., 5.)]);
            }
        }
    }
}
