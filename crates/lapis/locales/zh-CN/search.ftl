### Search: the panel below the search field, and the results page.

# Tabs of the results page that are not in common.ftl. The first one shows a few
# results of every type.
search-mixed = 综合
search-users = 用户

# Result counts next to the tabs. The ones for songs and episodes are in
# common.ftl.
search-playlist-count = { $count } 个
search-album-count = { $count } 张
search-artist-count = { $count } 位
search-podcast-count = { $count } 个
search-user-count = { $count } 位

# Link to all results of one type. $counted is one of the counts above, e.g.
# "12 首".
search-all-of-kind = 全部 { $counted }

# The best match, shown in large type, and details about it.
search-best = 最佳匹配
search-albums-of-artist = { $count } 张专辑
search-play-popular = 播放热门

# Shown when the service corrected the search query.
search-corrected = 已显示「{ $words }」的搜索结果
    .original = 仍然搜索「{ $words }」

# No results of one type. $kind is the name of a tab.
search-none-of-kind = 没有与「{ $words }」相关的{ $kind }
    .hint = 其他分类中有结果
    .see-mixed = 查看综合结果

# No results at all.
search-nothing = 没有找到「{ $words }」
    .hint = 请检查是否有错别字，或尝试更短的关键词
    .popular = 热门搜索

# Opens the page with the files on this computer.
search-in-local = 在本地与下载中搜索

# The panel while the search field is empty.
search-hot = 热搜
    .not-loaded = 热搜加载失败
    .no-network = 没有网络，无法显示热搜和搜索建议

# Badges next to hot searches: one or two characters.
search-mark-hot = 热
search-mark-blazing = 爆
search-mark-new = 新
search-mark-recommended = 推荐
search-mark-rising = 上升
search-mark-advert = 广告

# The panel while the user is typing.
search-for-words = 搜索「{ $words }」
search-open-directly = 直接打开
search-offline = 没有网络，无法搜索线上歌曲

# The user's own music that matches, above the suggestions. `.all` opens the results
# page, where `.tab` is the name of the tab with all of them and `.nothing` is shown
# if there are none. `.things` is the heading above the ones that are not songs.
search-own = 我的音乐
    .all = 查看全部 { $count } 项
    .tab = 我的
    .things = 歌单、专辑和歌手
    .nothing = 我的音乐中没有「{ $words }」
    .place = 所在位置

# A link to a page or a song, typed into the field or copied. $kind is the name of
# a kind of page, e.g. "歌单".
search-open-link = 打开{ $kind }
search-copied-link = 剪贴板中的链接
search-song-by-id = 该 ID 对应的歌曲
search-song-not-loaded = 歌曲加载失败
search-no-such-song = 没有找到这首歌
search-link-not-opened = 无法打开链接

# Where a song played from a link comes from, in place of the name of a playlist.
search-link = 链接

# An artist's name and an alias.
search-other-name = { $name }（{ $other }）

# Only for screen readers. $details is the text below the name. In the last
# message, $name may contain both.
search-suggestions = 搜索建议
search-suggestion = { $name }，{ $details }
search-chosen = 搜索，选中 { $name }，第 { $position } 项，共 { $count } 项

# Shown after removing entries from the search history.
search-deleted = 已删除「{ $words }」
search-not-deleted = 删除失败
search-cleared = 已清空搜索历史
search-not-cleared = 清空失败
