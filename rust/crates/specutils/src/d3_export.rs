#![cfg(feature = "d3-chart")]
// Ported from: SpecUtils/D3SpectrumExport.h, src/D3SpectrumExport.cpp,
//              src/SpecFile.cpp (SpecFile::write_d3_html)

//! Standalone D3.js HTML and JSON spectrum chart export.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Write};

use crate::energy_calibration::{EnergyCalType, fullrangefraction_coef_to_polynomial};
use crate::filesystem::append_path;
use crate::spec_file::SpecFile;
use crate::spec_file::enums::SpectrumType;
use crate::spec_file::measurement::Measurement;

const ENDLINE: &str = "\r\n";

/// Filename of the minified D3 v3 library in the runtime D3 resources directory.
pub const D3_MIN_JS_FILENAME: &str = "d3.v3.min.js";
/// Filename of the `SpectrumChartD3` JavaScript library in the runtime D3 resources directory.
pub const SPECTRUM_CHART_D3_JS_FILENAME: &str = "SpectrumChartD3.js";
/// Filename of the `SpectrumChartD3` CSS stylesheet in the runtime D3 resources directory.
pub const SPECTRUM_CHART_D3_CSS_FILENAME: &str = "SpectrumChartD3.css";
/// Default directory containing the runtime D3 JS and CSS support files in this repository.
pub const D3_SCRIPT_RUNTIME_DIR: &str =
    concat!(env!("CARGO_MANIFEST_DIR"), "/../../../d3_resources");

const SPECTRUM_CHART_SETUP_JS: &str = "var ondatachange=function(e,t,c){\"data\"===e.value?t.setData(c,!0):t.setData(null,!0)},onyscalechange=function(e,t){var c=e.value;\"lin\"===c?t.setLinearY():\"log\"===c?t.setLogY():\"sqrt\"===c&&t.setSqrtY()},ongridychange=function(e,t){t.setGridY(e.checked)},ongridxchange=function(e,t){t.setGridX(e.checked)},onrefgammachange=function(e,t,c){console.log(c);for(var n=[],o=0;o<e.options.length;o++){var s=e.options[o];if(s.selected){var a=-1;c.forEach(function(e,t){e&&e.parent&&e.parent===s.value&&(a=t)}),-1!==a&&n.push(c[a])}}t.setReferenceLines(n)},setShowMouseStats=function(e,t){t.setShowMouseStats(e.checked)},setCompactXAxis=function(e,t){t.setCompactXAxis(e.checked)},setAdjustYAxisPadding=function(e,t){t.setAdjustYAxisPadding(e.checked,e.checked?5:60)},setWheelScrollYAxis=function(e,t){t.setWheelScrollYAxis(e.checked)},setShowAnimation=function(e,t){t.setShowAnimation(e.checked)},setAnimationDuration=function(e,t){t.setAnimationDuration(e)},setShowLegend=function(e,t){t.setShowLegend(e.checked)},setShowUserLabels=function(e,t){t.setShowUserLabels(e.checked)},setShowPeakLabels=function(e,t){t.setShowPeakLabels(e.checked)},setShowNuclideNames=function(e,t){t.setShowNuclideNames(e.checked)},setShowNuclideEnergies=function(e,t){t.setShowNuclideEnergies(e.checked)},setComptonEdge=function(e,t){t.setComptonEdge(e.checked)},setComptonPeaks=function(e,t){t.setComptonPeaks(e.checked)},setComptonPeakAngle=function(e,t){t.setComptonPeakAngle(e)},setEscapePeaks=function(e,t){t.setEscapePeaks(e.checked)},setSumPeaks=function(e,t){t.setSumPeaks(e.checked)},showForegroundPeaks=function(e,t){t.setShowPeaks(0,e.checked)},showTitle=function(e,t){t.setTitle(e.checked?\"Simple Chart\":null)},setXRangeArrows=function(e,t){t.setXRangeArrows(e.checked)},setShowXAxisSliderChart=function(e,t){t.setShowXAxisSliderChart(e.checked)},setShowSpectrumScaleFactorWidget=function(e,t){t.setShowSpectrumScaleFactorWidget(e.checked)},setBackgroundSubtract=function(e,t){t.setBackgroundSubtract(e.checked)};";

const RESIZE_CHART_JS: &str = "\n    const resizeChart = function(){\n      let height = window.innerHeight;\n      let width = window.innerWidth;\n      let el = spec_chart_chart1.chart;\n      el.style.width = (width - 40) + \"px\";\n      el.style.height = Math.max(250, Math.min(0.4*width,height-175)) + \"px\";\n      el.style.marginLeft = \"20px\";\n      el.style.marginRight = \"20px\";\n      \n      spec_chart_chart1.handleResize();\n    };\n    \n    window.addEventListener('resize', resizeChart);\n    ";

#[cfg(feature = "d3-static")]
const D3_MIN_JS_STATIC: &str = include_str!("../../../../d3_resources/d3.v3.min.js");

#[cfg(feature = "d3-static")]
const SPECTRUM_CHART_D3_JS_STATIC: &str =
    include_str!("../../../../d3_resources/SpectrumChartD3.js");

#[cfg(feature = "d3-static")]
const SPECTRUM_CHART_D3_CSS_STATIC: &str =
    include_str!("../../../../d3_resources/SpectrumChartD3.css");

/// Returns the embedded `d3.v3.min.js` source code.
#[cfg(feature = "d3-static")]
pub fn d3_js() -> &'static str {
    D3_MIN_JS_STATIC
}

/// Returns the embedded `SpectrumChartD3.js` source code.
#[cfg(feature = "d3-static")]
pub fn spectrum_chart_d3_js() -> &'static str {
    SPECTRUM_CHART_D3_JS_STATIC
}

/// Returns the embedded `SpectrumChartD3.css` stylesheet.
#[cfg(feature = "d3-static")]
pub fn spectrum_chart_d3_css() -> &'static str {
    SPECTRUM_CHART_D3_CSS_STATIC
}

/// Returns the filename of the D3 v3 JavaScript library (`"d3.v3.min.js"`).
pub fn d3_js_filename() -> &'static str {
    D3_MIN_JS_FILENAME
}

/// Returns the filename of the `SpectrumChartD3` JavaScript library (`"SpectrumChartD3.js"`).
pub fn spectrum_chart_d3_js_filename() -> &'static str {
    SPECTRUM_CHART_D3_JS_FILENAME
}

/// Returns the filename of the `SpectrumChartD3` CSS stylesheet (`"SpectrumChartD3.css"`).
pub fn spectrum_chart_d3_css_filename() -> &'static str {
    SPECTRUM_CHART_D3_CSS_FILENAME
}

/// Returns the inline chart setup helper JavaScript (`SPECTRUM_CHART_SETUP_JS`).
pub fn spectrum_chart_setup_js() -> &'static str {
    SPECTRUM_CHART_SETUP_JS
}

/// Alias for [`spectrum_chart_setup_js`].
pub fn spectrum_chart_setup_code() -> &'static str {
    SPECTRUM_CHART_SETUP_JS
}

/// Specifies the display options for a single spectrum plotted on a D3 chart.
// Ported from: SpecUtils/D3SpectrumExport.h:D3SpectrumOptions
#[derive(Debug, Clone, PartialEq)]
pub struct D3SpectrumOptions {
    /// JSON array of peaks (e.g. from InterSpec's `peak_json`).
    pub peaks_json: String,

    /// Standard CSS color (e.g. `"steelblue"`, `"black"`, `"rgba(23,52,99,0.8)"`).
    /// If empty, `lineColor` is omitted for spectra (or defaults to `"#888888"` for templates).
    pub line_color: String,

    /// Default peak color if a peak does not define one.
    pub peak_color: String,

    /// If non-empty, overrides `Measurement::title()`.
    pub title: String,

    /// Optional legend label shown when `D3SpectrumChartOptions::legend_shows_titles` is enabled.
    pub legend_title: String,

    /// Optional lines of text for the legend entry's hover tooltip.
    pub legend_info: Vec<String>,

    /// Y-axis scale factor for displaying the spectrum (default `1.0`).
    pub display_scale_factor: f64,

    /// Spectrum type (foreground, background, or secondary).
    pub spectrum_type: SpectrumType,
}

impl Default for D3SpectrumOptions {
    fn default() -> Self {
        Self {
            peaks_json: String::new(),
            line_color: "black".to_owned(),
            peak_color: "blue".to_owned(),
            title: String::new(),
            legend_title: String::new(),
            legend_info: Vec::new(),
            display_scale_factor: 1.0,
            spectrum_type: SpectrumType::Foreground,
        }
    }
}

impl D3SpectrumOptions {
    /// Creates default spectrum display options (black line, blue peaks, scale factor 1.0,
    /// foreground).
    pub fn new() -> Self {
        Self::default()
    }
}

/// Holds the configuration and visual state of an exported D3 spectrum chart.
// Ported from: SpecUtils/D3SpectrumExport.h:D3SpectrumChartOptions
#[derive(Debug, Clone, PartialEq)]
pub struct D3SpectrumChartOptions {
    /// HTML `<title>` text.
    pub title: String,
    /// X-axis label (default `"Energy (keV)"`).
    pub x_axis_title: String,
    /// Y-axis label (default `"Counts"`).
    pub y_axis_title: String,
    /// Chart title / data dropdown label.
    pub data_title: String,

    /// Use logarithmic Y-axis (default `true`).
    pub use_log_y_axis: bool,
    /// Show vertical grid lines (default `false`).
    pub show_vertical_grid_lines: bool,
    /// Show horizontal grid lines (default `false`).
    pub show_horizontal_grid_lines: bool,
    /// Show chart legend (default `true`).
    pub legend_enabled: bool,
    /// Compact X-axis mode (default `false`).
    pub compact_x_axis: bool,
    /// Show user peak labels (default `false`).
    pub show_peak_user_labels: bool,
    /// Show peak energy labels (default `false`).
    pub show_peak_energy_labels: bool,
    /// Show peak nuclide name labels (default `false`).
    pub show_peak_nuclide_labels: bool,
    /// Show peak nuclide energy labels (default `false`).
    pub show_peak_nuclide_energy_labels: bool,
    /// Show escape peak markers (default `false`).
    pub show_escape_peak_marker: bool,
    /// Show Compton peak markers (default `false`).
    pub show_compton_peak_marker: bool,
    /// Show Compton edge markers (default `false`).
    pub show_compton_edge_marker: bool,
    /// Show sum peak markers (default `false`).
    pub show_sum_peak_marker: bool,
    /// Enable background subtraction (default `false`).
    pub background_subtract: bool,
    /// Allow dragging ROI extent edges (default `false`).
    pub allow_drag_roi_extent: bool,
    /// Legend displays `D3SpectrumOptions::legend_title` instead of `title` (default `false`).
    pub legend_shows_titles: bool,
    /// Compact one-line-per-spectrum legend (default `false`).
    pub compact_legend: bool,

    /// Zoomed X-axis minimum energy.
    pub x_min: f32,
    /// Zoomed X-axis maximum energy.
    pub x_max: f32,

    /// Map from reference nuclide name to its JSON representation.
    pub reference_lines_json: BTreeMap<String, String>,
}

impl Default for D3SpectrumChartOptions {
    fn default() -> Self {
        Self {
            title: String::new(),
            x_axis_title: "Energy (keV)".to_owned(),
            y_axis_title: "Counts".to_owned(),
            data_title: String::new(),
            use_log_y_axis: true,
            show_vertical_grid_lines: false,
            show_horizontal_grid_lines: false,
            legend_enabled: true,
            compact_x_axis: false,
            show_peak_user_labels: false,
            show_peak_energy_labels: false,
            show_peak_nuclide_labels: false,
            show_peak_nuclide_energy_labels: false,
            show_escape_peak_marker: false,
            show_compton_peak_marker: false,
            show_compton_edge_marker: false,
            show_sum_peak_marker: false,
            background_subtract: false,
            allow_drag_roi_extent: false,
            legend_shows_titles: false,
            compact_legend: false,
            x_min: 0.0,
            x_max: 0.0,
            reference_lines_json: BTreeMap::new(),
        }
    }
}

impl D3SpectrumChartOptions {
    /// Creates default chart options.
    pub fn new() -> Self {
        Self::default()
    }
}

// --- Internal UTF-8 sanitization, escaping, and numeric formatting helpers ---

/// Sanitizes an arbitrary byte slice (stopping at the first NUL byte, matching C++ `c_str()`)
/// identically to C++ `sanitize_unicode` / `copy_check_utf8`.
///
/// - Legal ASCII (`0x09`, `0x0A`, `0x0D`, `0x20..=0x7F`) passes through.
/// - Other ASCII control characters (`0x01..=0x08`, `0x0B`, `0x0C`, `0x0E..=0x1F`) become `'?'`.
/// - `U+2028` and `U+2029` become `'\n'`.
/// - `U+FFFE` and `U+FFFF` become `U+FFFD`.
/// - Invalid UTF-8 sequences consume the lead byte plus following continuation bytes and emit
///   `U+FFFD`.
// Ported from: src/D3SpectrumExport.cpp:copy_check_utf8, sanitize_unicode
fn sanitize_unicode_bytes(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len());
    let mut pos = 0usize;

    while pos < input.len() && input[pos] != 0 {
        let mut src_len = 0usize;
        while src_len < 4 && (pos + src_len) < input.len() && input[pos + src_len] != 0 {
            src_len += 1;
        }
        if src_len == 0 {
            break;
        }

        let b0 = input[pos];
        let mut length = 1usize;
        let mut legal = false;

        if b0 <= 0x7F {
            if b0 == 0x09 || b0 == 0x0A || b0 == 0x0D || b0 >= 0x20 {
                legal = true;
            }
        } else if b0 >= 0xF0 && src_len >= 4 {
            length = 4;
            let b1 = input[pos + 1];
            let b2 = input[pos + 2];
            let b3 = input[pos + 3];
            let tail_ok = (0x80..=0xBF).contains(&b2) && (0x80..=0xBF).contains(&b3);
            if tail_ok
                && ((b0 == 0xF0 && (0x90..=0xBF).contains(&b1))
                    || ((0xF1..=0xF3).contains(&b0) && (0x80..=0xBF).contains(&b1))
                    || (b0 == 0xF4 && (0x80..=0x8F).contains(&b1)))
            {
                legal = true;
            }
        } else if b0 >= 0xE0 && src_len >= 3 {
            length = 3;
            let b1 = input[pos + 1];
            let b2 = input[pos + 2];
            if (0x80..=0xBF).contains(&b2)
                && ((b0 == 0xE0 && (0xA0..=0xBF).contains(&b1))
                    || (((0xE1..=0xEC).contains(&b0) || (0xEE..=0xEF).contains(&b0))
                        && (0x80..=0xBF).contains(&b1))
                    || (b0 == 0xED && (0x80..=0x9F).contains(&b1)))
            {
                legal = true;
            }
        } else if b0 >= 0xC0 && src_len >= 2 {
            length = 2;
            let b1 = input[pos + 1];
            if (0xC2..=0xDF).contains(&b0) && (0x80..=0xBF).contains(&b1) {
                legal = true;
            }
        }

        if legal {
            if length == 3 {
                let b1 = input[pos + 1];
                let b2 = input[pos + 2];
                if b0 == 0xE2 && b1 == 0x80 && (b2 == 0xA8 || b2 == 0xA9) {
                    out.push(b'\n');
                } else if b0 == 0xEF && b1 == 0xBF && (b2 == 0xBE || b2 == 0xBF) {
                    out.extend_from_slice(&[0xEF, 0xBF, 0xBD]);
                } else {
                    out.extend_from_slice(&input[pos..pos + length]);
                }
            } else {
                out.extend_from_slice(&input[pos..pos + length]);
            }
            pos += length;
        } else {
            let mut num_bad = 1usize;
            while num_bad < length && (input[pos + num_bad] & 0xC0) == 0x80 {
                num_bad += 1;
            }
            if b0 <= 0x7F {
                out.push(b'?');
            } else {
                out.extend_from_slice(&[0xEF, 0xBF, 0xBD]);
            }
            pos += num_bad;
        }
    }

    out
}

/// Runs [`sanitize_unicode_bytes`] then maps each byte through `escape`, dropping `0x7F` (DEL)
/// and passing through printable ASCII and multi-byte UTF-8 bytes unchanged.
// Ported from: src/D3SpectrumExport.cpp:sanitize_and_escape
fn sanitize_and_escape_bytes<F>(input: &[u8], escape: F) -> String
where
    F: Fn(u8) -> Option<&'static str>,
{
    let sanitized = sanitize_unicode_bytes(input);
    let mut out = Vec::with_capacity(sanitized.len());
    for b in sanitized {
        if let Some(replacement) = escape(b) {
            out.extend_from_slice(replacement.as_bytes());
        } else if (0x20..=0x7E).contains(&b) || b >= 0x80 {
            out.push(b);
        }
    }
    String::from_utf8(out).unwrap_or_default()
}

/// Returns `text` ready to go between the double quotes of a JSON string in the chart's data:
/// invalid UTF-8 is replaced, `"` and `\` are escaped, tabs and newlines become spaces,
/// other control characters are removed or become `'?'`, and `&`, `<`, `>` become `&amp;`,
/// `&lt;`, `&gt;`.
// Ported from: src/D3SpectrumExport.cpp:escape_json_text
pub fn escape_json_text(text: &str) -> String {
    escape_json_text_bytes(text.as_bytes())
}

/// Byte-slice variant of [`escape_json_text`] that also handles arbitrary non-UTF-8 byte inputs.
pub fn escape_json_text_bytes(input: &[u8]) -> String {
    sanitize_and_escape_bytes(input, |b| match b {
        b'&' => Some("&amp;"),
        b'<' => Some("&lt;"),
        b'>' => Some("&gt;"),
        b'"' => Some("\\\""),
        b'\\' => Some("\\\\"),
        b'\n' | b'\r' | b'\t' => Some(" "),
        _ => None,
    })
}

/// Escapes text for a spectrum title / legend field in chart JSON and trims ASCII spaces from ends.
// Ported from: src/D3SpectrumExport.cpp:escape_text
fn escape_text(input: &str) -> String {
    let answer = escape_json_text(input);
    answer.trim_matches(' ').to_owned()
}

/// Escapes text for HTML element content or a quoted attribute value.
// Ported from: src/D3SpectrumExport.cpp:html_escape
fn html_escape(text: &str) -> String {
    let mut answer = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => answer.push_str("&amp;"),
            '<' => answer.push_str("&lt;"),
            '>' => answer.push_str("&gt;"),
            '"' => answer.push_str("&quot;"),
            '\'' => answer.push_str("&#39;"),
            _ => answer.push(c),
        }
    }
    answer
}

/// Returns `text` as a double-quoted JavaScript string literal safe inside a `<script>` tag.
// Ported from: src/D3SpectrumExport.cpp:js_string_literal
fn js_string_literal(text: &str) -> String {
    let escaped = sanitize_and_escape_bytes(text.as_bytes(), |b| match b {
        b'\\' => Some("\\\\"),
        b'"' => Some("\\u0022"),
        b'\'' => Some("\\u0027"),
        b'<' => Some("\\u003C"),
        b'>' => Some("\\u003E"),
        b'&' => Some("\\u0026"),
        b'\n' => Some("\\n"),
        b'\r' => Some("\\r"),
        b'\t' => Some("\\t"),
        _ => None,
    });
    let mut out = String::with_capacity(escaped.len() + 2);
    out.push('"');
    out.push_str(&escaped);
    out.push('"');
    out
}

/// Formats a floating-point value matching C++ `std::ostream` `%.*g` formatting with `sig_figs`
/// significant digits (default stream precision 6, or `f32::DIGITS + 1 = 7` for energies).
fn format_g(val: f64, sig_figs: usize) -> String {
    if val.is_nan() {
        return "nan".to_owned();
    }
    if val.is_infinite() {
        return if val.is_sign_negative() {
            "-inf".to_owned()
        } else {
            "inf".to_owned()
        };
    }
    if val == 0.0 {
        return if val.is_sign_negative() {
            "-0".to_owned()
        } else {
            "0".to_owned()
        };
    }

    let sig = sig_figs.max(1);
    let prec = sig - 1;
    let sci = format!("{val:.prec$e}");
    let Some(e_pos) = sci.find('e') else {
        return sci;
    };
    let mantissa = &sci[..e_pos];
    let exp: i32 = sci[e_pos + 1..].parse().unwrap_or(0);

    if exp < -4 || exp >= sig as i32 {
        let mut m = mantissa.to_owned();
        if m.contains('.') {
            while m.ends_with('0') {
                m.pop();
            }
            if m.ends_with('.') {
                m.pop();
            }
        }
        let exp_sign = if exp < 0 { '-' } else { '+' };
        let exp_abs = exp.unsigned_abs();
        format!("{m}e{exp_sign}{exp_abs:02}")
    } else {
        let frac_digits = (sig as i32 - 1 - exp).max(0) as usize;
        let mut fixed = format!("{val:.frac_digits$}");
        if fixed.contains('.') {
            while fixed.ends_with('0') {
                fixed.pop();
            }
            if fixed.ends_with('.') {
                fixed.pop();
            }
        }
        fixed
    }
}

/// Precision matching `std::numeric_limits<float>::digits10 + 1` (6 + 1 = 7).
const FLOAT_ENERGY_PRECISION: usize = 7;
/// Default `std::ostream` precision (6).
const DEFAULT_STREAM_PRECISION: usize = 6;

fn write_energy_axis_json<W: Write>(ostr: &mut W, meas: &Measurement) -> io::Result<()> {
    let caltype = meas.energy_calibration_model();
    let orig_coefs = meas.calibration_coeffs();
    let frf_low_e_term =
        caltype == EnergyCalType::FullRangeFraction && orig_coefs.len() > 4 && orig_coefs[4] != 0.0;

    if matches!(
        caltype,
        EnergyCalType::Polynomial
            | EnergyCalType::FullRangeFraction
            | EnergyCalType::UnspecifiedUsingDefaultPolynomial
    ) && meas.deviation_pairs().is_empty()
        && !frf_low_e_term
    {
        let calcoefs: Vec<f32> = if caltype == EnergyCalType::FullRangeFraction {
            fullrangefraction_coef_to_polynomial(orig_coefs, meas.num_gamma_channels())
        } else {
            orig_coefs.to_vec()
        };

        ostr.write_all(b"\n\t\"xeqn\": [")?;
        for (i, &c) in calcoefs.iter().enumerate() {
            if i > 0 {
                ostr.write_all(b",")?;
            }
            let s = format_g(f64::from(c), FLOAT_ENERGY_PRECISION);
            ostr.write_all(s.as_bytes())?;
        }
        ostr.write_all(b"],")?;
    } else {
        ostr.write_all(b"\n\t\"x\": [")?;
        if meas.num_gamma_channels() > 0
            && let Some(energies) = meas.channel_energies()
        {
            for (i, &e) in energies.iter().enumerate() {
                if i > 0 {
                    ostr.write_all(b",")?;
                }
                let s = format_g(f64::from(e), FLOAT_ENERGY_PRECISION);
                ostr.write_all(s.as_bytes())?;
            }
        }
        ostr.write_all(b"],")?;
    }
    Ok(())
}

fn write_y_and_scale_json<W: Write>(
    ostr: &mut W,
    meas: &Measurement,
    options: &D3SpectrumOptions,
) -> io::Result<()> {
    ostr.write_all(b"\n\t\t\t\"y\":[")?;
    if meas.num_gamma_channels() > 0
        && let Some(y0) = meas.gamma_channel_contents()
    {
        for (i, &v) in y0.iter().enumerate() {
            if i > 0 {
                ostr.write_all(b",")?;
            }
            let clean = if v.is_nan() || v.is_infinite() {
                0.0_f32
            } else {
                v
            };
            let s = format_g(f64::from(clean), DEFAULT_STREAM_PRECISION);
            ostr.write_all(s.as_bytes())?;
        }
    }
    ostr.write_all(b"],")?;

    let mut sf = options.display_scale_factor;
    if sf <= 0.0 || sf.is_infinite() || sf.is_nan() {
        sf = 1.0;
    }
    write!(
        ostr,
        "\n\t\t\t\"yScaleFactor\":{}",
        format_g(sf, DEFAULT_STREAM_PRECISION)
    )
}

// --- Public D3SpectrumExport functions ---

/// Writes the spectrum JSON object expected by `SpectrumChartD3`.
// Ported from: src/D3SpectrumExport.cpp:write_spectrum_data_js
pub fn write_spectrum_data_js<W: Write>(
    ostr: &mut W,
    meas: &Measurement,
    options: &D3SpectrumOptions,
    spec_id: usize,
    background_id: i32,
) -> bool {
    write_spectrum_data_js_inner(ostr, meas, options, spec_id, background_id).is_ok()
}

fn write_spectrum_data_js_inner<W: Write>(
    ostr: &mut W,
    meas: &Measurement,
    options: &D3SpectrumOptions,
    spec_id: usize,
    background_id: i32,
) -> io::Result<()> {
    ostr.write_all(b"\n\t\t{\n\t\t\t\"title\":")?;
    if !options.title.is_empty() {
        write!(ostr, "\"{}\",", escape_text(&options.title))?;
    } else if !meas.title().is_empty() {
        write!(ostr, "\"{}\",", escape_text(meas.title()))?;
    } else {
        ostr.write_all(b"null,")?;
    }

    if !options.legend_title.is_empty() {
        write!(
            ostr,
            "\n\t\t\t\"legendTitle\":\"{}\",",
            escape_text(&options.legend_title)
        )?;
    }

    if !options.legend_info.is_empty() {
        ostr.write_all(b"\n\t\t\t\"legendInfo\":[")?;
        for (i, line) in options.legend_info.iter().enumerate() {
            if i > 0 {
                ostr.write_all(b",")?;
            }
            write!(ostr, "\"{}\"", escape_text(line))?;
        }
        ostr.write_all(b"],")?;
    }

    write!(ostr, "\n\t\t\t\"id\":{spec_id},")?;
    write!(ostr, "\n\t\t\t\"backgroundID\":{background_id},")?;

    let type_str = match options.spectrum_type {
        SpectrumType::Foreground => "\"FOREGROUND\"",
        SpectrumType::Background => "\"BACKGROUND\"",
        SpectrumType::SecondForeground => "\"SECONDARY\"",
    };
    write!(ostr, "\n\t\t\t\"type\":{type_str},")?;

    ostr.write_all(b"\n\t\t\t\"peaks\":")?;
    if !options.peaks_json.is_empty() {
        ostr.write_all(options.peaks_json.as_bytes())?;
        ostr.write_all(b",")?;
    } else {
        ostr.write_all(b"[],")?;
    }

    let mut lt = meas.live_time();
    if lt <= 0.0 || lt.is_infinite() || lt.is_nan() {
        lt = 0.0;
    }
    write!(
        ostr,
        "\n\t\t\t\"liveTime\":{},",
        format_g(f64::from(lt), DEFAULT_STREAM_PRECISION)
    )?;

    let mut rt = meas.real_time();
    if rt <= 0.0 || rt.is_infinite() || rt.is_nan() {
        rt = 0.0;
    }
    write!(
        ostr,
        "\n\t\t\t\"realTime\":{},",
        format_g(f64::from(rt), DEFAULT_STREAM_PRECISION)
    )?;

    ostr.write_all(b"\n\t\t\t\"neutrons\":")?;
    if meas.contained_neutron() {
        let mut ns = meas.neutron_counts_sum();
        if ns <= 0.0 || ns.is_infinite() || ns.is_nan() {
            ns = 0.0;
        }
        let mut nlt = meas.neutron_live_time();
        if nlt <= 0.0 || nlt.is_infinite() || nlt.is_nan() {
            nlt = 0.0;
        }
        write!(
            ostr,
            "{},\n\t\t\t\"neutronLiveTime\":{},",
            format_g(ns, DEFAULT_STREAM_PRECISION),
            format_g(f64::from(nlt), DEFAULT_STREAM_PRECISION)
        )?;
    } else {
        ostr.write_all(b"null,")?;
    }

    if !options.line_color.is_empty() {
        write!(ostr, "\n\t\t\t\"lineColor\":\"{}\",", options.line_color)?;
    }

    ostr.write_all(b"\n\t\t\t\"peakColor\":")?;
    if !options.peak_color.is_empty() {
        write!(ostr, "\"{}\",", options.peak_color)?;
    } else {
        ostr.write_all(b"null,")?;
    }

    write_energy_axis_json(ostr, meas)?;
    write_y_and_scale_json(ostr, meas, options)?;
    ostr.write_all(b"\n\t\t}")?;
    Ok(())
}

/// Writes a single template-histogram JSON object (strict subset of spectrum JSON:
/// `title`, `lineColor`, `xeqn` or `x`, `y`, `yScaleFactor`).
// Ported from: src/D3SpectrumExport.cpp:write_template_data_js
pub fn write_template_data_js<W: Write>(
    ostr: &mut W,
    meas: &Measurement,
    options: &D3SpectrumOptions,
    _template_id: usize,
) -> bool {
    write_template_data_js_inner(ostr, meas, options).is_ok()
}

fn write_template_data_js_inner<W: Write>(
    ostr: &mut W,
    meas: &Measurement,
    options: &D3SpectrumOptions,
) -> io::Result<()> {
    ostr.write_all(b"\n\t\t{\n\t\t\t\"title\":")?;
    if !options.title.is_empty() {
        write!(ostr, "\"{}\",", escape_text(&options.title))?;
    } else if !meas.title().is_empty() {
        write!(ostr, "\"{}\",", escape_text(meas.title()))?;
    } else {
        ostr.write_all(b"null,")?;
    }

    let color = if options.line_color.is_empty() {
        "#888888"
    } else {
        &options.line_color
    };
    write!(ostr, "\n\t\t\t\"lineColor\":\"{color}\",")?;

    write_energy_axis_json(ostr, meas)?;
    write_y_and_scale_json(ostr, meas, options)?;
    ostr.write_all(b"\n\t\t}")?;
    Ok(())
}

/// Writes the HTML page header (`<!DOCTYPE html>...` through `</head>\r\n`), embedding the
/// compiled-in D3 JS and CSS resources.
// Ported from: src/D3SpectrumExport.cpp:write_html_page_header (static mode)
#[cfg(feature = "d3-static")]
pub fn write_html_page_header<W: Write>(ostr: &mut W, page_title: &str) -> bool {
    write_html_page_header_static_inner(ostr, page_title).is_ok()
}

#[cfg(feature = "d3-static")]
fn write_html_page_header_static_inner<W: Write>(ostr: &mut W, page_title: &str) -> io::Result<()> {
    write!(ostr, "<!DOCTYPE html><html>{ENDLINE}")?;
    write!(ostr, "<head>{ENDLINE}")?;
    write!(ostr, "<meta charset=\"utf-8\">{ENDLINE}")?;
    write!(ostr, "<title>{}</title>{ENDLINE}", html_escape(page_title))?;
    write!(ostr, "<script>{D3_MIN_JS_STATIC}</script>{ENDLINE}")?;
    write!(
        ostr,
        "<script>{SPECTRUM_CHART_D3_JS_STATIC}</script>{ENDLINE}"
    )?;
    write!(ostr, "<script>{SPECTRUM_CHART_SETUP_JS}</script>{ENDLINE}")?;
    write!(
        ostr,
        "<style>{SPECTRUM_CHART_D3_CSS_STATIC}</style>{ENDLINE}"
    )?;
    write!(ostr, "</head>{ENDLINE}")?;
    Ok(())
}

/// Writes the HTML page header (`<!DOCTYPE html>...` through `</head>\r\n`), loading D3 JS and
/// CSS files from `base_dir`.
// Ported from: src/D3SpectrumExport.cpp:write_html_page_header (runtime mode)
#[cfg(not(feature = "d3-static"))]
pub fn write_html_page_header<W: Write>(ostr: &mut W, page_title: &str, base_dir: &str) -> bool {
    write_html_page_header_from_dir(ostr, page_title, base_dir)
}

/// Writes the HTML page header (`<!DOCTYPE html>...` through `</head>\r\n`), loading D3 JS and
/// CSS files from `base_dir` at runtime.
pub fn write_html_page_header_from_dir<W: Write>(
    ostr: &mut W,
    page_title: &str,
    base_dir: &str,
) -> bool {
    write_html_page_header_from_dir_inner(ostr, page_title, base_dir).is_ok()
}

fn write_html_page_header_from_dir_inner<W: Write>(
    ostr: &mut W,
    page_title: &str,
    base_dir: &str,
) -> io::Result<()> {
    let d3_bytes = std::fs::read(append_path(base_dir, D3_MIN_JS_FILENAME))?;
    let chart_js_bytes = std::fs::read(append_path(base_dir, SPECTRUM_CHART_D3_JS_FILENAME))?;
    let chart_css_bytes = std::fs::read(append_path(base_dir, SPECTRUM_CHART_D3_CSS_FILENAME))?;

    write!(ostr, "<!DOCTYPE html><html>{ENDLINE}")?;
    write!(ostr, "<head>{ENDLINE}")?;
    write!(ostr, "<meta charset=\"utf-8\">{ENDLINE}")?;
    write!(ostr, "<title>{}</title>{ENDLINE}", html_escape(page_title))?;

    ostr.write_all(b"<script>")?;
    ostr.write_all(&d3_bytes)?;
    write!(ostr, "</script>{ENDLINE}")?;

    ostr.write_all(b"<script>")?;
    ostr.write_all(&chart_js_bytes)?;
    write!(ostr, "</script>{ENDLINE}")?;

    write!(ostr, "<script>{SPECTRUM_CHART_SETUP_JS}</script>{ENDLINE}")?;

    ostr.write_all(b"<style>")?;
    ostr.write_all(&chart_css_bytes)?;
    write!(ostr, "</style>{ENDLINE}")?;

    write!(ostr, "</head>{ENDLINE}")?;
    Ok(())
}

/// Writes JavaScript constructing `var spec_chart_{div_name} = new SpectrumChartD3(...)`.
/// Does not emit `<script>` tags.
// Ported from: src/D3SpectrumExport.cpp:write_js_for_chart
pub fn write_js_for_chart<W: Write>(
    ostr: &mut W,
    div_name: &str,
    chart_title: &str,
    x_axis_title: &str,
    y_axis_title: &str,
) -> bool {
    write!(
        ostr,
        "var spec_chart_{div_name} = new SpectrumChartD3('{div_name}', {{'title': {}, 'xlabel': {}, 'ylabel': {}}});{ENDLINE}",
        js_string_literal(chart_title),
        js_string_literal(x_axis_title),
        js_string_literal(y_axis_title),
    )
    .is_ok()
}

/// Writes `var data_{div_name} = {...};` and calls `spec_chart_{div_name}.setData(...)`.
/// Does not emit `<script>` tags.
// Ported from: src/D3SpectrumExport.cpp:write_and_set_data_for_chart (3-arg overload)
pub fn write_and_set_data_for_chart<W: Write>(
    ostr: &mut W,
    div_name: &str,
    measurements: &[(&Measurement, D3SpectrumOptions)],
) -> bool {
    write_and_set_data_for_chart_with_templates(ostr, div_name, measurements, &[])
}

/// Writes `var data_{div_name} = {...};` including optional stacked `templates` histograms,
/// and calls `spec_chart_{div_name}.setData(...)`. Does not emit `<script>` tags.
// Ported from: src/D3SpectrumExport.cpp:write_and_set_data_for_chart (4-arg overload)
pub fn write_and_set_data_for_chart_with_templates<W: Write>(
    ostr: &mut W,
    div_name: &str,
    measurements: &[(&Measurement, D3SpectrumOptions)],
    templates: &[(&Measurement, D3SpectrumOptions)],
) -> bool {
    write_and_set_data_for_chart_inner(ostr, div_name, measurements, templates).is_ok()
}

fn write_and_set_data_for_chart_inner<W: Write>(
    ostr: &mut W,
    div_name: &str,
    measurements: &[(&Measurement, D3SpectrumOptions)],
    templates: &[(&Measurement, D3SpectrumOptions)],
) -> io::Result<()> {
    write!(ostr, "{ENDLINE}var data_{div_name} = {{{ENDLINE}")?;

    let update_time = chrono::Local::now().format("%Y%m%dT%H%M%S");
    write!(ostr, "\"updateTime\": \"{update_time}\",{ENDLINE}")?;
    write!(ostr, "\"spectra\": [{ENDLINE}")?;

    let mut background_ids: BTreeMap<usize, i32> = BTreeMap::new();
    let mut foreground_ids: Vec<usize> = Vec::new();
    for (id, (_, opts)) in measurements.iter().enumerate() {
        if opts.spectrum_type == SpectrumType::Background {
            while let Some(fg_id) = foreground_ids.pop() {
                background_ids.insert(fg_id, id as i32);
            }
        } else {
            background_ids.insert(id, -1);
            foreground_ids.push(id);
        }
    }

    for (i, (meas, opts)) in measurements.iter().enumerate() {
        if i > 0 {
            write!(ostr, ",{ENDLINE}")?;
        }
        // Match C++ `std::map<size_t, int>::operator[]` which yields `0` for background entries.
        let bg_id = background_ids.get(&i).copied().unwrap_or(0);
        write_spectrum_data_js_inner(ostr, meas, opts, i, bg_id)?;
    }

    write!(ostr, "{ENDLINE}]")?;

    if !templates.is_empty() {
        write!(ostr, ",{ENDLINE}\"templates\": [{ENDLINE}")?;
        for (i, (meas, opts)) in templates.iter().enumerate() {
            if i > 0 {
                write!(ostr, ",{ENDLINE}")?;
            }
            write_template_data_js_inner(ostr, meas, opts)?;
        }
        write!(ostr, "{ENDLINE}]")?;
    }

    write!(ostr, "{ENDLINE}}};{ENDLINE}")?;
    write!(
        ostr,
        "spec_chart_{div_name}.setData(data_{div_name});{ENDLINE}"
    )?;
    Ok(())
}

/// Writes JavaScript option setter calls for `spec_chart_{div_name}` and defines
/// `var reference_lines_{div_name}`. Does not emit `<script>` tags.
// Ported from: src/D3SpectrumExport.cpp:write_set_options_for_chart
pub fn write_set_options_for_chart<W: Write>(
    ostr: &mut W,
    div_name: &str,
    options: &D3SpectrumChartOptions,
) -> bool {
    write_set_options_for_chart_inner(ostr, div_name, options).is_ok()
}

fn write_set_options_for_chart_inner<W: Write>(
    ostr: &mut W,
    div_name: &str,
    options: &D3SpectrumChartOptions,
) -> io::Result<()> {
    let graph = format!("spec_chart_{div_name}");

    if f64::from(options.x_min - options.x_max).abs() < f64::EPSILON
        && options.x_max > options.x_min
    {
        write!(
            ostr,
            "{graph}.setXRange({},{});{ENDLINE}",
            format_g(f64::from(options.x_min), DEFAULT_STREAM_PRECISION),
            format_g(f64::from(options.x_max), DEFAULT_STREAM_PRECISION),
        )?;
    }

    if options.use_log_y_axis {
        write!(ostr, "{graph}.setLogY();{ENDLINE}")?;
    } else {
        write!(ostr, "{graph}.setLinearY();{ENDLINE}")?;
    }

    if options.show_vertical_grid_lines {
        write!(ostr, "{graph}.setGridX(true);{ENDLINE}")?;
    }
    if options.show_horizontal_grid_lines {
        write!(ostr, "{graph}.setGridY(true);{ENDLINE}")?;
    }

    if options.legend_enabled {
        write!(ostr, "{graph}.setShowLegend(true);{ENDLINE}")?;
    }
    if options.compact_x_axis {
        write!(ostr, "{graph}.setCompactXAxis(true);{ENDLINE}")?;
    }
    if options.legend_shows_titles {
        write!(ostr, "{graph}.setLegendShowsTitles(true);{ENDLINE}")?;
    }
    if options.compact_legend {
        write!(ostr, "{graph}.setCompactLegend(true);{ENDLINE}")?;
    }

    if options.show_peak_user_labels {
        write!(ostr, "{graph}.setShowUserLabels(true);{ENDLINE}")?;
    }
    if options.show_peak_energy_labels {
        write!(ostr, "{graph}.setShowPeakLabels(true);{ENDLINE}")?;
    }
    if options.show_peak_nuclide_labels {
        write!(ostr, "{graph}.setShowNuclideNames(true);{ENDLINE}")?;
    }
    if options.show_peak_nuclide_energy_labels {
        write!(ostr, "{graph}.setShowNuclideEnergies(true);{ENDLINE}")?;
    }

    if options.background_subtract {
        write!(ostr, "{graph}.setBackgroundSubtract(true);{ENDLINE}")?;
    }

    if !options.allow_drag_roi_extent {
        write!(ostr, "{graph}.setAllowDragRoiExtent(false);{ENDLINE}")?;
    }

    if options.show_escape_peak_marker {
        write!(ostr, "{graph}.setEscapePeaks(true);{ENDLINE}")?;
    }
    if options.show_compton_peak_marker {
        write!(ostr, "{graph}.setComptonPeaks(true);{ENDLINE}")?;
    }
    if options.show_compton_edge_marker {
        write!(ostr, "{graph}.setComptonEdge(true);{ENDLINE}")?;
    }
    if options.show_sum_peak_marker {
        write!(ostr, "{graph}.setSumPeaks(true);{ENDLINE}")?;
    }

    if !options.reference_lines_json.is_empty() {
        let mut reference_json = String::from("[");
        for (idx, line_json) in options.reference_lines_json.values().enumerate() {
            if idx > 0 {
                reference_json.push(',');
            }
            reference_json.push_str(&line_json.replace('<', "\\u003C"));
        }
        reference_json.push_str("];");
        write!(
            ostr,
            "var reference_lines_{div_name} = {reference_json};{ENDLINE}"
        )?;
    } else {
        write!(ostr, "var reference_lines_{div_name} = [];{ENDLINE}")?;
    }

    Ok(())
}

/// Writes the HTML control panel (Y-scale selector, grid/legend/peak/marker checkboxes, and
/// reference gamma selector) for the chart in `div_id`.
// Ported from: src/D3SpectrumExport.cpp:write_html_display_options_for_chart
pub fn write_html_display_options_for_chart<W: Write>(
    ostr: &mut W,
    div_id: &str,
    options: &D3SpectrumChartOptions,
) -> bool {
    write_html_display_options_for_chart_inner(ostr, div_id, options).is_ok()
}

fn checked(flag: bool) -> &'static str {
    if flag { "checked" } else { "" }
}

fn write_html_display_options_for_chart_inner<W: Write>(
    ostr: &mut W,
    div_id: &str,
    options: &D3SpectrumChartOptions,
) -> io::Result<()> {
    let lin_sel = if !options.use_log_y_axis {
        "selected"
    } else {
        ""
    };
    let log_sel = if options.use_log_y_axis {
        "selected"
    } else {
        ""
    };

    write!(
        ostr,
        "<div style=\"margin-top: 10px; display: inline-block;\"><label>{ENDLINE}\
         Y Scale:{ENDLINE}\
         <select onchange=\"onyscalechange(this,spec_chart_{div_id})\" >{ENDLINE}\
         <option value=\"lin\" {lin_sel}>Linear</option>{ENDLINE}\
         <option value=\"log\" {log_sel}>Log</option>{ENDLINE}\
         <option value=\"sqrt\">Sqrt</option>{ENDLINE}\
         </select></label>{ENDLINE}{ENDLINE}"
    )?;

    write!(
        ostr,
        "<label><input type=\"checkbox\" onchange=\"ongridxchange(this,spec_chart_{div_id})\" {}>Grid X</label>{ENDLINE}\
         <label><input type=\"checkbox\" onchange=\"ongridychange(this,spec_chart_{div_id})\" {}>Grid Y</label>{ENDLINE}{ENDLINE}",
        checked(options.show_vertical_grid_lines),
        checked(options.show_horizontal_grid_lines),
    )?;

    write!(
        ostr,
        "<label>{ENDLINE}\
         Data to display:{ENDLINE}\
         <select onchange=\"ondatachange(this,spec_chart_{div_id},data_{div_id})\">{ENDLINE}\
         <option value=\"none\">none</option>{ENDLINE}\
         <option value=\"data\" selected>{}</option></select></label>{ENDLINE}{ENDLINE}",
        html_escape(&options.data_title),
    )?;

    write!(
        ostr,
        "<br /><label><input type=\"checkbox\" onchange=\"showForegroundPeaks(this,spec_chart_{div_id})\" checked>Draw foreground peaks</label>{ENDLINE}\
         <label><input type=\"checkbox\" onchange=\"alert('Peak drawing not implemented yet');\">Draw background peaks</label>{ENDLINE}\
         <label><input type=\"checkbox\" onchange=\"alert('Peak drawing not implemented yet');\">Draw secondary peaks</label>{ENDLINE}\
         <label><input type=\"checkbox\" onchange=\"showTitle(this,spec_chart_{div_id})\" checked>Show Title</label>{ENDLINE}{ENDLINE}"
    )?;

    write!(
        ostr,
        "<br /><label><input id=\"legendoption\" type=\"checkbox\" onchange=\"setShowLegend(this,spec_chart_{div_id});\" {}>Draw Legend</label>{ENDLINE}\
         <label><input type=\"checkbox\" onchange=\"setCompactXAxis(this,spec_chart_{div_id});\" {}>Compact x-axis</label>{ENDLINE}\
         <label><input type=\"checkbox\" onchange=\"setShowMouseStats(this,spec_chart_{div_id});\" checked>Mouse Position stats</label>{ENDLINE}\
         <label><input type=\"checkbox\" onchange=\"setShowAnimation(this,spec_chart_{div_id})\">Show zoom animation with duration: \
         <input type=\"number\" size=3 value=\"200\" min=\"0\" id=\"animation-duration\" \
         oninput=\"setAnimationDuration(this.value,spec_chart_{div_id});\"><label>ms</label></label>{ENDLINE}{ENDLINE}\
         <br /> ",
        checked(options.legend_enabled),
        checked(options.compact_x_axis),
    )?;

    write!(
        ostr,
        "<label><input type=\"checkbox\" onchange=\"setShowUserLabels(this,spec_chart_{div_id});\" {}>Show User Labels</label>{ENDLINE}\
         <label><input type=\"checkbox\" onchange=\"setShowPeakLabels(this,spec_chart_{div_id});\" {}>Show Peak Labels</label>{ENDLINE}\
         <label><input type=\"checkbox\" onchange=\"setShowNuclideNames(this,spec_chart_{div_id});\" {}>Show Nuclide Names</label>{ENDLINE}\
         <label><input type=\"checkbox\" onchange=\"setShowNuclideEnergies(this,spec_chart_{div_id});\" {}>Show Nuclide Energies</label>{ENDLINE}\
         {ENDLINE}{ENDLINE}\
         <br />{ENDLINE}\
         <label><input type=\"checkbox\" onchange=\"setAdjustYAxisPadding(this,spec_chart_{div_id});\" checked>Adjust for y-labels</label>{ENDLINE}\
         <label><input type=\"checkbox\" onchange=\"setWheelScrollYAxis(this,spec_chart_{div_id});\" checked>Scroll over y-axis zooms-y</label>{ENDLINE}{ENDLINE}",
        checked(options.show_peak_user_labels),
        checked(options.show_peak_energy_labels),
        checked(options.show_peak_nuclide_labels),
        checked(options.show_peak_nuclide_energy_labels),
    )?;

    write!(
        ostr,
        "<br />{ENDLINE}\
         <label><input type=\"checkbox\" onchange=\"setComptonEdge(this,spec_chart_{div_id});\" {}>Show compton edge</label>{ENDLINE}\
         <label><input type=\"checkbox\" onchange=\"setComptonPeaks(this,spec_chart_{div_id});\" {}>Show compton peak energy with angle: \
         <input type=\"number\" size=5 placeholder=\"180\" value=\"180\" max=\"180\" min=\"0\" id=\"angle-text\" \
         oninput=\"setComptonPeakAngle(this.value,spec_chart_{div_id});\"><label>degrees</label></label>{ENDLINE}\
         <label><input type=\"checkbox\" onchange=\"setEscapePeaks(this,spec_chart_{div_id});\" {}>Show escape peak energies</label>{ENDLINE}\
         <label><input type=\"checkbox\" onchange=\"setSumPeaks(this,spec_chart_{div_id});\" {}>Show sum peak energies</label>{ENDLINE}{ENDLINE}",
        checked(options.show_compton_edge_marker),
        checked(options.show_compton_peak_marker),
        checked(options.show_escape_peak_marker),
        checked(options.show_sum_peak_marker),
    )?;

    write!(
        ostr,
        "<br />{ENDLINE}\
         <label><input type=\"checkbox\" onchange=\"setBackgroundSubtract(this,spec_chart_{div_id})\" {}>Background subtract</label>{ENDLINE}\
         <label><input id=\"scaleroption\" type=\"checkbox\" onchange=\"setShowSpectrumScaleFactorWidget(this,spec_chart_{div_id})\">Enable scale background and secondary</label>{ENDLINE}\
         <label><input type=\"checkbox\" onchange=\"setShowXAxisSliderChart(this,spec_chart_{div_id});\">Show x-axis slider chart</label>{ENDLINE}\
         <label><input type=\"checkbox\" onchange=\"setXRangeArrows(this,spec_chart_{div_id})\" checked>Show x-axis range continuse arrows</label>{ENDLINE}{ENDLINE}\
         <br />{ENDLINE}{ENDLINE}</div>",
        checked(options.background_subtract),
    )?;

    write!(
        ostr,
        "<div class=\"referenceGammaSelectDiv\"><span>Reference Gammas: </span><br />{ENDLINE}"
    )?;

    if !options.reference_lines_json.is_empty() {
        write!(
            ostr,
            "<select id=\"referenceGammaSelect{div_id}\" multiple class=\"referenceGammaSelect\"  \
             onchange=\"onrefgammachange(this,spec_chart_{div_id},reference_lines_{div_id})\">{ENDLINE}"
        )?;

        for key in options.reference_lines_json.keys() {
            let name = html_escape(key);
            write!(
                ostr,
                "<option value=\"{name}\" selected>{name}</option>{ENDLINE}"
            )?;
        }

        write!(ostr, "</select>{ENDLINE}")?;
    }

    write!(ostr, "</div>{ENDLINE}")?;
    Ok(())
}

fn write_d3_html_body_inner<W: Write>(
    ostr: &mut W,
    measurements: &[(&Measurement, D3SpectrumOptions)],
    templates: &[(&Measurement, D3SpectrumOptions)],
    options: &D3SpectrumChartOptions,
) -> io::Result<()> {
    let div_id = "chart1";

    write!(
        ostr,
        "<body><div id=\"{div_id}\" class=\"chart\" oncontextmenu=\"return false;\"></div>{ENDLINE}"
    )?;
    write!(ostr, "<script>{ENDLINE}")?;

    write!(
        ostr,
        "var spec_chart_{div_id} = new SpectrumChartD3('{div_id}', {{'title': {}, 'xlabel': {}, 'ylabel': {}}});{ENDLINE}",
        js_string_literal(&options.data_title),
        js_string_literal(&options.x_axis_title),
        js_string_literal(&options.y_axis_title),
    )?;

    write_and_set_data_for_chart_inner(ostr, div_id, measurements, templates)?;

    write!(ostr, "{RESIZE_CHART_JS}{ENDLINE}")?;

    write_set_options_for_chart_inner(ostr, div_id, options)?;
    write!(ostr, "spec_chart_{div_id}.setShowPeaks(1,false);{ENDLINE}")?;
    write!(ostr, "spec_chart_{div_id}.setShowPeaks(2,false);{ENDLINE}")?;
    write!(ostr, "resizeChart();{ENDLINE}")?;
    write!(ostr, "</script>{ENDLINE}")?;

    write_html_display_options_for_chart_inner(ostr, div_id, options)?;

    if !options.reference_lines_json.is_empty() {
        write!(
            ostr,
            "<script>onrefgammachange(document.getElementById('referenceGammaSelect{div_id}'),\
             spec_chart_{div_id},reference_lines_{div_id});</script>{ENDLINE}"
        )?;
    }

    write!(ostr, "</body>{ENDLINE}")?;
    write!(ostr, "</html>{ENDLINE}")?;
    Ok(())
}

/// Writes a complete standalone HTML page containing a D3 spectrum chart using embedded assets.
// Ported from: src/D3SpectrumExport.cpp:write_d3_html (static mode)
#[cfg(feature = "d3-static")]
pub fn write_d3_html<W: Write>(
    ostr: &mut W,
    measurements: &[(&Measurement, D3SpectrumOptions)],
    options: &D3SpectrumChartOptions,
) -> bool {
    write_d3_html_with_templates(ostr, measurements, &[], options)
}

/// Writes a complete standalone HTML page containing a D3 spectrum chart plus stacked filled-area
/// template histograms using embedded assets.
// Ported from: src/D3SpectrumExport.cpp:write_d3_html (static mode, templates overload)
#[cfg(feature = "d3-static")]
pub fn write_d3_html_with_templates<W: Write>(
    ostr: &mut W,
    measurements: &[(&Measurement, D3SpectrumOptions)],
    templates: &[(&Measurement, D3SpectrumOptions)],
    options: &D3SpectrumChartOptions,
) -> bool {
    let res: io::Result<()> = (|| {
        write_html_page_header_static_inner(ostr, &options.title)?;
        write_d3_html_body_inner(ostr, measurements, templates, options)
    })();
    res.is_ok()
}

/// Writes a complete standalone HTML page containing a D3 spectrum chart, loading D3 JS and CSS
/// assets from `base_dir`.
// Ported from: src/D3SpectrumExport.cpp:write_d3_html (runtime mode)
#[cfg(not(feature = "d3-static"))]
pub fn write_d3_html<W: Write>(
    ostr: &mut W,
    measurements: &[(&Measurement, D3SpectrumOptions)],
    options: &D3SpectrumChartOptions,
    base_dir: &str,
) -> bool {
    write_d3_html_with_templates(ostr, measurements, &[], options, base_dir)
}

/// Writes a complete standalone HTML page containing a D3 spectrum chart plus stacked filled-area
/// template histograms, loading D3 JS and CSS assets from `base_dir`.
// Ported from: src/D3SpectrumExport.cpp:write_d3_html (runtime mode, templates overload)
#[cfg(not(feature = "d3-static"))]
pub fn write_d3_html_with_templates<W: Write>(
    ostr: &mut W,
    measurements: &[(&Measurement, D3SpectrumOptions)],
    templates: &[(&Measurement, D3SpectrumOptions)],
    options: &D3SpectrumChartOptions,
    base_dir: &str,
) -> bool {
    write_d3_html_with_templates_from_dir(ostr, measurements, templates, options, base_dir)
}

/// Writes a complete standalone HTML page containing a D3 spectrum chart, loading D3 JS and CSS
/// assets from `base_dir` at runtime.
pub fn write_d3_html_from_dir<W: Write>(
    ostr: &mut W,
    measurements: &[(&Measurement, D3SpectrumOptions)],
    options: &D3SpectrumChartOptions,
    base_dir: &str,
) -> bool {
    write_d3_html_with_templates_from_dir(ostr, measurements, &[], options, base_dir)
}

/// Writes a complete standalone HTML page containing a D3 spectrum chart plus stacked filled-area
/// template histograms, loading D3 JS and CSS assets from `base_dir` at runtime.
pub fn write_d3_html_with_templates_from_dir<W: Write>(
    ostr: &mut W,
    measurements: &[(&Measurement, D3SpectrumOptions)],
    templates: &[(&Measurement, D3SpectrumOptions)],
    options: &D3SpectrumChartOptions,
    base_dir: &str,
) -> bool {
    let res: io::Result<()> = (|| {
        write_html_page_header_from_dir_inner(ostr, &options.title, base_dir)?;
        write_d3_html_body_inner(ostr, measurements, templates, options)
    })();
    res.is_ok()
}

// --- SpecFile integration ---

impl SpecFile {
    fn prepare_d3_summed_measurement(
        &self,
        sample_nums: &BTreeSet<i32>,
        det_names: &[String],
    ) -> Option<Measurement> {
        let samples = if sample_nums.is_empty() {
            &self.sample_numbers
        } else {
            sample_nums
        };
        let dets = if det_names.is_empty() {
            self.detector_names.as_slice()
        } else {
            det_names
        };
        let Ok(Some(summed)) = self.sum_measurements(samples, dets, None) else {
            return None;
        };
        if summed.gamma_counts().is_none_or(|c| c.is_empty()) {
            return None;
        }
        Some(summed)
    }

    /// Exports the summed spectrum for `sample_nums` and `det_names` as a standalone D3 HTML file
    /// using compiled-in D3 assets.
    // Ported from: src/SpecFile.cpp:SpecFile::write_d3_html (static mode)
    #[cfg(feature = "d3-static")]
    pub fn write_d3_html<W: Write>(
        &self,
        ostr: &mut W,
        options: &D3SpectrumChartOptions,
        sample_nums: &BTreeSet<i32>,
        det_names: &[String],
    ) -> bool {
        let Some(summed) = self.prepare_d3_summed_measurement(sample_nums, det_names) else {
            return false;
        };
        let measurements = [(&summed, D3SpectrumOptions::default())];
        write_d3_html(ostr, &measurements, options)
    }

    /// Exports the summed spectrum for `sample_nums` and `det_names` as a standalone D3 HTML file,
    /// loading D3 JS and CSS assets from `base_dir`.
    // Ported from: src/SpecFile.cpp:SpecFile::write_d3_html (runtime mode)
    #[cfg(not(feature = "d3-static"))]
    pub fn write_d3_html<W: Write>(
        &self,
        ostr: &mut W,
        options: &D3SpectrumChartOptions,
        sample_nums: &BTreeSet<i32>,
        det_names: &[String],
        base_dir: &str,
    ) -> bool {
        self.write_d3_html_from_dir(ostr, options, sample_nums, det_names, base_dir)
    }

    /// Exports the summed spectrum for `sample_nums` and `det_names` as a standalone D3 HTML file,
    /// loading D3 JS and CSS assets from `base_dir` at runtime.
    pub fn write_d3_html_from_dir<W: Write>(
        &self,
        ostr: &mut W,
        options: &D3SpectrumChartOptions,
        sample_nums: &BTreeSet<i32>,
        det_names: &[String],
        base_dir: &str,
    ) -> bool {
        let Some(summed) = self.prepare_d3_summed_measurement(sample_nums, det_names) else {
            return false;
        };
        let measurements = [(&summed, D3SpectrumOptions::default())];
        write_d3_html_from_dir(ostr, &measurements, options, base_dir)
    }
}

/// Crate-internal entry point used by `SpecFile::write(..., SaveSpectrumAsType::HtmlD3)`.
#[allow(dead_code)]
pub(crate) fn write_d3_html_impl<W: Write>(
    spec: &SpecFile,
    ostr: &mut W,
    samples: &BTreeSet<i32>,
) -> bool {
    let options = D3SpectrumChartOptions::default();
    #[cfg(feature = "d3-static")]
    {
        spec.write_d3_html(ostr, &options, samples, &spec.detector_names)
    }
    #[cfg(not(feature = "d3-static"))]
    {
        spec.write_d3_html(
            ostr,
            &options,
            samples,
            &spec.detector_names,
            D3_SCRIPT_RUNTIME_DIR,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::energy_calibration::EnergyCalibration;
    use std::sync::Arc;

    fn make_poly_measurement(title: &str, counts: Vec<f32>) -> Measurement {
        let mut meas = Measurement::new();
        meas.set_title(title);
        let n = counts.len();
        meas.set_gamma_counts(Some(Arc::new(counts)), 300.0, 320.5);
        let mut cal = EnergyCalibration::new();
        if n > 0 {
            let _ = cal.set_polynomial(n, &[0.0, 3.0], &[]);
            let _ = meas.set_energy_calibration(Arc::new(cal));
        }
        meas
    }

    #[test]
    fn test_escape_json_text_and_unicode_sanitization() {
        assert_eq!(
            escape_json_text("A & B <script>\"\\</script>\t\r\n"),
            "A &amp; B &lt;script&gt;\\\"\\\\&lt;/script&gt;   "
        );
        // U+2028 / U+2029 -> '\n' -> ' ' in JSON text
        assert_eq!(escape_json_text("a\u{2028}b\u{2029}c"), "a b c");
        // U+FFFE / U+FFFF -> U+FFFD
        assert_eq!(escape_json_text("\u{FFFE}\u{FFFF}"), "\u{FFFD}\u{FFFD}");
        // ASCII control char -> '?', DEL (0x7F) dropped
        assert_eq!(escape_json_text("a\x01\x7Fb"), "a?b");
        // Stops at interior NUL like C++ c_str()
        assert_eq!(escape_json_text("abc\0def"), "abc");
        // Invalid UTF-8 bytes become U+FFFD while preserving following ASCII
        assert_eq!(escape_json_text_bytes(&[0xFF, b'A']), "\u{FFFD}A");
        // Valid multi-byte UTF-8 preserved (including 0xA0 trailing byte in 'à' = C3 A0)
        assert_eq!(escape_text("  à  "), "à");
        assert_eq!(escape_text("   \t\n  "), "");
    }

    #[test]
    fn test_js_string_literal_and_html_escape() {
        assert_eq!(
            js_string_literal("a\"b'c<d>e&f\\g\nh\ri\tj\u{2028}k"),
            "\"a\\u0022b\\u0027c\\u003Cd\\u003Ee\\u0026f\\\\g\\nh\\ri\\tj\\nk\""
        );
        assert_eq!(html_escape("<\"'&>"), "&lt;&quot;&#39;&amp;&gt;");
    }

    #[test]
    fn test_write_spectrum_data_js_polynomial_and_neutrons() {
        let mut meas =
            make_poly_measurement("  Test <Spec>  ", vec![1.0, 2.5, f32::NAN, f32::INFINITY]);
        meas.set_neutron_counts(vec![10.0, 20.0], 300.0);

        let mut opts = D3SpectrumOptions::new();
        opts.legend_title = "Legend Title".to_owned();
        opts.legend_info = vec!["File: a.n42".to_owned(), "Samples: 1".to_owned()];

        let mut buf = Vec::new();
        assert!(write_spectrum_data_js(&mut buf, &meas, &opts, 0, -1));
        let json_str = String::from_utf8(buf).unwrap_or_default();

        assert!(json_str.contains("\"title\":\"Test &lt;Spec&gt;\""));
        assert!(json_str.contains("\"legendTitle\":\"Legend Title\""));
        assert!(json_str.contains("\"legendInfo\":[\"File: a.n42\",\"Samples: 1\"]"));
        assert!(json_str.contains("\"id\":0,"));
        assert!(json_str.contains("\"backgroundID\":-1,"));
        assert!(json_str.contains("\"type\":\"FOREGROUND\","));
        assert!(json_str.contains("\"liveTime\":300,"));
        assert!(json_str.contains("\"realTime\":320.5,"));
        assert!(json_str.contains("\"neutrons\":30,"));
        assert!(json_str.contains("\"neutronLiveTime\":300,"));
        assert!(json_str.contains("\"xeqn\": [0,3],"));
        assert!(json_str.contains("\"y\":[1,2.5,0,0],"));
        assert!(json_str.contains("\"yScaleFactor\":1"));

        let parsed: serde_json::Result<serde_json::Value> = serde_json::from_str(&json_str);
        assert!(
            parsed.is_ok(),
            "spectrum JSON must be valid JSON: {json_str}"
        );
    }

    #[test]
    fn test_write_spectrum_data_js_frf_and_lower_edge() {
        // FRF without 5th term converts to xeqn
        let mut meas_frf = Measurement::new();
        meas_frf.set_gamma_counts(Some(Arc::new(vec![1.0, 2.0, 3.0, 4.0])), 10.0, 12.0);
        let mut cal_frf = EnergyCalibration::new();
        assert!(
            cal_frf
                .set_full_range_fraction(4, &[0.0, 400.0], &[])
                .is_ok()
        );
        assert!(meas_frf.set_energy_calibration(Arc::new(cal_frf)).is_ok());

        let mut buf = Vec::new();
        assert!(write_spectrum_data_js(
            &mut buf,
            &meas_frf,
            &D3SpectrumOptions::default(),
            1,
            0
        ));
        let s = String::from_utf8(buf).unwrap_or_default();
        assert!(s.contains("\"xeqn\": [0,100],"));

        // FRF with non-zero 5th term emits x array
        let mut meas_frf5 = Measurement::new();
        meas_frf5.set_gamma_counts(Some(Arc::new(vec![1.0, 2.0, 3.0, 4.0])), 10.0, 12.0);
        let mut cal_frf5 = EnergyCalibration::new();
        assert!(
            cal_frf5
                .set_full_range_fraction(4, &[0.0, 400.0, 0.0, 0.0, 5.0], &[])
                .is_ok()
        );
        assert!(meas_frf5.set_energy_calibration(Arc::new(cal_frf5)).is_ok());

        let mut buf5 = Vec::new();
        assert!(write_spectrum_data_js(
            &mut buf5,
            &meas_frf5,
            &D3SpectrumOptions::default(),
            2,
            -1
        ));
        let s5 = String::from_utf8(buf5).unwrap_or_default();
        assert!(s5.contains("\"x\": ["));
        assert!(!s5.contains("\"xeqn\":"));

        // LowerChannelEdge emits x array
        let mut meas_lce = Measurement::new();
        meas_lce.set_gamma_counts(Some(Arc::new(vec![5.0, 6.0, 7.0, 8.0])), 10.0, 12.0);
        let mut cal_lce = EnergyCalibration::new();
        assert!(
            cal_lce
                .set_lower_channel_energy(4, vec![0.0, 10.0, 25.0, 50.0, 100.0])
                .is_ok()
        );
        assert!(meas_lce.set_energy_calibration(Arc::new(cal_lce)).is_ok());

        let mut buf_lce = Vec::new();
        assert!(write_spectrum_data_js(
            &mut buf_lce,
            &meas_lce,
            &D3SpectrumOptions::default(),
            3,
            -1
        ));
        let s_lce = String::from_utf8(buf_lce).unwrap_or_default();
        assert!(s_lce.contains("\"x\": [0,10,25,50,100],"));
    }

    #[test]
    fn test_write_and_set_data_background_id_assignment_and_templates() {
        let fg1 = make_poly_measurement("FG1", vec![1.0, 2.0, 3.0, 4.0]);
        let fg2 = make_poly_measurement("FG2", vec![2.0, 3.0, 4.0, 5.0]);
        let bg = make_poly_measurement("BG", vec![0.5, 0.5, 0.5, 0.5]);
        let tmpl = make_poly_measurement("TMPL", vec![1.0, 1.0, 1.0, 1.0]);

        let mut bg_opts = D3SpectrumOptions::new();
        bg_opts.spectrum_type = SpectrumType::Background;
        let mut tmpl_opts = D3SpectrumOptions::new();
        tmpl_opts.line_color.clear(); // should default to #888888

        let measurements = [
            (&fg1, D3SpectrumOptions::new()),
            (&fg2, D3SpectrumOptions::new()),
            (&bg, bg_opts),
        ];
        let templates = [(&tmpl, tmpl_opts)];

        let mut buf = Vec::new();
        assert!(write_and_set_data_for_chart_with_templates(
            &mut buf,
            "chart1",
            &measurements,
            &templates
        ));
        let js = String::from_utf8(buf).unwrap_or_default();

        // Both foregrounds get backgroundID: 2; background itself gets backgroundID: 0
        assert!(js.contains("\"id\":0,\n\t\t\t\"backgroundID\":2,"));
        assert!(js.contains("\"id\":1,\n\t\t\t\"backgroundID\":2,"));
        assert!(js.contains("\"id\":2,\n\t\t\t\"backgroundID\":0,"));
        assert!(js.contains("\"templates\": ["));
        assert!(js.contains("\"lineColor\":\"#888888\","));
        assert!(js.contains("spec_chart_chart1.setData(data_chart1);"));
    }

    #[test]
    fn test_write_set_options_and_display_options_and_full_html() {
        let meas = make_poly_measurement("Cs137", vec![10.0, 20.0, 30.0, 40.0]);
        let mut opts = D3SpectrumChartOptions::new();
        opts.title = "Page <Title>".to_owned();
        opts.data_title = "Data <Title>".to_owned();
        opts.use_log_y_axis = false;
        opts.show_vertical_grid_lines = true;
        opts.show_horizontal_grid_lines = true;
        opts.reference_lines_json.insert(
            "Cs137".to_owned(),
            "{\"parent\":\"Cs137\",\"note\":\"</script>\"}".to_owned(),
        );

        let mut html_buf = Vec::new();
        #[cfg(feature = "d3-static")]
        let ok = write_d3_html(&mut html_buf, &[(&meas, D3SpectrumOptions::new())], &opts);
        #[cfg(not(feature = "d3-static"))]
        let ok = write_d3_html(
            &mut html_buf,
            &[(&meas, D3SpectrumOptions::new())],
            &opts,
            D3_SCRIPT_RUNTIME_DIR,
        );
        assert!(ok);

        let html = String::from_utf8(html_buf).unwrap_or_default();
        assert!(html.starts_with("<!DOCTYPE html><html>\r\n<head>\r\n"));
        assert!(html.contains("<title>Page &lt;Title&gt;</title>\r\n"));
        assert!(html.contains("spec_chart_chart1.setLinearY();\r\n"));
        assert!(html.contains("spec_chart_chart1.setGridX(true);\r\n"));
        assert!(html.contains("spec_chart_chart1.setGridY(true);\r\n"));
        assert!(html.contains("\\u003C/script>"));
        assert!(html.contains(
            "var reference_lines_chart1 = [{\"parent\":\"Cs137\",\"note\":\"\\u003C/script>\"}];;\r\n"
        ));
        assert!(html.contains("<option value=\"Cs137\" selected>Cs137</option>\r\n"));
        assert!(html.ends_with("</body>\r\n</html>\r\n"));

        // Runtime directory loading also succeeds and produces identical output to static mode
        let mut runtime_buf = Vec::new();
        assert!(write_d3_html_from_dir(
            &mut runtime_buf,
            &[(&meas, D3SpectrumOptions::new())],
            &opts,
            D3_SCRIPT_RUNTIME_DIR,
        ));
        assert!(!runtime_buf.is_empty());

        // Missing directory fails cleanly
        let mut fail_buf = Vec::new();
        assert!(!write_d3_html_from_dir(
            &mut fail_buf,
            &[(&meas, D3SpectrumOptions::new())],
            &opts,
            "/nonexistent_d3_dir_path",
        ));
    }

    #[test]
    fn test_spec_file_write_d3_html_and_impl() {
        let mut sf = SpecFile::new();
        let meas = make_poly_measurement("Single", vec![1.0, 2.0, 3.0, 4.0]);
        assert!(sf.add_measurement(meas, true).is_ok());

        let mut buf = Vec::new();
        assert!(write_d3_html_impl(&sf, &mut buf, &BTreeSet::new()));
        let html = String::from_utf8(buf).unwrap_or_default();
        assert!(html.contains("\"title\":\"Single\""));

        // Empty SpecFile returns false
        let empty = SpecFile::new();
        let mut empty_buf = Vec::new();
        assert!(!write_d3_html_impl(
            &empty,
            &mut empty_buf,
            &BTreeSet::new()
        ));
    }

    #[cfg(feature = "d3-static")]
    #[test]
    fn test_static_assets_non_empty() {
        assert!(!d3_js().is_empty());
        assert!(!spectrum_chart_d3_js().is_empty());
        assert!(!spectrum_chart_d3_css().is_empty());
        assert_eq!(spectrum_chart_setup_code(), spectrum_chart_setup_js());
    }
}
