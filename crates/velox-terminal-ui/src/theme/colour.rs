//! A colour a theme names, how it is written in `theme.toml`, and the SGR parameters that show it.

/// A colour, in whichever of the terminal's colour models the theme named it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Colour {
    /// The terminal's own foreground or background; for the card surface, no fill at all.
    Default,
    /// One of the 16 colours of the terminal's own palette: 0 to 7, then 8 to 15 for the bright
    /// ones.
    Ansi(u8),
    /// An entry of the 256-colour palette.
    Indexed(u8),
    Rgb(u8, u8, u8),
}

/// How many colours the terminal is known to show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Depth {
    TrueColour,
    /// The 256-colour palette: RGB colours are approximated.
    Palette,
}

impl Depth {
    /// What the terminal declares in `COLORTERM`: anything but `truecolor` or `24bit` is not
    /// trusted with RGB.
    pub(crate) fn of(colorterm: Option<&str>) -> Self {
        match colorterm {
            Some("truecolor" | "24bit") => Self::TrueColour,
            Some(_) | None => Self::Palette,
        }
    }

    pub(crate) fn detect() -> Self {
        Self::of(std::env::var("COLORTERM").ok().as_deref())
    }
}

/// Whether a colour is the text's or what is behind it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ground {
    Foreground,
    Background,
}

const ANSI_NAMES: [&str; 8] = [
    "black", "red", "green", "yellow", "blue", "magenta", "cyan", "white",
];

/// What a colour may be written as, for the message of one that is not.
pub(crate) const FORMS: &str = "`#rrggbb`, `#rgb`, an ANSI name (`black`, `red`, `green`, `yellow`, \
     `blue`, `magenta`, `cyan`, `white`, or any of them with a `bright_` prefix), a palette index \
     from 0 to 255, `oklch(L C H)` or `default`";

impl Colour {
    /// The colour a string value of `theme.toml` names.
    ///
    /// # Errors
    ///
    /// Says what is wrong with `text`, and what a colour may be.
    pub(crate) fn parse(text: &str) -> Result<Self, String> {
        if text == "default" {
            return Ok(Self::Default);
        }
        if let Some(digits) = text.strip_prefix('#') {
            return parse_hex(digits).ok_or_else(|| not_a_colour(text));
        }
        if let Some(arguments) = text
            .strip_prefix("oklch(")
            .and_then(|rest| rest.strip_suffix(')'))
        {
            return parse_oklch(arguments);
        }
        parse_ansi(text).ok_or_else(|| not_a_colour(text))
    }

    /// The colour of entry `index` of the 256-colour palette.
    ///
    /// # Errors
    ///
    /// Says that `index` is out of range.
    pub(crate) fn indexed(index: i64) -> Result<Self, String> {
        u8::try_from(index)
            .map(Self::Indexed)
            .map_err(|_| format!("palette index {index} is out of range: use 0 to 255"))
    }

    /// The SGR parameters that set this colour, or `None` for the terminal's own.
    pub(crate) fn sgr(self, ground: Ground, depth: Depth) -> Option<String> {
        let (set, bright, base) = match ground {
            Ground::Foreground => (38, 90, 30),
            Ground::Background => (48, 100, 40),
        };
        match self {
            Self::Default => None,
            Self::Ansi(index) if index < 8 => Some((base + u16::from(index)).to_string()),
            Self::Ansi(index) => Some((bright + u16::from(index) - 8).to_string()),
            Self::Indexed(index) => Some(format!("{set};5;{index}")),
            Self::Rgb(red, green, blue) => Some(match depth {
                Depth::TrueColour => format!("{set};2;{red};{green};{blue}"),
                Depth::Palette => format!("{set};5;{}", nearest_palette_index(red, green, blue)),
            }),
        }
    }
}

fn not_a_colour(text: &str) -> String {
    format!("`{text}` is not a colour: use {FORMS}")
}

fn parse_hex(digits: &str) -> Option<Colour> {
    let nibbles: Vec<u8> = digits
        .chars()
        .map(|c| c.to_digit(16).and_then(|digit| u8::try_from(digit).ok()))
        .collect::<Option<_>>()?;
    match nibbles.as_slice() {
        // `#abc` is `#aabbcc`: each digit is doubled.
        [red, green, blue] => Some(Colour::Rgb(red * 17, green * 17, blue * 17)),
        [r1, r2, g1, g2, b1, b2] => Some(Colour::Rgb(r1 * 16 + r2, g1 * 16 + g2, b1 * 16 + b2)),
        _ => None,
    }
}

fn parse_ansi(name: &str) -> Option<Colour> {
    let (name, offset) = match name.strip_prefix("bright_") {
        Some(plain) => (plain, 8),
        None => (name, 0),
    };
    let index = ANSI_NAMES.iter().position(|known| *known == name)?;
    Some(Colour::Ansi(u8::try_from(index).ok()? + offset))
}

/// `oklch(L C H)`: lightness as a fraction or a percentage, chroma, and hue in degrees.
fn parse_oklch(arguments: &str) -> Result<Colour, String> {
    let shape = "`oklch(L C H)` takes lightness, chroma and hue";
    let parts: Vec<&str> = arguments.split_whitespace().collect();
    let [lightness, chroma, hue] = parts.as_slice() else {
        return Err(format!("{shape}, separated by spaces"));
    };
    let lightness = match lightness.strip_suffix('%') {
        Some(percent) => number(percent, "lightness")? / 100.0,
        None => number(lightness, "lightness")?,
    };
    let chroma = number(chroma, "chroma")?;
    let hue = number(hue.strip_suffix("deg").unwrap_or(hue), "hue")?;
    if !(0.0..=1.0).contains(&lightness) {
        return Err("oklch lightness must be from 0 to 1, or 0% to 100%".to_owned());
    }
    if chroma < 0.0 {
        return Err("oklch chroma cannot be negative".to_owned());
    }
    Ok(oklch_to_rgb(lightness, chroma, hue))
}

fn number(text: &str, what: &str) -> Result<f64, String> {
    text.parse::<f64>()
        .ok()
        .filter(|value| value.is_finite())
        .ok_or_else(|| format!("oklch {what} `{text}` is not a number"))
}

/// The sRGB colour nearest an OKLCH one: colours outside the sRGB gamut are clipped to it.
fn oklch_to_rgb(lightness: f64, chroma: f64, hue_degrees: f64) -> Colour {
    let hue = hue_degrees.to_radians();
    let (green_red, blue_yellow) = (chroma * hue.cos(), chroma * hue.sin());
    let [long, medium, short] = [
        lightness + 0.396_337_777_4 * green_red + 0.215_803_757_3 * blue_yellow,
        lightness - 0.105_561_345_8 * green_red - 0.063_854_172_8 * blue_yellow,
        lightness - 0.089_484_177_5 * green_red - 1.291_485_548_0 * blue_yellow,
    ]
    .map(|cone| cone.powi(3));
    let linear = [
        4.076_741_662_1 * long - 3.307_711_591_3 * medium + 0.230_969_929_2 * short,
        -1.268_438_004_6 * long + 2.609_757_401_1 * medium - 0.341_319_396_5 * short,
        -0.004_196_086_3 * long - 0.703_418_614_7 * medium + 1.707_614_701_0 * short,
    ];
    let [red, green, blue] = linear.map(srgb_channel);
    Colour::Rgb(red, green, blue)
}

/// A linear-light channel as an sRGB byte.
fn srgb_channel(linear: f64) -> u8 {
    let linear = linear.clamp(0.0, 1.0);
    let encoded = if linear <= 0.003_130_8 {
        12.92 * linear
    } else {
        1.055 * linear.powf(1.0 / 2.4) - 0.055
    };
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the value is clamped to 0..=255 and rounded"
    )]
    let byte = (encoded.clamp(0.0, 1.0) * 255.0).round() as u8;
    byte
}

/// The levels of one channel of the 256-colour palette's 6×6×6 cube.
const CUBE: [u8; 6] = [0, 95, 135, 175, 215, 255];

/// The entry of the 256-colour palette nearest an RGB colour, among the cube and the greys. The
/// 16 first entries are the terminal's to choose, so they are never picked for a colour.
fn nearest_palette_index(red: u8, green: u8, blue: u8) -> u8 {
    let [
        (cube_red, red_level),
        (cube_green, green_level),
        (cube_blue, blue_level),
    ] = [red, green, blue].map(nearest_cube_level);
    let cube = (
        16 + 36 * cube_red + 6 * cube_green + cube_blue,
        [red_level, green_level, blue_level],
    );
    let average =
        u8::try_from((u16::from(red) + u16::from(green) + u16::from(blue)) / 3).unwrap_or(u8::MAX);
    let grey_step = (average.saturating_sub(8) + 5) / 10;
    let grey_step = grey_step.min(23);
    let grey_level = 8 + 10 * grey_step;
    let grey = (232 + grey_step, [grey_level; 3]);

    let distance = |(_, level): &(u8, [u8; 3])| {
        [red, green, blue]
            .into_iter()
            .zip(level)
            .map(|(wanted, got)| u32::from(wanted.abs_diff(*got)).pow(2))
            .sum::<u32>()
    };
    [cube, grey]
        .into_iter()
        .min_by_key(distance)
        .map_or(16, |(index, _)| index)
}

/// The cube step nearest `value`, and that step's level.
fn nearest_cube_level(value: u8) -> (u8, u8) {
    CUBE.iter()
        .zip(0..)
        .min_by_key(|(level, _)| level.abs_diff(value))
        .map_or((0, 0), |(level, step)| (step, *level))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_colours_come_in_six_and_three_digits_in_either_case() {
        assert_eq!(Colour::parse("#1e1E2e"), Ok(Colour::Rgb(0x1e, 0x1e, 0x2e)));
        assert_eq!(Colour::parse("#f0a"), Ok(Colour::Rgb(0xff, 0x00, 0xaa)));
    }

    #[test]
    fn ansi_names_are_lowercase_and_bright_has_a_prefix() {
        assert_eq!(Colour::parse("red"), Ok(Colour::Ansi(1)));
        assert_eq!(Colour::parse("bright_white"), Ok(Colour::Ansi(15)));
        assert!(Colour::parse("Red").is_err());
        assert!(Colour::parse("bright_default").is_err());
    }

    #[test]
    fn default_is_the_terminals_own() {
        assert_eq!(Colour::parse("default"), Ok(Colour::Default));
    }

    #[test]
    fn a_palette_index_is_from_0_to_255() {
        assert_eq!(Colour::indexed(0), Ok(Colour::Indexed(0)));
        assert_eq!(Colour::indexed(255), Ok(Colour::Indexed(255)));
        assert!(Colour::indexed(256).is_err());
        assert!(Colour::indexed(-1).is_err());
    }

    #[test]
    fn a_colour_that_is_none_of_the_forms_says_what_they_are() {
        for text in ["", "#12", "#1234567", "#gg0000", "blue-ish", "rgb(1 2 3)"] {
            let error = Colour::parse(text).unwrap_err();

            assert!(error.contains(&format!("`{text}`")), "{error}");
            assert!(
                error.contains("`#rrggbb`") && error.contains("`default`"),
                "{error}"
            );
        }
    }

    #[test]
    fn oklch_names_the_srgb_primaries() {
        assert_eq!(
            Colour::parse("oklch(1 0 0)"),
            Ok(Colour::Rgb(255, 255, 255))
        );
        assert_eq!(Colour::parse("oklch(0 0 0)"), Ok(Colour::Rgb(0, 0, 0)));
        let Ok(Colour::Rgb(red, green, blue)) = Colour::parse("oklch(0.62796 0.25768 29.23)")
        else {
            panic!("not an rgb colour");
        };
        assert!(
            red >= 254 && green <= 1 && blue <= 1,
            "{red} {green} {blue}"
        );
    }

    #[test]
    fn oklch_lightness_may_be_a_percentage_and_hue_may_carry_deg() {
        assert_eq!(
            Colour::parse("oklch(70% 0.1 200deg)"),
            Colour::parse("oklch(0.7 0.1 200)")
        );
    }

    #[test]
    fn a_malformed_oklch_is_an_error_that_says_why() {
        for (text, wanted) in [
            ("oklch(1 0)", "lightness, chroma and hue"),
            ("oklch(1.5 0 0)", "lightness must be from 0 to 1"),
            ("oklch(0.5 -1 0)", "chroma cannot be negative"),
            ("oklch(0.5 x 0)", "chroma `x` is not a number"),
            ("oklch(0.5 0 inf)", "hue `inf` is not a number"),
        ] {
            let error = Colour::parse(text).unwrap_err();

            assert!(error.contains(wanted), "{text}: {error}");
        }
    }

    #[test]
    fn colours_show_as_the_sgr_of_their_ground() {
        use Ground::{Background, Foreground};
        let rgb = Colour::Rgb(1, 2, 3);

        assert_eq!(
            rgb.sgr(Foreground, Depth::TrueColour).as_deref(),
            Some("38;2;1;2;3")
        );
        assert_eq!(
            rgb.sgr(Background, Depth::TrueColour).as_deref(),
            Some("48;2;1;2;3")
        );
        assert_eq!(
            Colour::Ansi(1)
                .sgr(Foreground, Depth::TrueColour)
                .as_deref(),
            Some("31")
        );
        assert_eq!(
            Colour::Ansi(9)
                .sgr(Foreground, Depth::TrueColour)
                .as_deref(),
            Some("91")
        );
        assert_eq!(
            Colour::Ansi(4)
                .sgr(Background, Depth::TrueColour)
                .as_deref(),
            Some("44")
        );
        assert_eq!(
            Colour::Ansi(12)
                .sgr(Background, Depth::TrueColour)
                .as_deref(),
            Some("104")
        );
        assert_eq!(
            Colour::Indexed(200)
                .sgr(Foreground, Depth::Palette)
                .as_deref(),
            Some("38;5;200")
        );
        assert_eq!(Colour::Default.sgr(Foreground, Depth::TrueColour), None);
        assert_eq!(Colour::Default.sgr(Background, Depth::Palette), None);
    }

    #[test]
    fn without_truecolour_rgb_is_the_nearest_palette_entry() {
        let sgr = |colour: Colour| colour.sgr(Ground::Foreground, Depth::Palette);

        // The corners of the cube, exact greys, and a colour between cube levels.
        assert_eq!(sgr(Colour::Rgb(255, 0, 0)).as_deref(), Some("38;5;196"));
        assert_eq!(sgr(Colour::Rgb(0, 0, 0)).as_deref(), Some("38;5;16"));
        assert_eq!(sgr(Colour::Rgb(255, 255, 255)).as_deref(), Some("38;5;231"));
        assert_eq!(sgr(Colour::Rgb(128, 128, 128)).as_deref(), Some("38;5;244"));
        assert_eq!(
            sgr(Colour::Rgb(0x89, 0xb4, 0xfa)).as_deref(),
            Some("38;5;111")
        );
    }

    #[test]
    fn truecolour_is_declared_by_colorterm_and_nothing_else() {
        assert_eq!(Depth::of(Some("truecolor")), Depth::TrueColour);
        assert_eq!(Depth::of(Some("24bit")), Depth::TrueColour);
        assert_eq!(Depth::of(Some("yes")), Depth::Palette);
        assert_eq!(Depth::of(None), Depth::Palette);
    }
}
