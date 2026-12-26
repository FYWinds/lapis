### Number, size and time formats shared by the whole app.

# Durations.
format-minutes = { $minutes } 分钟
format-hours = { $hours } 小时
format-hours-minutes = { $hours } 小时 { $minutes } 分钟

# Play counts. The code has already divided by 10,000 or 100,000,000; $count
# has at most one decimal place, e.g. 1.2.
format-ten-thousands = { $count }万
format-hundred-millions = { $count }亿

# File sizes.
format-kilobytes = { $size } KB
format-megabytes = { $size } MB
format-gigabytes = { $size } GB

# Relative times.
format-just-now = 刚刚
format-minutes-ago = { $minutes } 分钟前
format-hours-ago = { $hours } 小时前
format-days-ago = { $days } 天前

# Dates. $time is a time of day, e.g. 21:08.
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

# Short forms of the two dates above, for places with less room.
format-short-day = { $month } 月 { $day } 日
format-short-day-and-year = { $year } 年 { $month } 月 { $day } 日

# The same with the time of day.
format-short-day-at = { $month } 月 { $day } 日 { $time }
format-short-day-and-year-at = { $year } 年 { $month } 月 { $day } 日 { $time }
