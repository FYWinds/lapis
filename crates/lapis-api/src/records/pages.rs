//! Lists that come in pieces, asked for by how many records to leave out.

use lapis_model::{Cursor, Error, ErrorKind, Page, Result};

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

/// `received` counts what the service sent, also what was left out of `items`:
/// the next piece starts behind all of it. Nothing received is the end,
/// whatever the service says about more.
pub fn page<T>(
    items: Vec<T>,
    offset: u32,
    received: usize,
    more: bool,
    total: Option<u32>,
) -> Page<T> {
    let next = u32::try_from(received)
        .ok()
        .filter(|&received| more && received > 0)
        .and_then(|received| offset.checked_add(received))
        .map(|offset| Cursor::new(offset.to_string()));
    Page { items, total, next }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pieces_follow_each_other_without_gaps() {
        // One of the thirty could not be read.
        let first = page(vec![(); 29], 0, 30, true, Some(45));
        let at = offset(first.next.as_ref()).expect("a place");
        assert_eq!(at, 30);
        assert_eq!(page(vec![(); 15], at, 15, false, Some(45)).next, None);
        assert_eq!(page(Vec::<()>::new(), at, 0, true, None).next, None);
        assert_eq!(offset(None), Ok(0));
        assert!(offset(Some(&Cursor::new("elsewhere"))).is_err());
    }
}
