### Active downloads and uploads, shown above the lists of downloads and of the
### cloud drive. `.songs` and `.episodes` are downloads, `.files` are uploads. A
### mix of songs and episodes is counted as songs.

# The heading. It shares a single line with the details below.
files-transfers-running =
    .songs = 正在下载 { $count } 首
    .episodes = 正在下载 { $count } 期
    .files = 正在上传 { $count } 个
files-transfers-not-done =
    .songs = { $count } 首下载失败
    .episodes = { $count } 期下载失败
    .files = { $count } 个上传失败

# The state of one item. The attributes are the headings for all items.
files-transfers-paused = 已暂停
    .download = 下载已暂停
    .upload = 上传已暂停
files-transfers-waiting = 等待中
    .songs = { $count } 首等待中
    .episodes = { $count } 期等待中
    .files = { $count } 个等待中

# Details next to the heading.
files-transfers-more-waiting =
    .songs = 另有 { $count } 首等待中
    .episodes = 另有 { $count } 期等待中
    .files = 另有 { $count } 个等待中
files-transfers-failed =
    .songs = { $count } 首失败
    .episodes = { $count } 期失败
    .files = { $count } 个失败

# Estimated time left. $length is a duration in hours and minutes.
files-transfers-almost-done = 即将完成
files-transfers-seconds-left = 约剩 { $seconds } 秒
files-transfers-time-left = 约剩 { $length }

# Shown instead of the heading when all transfers are blocked.
files-transfers-stuck-offline = 网络已断开，恢复后自动继续
files-transfers-stuck-signed-out =
    .download = 登录后继续下载
    .upload = 登录后继续上传
files-transfers-stuck =
    .download = 下载已中断
    .upload = 上传已中断

# Buttons.
files-transfers-pause-all = 全部暂停
files-transfers-resume-all = 全部继续
files-transfers-retry-all = 全部重试
files-transfers-make-room = 清理空间
files-transfers-show-rest =
    .songs = 显示其余 { $count } 首
    .episodes = 显示其余 { $count } 期
    .files = 显示其余 { $count } 个
files-transfers-first =
    .download = 优先下载
    .upload = 优先上传

# Retrying failed transfers and removing them from the list.
files-transfers-retry-failed = 重试失败项
files-transfers-drop-failed = 移除失败项
files-transfers-drop = 从列表移除
files-transfers-dropped = 已移除《{ $title }》
    .songs = 已移除 { $count } 首
    .episodes = 已移除 { $count } 期
    .files = 已移除 { $count } 个

# Canceling transfers that have not failed.
files-transfers-cancel-all =
    .download = 取消全部下载
    .upload = 取消全部上传
files-transfers-cancelled =
    .download = 已取消下载《{ $title }》
    .upload = 已取消上传《{ $title }》
    .songs = 已取消 { $count } 首
    .episodes = 已取消 { $count } 期
    .files = 已取消 { $count } 个

# Progress of one item.
files-transfers-connecting = 正在连接
files-transfers-stopped-at = 停在 { $percent }%
files-transfers-processing = 上传完成，服务器正在处理

# An estimated size.
files-transfers-about = 约 { $size }

# Why a download failed. `.stuck` is the heading when this blocks all downloads.
# $disk is a disk name, e.g. `D 盘`.
files-transfers-no-file = 服务器未提供文件
files-transfers-not-offered =
    .song = 此歌曲不提供下载
    .cloud = 云盘中已没有此文件
    .episode = 此节目不提供下载
files-transfers-limit = 本月下载次数已用完
    .stuck = 本月下载次数已用完，下载已中断
files-transfers-not-better = 没有可下载的更高音质
files-transfers-incomplete = 接收到的文件不完整
files-transfers-disk-full = { $disk }空间不足
    .stuck = { $disk }空间不足，下载已中断
files-transfers-no-permission = 没有下载文件夹的写入权限
    .stuck = 没有下载文件夹的写入权限，下载已中断
files-transfers-no-folder = 下载文件夹不存在
    .stuck = 下载文件夹不存在，下载已中断
files-transfers-in-use = 文件被其他程序占用
files-transfers-disk-failed = { $disk }写入失败

# The selected download folder cannot be used.
files-transfers-bad-folder = 无法下载到此文件夹

# Why an upload failed. $format is the file extension, e.g. TXT.
files-transfers-not-taken = 服务器未接收文件，请稍后重试
files-transfers-verification = 需要身份验证，请先在官方客户端登录一次
    .stuck = 需要身份验证，上传已中断
files-transfers-unsupported = 不支持 { $format }
    .unnamed = 不支持此类文件
files-transfers-too-large = 文件大小超过云盘限制
files-transfers-drive-full = 云盘空间不足
    .stuck = 云盘空间不足，上传已中断
files-transfers-refused = 云盘拒绝了此文件，可能涉嫌违规
files-transfers-unreadable = 无法读取此文件

# Why a download or an upload failed.
files-transfers-signed-out =
    .download = 登录后才能下载
    .upload = 登录后才能上传
