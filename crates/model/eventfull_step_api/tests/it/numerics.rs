//! The little linear algebra both steps need.

/// A square matrix, row by row.
pub type Matrix = Vec<Vec<f64>>;

/// The inverse of `matrix` by Gauss and Jordan with pivots; none where a pivot is 0.
pub fn inverse(mut matrix: Matrix) -> Option<Matrix> {
    let n = matrix.len();
    let mut inverse: Matrix = (0..n).map(|row| (0..n).map(|column| f64::from(u8::from(row == column))).collect()).collect();
    for at in 0..n {
        let pivot = (at..n).max_by(|a, b| matrix[*a][at].abs().total_cmp(&matrix[*b][at].abs()))?;
        matrix.swap(at, pivot);
        inverse.swap(at, pivot);
        let by = matrix[at][at];
        if by == 0.0 || !by.is_finite() {
            return None;
        }
        for column in 0..n {
            matrix[at][column] /= by;
            inverse[at][column] /= by;
        }
        for row in (0..n).filter(|row| *row != at) {
            let by = matrix[row][at];
            for column in 0..n {
                matrix[row][column] -= by * matrix[at][column];
                inverse[row][column] -= by * inverse[at][column];
            }
        }
    }
    Some(inverse)
}

/// `matrix` times `vector`.
pub fn times(matrix: &Matrix, vector: &[f64]) -> Vec<f64> {
    matrix.iter().map(|row| row.iter().zip(vector).map(|(a, b)| a * b).sum()).collect()
}

/// Adds the equation `row` · x = `right` to the normal equations of a least-squares fit.
pub fn add_equation(matrix: &mut Matrix, rights: &mut [f64], row: &[f64], right: f64) {
    for (i, a) in row.iter().enumerate() {
        rights[i] += a * right;
        for (j, b) in row.iter().enumerate() {
            matrix[i][j] += a * b;
        }
    }
}
