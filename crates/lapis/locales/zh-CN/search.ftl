### Searching: the panel below the search field, and the page with what was found.

# The tabs of the page that are not kinds of things as elsewhere. The first one
# has a little of everything.
search-mixed = 综合
search-lyrics = 歌词
search-users = 用户

# How many were found, beside the tabs. Those of songs and episodes are in
# common.ftl.
search-playlist-count = { $count } 个
search-album-count = { $count } 张
search-artist-count = { $count } 位
search-podcast-count = { $count } 个
search-user-count = { $count } 位

# A link to all of one kind. $counted is one of those above, as "12 首".
search-all-of-kind = 全部 { $counted }

# The one thing the words most likely mean, large, and what is known about it.
search-best = 最匹配
search-albums-of-artist = { $count } 张专辑
search-play-popular = 播放热门
search-followed = 已关注
search-subscribed = 已订阅

# When other words were searched for than those that were typed.
search-corrected = 显示的是「{ $words }」的结果
    .original = 仍然搜索「{ $words }」

# When there is nothing of one kind. $kind is the name of a tab.
search-none-of-kind = 没有和「{ $words }」有关的{ $kind }
    .hint = 别的类别里有
    .see-mixed = 看综合结果

# When there is nothing at all.
search-nothing = 没有找到「{ $words }」
    .hint = 看看有没有错字，或者换个短一点的词
    .popular = 大家在搜

# Leads to the page with the files on this computer.
search-in-local = 去本地与下载里找

# The panel while nothing is typed.
search-history = 搜索历史
    .clear = 清空
search-hot = 热搜
    .not-loaded = 热搜没能加载出来
    .no-network = 没有网络，热搜和联想暂时看不到

# Small marks beside what many search for: one or two characters.
search-mark-hot = 热
search-mark-blazing = 爆
search-mark-new = 新
search-mark-recommended = 推荐
search-mark-rising = 上升
search-mark-advert = 广告

# The panel while something is typed.
search-for-words = 搜索「{ $words }」
search-open-directly = 直接打开
search-offline = 没有网络，搜不到线上的歌

# The name of an artist, and another one they are known by.
search-other-name = { $name }（{ $other }）

# Nobody sees these: a screen reader says them. $details is what stands below
# the name, and $name in the last one can be both.
search-suggestions = 搜索建议
search-suggestion = { $name }，{ $details }
search-chosen = 搜索，选中 { $name }，第 { $position } 项，共 { $count } 项

# After something was taken out of the history.
search-deleted = 已删除「{ $words }」
search-not-deleted = 没能删除
search-cleared = 已清空搜索历史
search-not-cleared = 没能清空
