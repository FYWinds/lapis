//! Lists that are loaded in pages, requested by offset.

use lapis_model::{Cursor, Error, ErrorKind, Page, Result};

use super::json::List;

/// Returns how many records come before the page.
pub fn offset(from: Option<&Cursor>) -> Result<u32> {
    from.map_or(Ok(0), |cursor| {
        cursor.as_str().parse().map_err(|_| foreign())
    })
}

/// The error for a cursor that was created by another list.
pub fn foreign() -> Error {
    Error::new(ErrorKind::Protocol, "the cursor belongs to another list")
}

/// Returns the page after the first `offset` records. Records that are skipped,
/// here or by `turn`, count as received, so the next page starts after all of
/// them. An empty page is the last one, even if the service says that there is
/// more.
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
        // One of the thirty records could not be read.
        let first = piece(29, 1, 0, true).expect("a piece");
        let at = offset(first.next.as_ref()).expect("a place");
        assert_eq!(at, 30);
        assert_eq!(piece(15, 0, at, false).expect("a piece").next, None);
        assert_eq!(piece(0, 0, at, true).expect("a piece").next, None);
        assert_eq!(offset(None), Ok(0));
        assert!(offset(Some(&Cursor::new("elsewhere"))).is_err());
    }
}
