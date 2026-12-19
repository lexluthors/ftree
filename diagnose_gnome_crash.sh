#!/usr/bin/env bash
#
# diagnose_gnome_crash.sh —— 记录窗口几何时间线，定位 GNOME Shell 46「尺寸变化动画」崩溃
#
# 背景（本机实测 2026-09-30）：
#   应用启动新窗口时 gnome-shell 会 SIGABRT：
#     value "nan" ... property 'width' → Clutter 断言 actor != NULL
#     #0 windowManager.js:1303  actor.paint_to_content()   ← 崩在这
#     #1 windowManager.js:1295  _sizeChangeWindow() → _prepareAnimationInfo()
#   然后 org.gnome.Shell@x11.service 被判失败 → 会话结束 → 注销回 GDM。
#
# 本脚本干三件事：
#   1) 以 ~25ms 轮询目标窗口的几何 / Map State / _NET_WM_STATE，记录每一次变化；
#   2) 同时抓 gnome-shell 的崩溃前兆与崩溃日志（带精确时间戳）；
#   3) 按时间合并成一条时间线，并标出「窗口可见(map)之后仍然发生的尺寸变化」
#      —— 那就是触发崩溃的可疑动作。
#
# 用法:
#   ./diagnose_gnome_crash.sh                    # 监视 terax，25 秒
#   ./diagnose_gnome_crash.sh --timeout 60       # 加长观察时间
#   ./diagnose_gnome_crash.sh --class tilix      # 监视别的窗口类
#
# 标准流程: 先运行本脚本 → 再去 ftree 里双击文本文件 → 等脚本自己结束 → 读报告
#
set -uo pipefail

CLASS=terax
TIMEOUT=25
POLL_MS=25

usage() { sed -n '2,25p' "$0"; }

while [[ $# -gt 0 ]]; do
    case "$1" in
        --class)   CLASS="$2"; shift 2 ;;
        --timeout) TIMEOUT="$2"; shift 2 ;;
        --poll-ms) POLL_MS="$2"; shift 2 ;;
        -h|--help) usage; exit 0 ;;
        *) echo "未知参数: $1" >&2; usage; exit 2 ;;
    esac
done

for bin in xdotool xwininfo journalctl; do
    command -v "$bin" >/dev/null || { echo "缺少依赖: $bin" >&2; exit 1; }
done

RAW=$(mktemp /tmp/gnome-crash-trace.XXXXXX.tsv)
JOURNAL=$(mktemp /tmp/gnome-crash-journal.XXXXXX.log)
T0=$(date +%s.%N)
POLL_S=$(awk -v ms="$POLL_MS" 'BEGIN{printf "%.3f", ms/1000}')

rel() { awk -v t0="$T0" -v n="$(date +%s.%N)" 'BEGIN{printf "%.3f", n-t0}'; }
emit() { printf '%s\t%s\t%s\n' "$(rel)" "$1" "$2" >>"$RAW"; }

SHELLPID_BEFORE=$(pgrep -x gnome-shell | head -1)

echo "▶ 监视窗口类: $CLASS   时长: ${TIMEOUT}s   轮询: ${POLL_MS}ms"
echo "▶ gnome-shell pid: ${SHELLPID_BEFORE:-?}   开始时间: $(date '+%H:%M:%S')"
echo "▶ 现在去 ftree 里双击文本文件（或手动启动目标程序）..."

# ---------- 后台抓 shell 日志 ----------
timeout $((TIMEOUT + 5)) journalctl -b -f -o short-iso-precise -n 0 2>/dev/null \
    | grep --line-buffered -E 'value "nan"|GNOME Shell crashed with signal|windowManager.js:|Bail out!|org\.gnome\.Shell@x11\.service: Main process exited|Registering session with GDM' \
    | while IFS= read -r line; do
        printf '%s\n' "$line" >>"$JOURNAL"
        ts=${line%% *}
        ep=$(date -d "$ts" +%s.%N 2>/dev/null || echo 0)
        r=$(awk -v t0="$T0" -v e="$ep" 'BEGIN{printf "%.3f", e-t0}')
        printf '%s\tjournal\t%s\n' "$r" "${line#* }" >>"$RAW"
      done &
JPID=$!

# ---------- 轮询窗口 ----------
declare -A LASTGEOM MAPSTATE WMSTATE SEEN
END=$(( $(date +%s) + TIMEOUT ))
i=0
while [[ $(date +%s) -lt $END ]]; do
    i=$((i + 1))
    for id in $(xdotool search --class "$CLASS" 2>/dev/null); do
        g=$(xdotool getwindowgeometry --shell "$id" 2>/dev/null) || continue
        X=$(awk -F= '/^X=/{print $2}'      <<<"$g")
        Y=$(awk -F= '/^Y=/{print $2}'      <<<"$g")
        W=$(awk -F= '/^WIDTH=/{print $2}'  <<<"$g")
        H=$(awk -F= '/^HEIGHT=/{print $2}' <<<"$g")
        [[ -z ${W:-} || -z ${H:-} ]] && continue
        sig="${W}x${H}+${X}+${Y}"

        if [[ -z ${SEEN[$id]:-} ]]; then
            SEEN[$id]=1
            name=$(xdotool getwindowname "$id" 2>/dev/null)
            pid=$(xdotool getwindowpid "$id" 2>/dev/null)
            emit window "发现窗口 id=$id (0x$(printf %x "$id")) pid=${pid:-?} name='${name}' 初始几何=$sig"
            LASTGEOM[$id]="$sig"; MAPSTATE[$id]=""; WMSTATE[$id]=""
        fi

        if [[ ${LASTGEOM[$id]:-} != "$sig" ]]; then
            emit geom "  窗口 $id 几何变化: ${LASTGEOM[$id]:-?} → $sig"
            LASTGEOM[$id]="$sig"
        fi

        # Map State / _NET_WM_STATE 每 4 次轮询查一次（这两条命令较慢）
        if (( i % 4 == 0 )); then
            ms=$(xwininfo -id "$id" 2>/dev/null | awk -F': ' '/Map State/{print $2}')
            if [[ -n ${ms:-} && ${MAPSTATE[$id]:-} != "$ms" ]]; then
                MAPSTATE[$id]="$ms"
                emit map "  窗口 $id Map State: $ms"
            fi
            if command -v xprop >/dev/null; then
                st=$(xprop -id "$id" _NET_WM_STATE 2>/dev/null | sed 's/^[^=]*= //')
                if [[ -n ${st:-} && ${WMSTATE[$id]:-} != "$st" ]]; then
                    WMSTATE[$id]="$st"
                    emit wmstate "  窗口 $id _NET_WM_STATE: $st"
                fi
            fi
        fi
    done
    sleep "$POLL_S"
done

kill "$JPID" 2>/dev/null
sleep 0.5

SHELLPID_AFTER=$(pgrep -x gnome-shell | head -1)

# ---------- 报告 ----------
echo
echo "════════════════ 时间线（T+ 秒）════════════════"
sort -n -k1,1 "$RAW" | awk -F'\t' '{ printf "T+%8ss  %-7s %s\n", $1, $2, $3 }'

echo
echo "════════════════ 判定 ════════════════"
declare -A VIEWABLE
sort -n -k1,1 "$RAW" | while IFS=$'\t' read -r t kind text; do
    case "$kind" in
        map)
            if [[ $text == *IsViewable* ]]; then
                id=$(sed -n 's/.*窗口 \([0-9]*\) Map State.*/\1/p' <<<"$text")
                if [[ -n $id && -z ${VIEWABLE[$id]:-} ]]; then
                    VIEWABLE[$id]=$t
                    printf '✔ T+%-8s 窗口 %s 变为可见（map 完成）\n' "$t" "$id"
                fi
            fi
            ;;
        geom)
            id=$(sed -n 's/.*窗口 \([0-9]*\) 几何变化.*/\1/p' <<<"$text")
            v=${VIEWABLE[$id]:-}
            [[ -z $v ]] && continue
            d=$(awk -v a="$t" -v b="$v" 'BEGIN{printf "%d", (a-b)*1000}')
            if (( $(awk -v d="$d" 'BEGIN{print (d>=0)?1:0}') )); then
                printf '⚠ 可见后 %5s ms 仍有尺寸变化 → %s\n' "$d" "$text"
            fi
            ;;
    esac
done

echo
echo "════════════════ shell 状态 ════════════════"
if [[ "$SHELLPID_BEFORE" != "$SHELLPID_AFTER" ]]; then
    echo "❌ gnome-shell 在观察期间重启了（${SHELLPID_BEFORE:-?} → ${SHELLPID_AFTER:-?}）—— 发生了崩溃/注销"
else
    echo "✅ gnome-shell pid 未变（${SHELLPID_BEFORE:-?}），观察期间没有崩溃"
fi
if rg -q "GNOME Shell crashed with signal" "$JOURNAL" 2>/dev/null; then
    echo "❌ 日志里出现 'GNOME Shell crashed with signal'"
    rg -n "value \"nan\"|GNOME Shell crashed|windowManager.js:" "$JOURNAL" | tail -15
else
    echo "✅ 日志里没有崩溃记录"
fi

echo
echo "原始数据: $RAW"
echo "shell 日志: $JOURNAL"