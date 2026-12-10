//! Card colours. Flat and neutral, with a light and a dark set.

/// sRGB colour with alpha, each channel 0.0..=1.0.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Rgba(pub f64, pub f64, pub f64, pub f64);

impl Rgba {
    /// Flatten this colour onto an opaque background. For renderers that
    /// cannot blend, and for a shape that must hide what is under it.
    pub fn over(self, bg: Rgba) -> Rgba {
        let a = self.3;
        Rgba(
            self.0 * a + bg.0 * (1.0 - a),
            self.1 * a + bg.1 * (1.0 - a),
            self.2 * a + bg.2 * (1.0 - a),
            1.0,
        )
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Theme {
    pub background: Rgba,
    pub border: Rgba,
    pub text: Rgba,
    pub muted: Rgba,
    pub button: Rgba,
    pub button_hover: Rgba,
    pub button_pressed: Rgba,
    pub success: Rgba,
    /// The inside of the text box.
    pub field: Rgba,
    /// The edge of the text box, at rest and while it has the keyboard.
    pub field_border: Rgba,
    pub accent: Rgba,
}

impl Theme {
    pub fn for_dark(dark: bool) -> Self {
        if dark { Self::dark() } else { Self::light() }
    }

    pub fn light() -> Self {
        Self {
            background: Rgba(1.0, 1.0, 1.0, 1.0),
            border: Rgba(0.0, 0.0, 0.0, 0.14),
            text: Rgba(0.10, 0.10, 0.10, 1.0),
            muted: Rgba(0.42, 0.42, 0.42, 1.0),
            button: Rgba(0.0, 0.0, 0.0, 0.055),
            button_hover: Rgba(0.0, 0.0, 0.0, 0.095),
            button_pressed: Rgba(0.0, 0.0, 0.0, 0.15),
            success: Rgba(0.13, 0.59, 0.33, 1.0),
            field: Rgba(0.0, 0.0, 0.0, 0.03),
            field_border: Rgba(0.0, 0.0, 0.0, 0.18),
            accent: Rgba(0.04, 0.45, 0.93, 1.0),
        }
    }

    pub fn dark() -> Self {
        Self {
            background: Rgba(0.16, 0.16, 0.16, 1.0),
            border: Rgba(1.0, 1.0, 1.0, 0.14),
            text: Rgba(0.94, 0.94, 0.94, 1.0),
            muted: Rgba(0.64, 0.64, 0.64, 1.0),
            button: Rgba(1.0, 1.0, 1.0, 0.08),
            button_hover: Rgba(1.0, 1.0, 1.0, 0.13),
            button_pressed: Rgba(1.0, 1.0, 1.0, 0.19),
            success: Rgba(0.36, 0.79, 0.52, 1.0),
            field: Rgba(0.0, 0.0, 0.0, 0.22),
            field_border: Rgba(1.0, 1.0, 1.0, 0.20),
            accent: Rgba(0.33, 0.62, 1.0, 1.0),
        }
    }
}
