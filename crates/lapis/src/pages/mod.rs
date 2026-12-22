mod album;
mod artist;
mod chart;
mod charts;
mod collection;
mod common;
mod daily;
pub mod files;
#[cfg(feature = "devtools")]
mod gallery;
mod home;
mod liked;
mod listing;
mod part;
mod person;
mod pieces;
mod playlist;
mod podcasts;
mod recent;
mod roam;
mod search;

use gpui::{App, AppContext as _, Context, Window};
use lapis_ui::IconName;

pub use self::home::Past as HomePast;
use crate::navigator::{OpenPage, Page};
use crate::route::Route;

fn page<P: Page>(route: Route, build: impl FnOnce(&mut Context<P>) -> P, cx: &mut App) -> OpenPage {
    let page = cx.new(build);
    OpenPage::new(route, page, cx)
}

/// Builds the page of a route.
pub fn open(route: Route, window: &mut Window, cx: &mut App) -> OpenPage {
    match route {
        Route::Liked => page(route, liked::LikedPage::new, cx),
        Route::Home => page(route, home::HomePage::new, cx),
        Route::Daily => page(route, daily::DailyPage::new, cx),
        Route::Roam => page(route, roam::RoamPage::new, cx),
        Route::Charts => page(route, charts::ChartsPage::new, cx),
        Route::Chart(id) => page(route, |cx| chart::ChartPage::new(id, window, cx), cx),
        Route::Playlist(id) => page(route, |cx| playlist::PlaylistPage::new(id, window, cx), cx),
        Route::Podcasts => page(route, podcasts::FrontPage::new, cx),
        Route::PodcastUpdates => page(route, podcasts::UpdatesPage::new, cx),
        Route::PodcastCategory(number) => {
            page(route, |cx| podcasts::CategoryPage::new(number, cx), cx)
        }
        Route::PodcastChart | Route::EpisodeChart => {
            let episodes = route == Route::EpisodeChart;
            page(route, |cx| podcasts::ChartPage::new(episodes, cx), cx)
        }
        Route::Podcast(id) | Route::FreeEpisodes(id) => {
            let free = matches!(route, Route::FreeEpisodes(_));
            page(
                route,
                |cx| podcasts::PodcastPage::new(id, free, window, cx),
                cx,
            )
        }
        Route::Episode(id) => page(route, |cx| podcasts::EpisodePage::new(id, window, cx), cx),
        Route::Album(id) => page(route, |cx| album::AlbumPage::new(id, window, cx), cx),
        Route::Artist(id) | Route::ArtistAlbums(id) => {
            let albums = matches!(route, Route::ArtistAlbums(_));
            page(
                route,
                |cx| artist::ArtistPage::new(id, albums, window, cx),
                cx,
            )
        }
        Route::Person(id) => page(route, |cx| person::PersonPage::new(id, window, cx), cx),
        Route::Recent => page(route, |cx| recent::RecentPage::new(window, cx), cx),
        Route::Collection => page(route, |cx| collection::CollectionPage::new(window, cx), cx),
        Route::Search(term) => {
            let page = search::open(term, cx);
            OpenPage::new(route, page, cx)
        }
        Route::Local | Route::Downloads => {
            let half = if route == Route::Local {
                files::Half::Local
            } else {
                files::Half::Downloads
            };
            page(route, |cx| files::HalvesPage::new(half, window, cx), cx)
        }
        Route::LocalPart(part) => page(route, |cx| files::PartPage::new(part, window, cx), cx),
        Route::Cloud => page(route, |cx| files::CloudPage::new(window, cx), cx),
        #[cfg(feature = "devtools")]
        Route::Gallery => page(route, |cx| gallery::GalleryPage::new(window, cx), cx),
    }
}

/// The icon and the name of the pages that have a place of their own.
pub fn place(route: Route) -> (IconName, &'static str) {
    match route {
        Route::Home => (IconName::House, "首页"),
        Route::Podcasts => (IconName::Podcast, "播客"),
        Route::Liked => (IconName::Heart, "我喜欢的音乐"),
        Route::Recent => (IconName::History, "最近播放"),
        Route::Collection => (IconName::Star, "收藏"),
        Route::Local | Route::Downloads | Route::LocalPart(_) => {
            (IconName::HardDrive, "本地与下载")
        }
        Route::Cloud => (IconName::Cloud, "云盘"),
        Route::Daily => (IconName::CalendarDays, "每日推荐"),
        Route::Roam => (IconName::Radio, "私人漫游"),
        Route::Charts => (IconName::Chart, "排行榜"),
        Route::Search(_) => (IconName::Search, "搜索"),
        Route::Chart(_) => (IconName::Chart, "排行榜"),
        Route::Playlist(_) => (IconName::ListMusic, "歌单"),
        Route::Album(_) => (IconName::Disc, "专辑"),
        Route::Artist(_) | Route::ArtistAlbums(_) => (IconName::MicVocal, "歌手"),
        Route::Podcast(_)
        | Route::FreeEpisodes(_)
        | Route::PodcastUpdates
        | Route::PodcastCategory(_)
        | Route::PodcastChart
        | Route::EpisodeChart => (IconName::Podcast, "播客"),
        Route::Episode(_) => (IconName::Podcast, "节目"),
        Route::Person(_) => (IconName::User, "用户"),
        #[cfg(feature = "devtools")]
        Route::Gallery => (IconName::LayoutGrid, "组件与动画"),
    }
}
