//! What the service's own client does differently at some endpoints. Every
//! request looks itself up here, so that whoever adds an endpoint has one place
//! to write it down.

/// Endpoints that want a check token. The original list is the service's; this
/// is the part that matters here. An entry that ends in a slash stands for
/// everything below it.
const CHECKED: &[&str] = &[
    "/api/artist/sub",
    "/api/login/token/refresh",
    "/api/playlist/create",
    "/api/playlist/subscribe",
    "/api/playlist/update/playcount",
    "/api/playmode/intelligence/list",
    "/api/resource/comments/add",
    "/api/resource/like",
    "/api/resource/unlike",
    "/api/search/song/list/page",
    "/api/song/like",
    "/api/user/follow/",
    "/api/v1/comment/like",
    "/api/v1/comment/unlike",
    "/api/v1/playlist/manipulate/tracks",
    "/api/v1/resource/comments/reply",
    "/api/v1/search/playlist/get",
    "/api/v6/playlist/detail",
];

/// Endpoints that want their parameters again as a key.
const KEYED: [&str; 3] = [
    "/api/album/v3/detail",
    "/api/artist/v3/detail",
    "/api/playlist/v4/detail",
];

/// The pages that endpoints with answers worth keeping are asked from.
const SCENES: [(&str, &[&str]); 10] = [
    (
        "choicePage",
        &[
            "/api/personalized/newsong",
            "/api/playlist/v4/detail",
            "/api/rtrs/abt/front/expinfo/list",
            "/api/secondary/tab/list",
            "/api/v2/banner/get",
            "/api/v6/playlist/detail",
            "/api/vipnewcenter/app/vip/logo/",
        ],
    ),
    (
        "profilePage",
        &[
            "/api/music-vip-membership/client/vip/info",
            "/api/user/playlist",
            "/api/user/playlist/v2",
            "/api/w/v1/user/detail/",
        ],
    ),
    (
        "playlistDetailGetAction",
        &["/api/playlist/detail/dynamic", "/api/v3/song/detail"],
    ),
    (
        "recommendPage",
        &[
            "/api/pc/daily/rcmd/block",
            "/api/pc/recent/listen/list",
            "/api/pc/voicelist/rcmd/list",
            "/api/toplist/detail/v2",
            "/api/v3/discovery/recommend/songs",
        ],
    ),
    (
        "searchPage",
        &[
            "/api/search/default/keyword/get",
            "/api/search/pc/chart/detail",
            "/api/search/pc/chart/list",
        ],
    ),
    (
        "recentPlayPage",
        &[
            "/api/play-record/album/list",
            "/api/play-record/djradio/list",
            "/api/play-record/playlist/list",
            "/api/play-record/song/list",
            "/api/play-record/voice/book/timeline/list",
            "/api/play-record/voice/list",
        ],
    ),
    ("privateFm", &["/api/v1/radio/get"]),
    ("cloudDiskPage", &["/api/v1/cloud/get"]),
    ("messageCenter", &["/api/user/setting"]),
    ("default", &["/api/song/enhance/privilege"]),
];

pub fn is_checked(path: &str) -> bool {
    CHECKED.iter().any(|entry| covers(entry, path))
}

pub fn is_keyed(path: &str) -> bool {
    KEYED.contains(&path)
}

pub fn scene(path: &str) -> Option<&'static str> {
    SCENES
        .iter()
        .find(|(_, paths)| paths.iter().any(|entry| covers(entry, path)))
        .map(|(scene, _)| *scene)
}

fn covers(entry: &str, path: &str) -> bool {
    if entry.ends_with('/') {
        path.len() > entry.len() && path.starts_with(entry)
    } else {
        path == entry
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_cover_themselves_or_what_is_below() {
        assert!(is_checked("/api/song/like"));
        assert!(!is_checked("/api/song/like/count"));
        assert!(is_checked("/api/user/follow/12"));
        assert!(!is_checked("/api/user/follow/"));
        // These two are told apart by the service.
        assert!(!is_checked("/api/playlist/unsubscribe"));
        assert_eq!(scene("/api/w/v1/user/detail/12"), Some("profilePage"));
        assert_eq!(scene("/api/user/playlist/create"), None);
    }
}
