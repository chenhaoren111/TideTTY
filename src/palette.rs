//! Translate Tide's UI colors for both GPUI and the standalone preview.
//! Pass only application colors here. Explicit remote ANSI and RGB colors
//! belong to the terminal, even when they happen to match a UI color.
use crate::settings::Theme;

/// Double-click boundaries shared by the demo and live sessions. Keep paths intact.
pub const SELECTION_DELIMITERS: &str = ",│`|:\"' ()[]{}<>\t=;，。：；、（）【】";

pub fn color(theme: Theme, rgb: u32) -> u32 {
    if theme == Theme::Tide {
        return rgb;
    }
    // Each row has the original Tide color and its Graphite and Daylight peers.
    let (graphite, daylight) = match rgb {
        // Recessed canvas and the hairline around each workspace surface.
        0x0a0d14 => (0x101014, 0xe2e8ef),
        0x2a3242 => (0x34353d, 0xc7d1dd),
        // Window, sidebar, title bar, active tab, dividers and dialogs.
        0x11151f => (0x191a1e, 0xf8fafc),
        0x181e2a => (0x202125, 0xeff3f7),
        0x161b27 => (0x1e1f24, 0xf1f5f9),
        0x242d3d => (0x33333c, 0xdfe8f1),
        0x293141 => (0x3c3c44, 0xcbd5df),
        0x394457 => (0x4c4b55, 0xb8c6d4),
        0x1b2230 => (0x25262b, 0xffffff),
        0x2b3547 => (0x393940, 0xe3eaf1),
        0x223b40 => (0x373149, 0xd9f0ef),
        0x253744 => (0x38344a, 0xe1f2f0),
        0x111824 => (0x1c1c21, 0xe8eff4),
        0x254340 => (0x3c3551, 0xd9f0ef),
        // Labels, primary actions and status colors.
        0xdce4f2 => (0xe9e7e4, 0x263347),
        0xeef4fc => (0xf8f7f5, 0x152338),
        0xa0aec2 => (0xbdbbc6, 0x46596c),
        0x8a9ab2 => (0xa3a1ac, 0x56697c),
        0x6de0c0 => (0xbba4f9, 0x08766d),
        0x102927 => (0x241937, 0xffffff),
        0x8db7ff => (0x9ec6ff, 0x275daa),
        0xefc17e => (0xe9bf86, 0x925607),
        0xc2a5ff => (0xf1a9cc, 0x7649ab),
        0xf48c9c => (0xff9c99, 0xb33351),
        // Fields, selection and IME composition.
        0x141925 => (0x191a1f, 0xf8fafc),
        0x313949 => (0x505059, 0xb3c1cf),
        0x647289 => (0x85838e, 0x687c8e),
        0x63d4c0 => (0xbba4f9, 0x08766d),
        0xe4ebf7 => (0xf4f2ef, 0x1c2d41),
        0x78879f | 0x8291a8 => (0x9a9aa5, 0x596a7d),
        0x285061 => (0x514271, 0xbfe8e4),
        0x212d3b => (0x34313f, 0xe1f2f0),
        // The welcome illustration and color samples.
        0xb1c5ef => (0xd2cae8, 0x8ea6c5),
        0xffcc89 => (0xf2c594, 0xf0ab4f),
        0x4263a0 => (0x504779, 0x7399c9),
        0x92efd3 => (0xdaccff, 0x64c6bb),
        0x3fb9b2 => (0x9281d6, 0x30a79f),
        0x2d829c => (0x685f9b, 0x277c95),
        0x4d7eba => (0x827aba, 0x6389be),
        0x6bdcc8 => (0xbfaef5, 0x229990),
        0x38455f => (0x4e4c5b, 0x8394a8),
        0xdedc94 => (0xe1d59c, 0xa18c30),
        // Keep the scrim dark on all themes and pass through custom artwork.
        _ => return rgb,
    };
    if theme == Theme::Graphite {
        graphite
    } else {
        daylight
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn luminance(rgb: u32) -> f64 {
        let channel = |shift: u32| {
            let v = f64::from((rgb >> shift) & 255) / 255.;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0)
    }

    #[test]
    fn labels_buttons_fields_and_selection_remain_readable() {
        for theme in Theme::ALL {
            for (text, surface) in [
                (0xdce4f2, 0x11151f),
                (0x8a9ab2, 0x181e2a),
                (0xa0aec2, 0x1b2230),
                (0x6de0c0, 0x223b40),
                (0x6de0c0, 0x254340),
                (0x102927, 0x6de0c0),
                (0x102927, 0xf48c9c),
                (0xdce4f2, 0x2b3547),
                (0x78879f, 0x141925),
                (0xe4ebf7, 0x285061),
                (0xe4ebf7, 0x212d3b),
            ] {
                let a = luminance(color(theme, text));
                let b = luminance(color(theme, surface));
                let contrast = (a.max(b) + 0.05) / (a.min(b) + 0.05);
                assert!(
                    contrast >= 4.5,
                    "{theme:?} {text:06x}/{surface:06x} = {contrast}"
                );
            }
            assert_eq!(color(theme, 0x060910), 0x060910);
            assert_eq!(color(theme, 0x123456), 0x123456);
        }
    }
}
