//! Lists given a page at a time.

use serde::Serialize;

use crate::error::QueryError;

/// The rows of a page when the question names no limit.
pub const ROWS_DEFAULT: u32 = 50;
/// The most rows of a page.
pub const ROWS_MAX: u32 = 1000;

/// A page of a list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Rows<T> {
    /// The rows.
    pub rows: Vec<T>,
    /// Rows after these; none where the question would have to read on to count them.
    pub left: Option<u64>,
    /// The cursor to ask the next page with; none at the end.
    pub next: Option<String>,
}

/// How many rows are asked for.
pub(crate) fn limit(asked: Option<u32>) -> Result<usize, QueryError> {
    match asked.unwrap_or(ROWS_DEFAULT) {
        0 => Err(QueryError::Argument { name: "limit", why: "it is at least 1".to_owned() }),
        n => Ok(n.min(ROWS_MAX) as usize),
    }
}

/// How many of `name` are asked for: `usual` unless given, `max` at most.
pub(crate) fn up_to(name: &'static str, asked: Option<u32>, (usual, max): (u32, u32)) -> Result<usize, QueryError> {
    match asked.unwrap_or(usual) {
        n if (1..=max).contains(&n) => Ok(n as usize),
        _ => Err(QueryError::Argument { name, why: format!("it is 1 to {max}") }),
    }
}

/// The page of `all` that `cursor` starts, each row made by `row`: only the rows of the page are made.
pub(crate) fn page<S, T>(
    all: &[S],
    (asked, cursor): (Option<u32>, Option<&str>),
    row: impl FnMut(&S) -> Result<T, QueryError>,
) -> Result<Rows<T>, QueryError> {
    let limit = limit(asked)?;
    let from = match cursor {
        None => 0,
        Some(c) => c
            .parse::<usize>()
            .map_err(|e| QueryError::Argument { name: "cursor", why: format!("not one of an answer: {e}") })?,
    };
    let rest = all.get(from..).unwrap_or(&[]);
    let rows = rest.iter().take(limit).map(row).collect::<Result<Vec<T>, _>>()?;
    let left = rest.len() - rows.len();
    Ok(Rows {
        next: (left > 0).then(|| (from + rows.len()).to_string()),
        left: Some(left as u64),
        rows,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_follow_each_other_to_the_end() {
        let all: Vec<u32> = (0..5).collect();
        let mut cursor = None;
        let mut got = Vec::new();
        loop {
            let p = page(&all, (Some(2), cursor.as_deref()), |n| Ok(*n)).expect("a page");
            assert_eq!(p.left, Some((5 - got.len() - p.rows.len()) as u64));
            got.extend(p.rows);
            cursor = p.next;
            if cursor.is_none() {
                break;
            }
        }
        assert_eq!(got, all);
        assert!(page(&all, (Some(0), None), |n| Ok(*n)).is_err());
        assert!(page(&all, (None, Some("x")), |n| Ok(*n)).is_err());
        assert_eq!(page(&all, (None, Some("99")), |n| Ok(*n)).expect("past the end").rows, Vec::<u32>::new());
    }
}
