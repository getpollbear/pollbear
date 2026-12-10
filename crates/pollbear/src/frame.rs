//! The card's rounded edge and its shadow on Windows, as pixels.
//!
//! Windows rounds and shadows a window by itself only on some versions, and
//! only when it has a GPU to do it with. A window can be cut to a rounded
//! shape anywhere, but the cut has jagged corners. So the card's own window
//! is cut to a plain rounded shape a little inside the card's edge, and a
//! second window around it draws what is left: the smooth corners, the
//! hairline edge and a soft shadow. This module makes that second window's
//! picture. It knows nothing about Windows, so it can be tested anywhere.

/// The colours a frame is drawn in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Look {
    /// The card's own colour: red, green, blue.
    pub background: [u8; 3],
    /// Its hairline edge.
    pub border: [u8; 3],
    /// How dark the shadow is where it meets the card, 0 to 1.
    pub shadow: f64,
}

/// The sizes of a frame, in pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Shape {
    /// The card.
    pub width: i32,
    pub height: i32,
    /// The radius of its corners.
    pub radius: f64,
    /// The width of its hairline edge.
    pub border: i32,
    /// How far the shadow reaches.
    pub blur: f64,
    /// How far the shadow sits below the card.
    pub drop: f64,
}

/// How far a shadow reaches and how far it drops, at a scale of one.
const BLUR: f64 = 12.0;
const DROP: f64 = 3.0;

impl Shape {
    /// The frame for a card of `width` by `height` pixels whose corners have
    /// a radius of `radius` at a scale of one, on a screen at `scale`.
    pub fn of_card(width: i32, height: i32, radius: f64, scale: f64) -> Self {
        let scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        Self {
            width: width.max(1),
            height: height.max(1),
            radius: radius * scale,
            border: scale.round().max(1.0) as i32,
            blur: BLUR * scale,
            drop: DROP * scale,
        }
    }

    /// How far the picture reaches beyond the card, on every side.
    pub fn margin(&self) -> i32 {
        (self.blur + self.drop).ceil() as i32 + 1
    }

    /// How far inside the card's edge the card's own window starts: clear
    /// of the hairline, with a pixel to spare for the jagged cut.
    pub fn inset(&self) -> i32 {
        self.border + 1
    }

    /// Past this far inside the card's edge the picture is see-through: the
    /// card's own window is certain to cover it.
    fn hole(&self) -> f64 {
        f64::from(self.inset()) + 3.0
    }
}

/// A picture of a frame.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Frame {
    pub width: i32,
    pub height: i32,
    /// The card starts this far in from the picture's left and top.
    pub margin: i32,
    /// Four bytes a pixel, rows from the top: blue, green, red, alpha, with
    /// the colours already multiplied by the alpha, which is what a layered
    /// window on Windows takes.
    pub pixels: Vec<u8>,
}

/// How far the middle of a pixel is from the edge of a rounded rectangle
/// that starts at the origin. Negative inside it.
fn distance(x: f64, y: f64, width: f64, height: f64, radius: f64) -> f64 {
    let radius = radius.min(width / 2.0).min(height / 2.0).max(0.0);
    let from_corner_x = (x - width / 2.0).abs() - (width / 2.0 - radius);
    let from_corner_y = (y - height / 2.0).abs() - (height / 2.0 - radius);
    let outside = from_corner_x.max(0.0).hypot(from_corner_y.max(0.0));
    let inside = from_corner_x.max(from_corner_y).min(0.0);
    outside + inside - radius
}

/// How much of a pixel a shape covers, given how far the pixel's middle is
/// from the shape's edge.
fn coverage(distance: f64) -> f64 {
    (0.5 - distance).clamp(0.0, 1.0)
}

/// Draw the frame for `shape` in the colours of `look`.
pub(crate) fn render(shape: &Shape, look: &Look) -> Frame {
    let margin = shape.margin();
    let (width, height) = (shape.width + 2 * margin, shape.height + 2 * margin);
    let (card_w, card_h) = (f64::from(shape.width), f64::from(shape.height));
    let border = f64::from(shape.border);
    let blur = shape.blur.max(1.0);
    let mut pixels = vec![0u8; width as usize * height as usize * 4];

    for (index, pixel) in pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        // The middle of this pixel, measured from the card's corner.
        let x = (index % width as usize) as f64 + 0.5 - f64::from(margin);
        let y = (index / width as usize) as f64 + 0.5 - f64::from(margin);

        let edge = distance(x, y, card_w, card_h, shape.radius);
        if edge <= -shape.hole() {
            // The card's own window is here.
            continue;
        }

        // The card, and how much of this pixel is its hairline.
        let card = coverage(edge);
        let within = coverage(edge + border);
        let hairline = if card > 0.0 {
            ((card - within) / card).clamp(0.0, 1.0)
        } else {
            0.0
        };

        // The shadow is the card's shape, a little lower, fading with
        // distance. It is black, so it adds darkness and no colour.
        let fall = distance(x, y - shape.drop, card_w, card_h, shape.radius);
        let shadow = look.shadow.clamp(0.0, 1.0) * (1.0 - (fall / blur).clamp(0.0, 1.0)).powi(2);

        let alpha = card + shadow * (1.0 - card);
        let channel = |background: u8, border: u8| {
            let colour = f64::from(background) * (1.0 - hairline) + f64::from(border) * hairline;
            (colour * card).round().min(alpha * 255.0) as u8
        };
        pixel[0] = channel(look.background[2], look.border[2]);
        pixel[1] = channel(look.background[1], look.border[1]);
        pixel[2] = channel(look.background[0], look.border[0]);
        pixel[3] = (alpha * 255.0).round() as u8;
    }

    Frame {
        width,
        height,
        margin,
        pixels,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIGHT: Look = Look {
        background: [255, 255, 255],
        border: [219, 219, 219],
        shadow: 0.2,
    };

    fn card() -> Shape {
        Shape::of_card(300, 116, 12.0, 1.0)
    }

    /// Blue, green, red and alpha at a point measured from the card's
    /// top-left corner.
    fn at(frame: &Frame, x: i32, y: i32) -> [u8; 4] {
        let index = ((y + frame.margin) * frame.width + (x + frame.margin)) as usize * 4;
        frame.pixels[index..index + 4].try_into().unwrap()
    }

    #[test]
    fn the_picture_reaches_past_the_card_on_every_side() {
        let shape = card();
        let frame = render(&shape, &LIGHT);
        assert_eq!(shape.margin(), 16);
        assert_eq!((frame.width, frame.height), (300 + 32, 116 + 32));
        assert_eq!(frame.pixels.len(), (332 * 148 * 4) as usize);
    }

    #[test]
    fn it_is_see_through_where_the_card_itself_is() {
        let frame = render(&card(), &LIGHT);
        assert_eq!(at(&frame, 150, 58), [0, 0, 0, 0]);
        // Well inside the edge, and inside a corner.
        assert_eq!(at(&frame, 8, 58), [0, 0, 0, 0]);
        assert_eq!(at(&frame, 12, 12), [0, 0, 0, 0]);
    }

    #[test]
    fn it_fills_the_strip_the_card_leaves_inside_its_edge() {
        let shape = card();
        let frame = render(&shape, &LIGHT);
        // The outermost pixel of each side is the hairline.
        for (x, y) in [(0, 58), (299, 58), (150, 0), (150, 115)] {
            assert_eq!(at(&frame, x, y), [219, 219, 219, 255], "at {x},{y}");
        }
        // From there to where the card's own window starts, and a little
        // under it, is the card's colour: no gap for the host to show in.
        for depth in 1..=shape.inset() + 2 {
            assert_eq!(
                at(&frame, depth, 58),
                [255, 255, 255, 255],
                "{depth} in from the left"
            );
            assert_eq!(
                at(&frame, 150, 115 - depth),
                [255, 255, 255, 255],
                "{depth} up from the bottom"
            );
        }
    }

    #[test]
    fn the_corners_are_smooth() {
        let frame = render(&card(), &LIGHT);
        // The corner of the card's box is outside its rounded shape: no
        // card there, only a little shadow.
        let corner = at(&frame, 0, 0);
        assert_eq!(corner[..3], [0, 0, 0]);
        assert!(corner[3] < 60, "alpha {}", corner[3]);

        // Along the curve some pixels are partly the hairline and partly
        // what is behind it. A jagged cut would have none.
        let part_covered = (0..12)
            .flat_map(|y| (0..12).map(move |x| (x, y)))
            .filter(|&(x, y)| {
                let [blue, _, _, alpha] = at(&frame, x, y);
                blue > 20 && blue < 200 && alpha < 255
            })
            .count();
        assert!(part_covered >= 6, "{part_covered} part-covered pixels");

        // The four corners are the same picture, turned about the middle.
        for (x, y) in [(1, 3), (3, 1), (5, 0), (2, 2)] {
            let top_left = at(&frame, x, y);
            assert_eq!(at(&frame, 299 - x, y)[..3], top_left[..3]);
            // The shadow sits lower, so only the colours match below.
            assert_eq!(at(&frame, x, 115 - y)[..3], top_left[..3]);
        }
    }

    #[test]
    fn colours_never_exceed_their_alpha() {
        for look in [
            LIGHT,
            Look {
                background: [41, 41, 41],
                border: [71, 71, 71],
                shadow: 0.45,
            },
        ] {
            let frame = render(&Shape::of_card(300, 216, 12.0, 1.5), &look);
            for pixel in frame.pixels.as_chunks::<4>().0 {
                assert!(pixel[0] <= pixel[3] && pixel[1] <= pixel[3] && pixel[2] <= pixel[3]);
            }
        }
    }

    #[test]
    fn the_shadow_is_heavier_below_and_fades_to_nothing() {
        let frame = render(&card(), &LIGHT);
        let alpha = |x, y| at(&frame, x, y)[3];
        // Just outside the card, in the middle of each side.
        let (above, below, beside) = (alpha(150, -2), alpha(150, 117), alpha(-2, 58));
        assert!(below > beside && beside > above, "{above} {beside} {below}");
        assert!(below <= (0.2f64 * 255.0).round() as u8);
        // Further out it only ever gets lighter, down to nothing at the
        // edge of the picture.
        let mut last = below;
        for y in 118..116 + frame.margin {
            assert!(alpha(150, y) <= last, "at {y}");
            last = alpha(150, y);
        }
        assert_eq!(last, 0);
        assert_eq!(alpha(-frame.margin, -frame.margin), 0);
        assert_eq!(alpha(299 + frame.margin, 58), 0);
        // And it has no colour of its own.
        assert_eq!(at(&frame, 150, 118)[..3], [0, 0, 0]);
    }

    #[test]
    fn a_bigger_screen_scale_makes_all_of_it_bigger() {
        let single = Shape::of_card(300, 116, 12.0, 1.0);
        let double = Shape::of_card(600, 232, 12.0, 2.0);
        assert_eq!((single.radius, single.border), (12.0, 1));
        assert_eq!((double.radius, double.border), (24.0, 2));
        assert_eq!(double.blur, 2.0 * single.blur);
        assert_eq!(double.inset(), 3);
        assert_eq!(double.margin(), 31);
        // In between, the hairline stays a whole number of pixels.
        assert_eq!(Shape::of_card(375, 145, 12.0, 1.25).border, 1);
        assert_eq!(Shape::of_card(450, 174, 12.0, 1.5).border, 2);
        // A scale that makes no sense is taken as one.
        assert_eq!(Shape::of_card(300, 116, 12.0, 0.0), single);
        assert_eq!(Shape::of_card(300, 116, 12.0, f64::NAN), single);
    }

    #[test]
    fn a_card_smaller_than_its_corners_is_still_drawn() {
        let frame = render(
            &Shape::of_card(10, 6, 12.0, 1.0),
            &Look {
                shadow: 0.0,
                ..LIGHT
            },
        );
        // Without a shadow, nothing is drawn outside the card's box.
        assert_eq!(at(&frame, -1, 3)[3], 0);
        assert_eq!(at(&frame, 5, -1)[3], 0);
        assert!(at(&frame, 5, 3)[3] > 0);
    }
}
