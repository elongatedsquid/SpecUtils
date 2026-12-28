// Ported from: SpecUtils/SpecFile_location.h, src/SpecFile_location.cpp

use std::sync::Arc;

use crate::date_time::{
    DateParseEndianType, TimePoint, is_special, time_from_str, to_extended_iso_string,
};
use crate::parse_utils::{valid_latitude, valid_longitude};
use crate::string_algo::{parse_double, parse_float};
use crate::xml_dom::{XmlElem, XmlNode};
use crate::{Result, SpecUtilsError};

use std::f64::consts::PI;

fn parse_child_float<'a, N: XmlElem<'a>>(parent: N, child_name: &str, answer: &mut f32) -> bool {
    let Some(child) = parent.first_node(child_name) else {
        return false;
    };
    let val_str = child.value();
    if val_str.is_empty() {
        return false;
    }
    if let Some(val) = parse_float(val_str) {
        *answer = val;
        true
    } else {
        false
    }
}

fn parse_child_double<'a, N: XmlElem<'a>>(parent: N, child_name: &str, answer: &mut f64) -> bool {
    let Some(child) = parent.first_node(child_name) else {
        return false;
    };
    let val_str = child.value();
    if val_str.is_empty() {
        return false;
    }
    if let Some(val) = parse_double(val_str) {
        *answer = val;
        true
    } else {
        false
    }
}

/// Geographical coordinates providing latitude, longitude, elevation, and accuracies.
// Ported from: SpecUtils/SpecFile_location.h:GeographicPoint
#[derive(Debug, Clone, PartialEq)]
pub struct GeographicPoint {
    /// Latitude in degrees (`NaN` if unspecified).
    pub latitude: f64,
    /// Longitude in degrees (`NaN` if unspecified).
    pub longitude: f64,
    /// Elevation in meters (`NaN` if unspecified).
    pub elevation: f32,
    /// Difference between elevation and earth's surface in meters (`NaN` if unspecified).
    pub elevation_offset: f32,
    /// Horizontal accuracy in meters (`NaN` if unspecified).
    pub coords_accuracy: f32,
    /// Elevation accuracy in meters (`NaN` if unspecified).
    pub elevation_accuracy: f32,
    /// Elevation offset accuracy in meters (`NaN` if unspecified).
    pub elevation_offset_accuracy: f32,
    /// Timestamp of the GPS fix.
    pub position_time: TimePoint,
}

impl Default for GeographicPoint {
    fn default() -> Self {
        Self {
            latitude: f64::NAN,
            longitude: f64::NAN,
            elevation: f32::NAN,
            elevation_offset: f32::NAN,
            coords_accuracy: f32::NAN,
            elevation_accuracy: f32::NAN,
            elevation_offset_accuracy: f32::NAN,
            position_time: TimePoint::ZERO,
        }
    }
}

impl GeographicPoint {
    /// Returns `true` if both latitude and longitude are valid.
    pub fn has_coordinates(&self) -> bool {
        valid_longitude(self.longitude) && valid_latitude(self.latitude)
    }
}

/// Coordinate representation of a [`RelativeLocation`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CoordinateType {
    /// `(dx, dy, dz)` cartesian offsets.
    Cartesian,
    /// `(azimuth, inclination, distance)` polar coordinates (degrees, degrees, mm).
    Polar,
    /// Unset.
    Undefined,
}

/// Relative position of an instrument, detector, or item relative to an origin.
// Ported from: SpecUtils/SpecFile_location.h:RelativeLocation
#[derive(Debug, Clone, PartialEq)]
pub struct RelativeLocation {
    /// Storage representation.
    pub coord_type: CoordinateType,
    /// Raw coordinate triplet.
    pub coordinates: [f32; 3],
    /// Optional origin description.
    pub origin_description: String,
    /// Optional geographic origin.
    pub origin_geo_point: Option<Arc<GeographicPoint>>,
}

impl Default for RelativeLocation {
    fn default() -> Self {
        Self {
            coord_type: CoordinateType::Undefined,
            coordinates: [f32::NAN; 3],
            origin_description: String::new(),
            origin_geo_point: None,
        }
    }
}

impl RelativeLocation {
    /// Sets cartesian `(dx, dy, dz)` coordinates.
    pub fn from_cartesian(&mut self, dx: f32, dy: f32, dz: f32) {
        self.coord_type = CoordinateType::Cartesian;
        self.coordinates = [dx, dy, dz];
    }

    /// Sets polar `(azimuth, inclination, distance)` coordinates.
    pub fn from_polar(&mut self, azimuth: f32, inclination: f32, distance: f32) {
        self.coord_type = CoordinateType::Polar;
        self.coordinates = [azimuth, inclination, distance];
    }

    /// Horizontal displacement (`dx`).
    pub fn dx(&self) -> f32 {
        match self.coord_type {
            CoordinateType::Undefined => return f32::NAN,
            CoordinateType::Cartesian => return self.coordinates[0],
            CoordinateType::Polar => {}
        }
        if self.coordinates[2].is_nan() {
            return f32::NAN;
        }
        let deg_to_rad = PI / 180.0;
        let azimuth = deg_to_rad
            * if self.coordinates[0].is_nan() {
                0.0
            } else {
                f64::from(self.coordinates[0])
            };
        let inclination = deg_to_rad
            * if self.coordinates[1].is_nan() {
                0.0
            } else {
                f64::from(self.coordinates[1])
            };
        let dist = f64::from(self.coordinates[2]);
        (dist * azimuth.sin() * inclination.cos()) as f32
    }

    /// Vertical displacement (`dy`).
    pub fn dy(&self) -> f32 {
        match self.coord_type {
            CoordinateType::Undefined => return f32::NAN,
            CoordinateType::Cartesian => return self.coordinates[1],
            CoordinateType::Polar => {}
        }
        if self.coordinates[2].is_nan() {
            return f32::NAN;
        }
        let deg_to_rad = PI / 180.0;
        let inclination = deg_to_rad
            * if self.coordinates[1].is_nan() {
                0.0
            } else {
                f64::from(self.coordinates[1])
            };
        let dist = f64::from(self.coordinates[2]);
        (dist * inclination.sin()) as f32
    }

    /// Displacement along detector axis (`dz`).
    pub fn dz(&self) -> f32 {
        match self.coord_type {
            CoordinateType::Undefined => return f32::NAN,
            CoordinateType::Cartesian => return self.coordinates[2],
            CoordinateType::Polar => {}
        }
        if self.coordinates[2].is_nan() {
            return f32::NAN;
        }
        let deg_to_rad = PI / 180.0;
        let azimuth = deg_to_rad
            * if self.coordinates[0].is_nan() {
                0.0
            } else {
                f64::from(self.coordinates[0])
            };
        let inclination = deg_to_rad
            * if self.coordinates[1].is_nan() {
                0.0
            } else {
                f64::from(self.coordinates[1])
            };
        let dist = f64::from(self.coordinates[2]);
        (dist * azimuth.cos() * inclination.cos()) as f32
    }

    /// Horizontal angle in degrees (`-180..=180`).
    pub fn azimuth(&self) -> f32 {
        match self.coord_type {
            CoordinateType::Undefined => return 0.0,
            CoordinateType::Polar => return self.coordinates[0],
            CoordinateType::Cartesian => {}
        }
        if self.coordinates[0].is_nan() || self.coordinates[2].is_nan() {
            return f32::NAN;
        }
        let rad_to_deg = 180.0 / PI;
        let x = f64::from(self.coordinates[2]);
        let y = f64::from(self.coordinates[0]);
        if x > 0.0 {
            (rad_to_deg * (y / x).atan()) as f32
        } else if x < 0.0 && y >= 0.0 {
            ((rad_to_deg * (y / x).atan()) + 180.0) as f32
        } else if x < 0.0 && y < 0.0 {
            ((rad_to_deg * (y / x).atan()) - 180.0) as f32
        } else if x == 0.0 && y > 0.0 {
            90.0
        } else if x == 0.0 && y < 0.0 {
            -90.0
        } else {
            0.0
        }
    }

    /// Vertical elevation angle in degrees (`-90..=90`).
    pub fn inclination(&self) -> f32 {
        match self.coord_type {
            CoordinateType::Undefined => return 0.0,
            CoordinateType::Polar => return self.coordinates[1],
            CoordinateType::Cartesian => {}
        }
        if self.coordinates[1].is_nan() {
            return f32::NAN;
        }
        let rad_to_deg = 180.0 / PI;
        let x = if self.coordinates[0].is_nan() {
            0.0
        } else {
            f64::from(self.coordinates[0])
        };
        let y = if self.coordinates[2].is_nan() {
            0.0
        } else {
            f64::from(self.coordinates[2])
        };
        let z = if self.coordinates[1].is_nan() {
            0.0
        } else {
            f64::from(self.coordinates[1])
        };
        let r = (x * x + y * y + z * z).sqrt();
        if r.abs() <= f64::from(f32::EPSILON) {
            return 0.0;
        }
        (rad_to_deg * (z / r).asin()) as f32
    }

    /// Distance in millimeters.
    pub fn distance(&self) -> f32 {
        match self.coord_type {
            CoordinateType::Undefined => return 0.0,
            CoordinateType::Polar => return self.coordinates[2],
            CoordinateType::Cartesian => {}
        }
        if self.coordinates[0].is_nan()
            && self.coordinates[1].is_nan()
            && self.coordinates[2].is_nan()
        {
            return f32::NAN;
        }
        let x = if self.coordinates[0].is_nan() {
            0.0
        } else {
            f64::from(self.coordinates[0])
        };
        let y = if self.coordinates[2].is_nan() {
            0.0
        } else {
            f64::from(self.coordinates[2])
        };
        let z = if self.coordinates[1].is_nan() {
            0.0
        } else {
            f64::from(self.coordinates[1])
        };
        (x * x + y * y + z * z).sqrt() as f32
    }
}

/// 3D orientation in degrees.
// Ported from: SpecUtils/SpecFile_location.h:Orientation
#[derive(Debug, Clone, PartialEq)]
pub struct Orientation {
    /// Azimuth in degrees.
    pub azimuth: f32,
    /// Inclination in degrees.
    pub inclination: f32,
    /// Roll in degrees.
    pub roll: f32,
}

impl Default for Orientation {
    fn default() -> Self {
        Self {
            azimuth: f32::NAN,
            inclination: f32::NAN,
            roll: f32::NAN,
        }
    }
}

/// Kind of N42-2012 state element owning a [`LocationState`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StateType {
    /// `<RadDetectorState>`
    Detector,
    /// `<RadInstrumentState>`
    Instrument,
    /// `<RadItemState>`
    Item,
    /// Undefined
    Undefined,
}

/// Position, speed, and/or orientation of an instrument, detector, or item.
// Ported from: SpecUtils/SpecFile_location.h:LocationState
#[derive(Debug, Clone, PartialEq)]
pub struct LocationState {
    /// State element kind.
    pub state_type: StateType,
    /// Speed in m/s (`NaN` if unset).
    pub speed: f32,
    /// Optional geographic location.
    pub geo_location: Option<Arc<GeographicPoint>>,
    /// Optional relative location.
    pub relative_location: Option<Arc<RelativeLocation>>,
    /// Optional orientation.
    pub orientation: Option<Arc<Orientation>>,
}

impl Default for LocationState {
    fn default() -> Self {
        Self {
            state_type: StateType::Undefined,
            speed: f32::NAN,
            geo_location: None,
            relative_location: None,
            orientation: None,
        }
    }
}

fn parse_geo_point_xml<'a, N: XmlElem<'a>>(geo_node: N) -> Option<Arc<GeographicPoint>> {
    let mut geo = GeographicPoint::default();
    if !parse_child_double(geo_node, "LatitudeValue", &mut geo.latitude) {
        parse_child_double(geo_node, "Latitude", &mut geo.latitude);
    }
    if !parse_child_double(geo_node, "LongitudeValue", &mut geo.longitude) {
        parse_child_double(geo_node, "Longitude", &mut geo.longitude);
    }
    if !parse_child_float(geo_node, "ElevationValue", &mut geo.elevation) {
        parse_child_float(geo_node, "Elevation", &mut geo.elevation);
    }
    if !parse_child_float(geo_node, "ElevationOffsetValue", &mut geo.elevation_offset) {
        parse_child_float(geo_node, "ElevationOffset", &mut geo.elevation_offset);
    }
    parse_child_float(geo_node, "GeoPointAccuracyValue", &mut geo.coords_accuracy);
    parse_child_float(
        geo_node,
        "ElevationAccuracyValue",
        &mut geo.elevation_accuracy,
    );
    parse_child_float(
        geo_node,
        "ElevationOffsetAccuracyValue",
        &mut geo.elevation_offset_accuracy,
    );

    let time_str = geo_node
        .first_node("PositionTime")
        .map(XmlElem::value)
        .or_else(|| geo_node.first_iattr("valueDateTime"))
        .or_else(|| geo_node.first_iattr("DateTime"))
        .or_else(|| geo_node.first_inode("DateTime").map(XmlElem::value))
        .or_else(|| geo_node.first_inode("ValueDateTime").map(XmlElem::value));

    if let Some(ts) = time_str
        && !ts.is_empty()
    {
        geo.position_time = time_from_str(ts, DateParseEndianType::MiddleEndianFirst);
    }

    if (valid_longitude(geo.longitude) && valid_latitude(geo.latitude)) || !geo.elevation.is_nan() {
        Some(Arc::new(geo))
    } else {
        None
    }
}

impl LocationState {
    /// Populates from an N42-2012 `<RadDetectorState>`, `<RadInstrumentState>`, or `<RadItemState>`.
    // Ported from: src/SpecFile_location.cpp:LocationState::from_n42_2012
    pub fn from_n42_2012(state_parent_node: &XmlNode) -> Result<Self> {
        Self::from_n42_2012_elem(state_parent_node)
    }

    pub(crate) fn from_n42_2012_elem<'a, N: XmlElem<'a>>(state_parent_node: N) -> Result<Self> {
        let state_vector = state_parent_node.first_node("StateVector").ok_or_else(|| {
            SpecUtilsError::SpecFile(
                "LocationState::from_n42_2012: no 'StateVector' child element.".to_owned(),
            )
        })?;

        let mut loc_state = Self::default();
        if state_parent_node.name_ieq("RadDetectorState") {
            loc_state.state_type = StateType::Detector;
        } else if state_parent_node.name_ieq("RadInstrumentState") {
            loc_state.state_type = StateType::Instrument;
        } else if state_parent_node.name_ieq("RadItemState") {
            loc_state.state_type = StateType::Item;
        } else {
            loc_state.state_type = StateType::Undefined;
        }

        let mut read_something_in = false;
        if parse_child_float(state_vector, "SpeedValue", &mut loc_state.speed) {
            read_something_in = true;
        }

        if let Some(orientation_node) = state_vector.first_node("Orientation") {
            let mut tmp = Orientation::default();
            parse_child_float(orientation_node, "AzimuthValue", &mut tmp.azimuth);
            parse_child_float(orientation_node, "InclinationValue", &mut tmp.inclination);
            parse_child_float(orientation_node, "RollValue", &mut tmp.roll);
            if !tmp.azimuth.is_nan() || !tmp.inclination.is_nan() || !tmp.roll.is_nan() {
                loc_state.orientation = Some(Arc::new(tmp));
                read_something_in = true;
            }
        }

        if let Some(geo_node) = state_vector.first_node("GeographicPoint")
            && let Some(geo) = parse_geo_point_xml(geo_node)
        {
            loc_state.geo_location = Some(geo);
            read_something_in = true;
        }

        if let Some(rel_loc_node) = state_vector.first_node("RelativeLocation") {
            let mut loc = RelativeLocation {
                coord_type: CoordinateType::Polar,
                ..RelativeLocation::default()
            };
            parse_child_float(
                rel_loc_node,
                "RelativeLocationAzimuthValue",
                &mut loc.coordinates[0],
            );
            parse_child_float(
                rel_loc_node,
                "RelativeLocationInclinationValue",
                &mut loc.coordinates[1],
            );
            parse_child_float(rel_loc_node, "DistanceValue", &mut loc.coordinates[2]);

            if let Some(origin_node) = rel_loc_node.first_node("Origin") {
                if let Some(desc_node) = origin_node.first_node("OriginDescription") {
                    loc.origin_description = desc_node.value().to_owned();
                }
                if let Some(gp_node) = origin_node.first_node("GeographicPoint") {
                    loc.origin_geo_point = parse_geo_point_xml(gp_node);
                }
            }

            if !loc.coordinates[0].is_nan()
                || !loc.coordinates[1].is_nan()
                || !loc.coordinates[2].is_nan()
                || loc.origin_geo_point.is_some()
                || !loc.origin_description.is_empty()
            {
                loc_state.relative_location = Some(Arc::new(loc));
                read_something_in = true;
            }
        }

        if !read_something_in {
            return Err(SpecUtilsError::SpecFile("No info read in".to_owned()));
        }

        Ok(loc_state)
    }

    /// Prepends a `<StateVector>` element representing this location to `node`.
    // Ported from: src/SpecFile_location.cpp:LocationState::add_to_n42_2012
    pub fn add_to_n42_2012(&self, node: &mut XmlNode) {
        let make_float_el = |parent: &mut XmlNode, name: &str, value: f64, more_precision: bool| {
            if value.is_nan() {
                return;
            }
            let valstr = if more_precision {
                format!("{value:.12}")
            } else {
                format!("{value:.8}")
            };
            parent.append_child(XmlNode::with_value(name, valstr));
        };

        let make_geo_point_node = |geo: &GeographicPoint| -> XmlNode {
            let mut gp = XmlNode::new("GeographicPoint");
            make_float_el(&mut gp, "LatitudeValue", geo.latitude, true);
            make_float_el(&mut gp, "LongitudeValue", geo.longitude, true);
            make_float_el(&mut gp, "ElevationValue", f64::from(geo.elevation), false);
            make_float_el(
                &mut gp,
                "ElevationOffsetValue",
                f64::from(geo.elevation_offset),
                false,
            );
            make_float_el(
                &mut gp,
                "GeoPointAccuracyValue",
                f64::from(geo.coords_accuracy),
                false,
            );
            make_float_el(
                &mut gp,
                "ElevationAccuracyValue",
                f64::from(geo.elevation_accuracy),
                false,
            );
            make_float_el(
                &mut gp,
                "ElevationOffsetAccuracyValue",
                f64::from(geo.elevation_offset_accuracy),
                false,
            );
            if !is_special(geo.position_time) {
                let valstr = format!("{}Z", to_extended_iso_string(geo.position_time));
                gp.append_child(XmlNode::with_value("PositionTime", valstr));
            }
            gp
        };

        let mut state_vector = XmlNode::new("StateVector");

        if let Some(ref geo) = self.geo_location {
            state_vector.append_child(make_geo_point_node(geo));
        }

        if let Some(ref rel) = self.relative_location {
            let mut rel_node = XmlNode::new("RelativeLocation");
            make_float_el(
                &mut rel_node,
                "RelativeLocationAzimuthValue",
                f64::from(rel.azimuth()),
                false,
            );
            make_float_el(
                &mut rel_node,
                "RelativeLocationInclinationValue",
                f64::from(rel.inclination()),
                false,
            );
            make_float_el(
                &mut rel_node,
                "DistanceValue",
                f64::from(rel.distance()),
                false,
            );

            if rel.origin_geo_point.is_some() || !rel.origin_description.is_empty() {
                let mut origin = XmlNode::new("Origin");
                if let Some(ref ogp) = rel.origin_geo_point {
                    origin.append_child(make_geo_point_node(ogp));
                }
                if !rel.origin_description.is_empty() {
                    origin.append_child(XmlNode::with_value(
                        "OriginDescription",
                        rel.origin_description.clone(),
                    ));
                }
                rel_node.append_child(origin);
            }
            state_vector.append_child(rel_node);
        }

        if let Some(ref orient) = self.orientation {
            let mut onode = XmlNode::new("Orientation");
            make_float_el(&mut onode, "AzimuthValue", f64::from(orient.azimuth), false);
            make_float_el(
                &mut onode,
                "InclinationValue",
                f64::from(orient.inclination),
                false,
            );
            make_float_el(&mut onode, "RollValue", f64::from(orient.roll), false);
            state_vector.append_child(onode);
        }

        make_float_el(
            &mut state_vector,
            "SpeedValue",
            f64::from(self.speed),
            false,
        );
        node.prepend_child(state_vector);
    }

    /// Approximate memory footprint in bytes.
    pub fn memory_size(&self) -> usize {
        let mut n = std::mem::size_of::<Self>();
        if self.geo_location.is_some() {
            n += std::mem::size_of::<GeographicPoint>();
        }
        if let Some(ref rel) = self.relative_location {
            n += std::mem::size_of::<RelativeLocation>() + rel.origin_description.capacity();
            if rel.origin_geo_point.is_some() {
                n += std::mem::size_of::<GeographicPoint>();
            }
        }
        if self.orientation.is_some() {
            n += std::mem::size_of::<Orientation>();
        }
        n
    }
}

#[cfg(feature = "equality-checks")]
fn test_float(lhs: f32, rhs: f32, name: &str, error_msg: &mut String) {
    if lhs.is_nan() && rhs.is_nan() {
        return;
    }
    if lhs.is_nan() != rhs.is_nan() {
        if !error_msg.is_empty() {
            error_msg.push('\n');
        }
        let set_side = if lhs.is_nan() { "RHS" } else { "LHS" };
        let unset_side = if lhs.is_nan() { "LHS" } else { "RHS" };
        error_msg.push_str(&format!(
            "variable {name} has {set_side} set, and not {unset_side}"
        ));
        return;
    }
    let diff = (f64::from(lhs) - f64::from(rhs)).abs();
    let maxval = f64::from(lhs.abs().max(rhs.abs()));
    if diff > maxval * 1.0e-5 && diff > 1.0e-4 {
        if !error_msg.is_empty() {
            error_msg.push('\n');
        }
        error_msg.push_str(&format!(
            "variable {name} LHS value ({lhs:.8E}) doesnt match RHS ({rhs:.8E})"
        ));
    }
}

#[cfg(feature = "equality-checks")]
impl GeographicPoint {
    /// Checks approximate equality between two [`GeographicPoint`]s.
    pub fn equal_enough(lhs: &Self, rhs: &Self) -> Result<()> {
        let mut error_msg = String::new();
        test_float(
            lhs.latitude as f32,
            rhs.latitude as f32,
            "GeographicPoint::latitude_",
            &mut error_msg,
        );
        test_float(
            lhs.longitude as f32,
            rhs.longitude as f32,
            "GeographicPoint::longitude_",
            &mut error_msg,
        );
        test_float(
            lhs.elevation,
            rhs.elevation,
            "GeographicPoint::elevation_",
            &mut error_msg,
        );
        test_float(
            lhs.elevation_offset,
            rhs.elevation_offset,
            "GeographicPoint::elevation_offset_",
            &mut error_msg,
        );
        test_float(
            lhs.coords_accuracy,
            rhs.coords_accuracy,
            "GeographicPoint::coords_accuracy_",
            &mut error_msg,
        );
        test_float(
            lhs.elevation_accuracy,
            rhs.elevation_accuracy,
            "GeographicPoint::elevation_accuracy_",
            &mut error_msg,
        );
        test_float(
            lhs.elevation_offset_accuracy,
            rhs.elevation_offset_accuracy,
            "GeographicPoint::elevation_offset_accuracy_",
            &mut error_msg,
        );
        if lhs.position_time != rhs.position_time {
            if !error_msg.is_empty() {
                error_msg.push('\n');
            }
            error_msg.push_str(&format!(
                "variable position_time_ LHS value ({}) doesnt match RHS ({})",
                crate::date_time::to_iso_string(lhs.position_time),
                crate::date_time::to_iso_string(rhs.position_time)
            ));
        }
        if error_msg.is_empty() {
            Ok(())
        } else {
            Err(SpecUtilsError::EqualityCheck(error_msg))
        }
    }
}

#[cfg(feature = "equality-checks")]
impl RelativeLocation {
    /// Checks approximate equality between two [`RelativeLocation`]s.
    pub fn equal_enough(lhs: &Self, rhs: &Self) -> Result<()> {
        let mut error_msg = String::new();
        if lhs.coord_type != rhs.coord_type {
            if lhs.coord_type == CoordinateType::Undefined
                || rhs.coord_type == CoordinateType::Undefined
            {
                return Err(SpecUtilsError::EqualityCheck(format!(
                    "RelativeLocation LHS type ({:?}) doesnt match RHS type ({:?}).",
                    lhs.coord_type, rhs.coord_type
                )));
            }
            test_float(lhs.dx(), rhs.dx(), "RelativeLocation::dx", &mut error_msg);
            test_float(lhs.dy(), rhs.dy(), "RelativeLocation::dy", &mut error_msg);
            test_float(lhs.dz(), rhs.dz(), "RelativeLocation::dz", &mut error_msg);
        } else {
            test_float(
                lhs.coordinates[0],
                rhs.coordinates[0],
                "RelativeLocation::coordinate[0]",
                &mut error_msg,
            );
            test_float(
                lhs.coordinates[1],
                rhs.coordinates[1],
                "RelativeLocation::coordinate[1]",
                &mut error_msg,
            );
            test_float(
                lhs.coordinates[2],
                rhs.coordinates[2],
                "RelativeLocation::coordinate[2]",
                &mut error_msg,
            );
        }
        if lhs.origin_description != rhs.origin_description {
            if !error_msg.is_empty() {
                error_msg.push('\n');
            }
            error_msg.push_str(&format!(
                "Origin description of LHS ('{}') doesnt match RHS ('{}').",
                lhs.origin_description, rhs.origin_description
            ));
        }
        match (&lhs.origin_geo_point, &rhs.origin_geo_point) {
            (Some(a), Some(b)) => {
                if let Err(e) = GeographicPoint::equal_enough(a, b) {
                    if !error_msg.is_empty() {
                        error_msg.push('\n');
                    }
                    error_msg.push_str(&e.to_string());
                }
            }
            (None, None) => {}
            (Some(_), None) => {
                if !error_msg.is_empty() {
                    error_msg.push('\n');
                }
                error_msg.push_str("Origin geography point specified for LHS but not RHS.");
            }
            (None, Some(_)) => {
                if !error_msg.is_empty() {
                    error_msg.push('\n');
                }
                error_msg.push_str("Origin geography point specified for RHS but not LHS.");
            }
        }
        if error_msg.is_empty() {
            Ok(())
        } else {
            Err(SpecUtilsError::EqualityCheck(error_msg))
        }
    }
}

#[cfg(feature = "equality-checks")]
impl Orientation {
    /// Checks approximate equality between two [`Orientation`]s.
    pub fn equal_enough(lhs: &Self, rhs: &Self) -> Result<()> {
        let mut error_msg = String::new();
        test_float(
            lhs.azimuth,
            rhs.azimuth,
            "Orientation::azimuth_",
            &mut error_msg,
        );
        test_float(
            lhs.inclination,
            rhs.inclination,
            "Orientation::inclination_",
            &mut error_msg,
        );
        test_float(lhs.roll, rhs.roll, "Orientation::roll_", &mut error_msg);
        if error_msg.is_empty() {
            Ok(())
        } else {
            Err(SpecUtilsError::EqualityCheck(error_msg))
        }
    }
}

#[cfg(feature = "equality-checks")]
impl LocationState {
    /// Checks approximate equality between two [`LocationState`]s.
    pub fn equal_enough(lhs: &Self, rhs: &Self) -> Result<()> {
        let mut error_msg = String::new();
        if lhs.state_type != rhs.state_type {
            error_msg.push_str(&format!(
                "LocationState::type_ LHS value ({:?}) doesnt match RHS value ({:?}).",
                lhs.state_type, rhs.state_type
            ));
        }
        test_float(
            lhs.speed,
            rhs.speed,
            "LocationState::speed_",
            &mut error_msg,
        );

        match (&lhs.geo_location, &rhs.geo_location) {
            (Some(a), Some(b)) => {
                if let Err(e) = GeographicPoint::equal_enough(a, b) {
                    if !error_msg.is_empty() {
                        error_msg.push('\n');
                    }
                    error_msg.push_str(&e.to_string());
                }
            }
            (None, None) => {}
            _ => {
                if !error_msg.is_empty() {
                    error_msg.push('\n');
                }
                error_msg.push_str("LocationState::geo_location_ mismatch");
            }
        }

        match (&lhs.relative_location, &rhs.relative_location) {
            (Some(a), Some(b)) => {
                if let Err(e) = RelativeLocation::equal_enough(a, b) {
                    if !error_msg.is_empty() {
                        error_msg.push('\n');
                    }
                    error_msg.push_str(&e.to_string());
                }
            }
            (None, None) => {}
            _ => {
                if !error_msg.is_empty() {
                    error_msg.push('\n');
                }
                error_msg.push_str("LocationState::relative_location_ mismatch");
            }
        }

        match (&lhs.orientation, &rhs.orientation) {
            (Some(a), Some(b)) => {
                if let Err(e) = Orientation::equal_enough(a, b) {
                    if !error_msg.is_empty() {
                        error_msg.push('\n');
                    }
                    error_msg.push_str(&e.to_string());
                }
            }
            (None, None) => {}
            _ => {
                if !error_msg.is_empty() {
                    error_msg.push('\n');
                }
                error_msg.push_str("LocationState::orientation_ mismatch");
            }
        }

        if error_msg.is_empty() {
            Ok(())
        } else {
            Err(SpecUtilsError::EqualityCheck(error_msg))
        }
    }
}
