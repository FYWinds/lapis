### The first start: a welcome, then five steps.

# Only for screen readers.
onboarding-label = 欢迎使用 lapis

# The first page.
onboarding-slogan = 在电脑上听网易云音乐
onboarding-start = 开始
onboarding-skip-all = 跳过设置
onboarding-not-official = 第三方开源客户端，与网易云音乐官方无关。
onboarding-songs-from = 歌曲由网易云音乐提供，可播放的内容取决于你的账号。

# The way through. `leave` is there when somebody goes through it again.
onboarding-leave = 退出
onboarding-back = 上一步
onboarding-next = 下一步
onboarding-enter = 进入 lapis

# The account.
onboarding-sign-in-text = 使用网易云音乐账号登录，同步你的歌单、收藏和喜欢的歌曲。
onboarding-without-account = 不登录也可以搜索和播放歌曲、查看排行榜、播放本地音乐。
onboarding-hello = 你好，{ $user }
    .text = 你的歌单、收藏和喜欢的歌曲会同步到 lapis。
    .text-again = 当前登录的是此账号。
onboarding-change-account = { common-change-account }
    .text = 使用另一个账号扫码。登录成功前仍使用 { $user }。
    .keep = 取消切换

# The looks. These name the step and its groups of choices.
onboarding-look = 外观
onboarding-theme = 主题
onboarding-player = 播放页

# Whether the service is told what one hears. `record` names the step.
onboarding-record = 播放记录
    .title = 是否上报播放记录
    .text = 网易云音乐根据上报记录你的听歌历史。
    .aside = 无论如何选择，都不会上报界面点击、性能和日志等统计。
onboarding-report = 上报
    .hint = 播放的歌曲会出现在网易云音乐的「最近播放」中，手机端也能看到
onboarding-keep-quiet = 不上报
    .hint = 播放的歌曲不会出现在网易云音乐的「最近播放」中

# The music on this computer. `.choose` is on the button of the system's file
# dialog. `onboarding-official` is beside a switch.
onboarding-local = { common-local-music }
    .text = 选择文件夹，其中的歌曲会显示在「本地与下载」中。文件只会被读取，不会移动或上传。
    .choose = 选择文件夹
    .drop = 将文件夹拖放到此处
onboarding-official = 使用网易云音乐的下载文件夹
onboarding-folder-in-downloads = 「{ $folder }」中的歌曲在「下载」中
onboarding-folder-failed = 「{ $folder }」添加失败

# Beside a folder.
onboarding-no-music = 未找到音乐

# How good the sound is. In the table are what the qualities come in and how
# large a song is; $size is one such as 9.6 MB.
onboarding-quality = { common-quality }
    .text = 音质越高，占用的流量和空间越大。之后可以在设置中更改。
    .sizes = 每首歌曲的大小
    .length = 按 4 分钟估算
    .about = 约 { $size }
