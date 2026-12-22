//! Other people, and what they say.

use lapis_model::{Library, PlaylistKind, Social, UserId};

use super::{Bench, block_on, server::Service};

pub fn serve(_service: &Service) {}

#[test]
fn playlists_of_others_are_what_they_are_to_the_account() {
    let bench = Bench::signed_in();
    let kinds = || {
        let lists = block_on(bench.api.user_playlists(UserId(8))).expect("playlists");
        lists
            .iter()
            .map(|list| (list.id.0, list.kind))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        kinds(),
        [(12, PlaylistKind::Other), (13, PlaylistKind::Other)]
    );
    block_on(bench.api.my_playlists()).expect("playlists");
    assert_eq!(
        kinds(),
        [(12, PlaylistKind::Subscribed), (13, PlaylistKind::Other)]
    );
}
