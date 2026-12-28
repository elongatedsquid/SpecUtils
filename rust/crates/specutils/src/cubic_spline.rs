// Ported from: SpecUtils/CubicSpline.h, src/CubicSpline.cpp

use crate::{Result, SpecUtilsError};

/// The derivative type used to specify boundary conditions for the cubic spline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(i32)]
pub enum DerivativeType {
    /// First derivative boundary condition.
    First = 1,
    /// Second derivative boundary condition.
    Second = 2,
}

/// Parameters to calculate values of a cubic spline within an interval:
/// `f(x) = a*(x - x_i)^3 + b*(x - x_i)^2 + c*(x - x_i) + y_i`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct CubicSplineNode {
    /// Starting x-value of the interval.
    pub x: f64,
    /// Input y-value at `x`.
    pub y: f64,
    /// Cubic coefficient.
    pub a: f64,
    /// Quadratic coefficient.
    pub b: f64,
    /// Linear coefficient.
    pub c: f64,
}

fn dev_pairs_need_cleanup(orig: &[(f32, f32)]) -> bool {
    let mut input_ok = orig.len() >= 2;
    for &(x, y) in orig {
        if !input_ok {
            break;
        }
        input_ok = x.is_finite() && y.is_finite();
    }
    for w in orig.windows(2) {
        if !input_ok {
            break;
        }
        input_ok = w[0].0 < w[1].0;
    }
    !input_ok
}

fn cleanup_dev_pairs(orig: &[(f32, f32)]) -> Vec<(f32, f32)> {
    let mut altered: Vec<(f32, f32)> = orig
        .iter()
        .copied()
        .filter(|&(x, y)| x.is_finite() && y.is_finite())
        .collect();

    altered.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)));

    const EPSILON: f64 = 0.1;
    let mut i = 1usize;
    while i < altered.len() {
        if f64::from((altered[i].0 - altered[i - 1].0).abs()) < EPSILON {
            altered.remove(i);
        } else {
            i += 1;
        }
    }

    if altered.len() == 1 && f64::from(altered[0].0.abs()) < EPSILON {
        altered.clear();
    } else if altered.len() == 1 && altered[0].0 > 0.0 {
        altered.insert(0, (0.0_f32, 0.0_f32));
    }

    altered
}

/// Given input `(x, y)` points, creates the cubic spline nodes for the data.
///
/// No two input elements can have the same `x` value and `data` must be sorted in ascending `x`.
// Ported from: src/CubicSpline.cpp:create_cubic_spline
pub fn create_cubic_spline(
    data: &[(f32, f32)],
    left_bc_type: DerivativeType,
    left_bc_value: f64,
    right_bc_type: DerivativeType,
    right_bc_value: f64,
) -> Result<Vec<CubicSplineNode>> {
    let ndata = data.len();
    if ndata < 2 {
        return Ok(Vec::new());
    }

    for i in 0..(ndata - 1) {
        if data[i].0 >= data[i + 1].0 {
            return Err(SpecUtilsError::CubicSpline(
                "create_cubic_spline: input data not sorted.".to_owned(),
            ));
        }
    }

    let mut a_matrix = vec![[0.0_f64; 4]; ndata];
    let mut rhs = vec![0.0_f64; ndata];

    for i in 1..(ndata - 1) {
        a_matrix[i][0] = (f64::from(data[i].0) - f64::from(data[i - 1].0)) / 3.0;
        a_matrix[i][1] = (f64::from(data[i + 1].0) - f64::from(data[i - 1].0)) / 1.5;
        a_matrix[i][2] = (f64::from(data[i + 1].0) - f64::from(data[i].0)) / 3.0;
        let right_slope = f64::from((data[i + 1].1 - data[i].1) / (data[i + 1].0 - data[i].0));
        let left_slope = (f64::from(data[i].1) - f64::from(data[i - 1].1))
            / (f64::from(data[i].0) - f64::from(data[i - 1].0));
        rhs[i] = right_slope - left_slope;
    }

    match left_bc_type {
        DerivativeType::Second => {
            a_matrix[0][1] = 2.0;
            a_matrix[0][2] = 0.0;
            rhs[0] = left_bc_value;
        }
        DerivativeType::First => {
            let dx = f64::from(data[1].0 - data[0].0);
            let slope = f64::from((data[1].1 - data[0].1) / (data[1].0 - data[0].0));
            a_matrix[0][1] = 2.0 * dx;
            a_matrix[0][2] = 1.0 * dx;
            rhs[0] = 3.0 * (slope - left_bc_value);
        }
    }

    match right_bc_type {
        DerivativeType::Second => {
            a_matrix[ndata - 1][1] = 2.0;
            a_matrix[ndata - 1][0] = 0.0;
            rhs[ndata - 1] = right_bc_value;
        }
        DerivativeType::First => {
            let dx = f64::from(data[ndata - 1].0 - data[ndata - 2].0);
            let slope = f64::from(
                (data[ndata - 1].1 - data[ndata - 2].1) / (data[ndata - 1].0 - data[ndata - 2].0),
            );
            a_matrix[ndata - 1][1] = 2.0 * dx;
            a_matrix[ndata - 1][0] = 1.0 * dx;
            rhs[ndata - 1] = 3.0 * (right_bc_value - slope);
        }
    }

    // Normalize rows so diagonal elements are 1.0; store 1/orig_diag in column 3.
    for row in &mut a_matrix {
        row[3] = 1.0 / row[1];
        row[0] *= row[3];
        row[2] *= row[3];
        row[1] = 1.0;
    }

    // Gauss LR-Decomposition.
    for k in 0..(a_matrix.len() - 1) {
        let x = -a_matrix[k + 1][0] / a_matrix[k][1];
        a_matrix[k + 1][0] = -x;
        a_matrix[k + 1][1] += x * a_matrix[k][2];
    }

    // Solve L y = b.
    let mut y = vec![0.0_f64; a_matrix.len()];
    y[0] = rhs[0] * a_matrix[0][3];
    for i in 1..a_matrix.len() {
        y[i] = (rhs[i] * a_matrix[i][3]) - a_matrix[i][0] * y[i - 1];
    }

    // Solve R x = y.
    let mut b = vec![0.0_f64; a_matrix.len()];
    let last_diag = a_matrix[ndata - 1][1];
    if last_diag == 0.0 {
        return Err(SpecUtilsError::CubicSpline(
            "CubicSpline: zero pivot in back-substitution".to_owned(),
        ));
    }
    b[ndata - 1] = y[ndata - 1] / last_diag;
    for i in (1..a_matrix.len()).rev() {
        b[i - 1] = (y[i - 1] - a_matrix[i - 1][2] * b[i]) / a_matrix[i - 1][1];
    }

    let mut nodes = vec![CubicSplineNode::default(); ndata];
    for i in 0..(ndata - 1) {
        let dx_f32 = data[i + 1].0 - data[i].0;
        let dx = f64::from(dx_f32);
        let slope = f64::from((data[i + 1].1 - data[i].1) / dx_f32);
        nodes[i].x = f64::from(data[i].0);
        nodes[i].y = f64::from(data[i].1);
        nodes[i].a = (b[i + 1] - b[i]) / dx / 3.0;
        nodes[i].b = b[i];
        nodes[i].c = slope - ((2.0 * b[i] + b[i + 1]) * dx / 3.0);
    }

    nodes[ndata - 1].x = f64::from(data[ndata - 1].0);
    nodes[ndata - 1].y = f64::from(data[ndata - 1].1);
    nodes[ndata - 1].a = 0.0;
    nodes[ndata - 1].b = 0.0;
    nodes[ndata - 1].c = 0.0;

    Ok(nodes)
}

/// Evaluates the cubic spline at `x`, clamping outside the first/last node to the endpoint `y`.
// Ported from: src/CubicSpline.cpp:eval_cubic_spline
pub fn eval_cubic_spline(x: f64, nodes: &[CubicSplineNode]) -> f64 {
    let Some(first) = nodes.first() else {
        return 0.0;
    };

    // Equivalent to `std::upper_bound(nodes.begin(), nodes.end(), x, |e, n| e < n.x)`.
    let idx = nodes
        .partition_point(|node| !matches!(x.partial_cmp(&node.x), Some(std::cmp::Ordering::Less)));
    if idx == 0 {
        return first.y;
    }
    if idx == nodes.len() {
        return nodes[nodes.len() - 1].y;
    }

    let node = &nodes[idx - 1];
    let h = x - node.x;
    ((node.a * h + node.b) * h + node.c) * h + node.y
}

/// Creates cubic spline coefficients for deviation pairs `(energy, offset)`.
// Ported from: src/CubicSpline.cpp:create_cubic_spline_for_dev_pairs
pub fn create_cubic_spline_for_dev_pairs(dps: &[(f32, f32)]) -> Result<Vec<CubicSplineNode>> {
    if dps.is_empty() || (dps.len() == 1 && f64::from(dps[0].0) < 0.1) {
        return Ok(Vec::new());
    }

    let mut offsets = if dev_pairs_need_cleanup(dps) {
        cleanup_dev_pairs(dps)
    } else {
        dps.to_vec()
    };

    if offsets.is_empty() || (offsets.len() == 1 && f64::from(offsets[0].0) < 0.1) {
        return Ok(Vec::new());
    }

    for pair in &mut offsets {
        pair.0 -= pair.1;
    }

    create_cubic_spline(
        &offsets,
        DerivativeType::Second,
        0.0,
        DerivativeType::First,
        0.0,
    )
}

/// Creates the inverse cubic spline mapping true energy back to polynomial/FRF offset.
// Ported from: src/CubicSpline.cpp:create_inverse_dev_pairs_cubic_spline
pub fn create_inverse_dev_pairs_cubic_spline(dps: &[(f32, f32)]) -> Result<Vec<CubicSplineNode>> {
    if dps.is_empty() || (dps.len() == 1 && f64::from(dps[0].0) < 0.1) {
        return Ok(Vec::new());
    }

    if dev_pairs_need_cleanup(dps) {
        let offsets = cleanup_dev_pairs(dps);
        if offsets.is_empty() || (offsets.len() == 1 && f64::from(offsets[0].0) < 0.1) {
            return Ok(Vec::new());
        }
        return create_cubic_spline(
            &offsets,
            DerivativeType::Second,
            0.0,
            DerivativeType::First,
            0.0,
        );
    }

    create_cubic_spline(dps, DerivativeType::Second, 0.0, DerivativeType::First, 0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cubic_spline_simple() {
        let data = [
            (0.1_f32, 0.1_f32),
            (0.4, 0.7),
            (1.2, 0.6),
            (1.8, 1.1),
            (2.0, 0.9),
        ];
        let nodes = create_cubic_spline(
            &data,
            DerivativeType::Second,
            0.0,
            DerivativeType::Second,
            0.0,
        )
        .unwrap();
        let val = eval_cubic_spline(1.5, &nodes);
        assert!((0.915345 - val).abs() < 0.00001, "val={val}");
    }

    #[test]
    fn cubic_spline_non_zero_anchored_forward() {
        let no_dev_pairs_peak_means = [
            87.47_f32, 88.97, 331.64, 344.53, 352.78, 506.90, 627.52, 643.11, 650.94, 96.05, 98.07,
            134.14, 148.28, 174.90, 237.42, 304.74, 312.32, 335.91, 364.51, 447.37, 501.76, 622.23,
            824.28, 934.16, 2413.31, 1191.90, 1344.43, 921.53, 1801.03, 82.51, 100.85, 319.54,
            401.62, 756.75,
        ];
        let gamma_energies = [
            65.12_f32, 66.83, 295.96, 308.46, 316.51, 468.07, 588.58, 604.41, 612.47, 74.82, 77.11,
            115.18, 129.06, 153.98, 209.25, 270.25, 277.36, 300.09, 328.00, 409.46, 463.00, 583.19,
            794.95, 911.20, 2614.53, 1173.23, 1332.49, 898.04, 1836.06, 59.54, 80.19, 284.31,
            364.49, 722.91,
        ];
        let devpairs = [
            (60.0_f32, -23.0_f32),
            (81.0, -20.6),
            (239.0, -32.0),
            (356.0, -37.0),
            (661.0, -37.0),
            (898.0, -23.5),
            (1332.0, -12.0),
            (1460.0, 0.0),
            (1836.0, 35.0),
            (2223.0, 70.0),
            (2614.0, 201.0),
            (3000.0, 320.0),
        ];

        let nodes = create_cubic_spline_for_dev_pairs(&devpairs).unwrap();
        for (&mean, &expected) in no_dev_pairs_peak_means.iter().zip(&gamma_energies) {
            let corrected = f64::from(mean) + eval_cubic_spline(f64::from(mean), &nodes);
            assert!(
                (f64::from(expected) - corrected).abs() < 0.06,
                "corrected={corrected} expected={expected}"
            );
        }
    }
}
