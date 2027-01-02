mod album;
mod artist;
mod chart;
mod charts;
mod collection;
pub mod common;
mod daily;
pub mod files;
#[cfg(feature = "devtools")]
mod gallery;
mod home;
mod liked;
mod listing;
pub mod part;
mod person;
mod pieces;
mod playlist;
mod podcasts;
mod recent;
pub mod review;
mod roam;
mod search;
mod song;

use gpui::{App, AppContext as _, Context, Entity, Window};
use lapis_store::settings::Home;

pub use self::home::{Given as HomeGiven, HomeData, Past as HomePast};
pub use self::search::{search_own_again, show_own as show_own_results};
use crate::shell::navigator::{OpenPage, Page};
use crate::shell::route::Route;

fn page<P: Page>(route: Route, build: impl FnOnce(&mut Context<P>) -> P, cx: &mut App) -> OpenPage {
    let page = cx.new(build);
    OpenPage::new(route, page, cx)
}

/// Builds a home page of the given type from existing data.
pub fn home(which: Home, data: Entity<HomeData>, cx: &mut App) -> OpenPage {
    page(Route::Home, |cx| home::HomePage::of(which, data, cx), cx)
}

/// Builds the page for a route.
pub fn open(route: Route, window: &mut Window, cx: &mut App) -> OpenPage {
    match route {
        Route::Liked => page(route, liked::LikedPage::new, cx),
        Route::Home => page(route, home::HomePage::new, cx),
        Route::Daily => page(route, daily::DailyPage::new, cx),
        Route::PastDaily => page(route, daily::PastPage::new, cx),
        Route::StyleDaily => page(route, daily::StylePage::new, cx),
        Route::Roam => page(route, roam::RoamPage::new, cx),
        Route::Charts => page(route, charts::ChartsPage::new, cx),
        Route::Chart(id) => page(route, |cx| chart::ChartPage::new(id, window, cx), cx),
        Route::Playlist(id) => page(route, |cx| playlist::PlaylistPage::new(id, window, cx), cx),
        Route::Review(id) => page(route, |cx| review::ReviewPage::new(id, cx), cx),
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
        Route::Song(id) => page(route, |cx| song::SongPage::new(id, cx), cx),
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
