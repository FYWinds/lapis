use gpui::{App, Context, Entity, IntoElement, Render, SharedString, Window, prelude::*};
use lapis_ui::{CoverArt, IconName, Message, PageFrame, PageScroll};

use crate::navigator::{Headline, Page};
use crate::route::Route;

/// Stands in for every page there is a way to and that is not built yet.
pub struct UnbuiltPage {
    icon: IconName,
    title: &'static str,
    scroll: PageScroll,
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
        Route::Settings => (IconName::Settings, "设置"),
        Route::Search(_) => (IconName::Search, "搜索"),
        Route::NowPlaying => (IconName::Disc, "正在播放"),
        Route::Chart(_) => (IconName::Chart, "排行榜"),
        Route::Playlist(_) => (IconName::ListMusic, "歌单"),
        Route::Album(_) => (IconName::Disc, "专辑"),
        Route::Artist(_) => (IconName::MicVocal, "歌手"),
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

impl UnbuiltPage {
    pub fn new(route: Route) -> Self {
        let (icon, title) = place(route);
        Self {
            icon,
            title,
            scroll: PageScroll::new(),
        }
    }
}

impl Page for UnbuiltPage {
    fn scroll(&self) -> &PageScroll {
        &self.scroll
    }

    fn headline(this: &Entity<Self>, _: &mut Window, cx: &mut App) -> Option<Headline> {
        Some(Headline {
            title: SharedString::new_static(this.read(cx).title),
            cover: CoverArt::default(),
            playing: false,
            play: None,
        })
    }
}

impl Render for UnbuiltPage {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        PageFrame::new("unbuilt", &self.scroll).child(
            Message::new(self.icon, self.title)
                .text("这一页还没做")
                .page(),
        )
    }
}
