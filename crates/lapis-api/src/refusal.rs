//! Maps the service's response codes to errors.

use lapis_model::{Error, ErrorKind};

pub const OK: i64 = 200;
/// Some changes return this on success instead.
pub const DONE: i64 = 201;
/// For the changes where [`DONE`] does not mean success.
pub const NOT_DONE: [(i64, ErrorKind); 1] = [(DONE, ErrorKind::Refused)];
pub const SIGN_IN_OVER: i64 = 301;

/// The official client does not show the message that comes with this code.
const NOT_TO_BE_SHOWN: i64 = -462;

/// Codes with the same meaning at every endpoint.
fn common(code: i64) -> Option<ErrorKind> {
    Some(match code {
        // 311 is returned to visitors who request something that needs an
        // account.
        SIGN_IN_OVER | 311 => ErrorKind::SignedOut,
        401 | 403 => ErrorKind::Denied,
        404 => ErrorKind::NotFound,
        8821 => ErrorKind::Verification,
        // An internal error of the service.
        500 => ErrorKind::Server,
        _ => return None,
    })
}

/// The error for a query that failed. `label` names the endpoint.
pub fn of_question(label: &str, code: i64, message: Option<&str>) -> Error {
    let kind = common(code).unwrap_or(ErrorKind::Server);
    error(label, kind, code, message)
}

/// The error for a change that was not made. `known` lists the codes with a
/// special meaning at this endpoint. Any other code means that the service
/// understood and declined the request, and that nothing has changed.
pub fn of_change(
    label: &str,
    code: i64,
    message: Option<&str>,
    known: &[(i64, ErrorKind)],
) -> Error {
    let kind = known
        .iter()
        .find(|(known, _)| *known == code)
        .map(|(_, kind)| *kind)
        .or_else(|| common(code))
        .unwrap_or(ErrorKind::Refused);
    error(label, kind, code, message)
}

fn error(label: &str, kind: ErrorKind, code: i64, message: Option<&str>) -> Error {
    let message = message.map(str::trim).unwrap_or_default();
    let error = Error::new(kind, format!("{label}: code {code} {message}").trim_end());
    // The UI has a more detailed message for a missing sign-in than the
    // service.
    if message.is_empty() || kind == ErrorKind::SignedOut || code == NOT_TO_BE_SHOWN {
        error
    } else {
        error.with_notice(message)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_declined_change_is_told_from_a_broken_service() {
        let known = [(502, ErrorKind::Duplicate)];
        for (code, kind) in [
            (502, ErrorKind::Duplicate),
            (500, ErrorKind::Server),
            (512, ErrorKind::Refused),
        ] {
            assert_eq!(of_change("x", code, None, &known).kind, kind, "{code}");
        }
        assert_eq!(of_question("x", 502, None).kind, ErrorKind::Server);
    }

    #[test]
    fn the_words_of_the_service_are_passed_on() {
        let notice = |code, message| of_question("x", code, message).notice;
        assert_eq!(notice(400, Some("m")).as_deref(), Some("m"));
        assert_eq!(notice(-462, Some("m")), None);
        assert_eq!(notice(301, Some("m")), None);
    }
}
