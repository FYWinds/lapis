### Settings, 外观: colors, the app icon, sizes, the styles of the home page and
### the player page, and animations. `.hint` is shown below the name of an item.
### `.words` are hidden keywords for the settings search. Other attributes are
### options.

# Card titles.
settings-look-home-and-sidebar = 首页和侧栏
settings-look-player = 播放页
settings-look-animations = 动效

settings-look-theme = 主题
    .words = 深色 浅色 夜间 黑 白 暗色 模式

settings-look-accent = 主题色
    .words = 颜色 配色 主色 强调色

# The symbol on the app icon.
settings-look-icon = 应用图标
    .repeat = 反复记号
    .bass-clef = 低音谱号
    .flat = 降号
    .rest = 休止符
    .hint = 用于窗口、任务栏、托盘和通知。程序文件和固定到任务栏的快捷方式仍使用默认图标。
    .words = 标志 logo 图案 外观

# The background color of the app icon. `.custom` opens a color picker: `.shade`
# and `.hue` are the screen reader labels of its two parts, `.bad` is the error
# below the hex field.
settings-look-icon-color = 图标颜色
    .accent = 主题色
    .custom = 自定义
    .shade = 饱和度和明度
    .hue = 色相
    .bad = 请输入 #RRGGBB 格式的颜色
    .words = 应用图标 底色 背景 标志 logo 珊瑚红 取色

settings-look-text-size = 字体大小
    .small = 小
    .standard = 标准
    .large = 大
    .extra-large = 特大
    .words = 字号 放大

# Scales the whole interface, in addition to the system scaling. `.limited`
# replaces the hint when the screen is too small for the largest scale.
settings-look-scale = 界面缩放
    .hint = 可按 Ctrl 和 + 或 - 调整，按 Ctrl 和 0 恢复。不影响桌面歌词
    .limited = 当前屏幕最大可用 { $most }%。可按 Ctrl 和 + 或 - 调整，按 Ctrl 和 0 恢复。不影响桌面歌词
    .words = 放大 缩小 大小 比例 百分比 DPI

# Row spacing in song lists.
settings-look-song-rows = 歌曲列表密度
    .comfortable = 宽松
    .compact = 紧凑
    .hint = 紧凑模式缩小封面，每屏显示更多歌曲
    .words = 歌曲行 行高 间距 歌单

# The three home page styles. The first-run setup uses the same names. `.see` is a
# button that opens the home page.
settings-look-home = { common-home }
    .cover = 封面
    .today = 今天
    .shelves = 货架
    .see = 前往首页
    .words = 主页 布局 样式 货架 今天 封面 推荐

settings-look-sidebar = 侧栏
    .hint = 选择显示的页面，拖动调整顺序
    .words = 导航 钉 固定 歌单 顺序

# `.see` is a button that opens the page.
settings-look-page-style = 播放页样式
    .see = 打开播放页
    .words = 全屏 背景 封面 分栏

# The first-run setup uses the same style names.
settings-look-page-style-split = 分栏
settings-look-page-style-lyrics = 歌词为主
settings-look-page-style-cover = 封面铺满

settings-look-backdrop = 流动背景
    .clouds = 云雾
    .mesh = 网格
    .hint = 仅用于「{ settings-look-page-style-lyrics }」样式
    .words = 全屏 背景 动画

settings-look-motion = 动画
    .full = 完整
    .reduced = 减少
    .words = 动效 过渡 减少动效

settings-look-mode-animation = 播放模式按钮的切换动画
    .replace = 替换
    .blur = 模糊
    .draw = 描边
    .words = 图标 动效 随机 循环
