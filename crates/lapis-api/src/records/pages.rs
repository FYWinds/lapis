//! Lists that come in pieces, asked for by how many records to leave out.

use lapis_model::{Cursor, Error, ErrorKind, Page, Result};

use super::json::List;

/// How many records come before the piece.
pub fn offset(from: Option<&Cursor>) -> Result<u32> {
    from.map_or(Ok(0), |cursor| {
        cursor.as_str().parse().map_err(|_| foreign())
    })
}

/// For a cursor that the list it is used with did not make.
pub fn foreign() -> Error {
    Error::new(ErrorKind::Protocol, "a cursor of another list")
}

/// The piece behind the first `offset` records. What is left out of it, here or
/// by `turn`, counts as received: the next piece starts behind all of it. Nothing
/// received is the end, whatever the service says about more.
pub fn page<R, T>(
    records: List<R>,
    offset: u32,
    more: bool,
    total: Option<u32>,
    label: &str,
    turn: impl FnOnce(Vec<R>) -> Vec<T>,
) -> Result<Page<T>> {
    let next = u32::try_from(records.received())
        .ok()
        .filter(|&received| more && received > 0)
        .and_then(|received| offset.checked_add(received))
        .map(|offset| Cursor::new(offset.to_string()));
    let items = turn(records.usable(label)?);
    Ok(Page { items, total, next })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pieces_follow_each_other_without_gaps() {
        let piece = |count: usize, skipped: usize, at: u32, more: bool| {
            let records = List {
                items: vec![(); count],
                skipped,
                ..List::default()
            };
            page(records, at, more, Some(45), "/list", |records| records)
        };
        // One of the thirty could not be read.
        let first = piece(29, 1, 0, true).expect("a piece");
        let at = offset(first.next.as_ref()).expect("a place");
        assert_eq!(at, 30);
        assert_eq!(piece(15, 0, at, false).expect("a piece").next, None);
        assert_eq!(piece(0, 0, at, true).expect("a piece").next, None);
        assert_eq!(offset(None), Ok(0));
        assert!(offset(Some(&Cursor::new("elsewhere"))).is_err());
    }
}
