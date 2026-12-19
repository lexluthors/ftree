# ftree - 终端交互式文件树工具

一个在终端中运行的交互式文件浏览器，支持键盘和鼠标操作，可以快速复制路径、拼接命令行、打开终端和文件管理器。

## 特性

- 📁 **目录树浏览** - 懒加载，支持大目录
- 🖱️ **完整鼠标支持** - 点击展开/收缩、选中、行右侧按钮
- ⌨️ **丰富键盘操作** - vim 风格快捷键
- 📋 **多选复制** - 选中多个文件后一次性复制路径
- 📎 **复制文件** - 右键复制文件/目录，可直接粘贴到文件管理器和微信、QQ
- 🔧 **命令拼接** - 使用模板生成 ffmpeg/cat/tar/scp 等命令
- 🖥️ **快速打开** - 一键打开终端或系统文件管理器
- 📱 **一键构建安装** - 「更多」菜单自动识别 Flutter / 原生项目，构建并安装到已连接的 Android / iOS 设备
- 🤖 **Claude Code yolo** - 快速启动 Claude Code yolo 模式
- ⚙️ **可配置模板** - 自定义命令模板（~/.config/ftree/templates.toml）

## 安装

已安装到 `~/.local/bin/ftree`，同时有快捷命令 `ff`：

```bash
# 两种方式都可以启动
ff [目录]
ftree [目录]
```

## 使用方法

### 启动

```bash
ff              # 当前目录
ff ~/projects   # 指定目录
ff --hidden     # 显示隐藏文件
```

### 界面布局

```
~/lexWorkSpace/                        ← 顶部状态栏
▼ lexWorkSpace/                [复制] [更多] [终端] [打开] [yolo] [Git]
  ├─ docs/                     [复制] [更多] [终端] [打开] [yolo] [Git]
  ├─ video/a.mp4               [复制] [更多] [终端] [打开] [yolo] [Git]
  └─ install.sh                [复制] [更多] [终端] [打开] [yolo] [Git]
──────────────────────────────────────────────────────────
↑/↓ 移动  [空格]选中  [c]复制  [C]拼接命令  [t]隐藏  [q]退出
```

### 键盘操作

| 按键 | 功能 |
|------|------|
| `↑` `↓` / `j` `k` | 移动光标 |
| `Enter` / `→` | 展开目录 |
| `←` / `Backspace` | 收缩目录或返回上级 |
| `空格` | 选中/取消选中文件 |
| `c` | 复制路径（多选时复制所有选中项，否则复制当前项） |
| `d` | 复制 `cd <当前目录>` 命令 |
| `C` | 打开模板选择器，拼接命令 |
| `t` | 显示/隐藏隐藏文件 |
| `o` | 在当前目录打开系统终端 |
| `y` | 在当前目录启动 Claude Code yolo 模式 |
| `g` / `G` | 跳到顶部/底部 |
| `q` / `Esc` | 退出 |

### 鼠标操作

| 操作 | 功能 |
|------|------|
| 点击目录行 | 展开/收缩 |
| 点击文件行 | 选中/取消选中 |
| 滚轮 | 上下滚动 |
| 点击 `[复制]` 按钮 | 复制该行路径 |
| 点击 `[更多]` 按钮 | 打开菜单：构建安装到安卓设备 / iOS 设备 |
| 点击 `[终端]` 按钮 | 在该目录打开系统终端 |
| 点击 `[打开]` 按钮 | 在系统文件管理器中打开该目录 |
| 点击 `[yolo]` 按钮 | 在该目录启动 Claude Code yolo 模式 |
| 右键点击行 | 打开操作菜单：复制文件 / 粘贴文件（目录） / 运行脚本 / 删除 |

## 功能详解

### 复制路径

- **键盘 `c`**：复制当前行路径（多选时复制所有选中项，每行一个）
- **鼠标 `[复制]`**：复制当前行路径

### 复制文件 / 粘贴文件

- **右键 → `1. 复制文件`**：把选中的（或光标所在的）文件/目录以「文件」形式放进系统剪贴板
- **右键 → `2. 粘贴文件`**（光标在目录上时）：把剪贴板里的文件复制进该目录，同名自动加 `(1)` 后缀
- 复制后可粘贴到：

  | 目标程序 | 支持情况 |
  |---|---|
  | 微信、QQ（Linux 版） | ✅ 直接发文件 |
  | Nautilus / Thunar / Nemo | ✅ |
  | Dolphin、Kate、浏览器等 Qt/KDE 程序 | ✅ |
  | macOS：Finder、微信 mac | ✅ |

- 实现要点：X11 剪贴板按 `TARGETS` 协商格式，而 `xclip` 一次只能持有一种格式。
  ftree 因此自带一个剪贴板守护进程（`ftree --clip-daemon`），同时提供
  `text/uri-list`（聊天软件/KDE 认这个）和 `x-special/gnome-copied-files`（GNOME 文件管理器认这个），
  且 URI 做了百分号编码，空格 / 中文 / `#` / `&` 文件名都能正确传递。
  守护进程在 ftree 退出后仍持有剪贴板，直到被其他程序覆盖。

### 复制 cd 命令

- **键盘 `d`**：复制 `cd <路径>` 命令
- 路径包含空格时自动添加引号
- 示例：`cd /home/lex/projects/my-app`

### 构建安装到移动设备

- 点击行右侧 `[更多]`，选择「1. 构建安装到安卓设备」或「2. 构建安装到 iOS 设备」
- 自动识别项目类型并安装、启动：
  - **Flutter Android** → `flutter build apk --debug` + `adb install -r -t <apk>` 覆盖安装并启动（不用 `flutter install`：它在应用已安装时会先卸载，清空登录态等数据；安装失败也不会自动卸载）
  - **Flutter iOS** → `flutter build ios --profile` + `xcrun devicectl device install` + 自动启动（iOS debug 包只能由 Flutter 工具启动，直接点桌面图标会提示 “Flutter App can only be launched from flutter tooling”，所以这里用 profile 构建；也避免了 `flutter run` 依赖的 macOS 本地网络权限）
  - **原生 Android** → 自动定位 application 模块和 flavor，执行 `:app:install<Variant>Debug`（多个 flavor 时在终端里选择），安装后自动启动；避免根级 `installDebug` 误跑 library 的 androidTest 任务
  - **原生 iOS** → `xcodebuild build` + `xcrun devicectl device install` + 自动启动
- 构建在系统终端中执行，耗时过程不会阻塞 ftree
- 未连接设备时直接在底部提示，不会打开终端
- Android 需要 `adb`；iOS 构建安装仅支持 macOS，并需要 Xcode

### 打开终端

- **键盘 `o`** 或 **鼠标 `[终端]`**：在当前目录打开系统终端
- 自动检测可用终端：gnome-terminal、konsole、alacritty、kitty、xterm

### 打开文件管理器

- **鼠标 `[打开]`**：在系统文件管理器中打开该目录
- 使用 `xdg-open` 调用系统默认文件管理器

### 命令拼接

按 `C` 打开模板选择器，选择模板后自动生成命令：

```bash
# 选中多个视频文件后选择 "ffmpeg 合并" 模板
# 生成：
ffmpeg -i /path/video1.mp4 /path/video2.mp4 -c copy /path/output.mp4

# 选中多个文件后选择 "tar 打包" 模板
# 生成：
tar -czf archive.tar.gz file1 file2 file3
```

#### 模板占位符

- `{files}` - 完整路径，空格分隔
- `{files_quoted}` - 带引号的路径（推荐）
- `{names}` - 仅文件名
- `{dir}` - 选中文件的公共父目录
- `{n}` - 文件数量

### Claude Code yolo 模式

按 `y` 或点击 `[yolo]` 按钮，会在当前目录打开一个新的终端窗口并自动启动 Claude Code 的 yolo 模式（`--dangerously-skip-permissions`）。

这个模式下 Claude Code 会自动批准所有工具调用，适合快速迭代和批量操作场景。

```bash
# 等效命令：
cd /selected/path && claude --dangerously-skip-permissions
```

**注意**：yolo 模式会让 Claude Code 无需确认就执行所有操作，请确保在受控环境中使用。

## 配置

模板配置文件位于 `~/.config/ftree/templates.toml`，首次运行自动生成：

```toml
[[templates]]
name = "ffmpeg 转码 h264"
command = "ffmpeg -i {files_quoted} -c:v libx264 -c:a aac {dir}/out.mp4"

[[templates]]
name = "cat 合并"
command = "cat {files} > {dir}/merged.bin"

[[templates]]
name = "tar 打包"
command = "tar -czf {dir}/archive.tar.gz {files}"

[[templates]]
name = "scp 上传"
command = "scp {files} user@host:/remote/path/"

[[templates]]
name = "git add"
command = "git add {files}"
```

可以自定义任意模板，格式同上。

## 调试

设置环境变量 `FTREE_EVENT_LOG=1` 可以查看按键和鼠标事件日志：

```bash
FTREE_EVENT_LOG=1 ff
```

## 技术细节

- **语言**：Rust
- **TUI 框架**：ratatui 0.29 + crossterm 0.28
- **剪贴板**：X11 用自带守护进程（`ftree --clip-daemon`，基于 x11rb，一次提供多种格式），失败时回退 xclip；Wayland 用 wl-copy；macOS 用 pbcopy / osascript
- **性能**：懒加载目录，支持数千个文件的目录

### 已知问题与解决

- **crossterm 0.28 事件丢失**：快速批量按键时可能丢失事件，已通过在事件排空循环中使用 `poll(1ms)` 修复
- **0×0 终端渲染**：极小终端窗口可能导致渲染 panic，已添加防御性检查

## 开发

```bash
# 编译
cargo build --release

# 运行测试
cargo test

# 开发运行
cargo run
```

## 许可证

MIT
