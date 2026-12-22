//! What the service's codes mean to the interface.

use lapis_model::{Error, ErrorKind};

pub const OK: i64 = 200;
/// Some changes are confirmed with this instead.
pub const DONE: i64 = 201;
/// For the changes that are not: there it is no success.
pub const NOT_DONE: [(i64, ErrorKind); 1] = [(DONE, ErrorKind::Refused)];
pub const SIGN_IN_OVER: i64 = 301;

/// The service's own client does not show what comes with this one.
const NOT_TO_BE_SHOWN: i64 = -462;

/// Codes that mean the same everywhere.
fn common(code: i64) -> Option<ErrorKind> {
    Some(match code {
        // The second one answers visitors who ask for what needs an account.
        SIGN_IN_OVER | 311 => ErrorKind::SignedOut,
        401 | 403 => ErrorKind::Denied,
        404 => ErrorKind::NotFound,
        8821 => ErrorKind::Verification,
        // Something broke over there.
        500 => ErrorKind::Server,
        _ => return None,
    })
}

/// Something could not be had. `label` names the endpoint.
pub fn of_question(label: &str, code: i64, message: Option<&str>) -> Error {
    let kind = common(code).unwrap_or(ErrorKind::Server);
    error(label, kind, code, message)
}

/// Something was not done. `known` are the codes with a meaning of their own at
/// this endpoint. Any other means that the service understood and declined:
/// nothing has changed.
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
    // About a missing sign-in the interface has more to say than the service.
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
            (404, ErrorKind::NotFound),
            (301, ErrorKind::SignedOut),
        ] {
            assert_eq!(of_change("x", code, None, &known).kind, kind, "{code}");
        }
        assert_eq!(of_question("x", 502, None).kind, ErrorKind::Server);
    }

    #[test]
    fn the_words_of_the_service_are_passed_on() {
        let notice = |code, message| of_question("x", code, message).notice;
        assert_eq!(notice(400, Some("m")).as_deref(), Some("m"));
        assert_eq!(notice(-460, Some("m")).as_deref(), Some("m"));
        assert_eq!(notice(-462, Some("m")), None);
        assert_eq!(notice(301, Some("m")), None);
        assert_eq!(notice(400, Some(" ")), None);
    }
}
