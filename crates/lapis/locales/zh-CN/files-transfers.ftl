### What is on its way down or up, in a block over the lists of downloads and of
### the cloud drive. `.songs` and `.episodes` are downloaded, `.files` are sent to
### the drive. Songs with episodes among them are counted as songs.

# The heading: what goes on. It has one line, together with the facts below.
files-transfers-running =
    .songs = 正在下载 { $count } 首
    .episodes = 正在下载 { $count } 期
    .files = 正在上传 { $count } 个
files-transfers-not-done =
    .songs = { $count } 首没有下载成功
    .episodes = { $count } 期没有下载成功
    .files = { $count } 个没有上传成功

# The state of one thing, and with an attribute the heading for all of them.
files-transfers-paused = 已暂停
    .download = 下载已暂停
    .upload = 上传已暂停
files-transfers-waiting = 在等
    .songs = { $count } 首在等
    .episodes = { $count } 期在等
    .files = { $count } 个在等

# Facts beside the heading.
files-transfers-more-waiting =
    .songs = 还有 { $count } 首在等
    .episodes = 还有 { $count } 期在等
    .files = 还有 { $count } 个在等
files-transfers-failed =
    .songs = { $count } 首失败
    .episodes = { $count } 期失败
    .files = { $count } 个失败

# How long the rest will take. $length is in minutes and hours, in words.
files-transfers-almost-done = 马上就好
files-transfers-seconds-left = 大约 { $seconds } 秒
files-transfers-time-left = 大约 { $length }

# Why nothing goes on, instead of the heading.
files-transfers-stuck-offline = 网络断开了，连上以后自动继续
files-transfers-stuck-signed-out =
    .download = 登录后继续下载
    .upload = 登录后继续上传
files-transfers-stuck =
    .download = 下载先停下了
    .upload = 上传先停下了

# Buttons.
files-transfers-pause-all = 全部暂停
files-transfers-resume-all = 全部继续
files-transfers-retry-all = 全部重试
files-transfers-other-folder = 换个文件夹
files-transfers-make-room = 腾出空间
files-transfers-largest-first = 从大到小看
files-transfers-unfold = 展开
files-transfers-show-rest =
    .songs = 展开其余 { $count } 首
    .episodes = 展开其余 { $count } 期
    .files = 展开其余 { $count } 个
files-transfers-first =
    .download = 先下载这个
    .upload = 先上传这个

# What failed can be taken off the list.
files-transfers-retry-failed = 重试失败的
files-transfers-drop-failed = 去掉失败的
files-transfers-drop = 从这里去掉
files-transfers-dropped = 已去掉《{ $title }》
    .songs = 已去掉 { $count } 首
    .episodes = 已去掉 { $count } 期
    .files = 已去掉 { $count } 个

# What has not failed is cancelled.
files-transfers-cancel-all =
    .download = 取消全部下载
    .upload = 取消全部上传
files-transfers-cancelled =
    .download = 已取消下载《{ $title }》
    .upload = 已取消上传《{ $title }》
    .songs = 已取消 { $count } 首
    .episodes = 已取消 { $count } 期
    .files = 已取消 { $count } 个

# How far one thing is.
files-transfers-connecting = 正在连接
files-transfers-stopped-at = 停在 { $percent }%
files-transfers-processing = 传完了，服务器正在处理

# A size that was guessed.
files-transfers-about = 约 { $size }

# Why a download failed. `.stuck` is the heading when nothing goes on because of
# it. $disk is the name of a disk, like `D 盘`.
files-transfers-no-file = 服务器没有给出文件
files-transfers-not-offered =
    .song = 这首歌不提供下载
    .cloud = 云盘里没有这个文件了
    .episode = 这一期不提供下载
files-transfers-limit = 这个月的下载次数用完了
    .stuck = 这个月的下载次数用完了，下载先停下
files-transfers-incomplete = 收到的文件不完整
files-transfers-disk-full = { $disk }空间不够
    .stuck = { $disk }快满了，下载先停下
files-transfers-no-permission = 没有权限写入下载文件夹
    .stuck = 没有权限写入下载文件夹，下载先停下
files-transfers-no-folder = 下载文件夹不见了
    .stuck = 下载文件夹不见了，下载先停下
files-transfers-in-use = 文件正被别的程序占用
files-transfers-disk-failed = { $disk }写不进去

# The folder that was chosen for downloads does not work.
files-transfers-bad-folder = 不能下载到这里

# Why sending a file failed. $format is the ending of its name, like TXT.
files-transfers-not-taken = 服务器没有收下，等会儿再试
files-transfers-verification = 网易云要先确认是你本人，用官方客户端登录一次再试
    .stuck = 网易云要先确认是你本人，上传先停下
files-transfers-unsupported = 不支持 { $format }
    .unnamed = 不支持这种文件
files-transfers-too-large = 文件太大，云盘不收
files-transfers-drive-full = 云盘空间不够
    .stuck = 云盘满了，上传先停下
files-transfers-refused = 云盘不收这个文件
files-transfers-unreadable = 这个文件读不出来

# Either of them failed.
files-transfers-signed-out =
    .download = 登录后才能下载
    .upload = 登录后才能上传
