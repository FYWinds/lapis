### Numbers and times in words, the same everywhere.

# How long something is.
format-minutes = { $minutes } 分钟
format-hours = { $hours } 小时
format-hours-minutes = { $hours } 小时 { $minutes } 分钟

# How often something was played. The code divides by 10,000 or 100,000,000
# before; $count has one digit after the point at most, as in 1.2.
format-ten-thousands = { $count }万
format-hundred-millions = { $count }亿

# How large a file is.
format-kilobytes = { $size } KB
format-megabytes = { $size } MB
format-gigabytes = { $size } GB

# How long ago something was.
format-just-now = 刚刚
format-minutes-ago = { $minutes } 分钟前
format-hours-ago = { $hours } 小时前
format-days-ago = { $days } 天前

# Days. $time is a time of the day, as in 21:08.
format-today = 今天
format-today-at = 今天 { $time }
format-yesterday = 昨天
format-yesterday-at = 昨天 { $time }
format-monday-at = 周一 { $time }
format-tuesday-at = 周二 { $time }
format-wednesday-at = 周三 { $time }
format-thursday-at = 周四 { $time }
format-friday-at = 周五 { $time }
format-saturday-at = 周六 { $time }
format-sunday-at = 周日 { $time }

# $month is a number.
format-day = { $month } 月 { $day } 日
format-day-and-year = { $year } 年 { $month } 月 { $day } 日

# The same where there is less room.
format-short-day = { $month } 月 { $day } 日
format-short-day-and-year = { $year } 年 { $month } 月 { $day } 日
