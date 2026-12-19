//! 移动端构建安装：识别项目类型、检测已连接设备、生成终端执行脚本。
//!
//! - Flutter 项目：
//!   - Android：`flutter build apk --debug` + `adb install -r -t` 覆盖安装
//!     （`flutter install` 在应用已安装时会先卸载旧版本，清空登录态等数据）
//!   - iOS：`flutter build ios --profile` + `xcrun devicectl device install/process launch`
//!     （iOS debug 包只能由 flutter 工具启动，桌面点开会提示
//!     "Flutter App can only be launched from flutter tooling"；而 `flutter run`
//!     又依赖 macOS「本地网络」权限做 mDNS 发现。profile 是 AOT 构建，
//!     可由 devicectl 直接安装并启动，之后也能随时从桌面打开）
//! - 原生 Android：定位 application 模块与 flavor，执行 `:module:install<Variant>Debug`
//!   （避免根级 `installDebug` 误跑各 library 的 androidTest 任务），
//!   安装后通过 `adb shell monkey` 启动
//! - 原生 iOS：`xcodebuild ... build` + `xcrun devicectl device install`
//!   + `xcrun devicectl device process launch`（安装后自动启动）
//!
//! 设备检测在打开终端之前完成（带超时）；没有连接设备时直接返回提示，
//! 由调用方以 toast 展示，不会弹出终端窗口。

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::clipboard::read_cmd_with_timeout;
use crate::templates::quote;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MobileTarget {
    Android,
    Ios,
}

/// 「更多」菜单中一次构建安装操作的执行计划。
pub struct MobilePlan {
    /// 执行构建的目录（Flutter 工程根目录 / 原生工程根目录）
    pub dir: PathBuf,
    /// 在系统终端中执行的脚本
    pub script: String,
    /// 终端 toast 标签
    pub label: &'static str,
}

/// 设备检测超时。adb 首次拉起 server、devicectl 首次连接都可能稍慢，
/// 但 TUI 线程会同步等待，不能无限阻塞。
const DEVICE_TIMEOUT: Duration = Duration::from_secs(8);

/// 根据目标平台准备构建安装计划。
/// `dir` 为光标所在目录，`root` 为文件树根目录（向上查找工程根时不会越过它）。
pub fn prepare(target: MobileTarget, dir: &Path, root: &Path) -> Result<MobilePlan, String> {
    match target {
        MobileTarget::Android => prepare_android(dir, root),
        MobileTarget::Ios => prepare_ios(dir, root),
    }
}

fn prepare_android(dir: &Path, root: &Path) -> Result<MobilePlan, String> {
    // Flutter 工程优先：即使光标在 android/ 子目录里，也用 flutter 工具链构建
    if let Some(project) = find_project_root(dir, root, is_flutter_project) {
        if !project.join("android").is_dir() {
            return Err("该 Flutter 项目未启用 Android 平台（缺少 android/ 目录）".to_string());
        }
        if !has_command("flutter") {
            return Err("未找到 flutter 命令，请确认 Flutter SDK 已加入 PATH".to_string());
        }
        let device = android_device()?;
        let script = flutter_android_script(&project, &device);
        return Ok(MobilePlan {
            dir: project,
            script,
            label: "Flutter Android 构建安装",
        });
    }

    let project = find_android_project_root(dir, root)
        .ok_or_else(|| "当前目录不是 Flutter / Android 原生项目".to_string())?;

    if !project.join("gradlew").is_file() && !has_command("gradle") {
        return Err("未找到 Gradle（项目缺少 gradlew，系统也未安装 gradle）".to_string());
    }

    let device = android_device()?;
    let script = android_script(&project, &device);
    Ok(MobilePlan {
        dir: project,
        script,
        label: "Android 构建安装",
    })
}

#[cfg(not(target_os = "macos"))]
fn prepare_ios(_dir: &Path, _root: &Path) -> Result<MobilePlan, String> {
    // iOS 构建依赖 Xcode，只能在 macOS 上完成
    Err("iOS 构建安装仅支持 macOS".to_string())
}

#[cfg(target_os = "macos")]
fn prepare_ios(dir: &Path, root: &Path) -> Result<MobilePlan, String> {
    if let Some(project) = find_project_root(dir, root, is_flutter_project) {
        if !project.join("ios").is_dir() {
            return Err("该 Flutter 项目未启用 iOS 平台（缺少 ios/ 目录）".to_string());
        }
        if !has_command("xcodebuild") {
            return Err("未找到 xcodebuild，请安装 Xcode".to_string());
        }
        if !has_command("flutter") {
            return Err("未找到 flutter 命令，请确认 Flutter SDK 已加入 PATH".to_string());
        }
        let device = ios_device()?;
        let script = flutter_ios_script(&project, &device);
        return Ok(MobilePlan {
            dir: project,
            script,
            label: "Flutter iOS 构建安装",
        });
    }

    let project = find_project_root(dir, root, is_ios_project)
        .ok_or_else(|| "当前目录不是 Flutter / iOS 原生项目".to_string())?;
    if !has_command("xcodebuild") {
        return Err("未找到 xcodebuild，请安装 Xcode".to_string());
    }
    let device = ios_device()?;
    let script = ios_script(&project, &device);
    Ok(MobilePlan {
        dir: project,
        script,
        label: "iOS 构建安装",
    })
}

// ---------- 工程识别 ----------

/// 从 `dir` 开始向上查找（包含 `dir` 自身，最多到 `root`），
/// 返回第一个满足 `pred` 的目录。
fn find_project_root(dir: &Path, root: &Path, pred: fn(&Path) -> bool) -> Option<PathBuf> {
    let mut cur = Some(dir);
    while let Some(p) = cur {
        if pred(p) {
            return Some(p.to_path_buf());
        }
        if p == root {
            break;
        }
        cur = p.parent();
    }
    None
}

/// Flutter 工程：pubspec.yaml 依赖 flutter SDK（或包含顶层 flutter: 配置）。
fn is_flutter_project(dir: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(dir.join("pubspec.yaml")) else {
        return false;
    };
    text.lines().any(|line| {
        let line = line.trim();
        line == "flutter:" || line == "sdk: flutter"
    })
}

/// 原生 Android 的构建根目录：从光标目录向上找 Android 工程标记，
/// 再优先选择同一祖先链上的 Gradle 根（settings.gradle / gradlew），
/// 避免光标在 `app/` 模块里时误把模块目录当成构建根。
fn find_android_project_root(dir: &Path, root: &Path) -> Option<PathBuf> {
    let mut android = None;
    let mut gradle = None;
    let mut cur = Some(dir);
    while let Some(p) = cur {
        if android.is_none() && is_android_project(p) {
            android = Some(p.to_path_buf());
        }
        if gradle.is_none() && is_gradle_root(p) {
            gradle = Some(p.to_path_buf());
        }
        if p == root {
            break;
        }
        cur = p.parent();
    }
    android.as_ref()?;
    gradle.or(android)
}

fn is_gradle_root(dir: &Path) -> bool {
    dir.join("gradlew").is_file()
        || dir.join("settings.gradle").is_file()
        || dir.join("settings.gradle.kts").is_file()
}

/// 原生 Android 工程：标准 app 模块的 AndroidManifest.xml，
/// 或 Gradle 构建脚本中使用了 Android 插件。
fn is_android_project(dir: &Path) -> bool {
    if dir.join("app/src/main/AndroidManifest.xml").is_file()
        || dir.join("src/main/AndroidManifest.xml").is_file()
    {
        return true;
    }
    [
        "build.gradle",
        "build.gradle.kts",
        "settings.gradle",
        "settings.gradle.kts",
        "app/build.gradle",
        "app/build.gradle.kts",
    ]
    .iter()
    .any(|f| gradle_mentions_android(&dir.join(f)))
}

fn gradle_mentions_android(file: &Path) -> bool {
    std::fs::read_to_string(file)
        .map(|text| text.contains("com.android"))
        .unwrap_or(false)
}

/// 原生 iOS 工程：目录下存在 .xcworkspace 或 .xcodeproj。
fn is_ios_project(dir: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    entries.filter_map(|e| e.ok()).any(|e| {
        let name = e.file_name().to_string_lossy().into_owned();
        name.ends_with(".xcworkspace") || name.ends_with(".xcodeproj")
    })
}

// ---------- 设备检测 ----------

fn android_device() -> Result<String, String> {
    if !has_command("adb") {
        return Err("未检测到 adb，请安装 Android SDK Platform Tools".to_string());
    }
    let Some(out) = read_cmd_with_timeout("adb", &["devices"], DEVICE_TIMEOUT) else {
        return Err("检测安卓设备超时，请检查 adb 是否正常工作".to_string());
    };
    let devices = parse_adb_devices(&out);
    if devices.is_empty() {
        return Err(
            "未检测到已连接的安卓设备，请连接设备并开启 USB 调试（手机端需授权）".to_string(),
        );
    }

    // 尊重 ANDROID_SERIAL；多设备时不擅自选择，提示用户指定
    if let Some(serial) = std::env::var_os("ANDROID_SERIAL") {
        let serial = serial.to_string_lossy().into_owned();
        if devices.iter().any(|d| d == &serial) {
            return Ok(serial);
        }
        return Err(format!(
            "ANDROID_SERIAL={serial} 不在已连接设备中（{}）",
            devices.join(", ")
        ));
    }
    if devices.len() == 1 {
        return Ok(devices.into_iter().next().unwrap());
    }
    Err(format!(
        "检测到多台安卓设备，请设置 ANDROID_SERIAL 或只连接一台：{}",
        devices.join(", ")
    ))
}

/// 解析 `adb devices`：返回所有状态为 `device` 的序列号
/// （排除 offline / unauthorized）。
fn parse_adb_devices(output: &str) -> Vec<String> {
    let mut devices = Vec::new();
    for line in output.lines() {
        let mut tokens = line.split_whitespace();
        let (Some(serial), Some(state)) = (tokens.next(), tokens.next()) else {
            continue;
        };
        if state == "device" {
            devices.push(serial.to_string());
        }
    }
    devices
}

#[cfg(target_os = "macos")]
fn ios_device() -> Result<String, String> {
    // Xcode 15+：devicectl 带 Reality 列，可以精确过滤模拟器
    if let Some(out) =
        read_cmd_with_timeout("xcrun", &["devicectl", "list", "devices"], DEVICE_TIMEOUT)
    {
        if let Some(id) = parse_devicectl_devices(&out) {
            return Ok(id);
        }
    }
    // 旧版 Xcode 回退：xctrace 的 Devices 段只包含物理设备
    if let Some(out) = read_cmd_with_timeout("xcrun", &["xctrace", "list", "devices"], DEVICE_TIMEOUT)
    {
        if let Some(id) = parse_xctrace_devices(&out) {
            return Ok(id);
        }
    }
    Err("未检测到已连接的 iOS 真机设备，请用数据线连接并在手机上信任此电脑".to_string())
}

/// 解析 `xcrun devicectl list devices` 的表格输出。
/// 形如：`iPhone  00008101-... (UDID)  connected  iPhone 12 mini  physical`
#[cfg(any(target_os = "macos", test))]
fn parse_devicectl_devices(output: &str) -> Option<String> {
    for line in output.lines() {
        let tokens: Vec<&str> = line.split_whitespace().collect();
        if !tokens.iter().any(|t| *t == "connected") || !tokens.iter().any(|t| *t == "physical")
        {
            continue;
        }
        if let Some(pos) = tokens.iter().position(|t| *t == "(UDID)") {
            if pos > 0 {
                return Some(tokens[pos - 1].to_string());
            }
        }
    }
    None
}

/// 解析 `xcrun xctrace list devices` 的 `== Devices ==` 段。
/// 形如：`iPhone (27.0.1) (00008101-...)`；主机名行只有一个括号，会被排除。
#[cfg(any(target_os = "macos", test))]
fn parse_xctrace_devices(output: &str) -> Option<String> {
    let mut in_devices = false;
    for line in output.lines() {
        let line = line.trim();
        if line.starts_with("==") {
            in_devices = line.contains("Devices") && !line.contains("Simulators");
            continue;
        }
        if !in_devices || line.is_empty() {
            continue;
        }
        // 至少两组括号：版本号 + UDID
        let groups: Vec<&str> = line.split('(').collect();
        if groups.len() < 3 {
            continue;
        }
        let udid = groups.last()?.trim().trim_end_matches(')').trim();
        if udid.len() >= 20 {
            return Some(udid.to_string());
        }
    }
    None
}

fn has_command(name: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|paths| {
        std::env::split_paths(&paths).any(|dir| dir.join(name).is_file())
    })
}

// ---------- 构建脚本 ----------

fn tail_hint() -> &'static str {
    r#"echo ""
echo "按 Enter 键关闭..."
read
"#
}

/// 脚本公共头部：进入项目目录、打印目标信息。
fn script_header(title: &str, project: &Path, device: &str) -> String {
    let dir = quote(&project.to_string_lossy());
    let device = quote(device);
    let project_display = project.display().to_string();
    format!(
        r#"cd {dir} || {{ echo "✗ 无法进入项目目录"; echo ""; echo "按 Enter 键关闭..."; read; exit 1; }}
echo "=== {title} ==="
echo "项目: {project_display}"
DEVICE={device}
echo "设备: $DEVICE"
echo ""
"#
    )
}

/// iOS 构建完成后的公共流程：安装 →（devicectl / ios-deploy）→ 读取 Bundle ID → 启动。
/// 依赖调用方已设置 `$APP`（.app 路径）和 `$DEVICE`。
fn ios_install_launch_tail() -> String {
    format!(
        r#"echo ""
echo "正在安装到设备..."
INSTALLER=""
if xcrun devicectl --version >/dev/null 2>&1; then
    xcrun devicectl device install app --device "$DEVICE" "$APP"
    STATUS=$?
    INSTALLER="devicectl"
elif command -v ios-deploy >/dev/null 2>&1; then
    ios-deploy --id "$DEVICE" --bundle "$APP"
    STATUS=$?
    INSTALLER="ios-deploy"
else
    echo "✗ 未找到 devicectl（需要 Xcode 15+）或 ios-deploy"
    STATUS=1
fi
if [ $STATUS -ne 0 ]; then
    echo ""
    echo "✗ 安装失败（退出码 ${{STATUS}}）"
    {tail}
    exit $STATUS
fi
echo "✓ 安装完成"

echo ""
echo "正在启动应用..."
BUNDLE_ID=$(plutil -extract CFBundleIdentifier raw "$APP/Info.plist" 2>/dev/null)
if [ -z "$BUNDLE_ID" ]; then
    echo "✗ 无法读取 Bundle ID（$APP/Info.plist）"
    {tail}
    exit 1
fi
if [ "$INSTALLER" = "devicectl" ]; then
    xcrun devicectl device process launch --terminate-existing --device "$DEVICE" "$BUNDLE_ID"
    STATUS=$?
elif [ "$INSTALLER" = "ios-deploy" ]; then
    ios-deploy --id "$DEVICE" --justlaunch --bundle "$APP"
    STATUS=$?
else
    STATUS=1
fi

echo ""
if [ $STATUS -eq 0 ]; then
    echo "✓ 构建、安装并启动完成"
else
    echo "✗ 启动失败（退出码 ${{STATUS}}）"
fi
{tail}"#,
        tail = tail_hint(),
    )
}

fn flutter_android_script(project: &Path, device: &str) -> String {
    format!(
        r#"{header}if ! command -v flutter >/dev/null 2>&1; then
    echo "✗ 未找到 flutter 命令，请确认 Flutter SDK 已加入 PATH"
    STATUS=1
elif ! command -v adb >/dev/null 2>&1; then
    echo "✗ 未找到 adb，请安装 Android SDK Platform Tools"
    STATUS=1
else
    flutter build apk --debug
    STATUS=$?
    if [ $STATUS -eq 0 ]; then
        APK="build/app/outputs/flutter-apk/app-debug.apk"
        if [ ! -f "$APK" ]; then
            APK=$(find build/app/outputs/flutter-apk -maxdepth 1 -type f -name '*-debug.apk' 2>/dev/null | head -n 1)
        fi
        if [ -z "$APK" ] || [ ! -f "$APK" ]; then
            APK=$(find build/app/outputs -type f -name '*-debug.apk' 2>/dev/null | head -n 1)
        fi
        if [ -z "$APK" ] || [ ! -f "$APK" ]; then
            echo "✗ 未找到 debug APK（请检查 flutter build apk 的输出）"
            STATUS=1
        else
            # 关键：不要用 Flutter 的 install 子命令。该命令在应用已安装时会先
            # 卸载旧版本再安装，应用数据（登录态等）会被清空。
            # 直接用 `adb install -r` 覆盖安装，保留数据。
            echo ""
            echo "覆盖安装（保留应用数据）: $APK"
            adb -s "$DEVICE" install -r -t "$APK"
            STATUS=$?
            if [ $STATUS -eq 0 ]; then
                APP_ID=$(grep -Eho 'applicationId[[:space:]]*=?[[:space:]]*"[^"]+"' android/app/build.gradle android/app/build.gradle.kts 2>/dev/null \
                    | sed -E 's/.*"([^"]+)"/\1/' | head -n 1)
                if [ -z "$APP_ID" ]; then
                    APP_ID=$(sed -n 's/.*package="\([^"]*\)".*/\1/p' android/app/src/main/AndroidManifest.xml 2>/dev/null | head -n 1)
                fi
                if [ -n "$APP_ID" ]; then
                    echo "正在启动 ${{APP_ID}} ..."
                    if adb -s "$DEVICE" shell monkey -p "$APP_ID" -c android.intent.category.LAUNCHER 1 >/dev/null 2>&1; then
                        echo "✓ 构建、覆盖安装并启动完成（应用数据已保留）"
                    else
                        echo "✓ 构建、覆盖安装完成（自动启动失败，请手动打开；应用数据已保留）"
                    fi
                else
                    echo "✓ 构建、覆盖安装完成（未解析到 applicationId，请手动启动；应用数据已保留）"
                fi
            else
                echo ""
                echo "⚠ 覆盖安装失败。为避免清空应用数据，没有卸载旧版本。"
                echo "  常见原因：签名不一致、版本号回退、存储空间不足。"
            fi
        fi
    fi
fi
if [ $STATUS -ne 0 ]; then
    echo ""
    echo "✗ 构建安装失败（退出码 ${{STATUS}}）"
fi
{tail}"#,
        header = script_header("Flutter Android 构建安装", project, device),
        tail = tail_hint(),
    )
}

/// iOS Flutter 使用 profile 模式：
/// - debug 包必须由 `flutter run` 启动，而 flutter run 的 mDNS/VM service 发现
///   需要 macOS「本地网络」权限，否则报 "Flutter could not access the local network"；
/// - profile 包是 AOT 构建，可以由 devicectl 直接安装并启动，也能随时从桌面点开。
fn flutter_ios_script(project: &Path, device: &str) -> String {
    format!(
        r#"{header}if ! command -v flutter >/dev/null 2>&1; then
    echo "✗ 未找到 flutter 命令，请确认 Flutter SDK 已加入 PATH"
    {tail}
    exit 1
fi

echo "使用 profile 模式构建（iOS debug 包只能由 flutter 工具启动）..."
flutter build ios --profile
STATUS=$?
if [ $STATUS -ne 0 ]; then
    echo ""
    echo "✗ 构建失败（退出码 ${{STATUS}}）"
    {tail}
    exit $STATUS
fi

APP="build/ios/iphoneos/Runner.app"
if [ ! -d "$APP" ]; then
    APP=$(find build/ios/iphoneos -maxdepth 1 -name '*.app' -type d 2>/dev/null | head -n 1)
fi
if [ -z "$APP" ]; then
    echo "✗ 未找到 .app 构建产物"
    {tail}
    exit 1
fi

{install_launch}"#,
        header = script_header("Flutter iOS 构建安装", project, device),
        tail = tail_hint(),
        install_launch = ios_install_launch_tail(),
    )
}

/// Android 原生构建安装：
/// - 找到含 `applicationId` 的 application 模块（优先 `app/`）；
/// - 枚举该模块的 `install*Debug` 任务（自动排除 `*AndroidTest`），
///   多个 flavor 时在终端里让用户选择；
/// - 只执行 `:module:install<Variant>Debug`，避免根级 `installDebug`
///   把各 library 的 androidTest 任务一起拉起来；
/// - 安装后用 `adb shell monkey` 启动 App。
const ANDROID_BUILD_BODY: &str = r#"export ANDROID_SERIAL="$DEVICE"

if ! command -v adb >/dev/null 2>&1; then
    echo "✗ 未找到 adb，请安装 Android SDK Platform Tools"
    echo ""
    echo "按 Enter 键关闭..."
    read
    exit 1
fi

if [ -f ./gradlew ]; then
    run_gradle() { sh ./gradlew "$@"; }
elif command -v gradle >/dev/null 2>&1; then
    run_gradle() { gradle "$@"; }
else
    echo "✗ 未找到 Gradle（缺少 ./gradlew 或 gradle 命令）"
    echo ""
    echo "按 Enter 键关闭..."
    read
    exit 1
fi

# 定位 application 模块（root build.gradle 可能通过 subprojects 统一 apply 插件，
# 因此以 applicationId 作为判断依据）
APP_MODULE=""
APP_BUILD=""
while IFS= read -r f; do
    [ -z "$f" ] && continue
    if grep -Eq 'applicationId[[:space:]]*=?[[:space:]]*"' "$f" 2>/dev/null; then
        d=$(dirname "$f")
        case "$d" in
            ./app|app) APP_MODULE="$d"; APP_BUILD="$f"; break ;;
        esac
        if [ -z "$APP_MODULE" ]; then
            APP_MODULE="$d"
            APP_BUILD="$f"
        fi
    fi
done <<EOF
$(find . -maxdepth 4 \( -name build.gradle -o -name build.gradle.kts \) -not -path '*/build/*' -not -path './.gradle/*' 2>/dev/null)
EOF

if [ -z "$APP_MODULE" ]; then
    echo "✗ 未找到 Android application 模块（build.gradle 中缺少 applicationId）"
    echo ""
    echo "按 Enter 键关闭..."
    read
    exit 1
fi

APP_PATH=$(printf '%s' "$APP_MODULE" | sed 's|^\./||; s|/|:|g')
if [ -n "$APP_PATH" ]; then
    APP_PATH=":$APP_PATH"
fi
echo "应用模块: ${APP_PATH:-<root>}"

echo "正在检测构建变体..."
TASKS=$(run_gradle "${APP_PATH}:tasks" --all --console=plain 2>/dev/null \
    | awk '{print $1}' | grep -E '^install.*Debug$' | sort -u)

if [ -z "$TASKS" ]; then
    if grep -q "productFlavors" "$APP_BUILD" 2>/dev/null; then
        echo "✗ 检测到 productFlavors，但无法获取 install 任务列表"
        echo "  请确认项目能在终端中执行: ./gradlew ${APP_PATH}:tasks"
        echo ""
        echo "按 Enter 键关闭..."
        read
        exit 1
    fi
    TASKS="installDebug"
fi

TASK_COUNT=$(printf '%s\n' "$TASKS" | wc -l | tr -d ' ')
if [ "$TASK_COUNT" -eq 1 ]; then
    INSTALL_TASK=$(printf '%s\n' "$TASKS" | head -n 1)
else
    echo "检测到多个构建变体，请选择要安装的版本："
    PS3="请输入编号: "
    INSTALL_TASK=""
    if [ -t 0 ]; then
        select t in $TASKS; do
            if [ -n "$t" ]; then
                INSTALL_TASK="$t"
                break
            fi
        done
    else
        INSTALL_TASK=$(printf '%s\n' "$TASKS" | head -n 1)
        echo "非交互环境，默认使用: $INSTALL_TASK"
    fi
fi

if [ -z "$INSTALL_TASK" ]; then
    echo "✗ 未选择构建变体"
    echo ""
    echo "按 Enter 键关闭..."
    read
    exit 1
fi

echo ""
echo "执行: ./gradlew ${APP_PATH}:${INSTALL_TASK}（覆盖安装，保留应用数据）"
run_gradle "${APP_PATH}:${INSTALL_TASK}"
STATUS=$?

if [ $STATUS -ne 0 ]; then
    echo ""
    echo "✗ 构建安装失败（退出码 ${STATUS}）"
    echo ""
    echo "按 Enter 键关闭..."
    read
    exit $STATUS
fi

echo "✓ 安装完成"

# 解析 applicationId 并启动 App
APP_ID=$(grep -Eo 'applicationId[[:space:]]*=?[[:space:]]*"[^"]+"' "$APP_BUILD" 2>/dev/null \
    | sed -E 's/.*"([^"]+)"/\1/' | head -n 1)
if [ -z "$APP_ID" ]; then
    APP_ID=$(sed -n 's/.*package="\([^"]*\)".*/\1/p' "$APP_MODULE/src/main/AndroidManifest.xml" 2>/dev/null | head -n 1)
fi

if [ -z "$APP_ID" ]; then
    echo "⚠ 未能解析 applicationId，已安装但未自动启动"
else
    echo "正在启动 ${APP_ID} ..."
    if adb shell monkey -p "$APP_ID" -c android.intent.category.LAUNCHER 1 >/dev/null 2>&1; then
        echo "✓ 构建、安装并启动完成"
    else
        echo "⚠ 安装成功，但自动启动失败（请在手机上手动打开）"
    fi
fi

echo ""
echo "按 Enter 键关闭..."
read
"#;

fn android_script(project: &Path, device: &str) -> String {
    let mut script = script_header("Android 原生构建安装", project, device);
    script.push_str(ANDROID_BUILD_BODY);
    script
}

#[cfg(target_os = "macos")]
fn ios_script(project: &Path, device: &str) -> String {
    format!(
        r#"{header}if ! command -v xcodebuild >/dev/null 2>&1; then
    echo "✗ 未找到 xcodebuild，请安装 Xcode"
    {tail}
    exit 1
fi

WORKSPACE=$(ls -d ./*.xcworkspace 2>/dev/null | head -n 1)
PROJECT=$(ls -d ./*.xcodeproj 2>/dev/null | head -n 1)
if [ -n "$WORKSPACE" ]; then
    TARGET_FLAG="-workspace"
    TARGET="$WORKSPACE"
elif [ -n "$PROJECT" ]; then
    TARGET_FLAG="-project"
    TARGET="$PROJECT"
else
    echo "✗ 当前目录未找到 .xcworkspace / .xcodeproj"
    {tail}
    exit 1
fi

SCHEME=$(xcodebuild -list "$TARGET_FLAG" "$TARGET" 2>/dev/null | awk '/Schemes:/{{f=1; next}} f && NF {{gsub(/^[ \t]+|[ \t]+$/, ""); print; exit}}')
if [ -z "$SCHEME" ]; then
    SCHEME=$(basename "$TARGET")
    SCHEME=${{SCHEME%.xcworkspace}}
    SCHEME=${{SCHEME%.xcodeproj}}
fi

echo "工程: $TARGET"
echo "Scheme: $SCHEME"

# 项目未配置开发团队时，自动使用本机 Apple Development 证书对应的 Team，
# 否则 xcodebuild 会报 "Signing ... requires a development team"。
EXISTING_TEAM=$(xcodebuild "$TARGET_FLAG" "$TARGET" -scheme "$SCHEME" -configuration Debug -showBuildSettings 2>/dev/null \
    | sed -n 's/^ *DEVELOPMENT_TEAM = //p' | sed '/^$/d' | head -n 1)
TEAM_ARG=""
if [ -z "$EXISTING_TEAM" ]; then
    TEAM=$(security find-identity -v -p codesigning 2>/dev/null \
        | sed -En 's/.*Apple Development:.*\(([A-Z0-9]{{10}})\).*/\1/p' | head -n 1)
    if [ -n "$TEAM" ]; then
        echo "项目未配置开发团队，自动使用证书团队: $TEAM"
        TEAM_ARG="DEVELOPMENT_TEAM=$TEAM"
    else
        echo "⚠ 项目未配置开发团队，且本机未找到 Apple Development 证书"
        echo "  请登录 Xcode 的 Apple ID，或在 Signing & Capabilities 中选择 Team"
    fi
fi

echo ""
xcodebuild "$TARGET_FLAG" "$TARGET" -scheme "$SCHEME" -configuration Debug \
    -destination "id=$DEVICE" -derivedDataPath build -allowProvisioningUpdates $TEAM_ARG build
STATUS=$?
if [ $STATUS -ne 0 ]; then
    echo ""
    echo "✗ 构建失败（退出码 ${{STATUS}}）"
    {tail}
    exit $STATUS
fi

APP=$(find build/Build/Products/Debug-iphoneos -maxdepth 1 -name '*.app' -type d 2>/dev/null | head -n 1)
if [ -z "$APP" ]; then
    echo "✗ 未找到 .app 构建产物"
    {tail}
    exit 1
fi

{install_launch}"#,
        header = script_header("iOS 原生构建安装", project, device),
        tail = tail_hint(),
        install_launch = ios_install_launch_tail(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "ftree-test-mobile-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn parses_adb_device_list() {
        let out = "List of devices attached\n\
                   WGWWKNLZWKYDOBHY\tdevice\n\
                   emulator-5554\tdevice\n\
                   unauthorized-device\tunauthorized\n\
                   offline-device\toffline\n";
        assert_eq!(
            parse_adb_devices(out),
            vec!["WGWWKNLZWKYDOBHY", "emulator-5554"]
        );
        assert!(parse_adb_devices("List of devices attached\n\n").is_empty());
        assert!(parse_adb_devices("unauthorized-device\tunauthorized\n").is_empty());
    }

    #[test]
    fn parses_devicectl_connected_physical_device() {
        let out = "\
Name                Hostname   Identifier                                    State       Model                            Reality
-----------------   --------   -------------------------------------------   ---------   ------------------------------   ---------
iPhone                         00008101-000508211A78001E (UDID)              connected   iPhone 12 mini (iPhone13,1)      physical
iPhone 16          F9C8BB9C-E5A8-4687-892D-B1153B605DE9 (UDID)            shutdown    iPhone 16 (iPhone17,3)           simulated
";
        assert_eq!(
            parse_devicectl_devices(out).as_deref(),
            Some("00008101-000508211A78001E")
        );
        // 模拟器/未连接设备不参与
        let only_sim = "iPhone 16  F9C8BB9C-E5A8-4687-892D-B1153B605DE9 (UDID)  shutdown  iPhone 16  simulated\n";
        assert_eq!(parse_devicectl_devices(only_sim), None);
    }

    #[test]
    fn parses_xctrace_devices_section() {
        let out = "\
== Devices ==
macmini (1BDBE5D3-5085-532D-989B-2BFC2FD59890)
iPhone (27.0.1) (00008101-000508211A78001E)

== Simulators ==
iPhone 16 Simulator (18.1) (F9C8BB9C-E5A8-4687-892D-B1153B605DE9)
";
        assert_eq!(
            parse_xctrace_devices(out).as_deref(),
            Some("00008101-000508211A78001E")
        );
        assert_eq!(parse_xctrace_devices("== Devices ==\nmacmini (abc)\n"), None);
    }

    #[test]
    fn generated_scripts_are_valid_bash() {
        let project = Path::new("/tmp/ftree project");
        let mut scripts = vec![
            flutter_android_script(project, "device-1"),
            flutter_ios_script(project, "device-1"),
            android_script(project, "device-1"),
        ];
        #[cfg(target_os = "macos")]
        scripts.push(ios_script(project, "00008101-000508211A78001E"));

        for script in scripts {
            let out = std::process::Command::new("bash")
                .args(["-n", "-c", &script])
                .output()
                .expect("bash 不可用");
            assert!(
                out.status.success(),
                "生成的脚本语法错误:\n{}\n--- script ---\n{script}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }

    /// 用伪造的 flutter / adb 命令执行脚本，返回 (调用参数日志, 脚本输出)。
    #[cfg(unix)]
    fn run_with_fake_flutter(script: &str, tag: &str) -> (String, String) {
        use std::os::unix::fs::PermissionsExt;

        let bin = temp_dir(&format!("{tag}-bin"));
        let log_dir = temp_dir(&format!("{tag}-log"));
        let log = log_dir.join("calls.log");

        let flutter = bin.join("flutter");
        std::fs::write(
            &flutter,
            format!(
                "#!/bin/sh\necho \"flutter $@\" >> '{}'\n\
                 if [ \"$1\" = build ]; then\n\
                 mkdir -p build/app/outputs/flutter-apk\n\
                 : > build/app/outputs/flutter-apk/app-debug.apk\n\
                 fi\nexit 0\n",
                log.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&flutter, std::fs::Permissions::from_mode(0o755)).unwrap();

        let adb = bin.join("adb");
        std::fs::write(
            &adb,
            format!(
                "#!/bin/sh\necho \"adb $@\" >> '{}'\nexit 0\n",
                log.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&adb, std::fs::Permissions::from_mode(0o755)).unwrap();

        let out = std::process::Command::new("bash")
            .arg("-c")
            .arg(script)
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();

        // 末尾的 read 在 stdin 为 /dev/null 时返回 1（EOF），不影响命令校验
        assert!(
            out.stderr.is_empty(),
            "脚本执行报错:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );

        let calls = std::fs::read_to_string(&log).unwrap_or_default();
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();

        let _ = std::fs::remove_dir_all(&bin);
        let _ = std::fs::remove_dir_all(&log_dir);
        (calls, stdout)
    }

    /// 端到端校验 Flutter Android 脚本：先 build，再用 `adb install -r` 覆盖安装
    /// （绝不能走 `flutter install`，它会在已安装时先卸载，清空登录态等数据）。
    #[cfg(unix)]
    #[test]
    fn flutter_android_script_builds_then_overwrite_installs() {
        let project = temp_dir("flutter-android");
        std::fs::create_dir_all(project.join("android/app")).unwrap();
        std::fs::write(
            project.join("android/app/build.gradle.kts"),
            "android {\n    defaultConfig {\n        applicationId = \"com.example.demo\"\n    }\n}\n",
        )
        .unwrap();
        let script = flutter_android_script(&project, "device-1");

        // 防回归：脚本里不能出现会卸载应用的命令
        assert!(!script.contains("flutter install"), "脚本不应使用 flutter install");
        assert!(!script.contains("adb uninstall"), "脚本不应卸载应用");
        assert!(script.contains("install -r -t"), "必须是覆盖安装");

        let (calls, stdout) = run_with_fake_flutter(&script, "flutter-android");

        assert_eq!(
            calls,
            "flutter build apk --debug\n\
             adb -s device-1 install -r -t build/app/outputs/flutter-apk/app-debug.apk\n\
             adb -s device-1 shell monkey -p com.example.demo -c android.intent.category.LAUNCHER 1\n"
        );
        assert!(
            stdout.contains("✓ 构建、覆盖安装并启动完成（应用数据已保留）"),
            "输出: {stdout}"
        );

        let _ = std::fs::remove_dir_all(&project);
    }

    /// iOS 使用 profile 模式构建，再由 devicectl 安装并启动：
    /// - debug 包会提示 "Flutter App can only be launched from flutter tooling"；
    /// - flutter run 又依赖 macOS 本地网络权限做 mDNS 发现。
    #[cfg(unix)]
    #[test]
    fn flutter_ios_script_builds_installs_and_launches() {
        use std::os::unix::fs::PermissionsExt;

        let project = temp_dir("flutter-ios");
        let bin = temp_dir("flutter-ios-bin");
        let log_dir = temp_dir("flutter-ios-log");
        let log = log_dir.join("calls.log");

        let write_exec = |name: &str, body: String| {
            let path = bin.join(name);
            std::fs::write(&path, body).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        };

        // 模拟 flutter build ios --profile 产出 .app
        write_exec(
            "flutter",
            format!(
                "#!/bin/sh\necho \"flutter $@\" >> '{}'\n\
                 if [ \"$1\" = build ] && [ \"$2\" = ios ]; then\n\
                 mkdir -p build/ios/iphoneos/Runner.app\n\
                 echo '<plist/>' > build/ios/iphoneos/Runner.app/Info.plist\n\
                 fi\nexit 0\n",
                log.display()
            ),
        );
        // devicectl 的 version / install / launch 全部成功并记录
        write_exec(
            "xcrun",
            format!(
                "#!/bin/sh\necho \"xcrun $@\" >> '{}'\nexit 0\n",
                log.display()
            ),
        );
        // Bundle ID 读取
        write_exec("plutil", "#!/bin/sh\necho com.example.demo\n".to_string());

        let script = flutter_ios_script(&project, "device-1");
        let out = std::process::Command::new("bash")
            .arg("-c")
            .arg(&script)
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();

        assert!(
            out.stderr.is_empty(),
            "脚本执行报错:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(
            std::fs::read_to_string(&log).unwrap(),
            "flutter build ios --profile\n\
             xcrun devicectl --version\n\
             xcrun devicectl device install app --device device-1 build/ios/iphoneos/Runner.app\n\
             xcrun devicectl device process launch --terminate-existing --device device-1 com.example.demo\n"
        );
        assert!(
            String::from_utf8_lossy(&out.stdout).contains("✓ 构建、安装并启动完成"),
            "输出: {}",
            String::from_utf8_lossy(&out.stdout)
        );

        let _ = std::fs::remove_dir_all(&project);
        let _ = std::fs::remove_dir_all(&bin);
        let _ = std::fs::remove_dir_all(&log_dir);
    }

    /// 原生 iOS：项目没配 DEVELOPMENT_TEAM 时自动用本机证书团队，
/// 并验证构建失败时退出码能正确显示（不是 `??`）。
    #[cfg(all(target_os = "macos", unix))]
    #[test]
    fn ios_native_script_auto_selects_team_and_reports_exit_code() {
        use std::os::unix::fs::PermissionsExt;

        let project = temp_dir("ios-native");
        std::fs::create_dir_all(project.join("Demo.xcodeproj")).unwrap();
        let bin = temp_dir("ios-native-bin");
        let log_dir = temp_dir("ios-native-log");
        let log = log_dir.join("calls.log");

        let write_exec = |name: &str, body: String| {
            let path = bin.join(name);
            std::fs::write(&path, body).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        };

        write_exec(
            "xcodebuild",
            format!(
                "#!/bin/sh\necho \"xcodebuild $@\" >> '{}'\n\
                 case \"$*\" in\n\
                 *-showBuildSettings*) echo \"    DEVELOPMENT_TEAM = \"; exit 0 ;;\n\
                 *-list*) printf 'Information about project:\\n    Schemes:\\n        Demo\\n'; exit 0 ;;\n\
                 *) echo \"** BUILD FAILED **\"; exit 65 ;;\n\
                 esac\n",
                log.display()
            ),
        );
        // 模拟本机唯一的 Apple Development 证书
        write_exec(
            "security",
            "#!/bin/sh\necho '  1) ABC \"Apple Development: Test (FAKETEAM01)\"'\n".to_string(),
        );

        let script = ios_script(&project, "device-1");
        let out = std::process::Command::new("bash")
            .arg("-c")
            .arg(&script)
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();

        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            stdout.contains("自动使用证书团队: FAKETEAM01"),
            "未自动选择团队，输出:\n{stdout}"
        );
        assert!(
            stdout.contains("✗ 构建失败（退出码 65）"),
            "退出码显示异常，输出:\n{stdout}"
        );
        assert_eq!(out.status.code(), Some(65));

        let calls = std::fs::read_to_string(&log).unwrap();
        assert!(
            calls.contains("DEVELOPMENT_TEAM=FAKETEAM01"),
            "构建命令未带上团队参数:\n{calls}"
        );

        let _ = std::fs::remove_dir_all(&project);
        let _ = std::fs::remove_dir_all(&bin);
        let _ = std::fs::remove_dir_all(&log_dir);
    }

    #[test]
    fn detects_flutter_project_from_nested_dir() {
        let root = temp_dir("flutter");
        std::fs::create_dir_all(root.join("lib/src")).unwrap();
        std::fs::create_dir_all(root.join("android")).unwrap();
        std::fs::write(
            root.join("pubspec.yaml"),
            "name: demo\ndependencies:\n  flutter:\n    sdk: flutter\n",
        )
        .unwrap();

        let nested = root.join("lib/src");
        assert_eq!(
            find_project_root(&nested, &root, is_flutter_project),
            Some(root.clone())
        );

        // 纯 Dart 包不算 Flutter 项目
        std::fs::write(root.join("pubspec.yaml"), "name: demo\ndependencies:\n  path: ^1.9.0\n")
            .unwrap();
        assert_eq!(find_project_root(&nested, &root, is_flutter_project), None);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn detects_native_android_project() {
        let root = temp_dir("android");
        std::fs::create_dir_all(root.join("app/src/main")).unwrap();
        std::fs::write(root.join("settings.gradle.kts"), "include(\":app\")\n").unwrap();
        std::fs::write(
            root.join("app/build.gradle.kts"),
            "plugins { id(\"com.android.application\") }\n",
        )
        .unwrap();
        std::fs::write(root.join("app/src/main/AndroidManifest.xml"), "<manifest/>").unwrap();

        let nested = root.join("app/src/main");
        assert_eq!(
            find_android_project_root(&nested, &root),
            Some(root.clone())
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn detects_native_ios_project() {
        let root = temp_dir("ios");
        std::fs::create_dir_all(root.join("Demo.xcodeproj")).unwrap();
        std::fs::create_dir_all(root.join("Sources")).unwrap();

        let nested = root.join("Sources");
        assert_eq!(
            find_project_root(&nested, &root, is_ios_project),
            Some(root.clone())
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}